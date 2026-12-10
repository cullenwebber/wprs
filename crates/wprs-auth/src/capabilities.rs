//! wp-includes/capabilities.php (map_meta_cap, user_can, current_user_can,
//! author_can, is_super_admin and the default `user_has_cap` callbacks) and
//! class-wp-user.php role/capability loading and has_cap, single site only.
//!
//! Data comes from [`CapabilityContext`]: raw post/comment/term/user rows, meta
//! values and the request's current user. The registered core post types,
//! taxonomies and post statuses are the pinned registrations (verified against
//! PHP by `suite:caps`). Branches that would need a PHP warning, an object
//! argument other than the block-editor context, a non-scalar filter result or
//! a callback on an object-valued filter (`get_post_status`, `get_term`,
//! `get_comment`, metadata short-circuits, deprecated auth filters) return
//! [`CapError::Unsupported`] instead of a guess.
use crate::roles::RoleContext;
use std::fmt;
use wprs_hooks::{Callback, HookContext, Registry, apply_filters, do_action};
use wprs_options::OptionError;
use wprs_php::{Key, PhpArray, Value};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CapError {
    Unsupported(&'static str),
    Database,
    Option(String),
}
impl fmt::Display for CapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(part) => write!(f, "Capability behavior is not implemented: {part}"),
            Self::Database => f.write_str("Capability database read failed"),
            Self::Option(error) => write!(f, "Capability option read failed: {error}"),
        }
    }
}
impl std::error::Error for CapError {}
impl From<OptionError> for CapError {
    fn from(error: OptionError) -> Self {
        Self::Option(error.to_string())
    }
}

/// A `wp_posts` row as WP_Post::get_instance reads it (raw filter).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapPost {
    pub id: u64,
    /// `post_author` as stored text; PHP tests its string truthiness.
    pub post_author: Vec<u8>,
    pub post_status: Vec<u8>,
    pub post_type: Vec<u8>,
    pub post_parent: u64,
}

/// One `terms`/`term_taxonomy` join row for a term ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapTerm {
    pub term_id: u64,
    pub taxonomy: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetaKind {
    Post,
    User,
}
impl MetaKind {
    fn name(self) -> &'static str {
        match self {
            Self::Post => "post",
            Self::User => "user",
        }
    }
}

/// wp-config constants read by map_meta_cap and _doing_it_wrong; each is
/// "defined and truthy".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CapConstants {
    pub wp_debug: bool,
    pub disallow_file_edit: bool,
    pub disallow_file_mods: bool,
    pub allow_unfiltered_uploads: bool,
    pub disallow_unfiltered_html: bool,
}

/// Request-owned capability state: `$post_type_meta_caps` additions made by
/// get_post_type_capabilities during the request, and callback failures.
#[derive(Debug, Default)]
pub struct CapState {
    meta_caps: Vec<(Vec<u8>, &'static str)>,
    edit_block_binding_types: Vec<&'static str>,
    deferred: Option<CapError>,
}

pub trait CapabilityContext: RoleContext {
    fn cap_state(&mut self) -> &mut CapState;
    fn cap_constants(&self) -> CapConstants;
    /// get_current_user_id(): 0 when logged out or the user row is missing.
    fn current_user_id(&self) -> u64;
    /// `$wpdb->get_blog_prefix() . 'capabilities'`.
    fn cap_key(&self) -> String;
    /// `SELECT * FROM posts WHERE ID = id` (id > 0).
    fn cap_post(&mut self, id: u64) -> Result<Option<CapPost>, CapError>;
    /// The comment's raw `comment_post_ID`, or None when no row exists.
    fn cap_comment_post_id(&mut self, id: i64) -> Result<Option<Vec<u8>>, CapError>;
    /// Every terms/term_taxonomy join row for the term ID, in database order.
    fn cap_term_rows(&mut self, id: i64) -> Result<Vec<CapTerm>, CapError>;
    /// Whether a users row with this ID (> 0) exists.
    fn cap_user_exists(&mut self, id: u64) -> Result<bool, CapError>;
    /// The first (lowest meta_id) stored value for the key, decoded; None
    /// when no row exists.
    fn cap_meta(
        &mut self,
        kind: MetaKind,
        object_id: u64,
        key: &[u8],
    ) -> Result<Option<Value>, CapError>;
    /// `$GLOBALS['post']->ID`, when a global post is set.
    fn cap_global_post(&self) -> Option<u64> {
        None
    }
    /// `$GLOBALS['comment']->comment_ID`, when a global comment is set.
    fn cap_global_comment(&self) -> Option<u64> {
        None
    }
    /// Whether this request is running in WordPress Multisite mode.
    fn is_multisite(&self) -> bool {
        false
    }
    /// `user_login` for a user ID (> 0), used by multisite `is_super_admin()`.
    fn cap_user_login(&mut self, _id: u64) -> Result<Option<Vec<u8>>, CapError> {
        Ok(None)
    }
}

fn key(name: &[u8]) -> Key {
    Key::from_bytes(name.to_vec())
}
fn text(bytes: &[u8]) -> Value {
    Value::String(bytes.to_vec())
}
fn list(caps: &[Vec<u8>]) -> Value {
    let mut array = PhpArray::new();
    for (i, cap) in caps.iter().enumerate() {
        array.insert(Key::Int(i as i64), text(cap));
    }
    Value::Array(array)
}
fn args_array(args: &[Value]) -> Value {
    let mut array = PhpArray::new();
    for (i, arg) in args.iter().enumerate() {
        array.insert(Key::Int(i as i64), arg.clone());
    }
    Value::Array(array)
}
/// PHP empty().
fn empty(value: &Value) -> bool {
    !value.to_bool()
}
fn has_filter<C: HookContext>(ctx: &mut C, name: &str) -> bool {
    ctx.hooks().has(name, None, None).to_bool()
}
fn hook_text(bytes: &[u8]) -> Result<&str, CapError> {
    std::str::from_utf8(bytes).map_err(|_| CapError::Unsupported("non-UTF-8 hook names"))
}
fn take_deferred<C: CapabilityContext>(ctx: &mut C) -> Result<(), CapError> {
    match ctx.cap_state().deferred.take() {
        Some(error) => Err(error),
        None => Ok(()),
    }
}
/// String interpolation of a scalar argument ("{$meta_key}").
fn interpolate(value: &Value) -> Result<Vec<u8>, CapError> {
    match value {
        Value::String(s) => Ok(s.clone()),
        Value::Int(n) => Ok(n.to_string().into_bytes()),
        Value::Bool(true) => Ok(b"1".to_vec()),
        Value::Bool(false) | Value::Null => Ok(Vec::new()),
        _ => Err(CapError::Unsupported("non-scalar meta keys")),
    }
}

// ---------------------------------------------------------------------------
// Registered core objects.

/// A registered core post type's `map_meta_cap`, `capability_type` (singular
/// base) and `cap` object, in property order.
pub struct PostTypeCaps {
    pub name: &'static str,
    pub map_meta_cap: bool,
    pub capability_type: &'static str,
    pub cap: &'static [(&'static str, &'static str)],
}
impl PostTypeCaps {
    pub fn get(&self, name: &str) -> Option<&'static str> {
        self.cap.iter().find(|(k, _)| *k == name).map(|(_, v)| *v)
    }
}

macro_rules! caps {
    ($ep:expr, $rp:expr, $dp:expr, $eps:expr, $eop:expr, $dps:expr, $pp:expr, $rpp:expr,
     $read:expr, $dpp:expr, $dpubp:expr, $dop:expr, $eprp:expr, $epubp:expr, $cp:expr) => {
        &[
            ("edit_post", $ep),
            ("read_post", $rp),
            ("delete_post", $dp),
            ("edit_posts", $eps),
            ("edit_others_posts", $eop),
            ("delete_posts", $dps),
            ("publish_posts", $pp),
            ("read_private_posts", $rpp),
            ("read", $read),
            ("delete_private_posts", $dpp),
            ("delete_published_posts", $dpubp),
            ("delete_others_posts", $dop),
            ("edit_private_posts", $eprp),
            ("edit_published_posts", $epubp),
            ("create_posts", $cp),
        ]
    };
}
const ETO: &str = "edit_theme_options";
const POST_CAPS: &[(&str, &str)] = caps!(
    "edit_post",
    "read_post",
    "delete_post",
    "edit_posts",
    "edit_others_posts",
    "delete_posts",
    "publish_posts",
    "read_private_posts",
    "read",
    "delete_private_posts",
    "delete_published_posts",
    "delete_others_posts",
    "edit_private_posts",
    "edit_published_posts",
    "edit_posts"
);
const fn post_like(name: &'static str) -> PostTypeCaps {
    PostTypeCaps {
        name,
        map_meta_cap: true,
        capability_type: "post",
        cap: POST_CAPS,
    }
}

/// post.php::create_initial_post_types as resolved by get_post_type_capabilities.
pub const POST_TYPES: &[PostTypeCaps] = &[
    post_like("post"),
    PostTypeCaps {
        name: "page",
        map_meta_cap: true,
        capability_type: "page",
        cap: caps!(
            "edit_page",
            "read_page",
            "delete_page",
            "edit_pages",
            "edit_others_pages",
            "delete_pages",
            "publish_pages",
            "read_private_pages",
            "read",
            "delete_private_pages",
            "delete_published_pages",
            "delete_others_pages",
            "edit_private_pages",
            "edit_published_pages",
            "edit_pages"
        ),
    },
    PostTypeCaps {
        name: "attachment",
        map_meta_cap: true,
        capability_type: "post",
        cap: caps!(
            "edit_post",
            "read_post",
            "delete_post",
            "edit_posts",
            "edit_others_posts",
            "delete_posts",
            "publish_posts",
            "read_private_posts",
            "read",
            "delete_private_posts",
            "delete_published_posts",
            "delete_others_posts",
            "edit_private_posts",
            "edit_published_posts",
            "upload_files"
        ),
    },
    post_like("revision"),
    PostTypeCaps {
        name: "nav_menu_item",
        map_meta_cap: true,
        capability_type: "edit_theme_options",
        cap: caps!(
            "edit_post",
            "read_post",
            "delete_post",
            ETO,
            ETO,
            ETO,
            ETO,
            ETO,
            "read",
            ETO,
            ETO,
            ETO,
            ETO,
            ETO,
            ETO
        ),
    },
    PostTypeCaps {
        name: "custom_css",
        map_meta_cap: false,
        capability_type: "post",
        cap: &[
            ("edit_post", "edit_css"),
            ("read_post", "read"),
            ("delete_post", ETO),
            ("edit_posts", "edit_css"),
            ("edit_others_posts", "edit_css"),
            ("delete_posts", ETO),
            ("publish_posts", ETO),
            ("read_private_posts", "read"),
            ("delete_published_posts", ETO),
            ("delete_private_posts", ETO),
            ("delete_others_posts", ETO),
            ("edit_published_posts", "edit_css"),
            ("create_posts", "edit_css"),
        ],
    },
    PostTypeCaps {
        name: "customize_changeset",
        map_meta_cap: true,
        capability_type: "customize_changeset",
        cap: caps!(
            "customize",
            "customize",
            "customize",
            "customize",
            "customize",
            "customize",
            "customize",
            "customize",
            "read",
            "customize",
            "customize",
            "customize",
            "customize",
            "do_not_allow",
            "customize"
        ),
    },
    post_like("oembed_cache"),
    post_like("user_request"),
    PostTypeCaps {
        name: "wp_block",
        map_meta_cap: true,
        capability_type: "block",
        cap: caps!(
            "edit_block",
            "read_block",
            "delete_block",
            "edit_posts",
            "edit_others_posts",
            "delete_posts",
            "publish_blocks",
            "read_private_blocks",
            "edit_posts",
            "delete_private_blocks",
            "delete_published_posts",
            "delete_others_posts",
            "edit_private_blocks",
            "edit_published_posts",
            "publish_posts"
        ),
    },
    PostTypeCaps {
        name: "wp_template",
        map_meta_cap: true,
        capability_type: "template",
        cap: caps!(
            "edit_template",
            "read_template",
            "delete_template",
            ETO,
            ETO,
            ETO,
            ETO,
            ETO,
            ETO,
            ETO,
            ETO,
            ETO,
            ETO,
            ETO,
            ETO
        ),
    },
    PostTypeCaps {
        name: "wp_template_part",
        map_meta_cap: true,
        capability_type: "post",
        cap: caps!(
            "edit_post",
            "read_post",
            "delete_post",
            ETO,
            ETO,
            ETO,
            ETO,
            ETO,
            ETO,
            ETO,
            ETO,
            ETO,
            ETO,
            ETO,
            ETO
        ),
    },
    PostTypeCaps {
        name: "wp_global_styles",
        map_meta_cap: true,
        capability_type: "post",
        cap: caps!(
            "edit_post",
            "read_post",
            "delete_post",
            ETO,
            ETO,
            "delete_posts",
            "publish_posts",
            "read_private_posts",
            "edit_posts",
            "delete_private_posts",
            ETO,
            ETO,
            "edit_private_posts",
            ETO,
            ETO
        ),
    },
    PostTypeCaps {
        name: "wp_navigation",
        map_meta_cap: true,
        capability_type: "post",
        cap: caps!(
            "edit_post",
            "read_post",
            "delete_post",
            ETO,
            ETO,
            ETO,
            ETO,
            ETO,
            "read",
            ETO,
            ETO,
            ETO,
            ETO,
            ETO,
            ETO
        ),
    },
    font("wp_font_family"),
    font("wp_font_face"),
];
const fn font(name: &'static str) -> PostTypeCaps {
    PostTypeCaps {
        name,
        map_meta_cap: true,
        capability_type: "post",
        cap: caps!(
            "edit_post",
            "read_post",
            "delete_post",
            ETO,
            ETO,
            ETO,
            ETO,
            ETO,
            ETO,
            "delete_private_posts",
            ETO,
            ETO,
            "edit_private_posts",
            ETO,
            ETO
        ),
    }
}

pub fn post_type(name: &[u8]) -> Option<&'static PostTypeCaps> {
    POST_TYPES.iter().find(|t| t.name.as_bytes() == name)
}

/// The global `$post_type_meta_caps` after core registration, in order.
pub const POST_TYPE_META_CAPS: &[(&str, &str)] = &[
    ("edit_post", "edit_post"),
    ("read_post", "read_post"),
    ("delete_post", "delete_post"),
    ("edit_page", "edit_post"),
    ("read_page", "read_post"),
    ("delete_page", "delete_post"),
    ("customize", "delete_post"),
    ("edit_block", "edit_post"),
    ("read_block", "read_post"),
    ("delete_block", "delete_post"),
    ("edit_template", "edit_post"),
    ("read_template", "read_post"),
    ("delete_template", "delete_post"),
];

/// Taxonomy `cap` objects (manage, edit, delete, assign).
pub const TAXONOMIES: &[(&str, [&str; 4])] = &[
    (
        "category",
        [
            "manage_categories",
            "edit_categories",
            "delete_categories",
            "assign_categories",
        ],
    ),
    (
        "post_tag",
        [
            "manage_post_tags",
            "edit_post_tags",
            "delete_post_tags",
            "assign_post_tags",
        ],
    ),
    ("nav_menu", [ETO, ETO, ETO, ETO]),
    (
        "link_category",
        [
            "manage_links",
            "manage_links",
            "manage_links",
            "manage_links",
        ],
    ),
    (
        "post_format",
        [
            "manage_categories",
            "manage_categories",
            "manage_categories",
            "edit_posts",
        ],
    ),
    (
        "wp_theme",
        [
            "manage_categories",
            "manage_categories",
            "manage_categories",
            "edit_posts",
        ],
    ),
    (
        "wp_template_part_area",
        [
            "manage_categories",
            "manage_categories",
            "manage_categories",
            "edit_posts",
        ],
    ),
    (
        "wp_pattern_category",
        [
            "manage_categories",
            "manage_categories",
            "manage_categories",
            "edit_posts",
        ],
    ),
];
/// get_taxonomy( $name ) is not false.
pub fn taxonomy_registered(name: &[u8]) -> bool {
    taxonomy(name).is_some()
}

fn taxonomy(name: &[u8]) -> Option<&'static [&'static str; 4]> {
    TAXONOMIES
        .iter()
        .find(|(n, _)| n.as_bytes() == name)
        .map(|(_, caps)| caps)
}

/// Registered post statuses as (name, public, private). Mirrors
/// wprs-model::registry::POST_STATUSES (that crate depends on this one).
const POST_STATUSES: &[(&str, bool, bool)] = &[
    ("publish", true, false),
    ("future", false, false),
    ("draft", false, false),
    ("pending", false, false),
    ("private", false, true),
    ("trash", false, false),
    ("auto-draft", false, false),
    ("inherit", false, false),
    ("request-pending", false, false),
    ("request-confirmed", false, false),
    ("request-failed", false, false),
    ("request-completed", false, false),
];

// ---------------------------------------------------------------------------
// Object lookups.

/// functions.php::_doing_it_wrong for map_meta_cap. The action runs; with
/// WP_DEBUG the trigger filter runs too, but no notice is emitted.
fn doing_it_wrong<C: CapabilityContext>(ctx: &mut C, message: Vec<u8>, version: &str) {
    let args = [
        text(b"map_meta_cap"),
        Value::String(message),
        text(version.as_bytes()),
    ];
    do_action(ctx, "doing_it_wrong_run", &args);
    if ctx.cap_constants().wp_debug {
        apply_filters(
            ctx,
            "doing_it_wrong_trigger_error",
            Value::Bool(true),
            &args,
        );
    }
}
fn code(cap: &[u8]) -> Vec<u8> {
    [b"<code>".as_slice(), cap, b"</code>"].concat()
}
fn missing_object<C: CapabilityContext>(ctx: &mut C, cap: &[u8], object: &str) {
    let message = [
        b"When checking for the ".as_slice(),
        &code(cap),
        b" capability, you must always check it against a specific ",
        object.as_bytes(),
        b".",
    ]
    .concat();
    doing_it_wrong(ctx, message, "6.1.0");
}

/// post.php::get_post for an ID-like argument (no WP_Post objects).
fn get_post<C: CapabilityContext>(ctx: &mut C, post: &Value) -> Result<Option<CapPost>, CapError> {
    let post = match (empty(post), ctx.cap_global_post()) {
        (true, Some(id)) => Value::Int(id as i64),
        _ => post.clone(),
    };
    if matches!(post, Value::Object { .. }) {
        return Err(CapError::Unsupported("post object arguments"));
    }
    if post.numeric_value().is_none() {
        return Ok(None);
    }
    let id = post.to_int();
    if id <= 0 {
        return Ok(None);
    }
    ctx.cap_post(id as u64)
}

/// meta.php::get_metadata(..., single = true).
fn get_meta<C: CapabilityContext>(
    ctx: &mut C,
    kind: MetaKind,
    object_id: u64,
    meta_key: &[u8],
) -> Result<Value, CapError> {
    if object_id == 0 {
        return Ok(Value::Bool(false));
    }
    let name = kind.name();
    if has_filter(ctx, &format!("get_{name}_metadata")) {
        return Err(CapError::Unsupported(
            "get_*_metadata short-circuit filters",
        ));
    }
    match ctx.cap_meta(kind, object_id, meta_key)? {
        Some(value) => Ok(value),
        None => {
            if has_filter(ctx, &format!("default_{name}_metadata")) {
                return Err(CapError::Unsupported("default metadata filters"));
            }
            Ok(text(b""))
        }
    }
}

/// post.php::get_post_status for a resolved post.
fn get_post_status<C: CapabilityContext>(ctx: &mut C, post: &CapPost) -> Result<Value, CapError> {
    let mut status = text(&post.post_status);
    if post.post_type == b"attachment" && post.post_status == b"inherit" {
        let parent = if post.post_parent == 0 {
            None
        } else {
            get_post(ctx, &Value::Int(post.post_parent as i64))?
        };
        match parent {
            None => status = text(b"publish"),
            Some(_) if post.id == post.post_parent => status = text(b"publish"),
            Some(parent) => {
                let parent_status = get_post_status(ctx, &parent)?;
                if parent_status == text(b"trash") {
                    status = get_meta(ctx, MetaKind::Post, parent.id, b"_wp_trash_meta_status")?;
                    if empty(&status) {
                        status = text(b"publish");
                    }
                } else {
                    status = parent_status;
                }
            }
        }
    } else if post.post_type == b"attachment"
        && !matches!(
            post.post_status.as_slice(),
            b"private" | b"trash" | b"auto-draft"
        )
    {
        status = text(b"publish");
    }
    if has_filter(ctx, "get_post_status") {
        return Err(CapError::Unsupported("get_post_status filter callbacks"));
    }
    Ok(status)
}

/// comment.php::get_comment for an ID-like argument: the comment_post_ID.
fn get_comment<C: CapabilityContext>(
    ctx: &mut C,
    comment: &Value,
) -> Result<Option<Vec<u8>>, CapError> {
    let comment = match (empty(comment), ctx.cap_global_comment()) {
        (true, Some(id)) => Value::Int(id as i64),
        _ => comment.clone(),
    };
    if matches!(comment, Value::Object { .. }) {
        return Err(CapError::Unsupported("comment object arguments"));
    }
    if comment.numeric_value().is_none() {
        return Ok(None);
    }
    let id = comment.to_int();
    if id == 0 {
        return Ok(None);
    }
    let Some(post_id) = ctx.cap_comment_post_id(id)? else {
        return Ok(None);
    };
    if has_filter(ctx, "get_comment") {
        return Err(CapError::Unsupported("get_comment filter callbacks"));
    }
    Ok(Some(post_id))
}

enum TermLookup {
    Missing,
    Error,
    Found(CapTerm),
}
/// taxonomy.php::get_term(int) via WP_Term::get_instance without a taxonomy.
fn get_term<C: CapabilityContext>(ctx: &mut C, term_id: i64) -> Result<TermLookup, CapError> {
    if term_id == 0 {
        return Ok(TermLookup::Error);
    }
    let rows = ctx.cap_term_rows(term_id)?;
    if rows.is_empty() {
        return Ok(TermLookup::Missing);
    }
    let mut found = None;
    if rows.len() == 1 {
        found = rows.into_iter().next();
    } else {
        for row in rows {
            if taxonomy(&row.taxonomy).is_none() {
                continue;
            }
            if found.is_some() {
                return Ok(TermLookup::Error);
            }
            found = Some(row);
        }
    }
    let Some(term) = found else {
        return Ok(TermLookup::Missing);
    };
    if taxonomy(&term.taxonomy).is_none() {
        return Ok(TermLookup::Error);
    }
    let specific = format!("get_{}", hook_text(&term.taxonomy)?);
    if has_filter(ctx, "get_term") || has_filter(ctx, &specific) {
        return Err(CapError::Unsupported("get_term filter callbacks"));
    }
    Ok(TermLookup::Found(term))
}

/// class-wp-user.php::WP_User::get_data_by('id') existence.
fn user_exists<C: CapabilityContext>(ctx: &mut C, id: &Value) -> Result<Option<u64>, CapError> {
    if matches!(id, Value::Object { .. }) || id.numeric_value().is_none() {
        return Ok(None);
    }
    let id = id.to_int();
    if id < 1 {
        return Ok(None);
    }
    Ok(ctx.cap_user_exists(id as u64)?.then_some(id as u64))
}

/// meta.php::get_object_subtype.
fn get_object_subtype<C: CapabilityContext>(
    ctx: &mut C,
    object_type: &str,
    object_id: i64,
) -> Result<Value, CapError> {
    let subtype: Vec<u8> = match object_type {
        "post" => get_post(ctx, &Value::Int(object_id))?
            .map(|post| post.post_type)
            .unwrap_or_default(),
        "term" => match get_term(ctx, object_id)? {
            TermLookup::Found(term) => term.taxonomy,
            _ => Vec::new(),
        },
        "comment" => get_comment(ctx, &Value::Int(object_id))?
            .map(|_| b"comment".to_vec())
            .unwrap_or_default(),
        _ => user_exists(ctx, &Value::Int(object_id))?
            .map(|_| b"user".to_vec())
            .unwrap_or_default(),
    };
    Ok(apply_filters(
        ctx,
        &format!("get_object_subtype_{object_type}"),
        Value::String(subtype),
        &[Value::Int(object_id)],
    ))
}

/// meta.php::is_protected_meta.
pub fn is_protected_meta<C: HookContext>(
    ctx: &mut C,
    meta_key: &[u8],
    meta_type: &str,
) -> Result<bool, CapError> {
    let (sanitized, _) = wprs_php::pcre::preg_replace(b"/[^\x20-\x7E\\p{L}]/", b"", meta_key, None)
        .map_err(|_| CapError::Unsupported("is_protected_meta PCRE failure"))?;
    let protected = sanitized.first() == Some(&b'_');
    Ok(apply_filters(
        ctx,
        "is_protected_meta",
        Value::Bool(protected),
        &[text(meta_key), text(meta_type.as_bytes())],
    )
    .to_bool())
}

fn file_mod_allowed<C: CapabilityContext>(ctx: &mut C, context: &str) -> bool {
    let allowed = !ctx.cap_constants().disallow_file_mods;
    apply_filters(
        ctx,
        "file_mod_allowed",
        Value::Bool(allowed),
        &[text(context.as_bytes())],
    )
    .to_bool()
}

fn option_int<C: CapabilityContext>(ctx: &mut C, name: &str) -> Result<i64, CapError> {
    Ok(wprs_options::get(ctx, name, None)?.to_int())
}

fn unregistered_type<C: CapabilityContext>(ctx: &mut C, post_type: &[u8], cap: &[u8]) {
    let message = [
        b"The post type ".as_slice(),
        &code(post_type),
        b" is not registered, so it may not be reliable to check the capability ",
        &code(cap),
        b" against a post of that type.",
    ]
    .concat();
    doing_it_wrong(ctx, message, "4.4.0");
}

// ---------------------------------------------------------------------------
// map_meta_cap.

/// capabilities.php::map_meta_cap, including the `map_meta_cap` filter.
pub fn map_meta_cap<C: CapabilityContext>(
    ctx: &mut C,
    cap: &[u8],
    user_id: i64,
    args: &[Value],
) -> Result<Vec<Vec<u8>>, CapError> {
    let mut caps: Vec<Vec<u8>> = Vec::new();
    let mut filter_cap = cap.to_vec();
    let arg0 = args.first().filter(|v| !matches!(v, Value::Null));
    let push = |caps: &mut Vec<Vec<u8>>, s: &str| caps.push(s.as_bytes().to_vec());
    match cap {
        b"remove_user" => {
            let own = match arg0 {
                Some(arg) => user_id == arg.to_int() && !is_super_admin(ctx, user_id)?,
                None => false,
            };
            push(&mut caps, if own { "do_not_allow" } else { "remove_users" });
        }
        b"promote_user" | b"add_users" => push(&mut caps, "promote_users"),
        b"edit_user" | b"edit_users" => {
            if user_id < 1 {
                push(&mut caps, "do_not_allow");
            } else if !(cap == b"edit_user" && arg0.is_some_and(|a| user_id == a.to_int())) {
                if ctx.is_multisite() && !is_super_admin(ctx, user_id)? {
                    push(&mut caps, "do_not_allow");
                } else {
                    push(&mut caps, "edit_users");
                }
            }
        }
        b"delete_post" | b"delete_page" | b"edit_post" | b"edit_page" => {
            let delete = cap.starts_with(b"delete_");
            let singular = cap == b"delete_post" || cap == b"edit_post";
            let Some(arg) = arg0 else {
                missing_object(ctx, cap, if singular { "post" } else { "page" });
                push(&mut caps, "do_not_allow");
                return finish(ctx, caps, &filter_cap, user_id, args);
            };
            let Some(mut post) = get_post(ctx, arg)? else {
                push(&mut caps, "do_not_allow");
                return finish(ctx, caps, &filter_cap, user_id, args);
            };
            if post.post_type == b"revision" {
                if delete {
                    push(&mut caps, "do_not_allow");
                    return finish(ctx, caps, &filter_cap, user_id, args);
                }
                match get_post(ctx, &Value::Int(post.post_parent as i64))? {
                    Some(parent) => post = parent,
                    None => {
                        push(&mut caps, "do_not_allow");
                        return finish(ctx, caps, &filter_cap, user_id, args);
                    }
                }
            }
            if delete {
                let id = post.id as i64;
                if option_int(ctx, "page_for_posts")? == id
                    || option_int(ctx, "page_on_front")? == id
                {
                    push(&mut caps, "manage_options");
                    return finish(ctx, caps, &filter_cap, user_id, args);
                }
            }
            let Some(post_type) = post_type(&post.post_type) else {
                unregistered_type(ctx, &post.post_type, cap);
                push(&mut caps, "edit_others_posts");
                return finish(ctx, caps, &filter_cap, user_id, args);
            };
            let property = hook_text(cap)?;
            if !post_type.map_meta_cap {
                let Some(mapped) = post_type.get(property) else {
                    return Err(CapError::Unsupported("undefined post type cap property"));
                };
                push(&mut caps, mapped);
                if singular {
                    filter_cap = mapped.as_bytes().to_vec();
                }
                return finish(ctx, caps, &filter_cap, user_id, args);
            }
            let verb = if delete { "delete" } else { "edit" };
            let get = |name: String| -> Result<&'static str, CapError> {
                post_type
                    .get(&name)
                    .ok_or(CapError::Unsupported("undefined post type cap property"))
            };
            let published = matches!(post.post_status.as_slice(), b"publish" | b"future");
            if is_author(&post, user_id) {
                if published {
                    push(&mut caps, get(format!("{verb}_published_posts"))?);
                } else if post.post_status == b"trash" {
                    let status = get_meta(ctx, MetaKind::Post, post.id, b"_wp_trash_meta_status")?;
                    if status == text(b"publish") || status == text(b"future") {
                        push(&mut caps, get(format!("{verb}_published_posts"))?);
                    } else {
                        push(&mut caps, get(format!("{verb}_posts"))?);
                    }
                } else {
                    push(&mut caps, get(format!("{verb}_posts"))?);
                }
            } else {
                push(&mut caps, get(format!("{verb}_others_posts"))?);
                if published {
                    push(&mut caps, get(format!("{verb}_published_posts"))?);
                } else if post.post_status == b"private" {
                    push(&mut caps, get(format!("{verb}_private_posts"))?);
                }
            }
            if option_int(ctx, "wp_page_for_privacy_policy")? == post.id as i64 {
                caps.extend(map_meta_cap(ctx, b"manage_privacy_options", user_id, &[])?);
            }
        }
        b"read_post" | b"read_page" => {
            let singular = cap == b"read_post";
            let Some(arg) = arg0 else {
                missing_object(ctx, cap, if singular { "post" } else { "page" });
                push(&mut caps, "do_not_allow");
                return finish(ctx, caps, &filter_cap, user_id, args);
            };
            let Some(mut post) = get_post(ctx, arg)? else {
                push(&mut caps, "do_not_allow");
                return finish(ctx, caps, &filter_cap, user_id, args);
            };
            if post.post_type == b"revision" {
                match get_post(ctx, &Value::Int(post.post_parent as i64))? {
                    Some(parent) => post = parent,
                    None => {
                        push(&mut caps, "do_not_allow");
                        return finish(ctx, caps, &filter_cap, user_id, args);
                    }
                }
            }
            let Some(post_type) = post_type(&post.post_type) else {
                unregistered_type(ctx, &post.post_type, cap);
                push(&mut caps, "edit_others_posts");
                return finish(ctx, caps, &filter_cap, user_id, args);
            };
            if !post_type.map_meta_cap {
                let Some(mapped) = post_type.get(hook_text(cap)?) else {
                    return Err(CapError::Unsupported("undefined post type cap property"));
                };
                push(&mut caps, mapped);
                if singular {
                    filter_cap = mapped.as_bytes().to_vec();
                }
                return finish(ctx, caps, &filter_cap, user_id, args);
            }
            let status = get_post_status(ctx, &post)?;
            let Value::String(status) = status else {
                return Err(CapError::Unsupported("non-string post status"));
            };
            let Some(&(_, public, private)) = POST_STATUSES
                .iter()
                .find(|(name, ..)| name.as_bytes() == status)
            else {
                let message = [
                    b"The post status ".as_slice(),
                    &code(&status),
                    b" is not registered, so it may not be reliable to check the capability ",
                    &code(cap),
                    b" against a post with that status.",
                ]
                .concat();
                doing_it_wrong(ctx, message, "5.4.0");
                push(&mut caps, "edit_others_posts");
                return finish(ctx, caps, &filter_cap, user_id, args);
            };
            let read = post_type
                .get("read")
                .ok_or(CapError::Unsupported("undefined post type cap property"))?;
            if public || is_author(&post, user_id) {
                push(&mut caps, read);
            } else if private {
                push(
                    &mut caps,
                    post_type
                        .get("read_private_posts")
                        .ok_or(CapError::Unsupported("undefined post type cap property"))?,
                );
            } else {
                caps = map_meta_cap(ctx, b"edit_post", user_id, &[Value::Int(post.id as i64)])?;
            }
        }
        b"publish_post" => {
            let Some(arg) = arg0 else {
                missing_object(ctx, cap, "post");
                push(&mut caps, "do_not_allow");
                return finish(ctx, caps, &filter_cap, user_id, args);
            };
            let Some(post) = get_post(ctx, arg)? else {
                push(&mut caps, "do_not_allow");
                return finish(ctx, caps, &filter_cap, user_id, args);
            };
            match post_type(&post.post_type) {
                Some(post_type) => push(
                    &mut caps,
                    post_type
                        .get("publish_posts")
                        .ok_or(CapError::Unsupported("undefined post type cap property"))?,
                ),
                None => {
                    unregistered_type(ctx, &post.post_type, cap);
                    push(&mut caps, "edit_others_posts");
                }
            }
        }
        b"edit_post_meta"
        | b"delete_post_meta"
        | b"add_post_meta"
        | b"edit_comment_meta"
        | b"delete_comment_meta"
        | b"add_comment_meta"
        | b"edit_term_meta"
        | b"delete_term_meta"
        | b"add_term_meta"
        | b"edit_user_meta"
        | b"delete_user_meta"
        | b"add_user_meta" => {
            let cap_text = hook_text(cap)?;
            let object_type = cap_text.split('_').nth(1).expect("meta cap");
            let Some(arg) = arg0 else {
                missing_object(ctx, cap, object_type);
                push(&mut caps, "do_not_allow");
                return finish(ctx, caps, &filter_cap, user_id, args);
            };
            let object_id = arg.to_int();
            let subtype = get_object_subtype(ctx, object_type, object_id)?;
            if empty(&subtype) {
                push(&mut caps, "do_not_allow");
                return finish(ctx, caps, &filter_cap, user_id, args);
            }
            caps = map_meta_cap(
                ctx,
                format!("edit_{object_type}").as_bytes(),
                user_id,
                &[Value::Int(object_id)],
            )?;
            let meta_key = args.get(1).filter(|v| !matches!(v, Value::Null));
            if let Some(meta_key) = meta_key.filter(|v| v.to_bool()) {
                let key_text = interpolate(meta_key)?;
                let key_hook = hook_text(&key_text)?.to_string();
                let subtype = hook_text(&interpolate(&subtype)?)?.to_string();
                let mut allowed = Value::Bool(!is_protected_meta(ctx, &key_text, object_type)?);
                let filter_args = |caps: &[Vec<u8>]| {
                    [
                        meta_key.clone(),
                        Value::Int(object_id),
                        Value::Int(user_id),
                        text(cap),
                        list(caps),
                    ]
                };
                let specific = format!("auth_{object_type}_meta_{key_hook}_for_{subtype}");
                let name = if has_filter(ctx, &specific) {
                    specific
                } else {
                    format!("auth_{object_type}_meta_{key_hook}")
                };
                allowed = apply_filters(ctx, &name, allowed, &filter_args(&caps));
                take_deferred(ctx)?;
                if has_filter(
                    ctx,
                    &format!("auth_{object_type}_{subtype}_meta_{key_hook}"),
                ) {
                    return Err(CapError::Unsupported("deprecated auth meta filters"));
                }
                if !allowed.to_bool() {
                    caps.push(cap.to_vec());
                }
            }
        }
        b"edit_comment" => {
            let Some(arg) = arg0 else {
                missing_object(ctx, cap, "comment");
                push(&mut caps, "do_not_allow");
                return finish(ctx, caps, &filter_cap, user_id, args);
            };
            let Some(post_id) = get_comment(ctx, arg)? else {
                push(&mut caps, "do_not_allow");
                return finish(ctx, caps, &filter_cap, user_id, args);
            };
            caps = match get_post(ctx, &Value::String(post_id))? {
                Some(post) => {
                    map_meta_cap(ctx, b"edit_post", user_id, &[Value::Int(post.id as i64)])?
                }
                None => map_meta_cap(ctx, b"edit_posts", user_id, &[])?,
            };
        }
        b"unfiltered_upload" => {
            if ctx.cap_constants().allow_unfiltered_uploads {
                caps.push(cap.to_vec());
            } else {
                push(&mut caps, "do_not_allow");
            }
        }
        b"edit_css" | b"unfiltered_html" => {
            if ctx.cap_constants().disallow_unfiltered_html
                || (ctx.is_multisite() && !is_super_admin(ctx, user_id)?)
            {
                push(&mut caps, "do_not_allow");
            } else {
                push(&mut caps, "unfiltered_html");
            }
        }
        b"edit_files" | b"edit_plugins" | b"edit_themes" => {
            if ctx.cap_constants().disallow_file_edit
                || !file_mod_allowed(ctx, "capability_edit_themes")
                || (ctx.is_multisite() && !is_super_admin(ctx, user_id)?)
            {
                push(&mut caps, "do_not_allow");
            } else {
                caps.push(cap.to_vec());
            }
        }
        b"update_plugins" | b"delete_plugins" | b"install_plugins" | b"upload_plugins"
        | b"update_themes" | b"delete_themes" | b"install_themes" | b"upload_themes"
        | b"update_core" => {
            if !file_mod_allowed(ctx, "capability_update_core")
                || (ctx.is_multisite() && !is_super_admin(ctx, user_id)?)
            {
                push(&mut caps, "do_not_allow");
            } else if cap == b"upload_themes" {
                push(&mut caps, "install_themes");
            } else if cap == b"upload_plugins" {
                push(&mut caps, "install_plugins");
            } else {
                caps.push(cap.to_vec());
            }
        }
        b"install_languages" | b"update_languages" => {
            if !file_mod_allowed(ctx, "can_install_language_pack")
                || (ctx.is_multisite() && !is_super_admin(ctx, user_id)?)
            {
                push(&mut caps, "do_not_allow");
            } else {
                push(&mut caps, "install_languages");
            }
        }
        b"activate_plugins" | b"deactivate_plugins" | b"activate_plugin" | b"deactivate_plugin" => {
            push(&mut caps, "activate_plugins")
        }
        b"resume_plugin" => push(&mut caps, "resume_plugins"),
        b"resume_theme" => push(&mut caps, "resume_themes"),
        b"delete_user" | b"delete_users" => {
            if ctx.is_multisite() && !is_super_admin(ctx, user_id)? {
                push(&mut caps, "do_not_allow");
            } else {
                push(&mut caps, "delete_users");
            }
        }
        b"create_users" => caps.push(cap.to_vec()),
        b"manage_links" => {
            if wprs_options::get(ctx, "link_manager_enabled", None)?.to_bool() {
                caps.push(cap.to_vec());
            } else {
                push(&mut caps, "do_not_allow");
            }
        }
        b"customize" => push(&mut caps, "edit_theme_options"),
        b"delete_site" => push(&mut caps, "do_not_allow"),
        b"edit_term" | b"delete_term" | b"assign_term" => {
            let Some(arg) = arg0 else {
                missing_object(ctx, cap, "term");
                push(&mut caps, "do_not_allow");
                return finish(ctx, caps, &filter_cap, user_id, args);
            };
            let term_id = arg.to_int();
            let TermLookup::Found(term) = get_term(ctx, term_id)? else {
                push(&mut caps, "do_not_allow");
                return finish(ctx, caps, &filter_cap, user_id, args);
            };
            let tax_caps = taxonomy(&term.taxonomy).expect("registered taxonomy");
            let tax = hook_text(&term.taxonomy)?.to_string();
            if cap == b"delete_term"
                && (option_int(ctx, &format!("default_{tax}"))? == term.term_id as i64
                    || option_int(ctx, &format!("default_term_{tax}"))? == term.term_id as i64)
            {
                push(&mut caps, "do_not_allow");
                return finish(ctx, caps, &filter_cap, user_id, args);
            }
            let mapped = match cap {
                b"edit_term" => tax_caps[1],
                b"delete_term" => tax_caps[2],
                _ => tax_caps[3],
            };
            caps = map_meta_cap(ctx, mapped.as_bytes(), user_id, &[Value::Int(term_id)])?;
        }
        b"manage_post_tags" | b"edit_categories" | b"edit_post_tags" | b"delete_categories"
        | b"delete_post_tags" => push(&mut caps, "manage_categories"),
        b"assign_categories" | b"assign_post_tags" => push(&mut caps, "edit_posts"),
        b"create_sites"
        | b"delete_sites"
        | b"manage_network"
        | b"manage_sites"
        | b"manage_network_users"
        | b"manage_network_plugins"
        | b"manage_network_themes"
        | b"manage_network_options"
        | b"upgrade_network" => caps.push(cap.to_vec()),
        b"setup_network" => push(&mut caps, "manage_options"),
        b"update_php" => push(&mut caps, "update_core"),
        b"update_https" => {
            push(&mut caps, "manage_options");
            push(&mut caps, "update_core");
        }
        b"export_others_personal_data"
        | b"erase_others_personal_data"
        | b"manage_privacy_options" => push(&mut caps, "manage_options"),
        b"create_app_password"
        | b"list_app_passwords"
        | b"read_app_password"
        | b"edit_app_password"
        | b"delete_app_passwords"
        | b"delete_app_password" => {
            let Some(arg) = args.first() else {
                return Err(CapError::Unsupported("undefined argument warning"));
            };
            caps = map_meta_cap(ctx, b"edit_user", user_id, std::slice::from_ref(arg))?;
        }
        b"edit_block_binding" => {
            caps = edit_block_binding(ctx, user_id, args)?;
        }
        _ => {
            if let Some(core) = meta_cap(ctx, cap) {
                return map_meta_cap(ctx, core.as_bytes(), user_id, args);
            }
            const BLOCK_CAPS: [&[u8]; 10] = [
                b"edit_blocks",
                b"edit_others_blocks",
                b"publish_blocks",
                b"read_private_blocks",
                b"delete_blocks",
                b"delete_private_blocks",
                b"delete_published_blocks",
                b"delete_others_blocks",
                b"edit_private_blocks",
                b"edit_published_blocks",
            ];
            if BLOCK_CAPS.contains(&cap) {
                let replaced = hook_text(cap)?.replace("_blocks", "_posts");
                filter_cap = replaced.into_bytes();
            }
            caps.push(filter_cap.clone());
        }
    }
    finish(ctx, caps, &filter_cap, user_id, args)
}

fn is_author(post: &CapPost, user_id: i64) -> bool {
    let author = text(&post.post_author);
    author.to_bool() && user_id == author.to_int()
}

fn meta_cap<C: CapabilityContext>(ctx: &mut C, cap: &[u8]) -> Option<&'static str> {
    ctx.cap_state()
        .meta_caps
        .iter()
        .rev()
        .find(|(k, _)| k == cap)
        .map(|(_, v)| *v)
        .or_else(|| {
            POST_TYPE_META_CAPS
                .iter()
                .find(|(k, _)| k.as_bytes() == cap)
                .map(|(_, v)| *v)
        })
}

fn property<'a>(object: &'a Value, name: &str) -> Option<&'a Value> {
    match object {
        Value::Object { properties, .. } => properties
            .get(&key(name.as_bytes()))
            .filter(|v| !matches!(v, Value::Null)),
        _ => None,
    }
}

/// The `edit_block_binding` case, including get_post_type_capabilities'
/// request-wide `$post_type_meta_caps` registration.
fn edit_block_binding<C: CapabilityContext>(
    ctx: &mut C,
    user_id: i64,
    args: &[Value],
) -> Result<Vec<Vec<u8>>, CapError> {
    let Some(context) = args.first() else {
        return Err(CapError::Unsupported("undefined argument warning"));
    };
    if !matches!(context, Value::Object { .. }) {
        return Err(CapError::Unsupported("non-object block editor contexts"));
    }
    let object_id = match property(context, "post") {
        Some(post @ Value::Object { .. }) => property(post, "ID").cloned(),
        Some(_) => return Err(CapError::Unsupported("non-object block editor posts")),
        None => None,
    };
    let Some(object_id) = object_id else {
        if property(context, "name") != Some(&text(b"core/edit-site")) {
            return Ok(vec![b"do_not_allow".to_vec()]);
        }
        return map_meta_cap(ctx, b"edit_theme_options", user_id, &[]);
    };
    let object_id = object_id.to_int();
    let subtype = get_object_subtype(ctx, "post", object_id)?;
    if empty(&subtype) {
        return Ok(vec![b"do_not_allow".to_vec()]);
    }
    let Value::String(subtype) = subtype else {
        return Err(CapError::Unsupported("non-string object subtypes"));
    };
    let Some(post_type) = post_type(&subtype) else {
        return Err(CapError::Unsupported("property assignment on null"));
    };
    let singular = post_type.capability_type;
    let edit = format!("edit_{singular}");
    if post_type.map_meta_cap
        && !ctx
            .cap_state()
            .edit_block_binding_types
            .contains(&post_type.name)
    {
        let state = ctx.cap_state();
        state.edit_block_binding_types.push(post_type.name);
        for (prefix, core) in [
            ("edit_", "edit_post"),
            ("read_", "read_post"),
            ("delete_", "delete_post"),
        ] {
            state
                .meta_caps
                .push((format!("{prefix}{singular}").into_bytes(), core));
        }
    }
    map_meta_cap(ctx, edit.as_bytes(), user_id, &[Value::Int(object_id)])
}

/// The closing `map_meta_cap` filter.
fn finish<C: CapabilityContext>(
    ctx: &mut C,
    caps: Vec<Vec<u8>>,
    cap: &[u8],
    user_id: i64,
    args: &[Value],
) -> Result<Vec<Vec<u8>>, CapError> {
    let filtered = apply_filters(
        ctx,
        "map_meta_cap",
        list(&caps),
        &[text(cap), Value::Int(user_id), args_array(args)],
    );
    let Value::Array(filtered) = filtered else {
        return Err(CapError::Unsupported("non-array map_meta_cap results"));
    };
    filtered
        .iter()
        .map(|(_, v)| match v {
            Value::String(s) => Ok(s.clone()),
            Value::Int(n) => Ok(n.to_string().into_bytes()),
            _ => Err(CapError::Unsupported("non-string mapped capabilities")),
        })
        .collect()
}

// ---------------------------------------------------------------------------
// WP_User.

/// The capability-relevant state of a WP_User instance.
#[derive(Debug, Clone, PartialEq)]
pub struct User {
    /// `$user->ID`; 0 for the anonymous user.
    pub id: i64,
    /// `$user->caps` (the `{prefix}capabilities` meta, or empty).
    pub caps: PhpArray,
    /// `$user->roles`.
    pub roles: Vec<Key>,
    /// `$user->allcaps`.
    pub allcaps: PhpArray,
}
impl User {
    /// `new WP_User(0); $user->init(new stdClass())`, and WP_User for a
    /// missing row: no caps.
    pub fn anonymous() -> Self {
        Self {
            id: 0,
            caps: PhpArray::new(),
            roles: Vec::new(),
            allcaps: PhpArray::new(),
        }
    }
    /// WP_User::exists().
    pub fn exists(&self) -> bool {
        self.id != 0
    }
}

/// PHP array_merge for two arrays: integer keys are renumbered.
fn array_merge(left: PhpArray, right: &PhpArray) -> PhpArray {
    let mut out = PhpArray::new();
    let mut next = 0;
    for (k, v) in left.iter().chain(right.iter()) {
        match k {
            Key::Int(_) => {
                out.insert(Key::Int(next), v.clone());
                next += 1;
            }
            Key::String(_) => out.insert(k.clone(), v.clone()),
        }
    }
    out
}
/// PHP (array) cast for a role's capabilities.
fn array_cast(value: Value) -> Result<PhpArray, CapError> {
    Ok(match value {
        Value::Array(array) => array,
        Value::Null => PhpArray::new(),
        Value::Object { .. } => return Err(CapError::Unsupported("object role capabilities")),
        scalar => {
            let mut array = PhpArray::new();
            array.insert(Key::Int(0), scalar);
            array
        }
    })
}

/// WP_User::init/for_site/get_caps_data/get_role_caps for an existing user ID.
fn load_user<C: CapabilityContext>(ctx: &mut C, id: u64) -> Result<User, CapError> {
    let cap_key = ctx.cap_key();
    let caps = match get_meta(ctx, MetaKind::User, id, cap_key.as_bytes())? {
        Value::Array(caps) => caps,
        _ => PhpArray::new(),
    };
    let mut roles = Vec::new();
    for (name, val) in caps.iter() {
        if val.to_bool() && crate::roles::role_capabilities(ctx, name)?.is_some() {
            roles.push(name.clone());
        }
    }
    let mut allcaps = PhpArray::new();
    for role in &roles {
        let role_caps = crate::roles::role_capabilities(ctx, role)?.unwrap_or(Value::Null);
        allcaps = array_merge(allcaps, &array_cast(role_caps)?);
    }
    allcaps = array_merge(allcaps, &caps);
    Ok(User {
        id: id as i64,
        caps,
        roles,
        allcaps,
    })
}

/// pluggable.php::get_userdata for an ID argument; None when it returns false.
pub fn get_userdata<C: CapabilityContext>(
    ctx: &mut C,
    id: &Value,
) -> Result<Option<User>, CapError> {
    match user_exists(ctx, id)? {
        Some(id) => load_user(ctx, id).map(Some),
        None => Ok(None),
    }
}

/// pluggable.php::wp_get_current_user's capability state.
pub fn current_user<C: CapabilityContext>(ctx: &mut C) -> Result<User, CapError> {
    let id = ctx.current_user_id();
    Ok(get_userdata(ctx, &Value::Int(id as i64))?.unwrap_or_else(User::anonymous))
}

/// A `WP_User` object value for a loaded user (its ID, caps, roles and
/// allcaps), as hooks receive it.
pub fn user_object(user: &User) -> Value {
    let mut properties = PhpArray::new();
    properties.insert(key(b"ID"), Value::Int(user.id));
    properties.insert(key(b"caps"), Value::Array(user.caps.clone()));
    let mut roles = PhpArray::new();
    for (i, role) in user.roles.iter().enumerate() {
        roles.insert(
            Key::Int(i as i64),
            match role {
                Key::Int(n) => Value::Int(*n),
                Key::String(s) => Value::String(s.clone()),
            },
        );
    }
    properties.insert(key(b"roles"), Value::Array(roles));
    properties.insert(key(b"allcaps"), Value::Array(user.allcaps.clone()));
    Value::Object {
        class: "WP_User".into(),
        properties,
    }
}

/// class-wp-user.php::WP_User::has_cap.
pub fn has_cap<C: CapabilityContext>(
    ctx: &mut C,
    user: &User,
    cap: &[u8],
    args: &[Value],
) -> Result<bool, CapError> {
    let mut cap = cap.to_vec();
    if text(&cap).numeric_value().is_some() {
        let message = text(b"Usage of user levels is deprecated. Use capabilities instead.");
        let dep_args = [text(b"has_cap"), message, text(b"2.0.0")];
        do_action(ctx, "deprecated_argument_run", &dep_args);
        if ctx.cap_constants().wp_debug {
            apply_filters(
                ctx,
                "deprecated_argument_trigger_error",
                Value::Bool(true),
                &dep_args,
            );
        }
        cap = [b"level_".as_slice(), &cap].concat();
    }
    let caps = map_meta_cap(ctx, &cap, user.id, args)?;
    // Multisite super admins have all capabilities except `do_not_allow`
    // (wp-includes/class-wp-user.php::WP_User::has_cap).
    if ctx.is_multisite() && user.exists() && is_super_admin(ctx, user.id)? {
        return Ok(!caps.iter().any(|c| c == b"do_not_allow"));
    }
    let mut filter_args = vec![text(&cap), Value::Int(user.id)];
    filter_args.extend_from_slice(args);
    let capabilities = apply_filters(
        ctx,
        "user_has_cap",
        Value::Array(user.allcaps.clone()),
        &[list(&caps), args_array(&filter_args), user_object(user)],
    );
    take_deferred(ctx)?;
    let Value::Array(mut capabilities) = capabilities else {
        return Err(CapError::Unsupported("non-array user_has_cap results"));
    };
    capabilities.insert(key(b"exist"), Value::Bool(true));
    capabilities.remove(&key(b"do_not_allow"));
    Ok(caps.iter().all(|cap| {
        capabilities
            .get(&key(cap))
            .is_some_and(|value| value.to_bool())
    }))
}

/// capabilities.php::user_can for a user ID.
pub fn user_can<C: CapabilityContext>(
    ctx: &mut C,
    user_id: i64,
    cap: &[u8],
    args: &[Value],
) -> Result<bool, CapError> {
    let user = get_userdata(ctx, &Value::Int(user_id))?.unwrap_or_else(User::anonymous);
    has_cap(ctx, &user, cap, args)
}

/// capabilities.php::current_user_can.
pub fn current_user_can<C: CapabilityContext>(
    ctx: &mut C,
    cap: &[u8],
    args: &[Value],
) -> Result<bool, CapError> {
    let user = current_user(ctx)?;
    has_cap(ctx, &user, cap, args)
}

/// capabilities.php::author_can for a post ID argument.
pub fn author_can<C: CapabilityContext>(
    ctx: &mut C,
    post: &Value,
    cap: &[u8],
    args: &[Value],
) -> Result<bool, CapError> {
    let Some(post) = get_post(ctx, post)? else {
        return Ok(false);
    };
    let Some(author) = get_userdata(ctx, &text(&post.post_author))? else {
        return Ok(false);
    };
    has_cap(ctx, &author, cap, args)
}

/// capabilities.php::is_super_admin. On single-site: an existing user with
/// `delete_users`. On multisite: checks whether the user's `user_login` is in
/// `site_admins` (`wp_sitemeta`). ID 0 means the current user.
pub fn is_super_admin<C: CapabilityContext>(ctx: &mut C, user_id: i64) -> Result<bool, CapError> {
    if ctx.is_multisite() {
        let target_id = if user_id == 0 {
            ctx.current_user_id()
        } else if user_id > 0 {
            user_id as u64
        } else {
            return Ok(false);
        };
        if target_id == 0 {
            return Ok(false);
        }
        let Some(login) = ctx.cap_user_login(target_id)? else {
            return Ok(false);
        };
        if login.is_empty() {
            return Ok(false);
        }
        let admins = get_super_admins(ctx)?;
        if let Value::Array(arr) = admins {
            return Ok(arr.iter().any(|(_, v)| v.to_string_bytes() == login));
        }
        return Ok(false);
    }
    let user = if user_id == 0 {
        Some(current_user(ctx)?)
    } else {
        get_userdata(ctx, &Value::Int(user_id))?
    };
    match user {
        Some(user) if user.exists() => has_cap(ctx, &user, b"delete_users", &[]),
        _ => Ok(false),
    }
}

/// `capabilities.php::current_user_can_for_site( $site_id, $capability, ...$args )` (single-site).
pub fn current_user_can_for_site<C: CapabilityContext>(
    ctx: &mut C,
    _site_id: i64,
    cap: &[u8],
    args: &[Value],
) -> Result<bool, CapError> {
    current_user_can(ctx, cap, args)
}

/// `capabilities.php::user_can_for_site( $user, $site_id, $capability, ...$args )` (single-site).
pub fn user_can_for_site<C: CapabilityContext>(
    ctx: &mut C,
    user_id: i64,
    site_id: &Value,
    cap: &[u8],
    args: &[Value],
) -> Result<bool, CapError> {
    let numeric = match site_id {
        Value::Int(n) => Some(*n),
        Value::Float(f) if f.is_finite() => Some(*f as i64),
        Value::String(_) => site_id.numeric_value().map(|n| n.to_int()),
        _ => None,
    };
    let Some(sid) = numeric else {
        return Ok(false);
    };
    if sid <= 0 {
        return Ok(false);
    }
    user_can(ctx, user_id, cap, args)
}

/// `capabilities.php::get_super_admins()` (single-site: `get_site_option( 'site_admins', ['admin'] )`).
pub fn get_super_admins<C: CapabilityContext>(ctx: &mut C) -> Result<Value, CapError> {
    let mut default = PhpArray::new();
    default.insert(Key::Int(0), Value::String(b"admin".to_vec()));
    wprs_options::site::get(ctx, "site_admins", Value::Array(default)).map_err(CapError::from)
}

/// `capabilities.php::grant_super_admin( $user_id )` (single-site: always false when `!is_multisite()`).
pub fn grant_super_admin(_user_id: i64) -> bool {
    false
}

/// `capabilities.php::revoke_super_admin( $user_id )` (single-site: always false when `!is_multisite()`).
pub fn revoke_super_admin(_user_id: i64) -> bool {
    false
}

/// Multisite `wp-admin/includes/ms.php::grant_super_admin( $user_id )`.
pub fn grant_super_admin_for<C: CapabilityContext + wprs_options::OptionsWriteContext>(
    ctx: &mut C,
    user_id: i64,
) -> Result<bool, CapError> {
    if !ctx.is_multisite() || user_id <= 0 {
        return Ok(false);
    }
    let Some(login) = ctx.cap_user_login(user_id as u64)? else {
        return Ok(false);
    };
    if login.is_empty() {
        return Ok(false);
    }
    do_action(ctx, "grant_super_admin", &[Value::Int(user_id)]);
    let mut admins =
        match wprs_options::site::get(ctx, "site_admins", Value::Array(PhpArray::new()))? {
            Value::Array(arr) => arr,
            _ => PhpArray::new(),
        };
    if admins.iter().any(|(_, v)| v.to_string_bytes() == login) {
        return Ok(false);
    }
    let next_idx = admins.iter().count() as i64;
    admins.insert(Key::Int(next_idx), Value::String(login));
    wprs_options::site::update(ctx, "site_admins", Value::Array(admins))?;
    do_action(ctx, "granted_super_admin", &[Value::Int(user_id)]);
    Ok(true)
}

/// Multisite `wp-admin/includes/ms.php::revoke_super_admin( $user_id )`.
pub fn revoke_super_admin_for<C: CapabilityContext + wprs_options::OptionsWriteContext>(
    ctx: &mut C,
    user_id: i64,
) -> Result<bool, CapError> {
    if !ctx.is_multisite() || user_id <= 0 {
        return Ok(false);
    }
    let Some(login) = ctx.cap_user_login(user_id as u64)? else {
        return Ok(false);
    };
    if login.is_empty() {
        return Ok(false);
    }
    do_action(ctx, "revoke_super_admin", &[Value::Int(user_id)]);
    let admins = match wprs_options::site::get(ctx, "site_admins", Value::Array(PhpArray::new()))? {
        Value::Array(arr) => arr,
        _ => PhpArray::new(),
    };
    let mut next = PhpArray::new();
    let mut removed = false;
    let mut idx = 0i64;
    for (_, v) in admins.iter() {
        if v.to_string_bytes() == login {
            removed = true;
            continue;
        }
        next.insert(Key::Int(idx), v.clone());
        idx += 1;
    }
    if !removed {
        return Ok(false);
    }
    wprs_options::site::update(ctx, "site_admins", Value::Array(next))?;
    do_action(ctx, "revoked_super_admin", &[Value::Int(user_id)]);
    Ok(true)
}

// ---------------------------------------------------------------------------
// Default callbacks.

fn grant(allcaps: &mut PhpArray, cap: &[u8]) {
    allcaps.insert(key(cap), Value::Bool(true));
}
fn granted(allcaps: &PhpArray, cap: &[u8]) -> bool {
    allcaps.get(&key(cap)).is_some_and(Value::to_bool)
}
fn allcaps_callback<C: CapabilityContext + 'static>(
    accepted_args: i64,
    body: fn(&mut PhpArray),
) -> Callback<C> {
    Callback {
        accepted_args,
        function: std::sync::Arc::new(move |ctx: &mut C, args: &[Value]| match args.first() {
            Some(Value::Array(allcaps)) => {
                let mut allcaps = allcaps.clone();
                body(&mut allcaps);
                Value::Array(allcaps)
            }
            other => {
                ctx.cap_state()
                    .deferred
                    .get_or_insert(CapError::Unsupported("non-array user_has_cap values"));
                other.cloned().unwrap_or(Value::Null)
            }
        }),
    }
}
fn return_true<C: 'static>() -> Callback<C> {
    Callback {
        accepted_args: 6,
        function: std::sync::Arc::new(|_: &mut C, _| Value::Bool(true)),
    }
}

/// default-filters.php `user_has_cap` callbacks and the auth callbacks of the
/// meta keys core registers on init (wp_create_initial_post_meta,
/// wp_create_initial_comment_meta, wp_register_persisted_preferences_meta and
/// register_block_core_footnotes_post_meta), in registration order.
pub fn register_defaults<C: CapabilityContext + 'static>(
    registry: &mut Registry<C>,
    blog_prefix: &str,
) {
    registry.add(
        "user_has_cap",
        "wp_maybe_grant_install_languages_cap",
        1,
        allcaps_callback(1, |allcaps| {
            if granted(allcaps, b"update_core")
                || granted(allcaps, b"install_plugins")
                || granted(allcaps, b"install_themes")
            {
                grant(allcaps, b"install_languages");
            }
        }),
    );
    registry.add(
        "user_has_cap",
        "wp_maybe_grant_resume_extensions_caps",
        1,
        allcaps_callback(1, |allcaps| {
            if granted(allcaps, b"activate_plugins") {
                grant(allcaps, b"resume_plugins");
            }
            if granted(allcaps, b"switch_themes") {
                grant(allcaps, b"resume_themes");
            }
        }),
    );
    registry.add(
        "user_has_cap",
        "wp_maybe_grant_site_health_caps",
        1,
        allcaps_callback(4, |allcaps| {
            if granted(allcaps, b"install_plugins") {
                grant(allcaps, b"view_site_health_checks");
            }
        }),
    );
    registry.add(
        "auth_post_meta_wp_pattern_sync_status_for_wp_block",
        "__return_true",
        10,
        return_true(),
    );
    registry.add(
        "auth_comment_meta__wp_note_status",
        "wp_create_initial_comment_meta",
        10,
        Callback {
            accepted_args: 6,
            function: std::sync::Arc::new(|ctx: &mut C, args: &[Value]| {
                let object_id = args.get(2).cloned().unwrap_or(Value::Null);
                match current_user_can(ctx, b"edit_comment", &[object_id]) {
                    Ok(can) => Value::Bool(can),
                    Err(error) => {
                        ctx.cap_state().deferred.get_or_insert(error);
                        Value::Bool(false)
                    }
                }
            }),
        },
    );
    registry.add(
        &format!("auth_user_meta_{blog_prefix}persisted_preferences"),
        "__return_true",
        10,
        return_true(),
    );
    for post_type in ["post", "page", "wp_block"] {
        registry.add(
            &format!("auth_post_meta_footnotes_for_{post_type}"),
            "__return_true",
            10,
            return_true(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::roles::{RoleContext, RoleState};
    use std::collections::HashMap;
    use wprs_cache::ObjectCache;
    use wprs_hooks::Hooks;
    use wprs_options::{Flags, OptionsContext, Rows};

    struct TestCapCtx {
        hooks: Hooks<Self>,
        cache: ObjectCache,
        roles: RoleState,
        caps: CapState,
        options: HashMap<Vec<u8>, Vec<u8>>,
        user_meta: HashMap<(u64, Vec<u8>), Value>,
        current_user: u64,
    }

    impl HookContext for TestCapCtx {
        fn hooks(&mut self) -> &mut Hooks<Self> {
            &mut self.hooks
        }
    }

    impl OptionsContext for TestCapCtx {
        fn cache(&mut self) -> &mut ObjectCache {
            &mut self.cache
        }
        fn option_flags(&self) -> Flags {
            Flags::default()
        }
        fn option_rows(&mut self, _: Option<&[Vec<u8>]>) -> Result<Rows, OptionError> {
            Ok(self
                .options
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect())
        }
        fn option_rows_named(&mut self, names: &[Vec<u8>]) -> Result<Rows, OptionError> {
            Ok(names
                .iter()
                .filter_map(|n| self.options.get(n).map(|v| (n.clone(), v.clone())))
                .collect())
        }
        fn option_value(&mut self, name: &[u8]) -> Result<Option<Vec<u8>>, OptionError> {
            Ok(self.options.get(name).cloned())
        }
    }

    impl RoleContext for TestCapCtx {
        fn role_state(&mut self) -> &mut RoleState {
            &mut self.roles
        }
        fn role_key(&self) -> String {
            "wp_user_roles".into()
        }
    }

    impl CapabilityContext for TestCapCtx {
        fn cap_state(&mut self) -> &mut CapState {
            &mut self.caps
        }
        fn cap_constants(&self) -> CapConstants {
            CapConstants::default()
        }
        fn current_user_id(&self) -> u64 {
            self.current_user
        }
        fn cap_key(&self) -> String {
            "wp_capabilities".into()
        }
        fn cap_post(&mut self, _id: u64) -> Result<Option<CapPost>, CapError> {
            Ok(None)
        }
        fn cap_comment_post_id(&mut self, _id: i64) -> Result<Option<Vec<u8>>, CapError> {
            Ok(None)
        }
        fn cap_term_rows(&mut self, _id: i64) -> Result<Vec<CapTerm>, CapError> {
            Ok(Vec::new())
        }
        fn cap_user_exists(&mut self, id: u64) -> Result<bool, CapError> {
            Ok(id > 0)
        }
        fn cap_meta(
            &mut self,
            kind: MetaKind,
            object_id: u64,
            meta_key: &[u8],
        ) -> Result<Option<Value>, CapError> {
            if kind == MetaKind::User {
                Ok(self.user_meta.get(&(object_id, meta_key.to_vec())).cloned())
            } else {
                Ok(None)
            }
        }
    }

    fn make_roles_option() -> Vec<u8> {
        let mut admin_caps = PhpArray::new();
        admin_caps.insert(key(b"manage_options"), Value::Bool(true));
        admin_caps.insert(key(b"read"), Value::Bool(true));
        let mut admin = PhpArray::new();
        admin.insert(key(b"name"), text(b"Administrator"));
        admin.insert(key(b"capabilities"), Value::Array(admin_caps));

        let mut sub_caps = PhpArray::new();
        sub_caps.insert(key(b"read"), Value::Bool(true));
        let mut sub = PhpArray::new();
        sub.insert(key(b"name"), text(b"Subscriber"));
        sub.insert(key(b"capabilities"), Value::Array(sub_caps));

        let mut roles = PhpArray::new();
        roles.insert(key(b"administrator"), Value::Array(admin));
        roles.insert(key(b"subscriber"), Value::Array(sub));
        wprs_php::encode_stored(&Value::Array(roles)).unwrap()
    }

    #[test]
    fn explicitly_denied_role_does_not_grant_capabilities() {
        let mut options = HashMap::new();
        options.insert(b"wp_user_roles".to_vec(), make_roles_option());

        let mut denied_admin_caps = PhpArray::new();
        denied_admin_caps.insert(key(b"administrator"), Value::Bool(false));
        denied_admin_caps.insert(key(b"subscriber"), Value::Bool(true));

        let mut active_admin_caps = PhpArray::new();
        active_admin_caps.insert(key(b"administrator"), Value::Bool(true));

        let mut user_meta = HashMap::new();
        user_meta.insert(
            (2, b"wp_capabilities".to_vec()),
            Value::Array(denied_admin_caps),
        );
        user_meta.insert(
            (3, b"wp_capabilities".to_vec()),
            Value::Array(active_admin_caps),
        );

        let mut ctx = TestCapCtx {
            hooks: Hooks::default(),
            cache: ObjectCache::default(),
            roles: RoleState::default(),
            caps: CapState::default(),
            options,
            user_meta,
            current_user: 2,
        };

        let user2 = current_user(&mut ctx).unwrap();
        assert_eq!(user2.roles, vec![key(b"subscriber")]);
        assert!(!current_user_can(&mut ctx, b"manage_options", &[]).unwrap());
        assert!(current_user_can(&mut ctx, b"read", &[]).unwrap());

        ctx.current_user = 3;
        let user3 = current_user(&mut ctx).unwrap();
        assert_eq!(user3.roles, vec![key(b"administrator")]);
        assert!(current_user_can(&mut ctx, b"manage_options", &[]).unwrap());
    }

    #[test]
    fn multisite_non_super_admin_is_denied_network_sensitive_caps() {
        struct MsCtx {
            hooks: Hooks<Self>,
            cache: ObjectCache,
            roles: RoleState,
            caps: CapState,
            options: HashMap<Vec<u8>, Vec<u8>>,
            user_meta: HashMap<(u64, Vec<u8>), Value>,
            current_user: u64,
            is_super: bool,
        }
        impl HookContext for MsCtx {
            fn hooks(&mut self) -> &mut Hooks<Self> {
                &mut self.hooks
            }
        }
        impl OptionsContext for MsCtx {
            fn cache(&mut self) -> &mut ObjectCache {
                &mut self.cache
            }
            fn option_flags(&self) -> Flags {
                Flags::default()
            }
            fn option_rows(&mut self, _: Option<&[Vec<u8>]>) -> Result<Rows, OptionError> {
                Ok(Vec::new())
            }
            fn option_rows_named(&mut self, _: &[Vec<u8>]) -> Result<Rows, OptionError> {
                Ok(Vec::new())
            }
            fn option_value(&mut self, name: &[u8]) -> Result<Option<Vec<u8>>, OptionError> {
                Ok(self.options.get(name).cloned())
            }
        }
        impl RoleContext for MsCtx {
            fn role_state(&mut self) -> &mut RoleState {
                &mut self.roles
            }
            fn role_key(&self) -> String {
                "wp_user_roles".into()
            }
        }
        impl CapabilityContext for MsCtx {
            fn cap_state(&mut self) -> &mut CapState {
                &mut self.caps
            }
            fn cap_constants(&self) -> CapConstants {
                CapConstants::default()
            }
            fn is_multisite(&self) -> bool {
                true
            }
            fn cap_user_login(&mut self, _id: u64) -> Result<Option<Vec<u8>>, CapError> {
                Ok(Some(if self.is_super {
                    b"admin".to_vec()
                } else {
                    b"siteadmin".to_vec()
                }))
            }
            fn current_user_id(&self) -> u64 {
                self.current_user
            }
            fn cap_key(&self) -> String {
                "wp_capabilities".into()
            }
            fn cap_post(&mut self, _id: u64) -> Result<Option<CapPost>, CapError> {
                Ok(None)
            }
            fn cap_comment_post_id(&mut self, _id: i64) -> Result<Option<Vec<u8>>, CapError> {
                Ok(None)
            }
            fn cap_term_rows(&mut self, _id: i64) -> Result<Vec<CapTerm>, CapError> {
                Ok(Vec::new())
            }
            fn cap_user_exists(&mut self, id: u64) -> Result<bool, CapError> {
                Ok(id > 0)
            }
            fn cap_meta(
                &mut self,
                kind: MetaKind,
                object_id: u64,
                meta_key: &[u8],
            ) -> Result<Option<Value>, CapError> {
                if kind == MetaKind::User {
                    Ok(self.user_meta.get(&(object_id, meta_key.to_vec())).cloned())
                } else {
                    Ok(None)
                }
            }
        }
        let mut ctx = MsCtx {
            hooks: Hooks::default(),
            cache: ObjectCache::default(),
            roles: RoleState::default(),
            caps: CapState::default(),
            options: HashMap::new(),
            user_meta: HashMap::new(),
            current_user: 2,
            is_super: false,
        };
        for cap in [
            &b"unfiltered_html"[..],
            b"edit_plugins",
            b"install_plugins",
            b"delete_user",
        ] {
            let mapped = map_meta_cap(&mut ctx, cap, 2, &[]).unwrap();
            assert_eq!(
                mapped,
                vec![b"do_not_allow".to_vec()],
                "multisite non-super-admin must be denied {}",
                String::from_utf8_lossy(cap)
            );
        }
        ctx.is_super = true;
        let mapped = map_meta_cap(&mut ctx, b"unfiltered_html", 2, &[]).unwrap();
        assert_eq!(mapped, vec![b"unfiltered_html".to_vec()]);
    }
}
