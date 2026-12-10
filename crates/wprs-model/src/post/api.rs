//! Core Post API helpers from pinned wp-includes/post.php:
//! `post_type_exists`, `is_post_type_hierarchical`, `get_post_type_object`,
//! `add_post_type_support`, `remove_post_type_support`, `get_all_post_type_supports`,
//! `get_post_types_by_support`, `register_post_status`, `get_post_status_object`,
//! `get_post_stati`, `get_post_statuses`, `get_page_statuses`, `is_post_status_viewable`,
//! `register_post_meta`, `unregister_post_meta`, `_count_posts_cache_key`,
//! `get_post_mime_types`, `wp_match_mime_types`, `wp_post_mime_type_where`,
//! `get_extended`, `_wp_relative_upload_path`, `_truncate_post_slug`,
//! `get_page_children`, `get_page_hierarchy`, `_page_traverse_name`,
//! `wp_resolve_post_date`, `wp_cache_set_posts_last_changed`.

use std::collections::HashMap;
use wprs_formatting::{
    accents::utf8_uri_encode,
    query_arg::wp_parse_args,
    strings::sanitize_key,
    time::{SiteZone, current_time, get_date_from_gmt},
};
use wprs_hooks::{HookContext, apply_filters, wp_cache_set_last_changed};
use wprs_mime::{EXT_TYPES, MIME_TYPES};
use wprs_php::{
    Key, PhpArray, Value,
    functions_php::{wp_checkdate, wp_filter_object_list},
};

use crate::{
    meta_api::{MetaApiContext, register_meta, unregister_meta_key},
    registry::{PostType, post_type},
};

// ---------------------------------------------------------------------------
// Post Type Helpers
// ---------------------------------------------------------------------------

fn scalar_key_bytes(v: &Value) -> Option<Vec<u8>> {
    match v {
        Value::String(b) => Some(b.clone()),
        Value::Int(i) => Some(i.to_string().into_bytes()),
        Value::Float(_) => Some(v.to_string_bytes()),
        Value::Bool(b) => Some(if *b { b"1".to_vec() } else { Vec::new() }),
        Value::Null | Value::Array(_) | Value::Object { .. } => None,
    }
}

/// wp-includes/post.php::get_post_type_object( $post_type ).
pub fn get_post_type_object(post_type_name: &Value) -> Option<&'static PostType> {
    let key = scalar_key_bytes(post_type_name)?;
    post_type(&key)
}

/// wp-includes/post.php::post_type_exists( $post_type ).
pub fn post_type_exists(post_type_name: &Value) -> bool {
    get_post_type_object(post_type_name).is_some()
}

/// wp-includes/post.php::is_post_type_hierarchical( $post_type ).
pub fn is_post_type_hierarchical(post_type_name: &Value) -> bool {
    get_post_type_object(post_type_name).is_some_and(|pt| pt.hierarchical)
}

/// wp-includes/post.php::_count_posts_cache_key( $type = 'post', $perm = '' ).
///
/// `can_read_private` is `current_user_can( $post_type_object->cap->read_private_posts )`.
pub fn _count_posts_cache_key(
    post_type_name: &[u8],
    perm: &[u8],
    current_user_id: u64,
    can_read_private: bool,
) -> Vec<u8> {
    let mut cache_key = Vec::with_capacity(6 + post_type_name.len() + 24);
    cache_key.extend_from_slice(b"posts-");
    cache_key.extend_from_slice(post_type_name);
    if perm == b"readable"
        && current_user_id > 0
        && post_type(post_type_name).is_some()
        && !can_read_private
    {
        cache_key.push(b'_');
        cache_key.extend_from_slice(perm);
        cache_key.push(b'_');
        cache_key.extend_from_slice(current_user_id.to_string().as_bytes());
    }
    cache_key
}

// ---------------------------------------------------------------------------
// Post Type Supports ($_wp_post_type_features)
// ---------------------------------------------------------------------------

/// Global `$_wp_post_type_features` registry: `[post_type][feature] => true | args[]`.
#[derive(Clone, Debug, Default)]
pub struct PostTypeSupports {
    pub features: PhpArray,
}

impl PostTypeSupports {
    /// Initial `$_wp_post_type_features` registered by WordPress 7.1.4 core.
    pub fn initial() -> Self {
        let mut s = Self::default();

        let mut notes_arg = PhpArray::new();
        notes_arg.insert(
            Key::from_bytes("notes".as_bytes().to_vec()),
            Value::Bool(true),
        );
        let editor_notes = Value::Array(notes_arg);

        // post
        add_post_type_support(
            &mut s,
            b"post",
            &Value::String("title".as_bytes().to_vec()),
            &[],
        );
        add_post_type_support(
            &mut s,
            b"post",
            &Value::String("editor".as_bytes().to_vec()),
            std::slice::from_ref(&editor_notes),
        );
        for f in [
            "author",
            "thumbnail",
            "excerpt",
            "trackbacks",
            "custom-fields",
            "comments",
            "revisions",
            "post-formats",
            "autosave",
        ] {
            add_post_type_support(&mut s, b"post", &Value::String(f.as_bytes().to_vec()), &[]);
        }

        // page
        add_post_type_support(
            &mut s,
            b"page",
            &Value::String("title".as_bytes().to_vec()),
            &[],
        );
        add_post_type_support(
            &mut s,
            b"page",
            &Value::String("editor".as_bytes().to_vec()),
            std::slice::from_ref(&editor_notes),
        );
        for f in [
            "author",
            "thumbnail",
            "page-attributes",
            "custom-fields",
            "comments",
            "revisions",
            "autosave",
        ] {
            add_post_type_support(&mut s, b"page", &Value::String(f.as_bytes().to_vec()), &[]);
        }

        // attachment + attachment:audio / attachment:video
        for f in ["title", "author", "comments"] {
            add_post_type_support(
                &mut s,
                b"attachment",
                &Value::String(f.as_bytes().to_vec()),
                &[],
            );
        }
        add_post_type_support(
            &mut s,
            b"attachment:audio",
            &Value::String("thumbnail".as_bytes().to_vec()),
            &[],
        );
        add_post_type_support(
            &mut s,
            b"attachment:video",
            &Value::String("thumbnail".as_bytes().to_vec()),
            &[],
        );

        // revision
        add_post_type_support(
            &mut s,
            b"revision",
            &Value::String("author".as_bytes().to_vec()),
            &[],
        );

        // nav_menu_item
        for f in ["title", "editor", "autosave"] {
            add_post_type_support(
                &mut s,
                b"nav_menu_item",
                &Value::String(f.as_bytes().to_vec()),
                &[],
            );
        }

        // custom_css
        for f in ["title", "revisions"] {
            add_post_type_support(
                &mut s,
                b"custom_css",
                &Value::String(f.as_bytes().to_vec()),
                &[],
            );
        }

        // customize_changeset
        for f in ["title", "author"] {
            add_post_type_support(
                &mut s,
                b"customize_changeset",
                &Value::String(f.as_bytes().to_vec()),
                &[],
            );
        }

        // oembed_cache, user_request
        for pt in [b"oembed_cache".as_slice(), b"user_request".as_slice()] {
            for f in ["title", "editor", "autosave"] {
                add_post_type_support(&mut s, pt, &Value::String(f.as_bytes().to_vec()), &[]);
            }
        }

        // wp_block
        for f in [
            "title",
            "excerpt",
            "editor",
            "revisions",
            "custom-fields",
            "autosave",
        ] {
            add_post_type_support(
                &mut s,
                b"wp_block",
                &Value::String(f.as_bytes().to_vec()),
                &[],
            );
        }

        // wp_template, wp_template_part
        for pt in [b"wp_template".as_slice(), b"wp_template_part".as_slice()] {
            for f in [
                "title",
                "slug",
                "excerpt",
                "editor",
                "revisions",
                "author",
                "autosave",
            ] {
                add_post_type_support(&mut s, pt, &Value::String(f.as_bytes().to_vec()), &[]);
            }
        }

        // wp_global_styles (no autosave)
        for f in ["title", "editor", "revisions"] {
            add_post_type_support(
                &mut s,
                b"wp_global_styles",
                &Value::String(f.as_bytes().to_vec()),
                &[],
            );
        }

        // wp_navigation
        for f in ["title", "editor", "revisions", "autosave"] {
            add_post_type_support(
                &mut s,
                b"wp_navigation",
                &Value::String(f.as_bytes().to_vec()),
                &[],
            );
        }

        // wp_font_family, wp_font_face
        add_post_type_support(
            &mut s,
            b"wp_font_family",
            &Value::String("title".as_bytes().to_vec()),
            &[],
        );
        add_post_type_support(
            &mut s,
            b"wp_font_face",
            &Value::String("title".as_bytes().to_vec()),
            &[],
        );

        s
    }
}

/// wp-includes/post.php::add_post_type_support( $post_type, $feature, ...$args ).
pub fn add_post_type_support(
    supports: &mut PostTypeSupports,
    post_type_name: &[u8],
    feature: &Value,
    args: &[Value],
) {
    let pt_key = Key::from_bytes(post_type_name.to_vec());
    let mut pt_map = match supports.features.get(&pt_key) {
        Some(Value::Array(a)) => a.clone(),
        _ => PhpArray::new(),
    };
    let val = if args.is_empty() {
        Value::Bool(true)
    } else {
        let mut a = PhpArray::new();
        for (i, arg) in args.iter().enumerate() {
            a.insert(Key::Int(i as i64), arg.clone());
        }
        Value::Array(a)
    };
    match feature {
        Value::Array(list) => {
            for (_, item) in list.iter() {
                let k = Key::from_bytes(item.to_string_bytes());
                pt_map.insert(k, val.clone());
            }
        }
        other => {
            let k = Key::from_bytes(other.to_string_bytes());
            pt_map.insert(k, val);
        }
    }
    supports.features.insert(pt_key, Value::Array(pt_map));
}

/// wp-includes/post.php::remove_post_type_support( $post_type, $feature ).
pub fn remove_post_type_support(
    supports: &mut PostTypeSupports,
    post_type_name: &[u8],
    feature: &[u8],
) {
    let pt_key = Key::from_bytes(post_type_name.to_vec());
    if let Some(Value::Array(pt_map)) = supports.features.get_mut(&pt_key) {
        pt_map.remove(&Key::from_bytes(feature.to_vec()));
    }
}

/// wp-includes/post.php::get_all_post_type_supports( $post_type ).
pub fn get_all_post_type_supports(supports: &PostTypeSupports, post_type_name: &[u8]) -> PhpArray {
    let pt_key = Key::from_bytes(post_type_name.to_vec());
    match supports.features.get(&pt_key) {
        Some(Value::Array(a)) => a.clone(),
        _ => PhpArray::new(),
    }
}

/// wp-includes/post.php::post_type_supports( $post_type, $feature ).
pub fn post_type_supports(
    supports: &PostTypeSupports,
    post_type_name: &[u8],
    feature: &[u8],
) -> bool {
    let pt_key = Key::from_bytes(post_type_name.to_vec());
    match supports.features.get(&pt_key) {
        Some(Value::Array(a)) => matches!(
            a.get(&Key::from_bytes(feature.to_vec())),
            Some(v) if !matches!(v, Value::Null)
        ),
        _ => false,
    }
}

/// wp-includes/post.php::get_post_types_by_support( $feature, $operator = 'and' ).
pub fn get_post_types_by_support(
    supports: &PostTypeSupports,
    feature: &Value,
    operator: &[u8],
) -> Vec<Vec<u8>> {
    let mut features = PhpArray::new();
    match feature {
        Value::Array(list) => {
            for (_, item) in list.iter() {
                features.insert(Key::from_bytes(item.to_string_bytes()), Value::Bool(true));
            }
        }
        other => {
            features.insert(Key::from_bytes(other.to_string_bytes()), Value::Bool(true));
        }
    }
    let filtered = wp_filter_object_list(
        &Value::Array(supports.features.clone()),
        &features,
        operator,
        &Value::Bool(false),
    );
    filtered
        .iter()
        .map(|(k, _)| match k {
            Key::String(s) => s.clone(),
            Key::Int(i) => i.to_string().into_bytes(),
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Post Statuses ($wp_post_statuses)
// ---------------------------------------------------------------------------

fn n_noop(singular: &[u8], plural: &[u8]) -> Value {
    let mut a = PhpArray::new();
    a.insert(Key::Int(0), Value::String(singular.to_vec()));
    a.insert(Key::Int(1), Value::String(plural.to_vec()));
    a.insert(
        Key::from_bytes("singular".as_bytes().to_vec()),
        Value::String(singular.to_vec()),
    );
    a.insert(
        Key::from_bytes("plural".as_bytes().to_vec()),
        Value::String(plural.to_vec()),
    );
    a.insert(Key::from_bytes("context".as_bytes().to_vec()), Value::Null);
    a.insert(Key::from_bytes("domain".as_bytes().to_vec()), Value::Null);
    Value::Array(a)
}

/// Global `$wp_post_statuses` registry.
#[derive(Clone, Debug, Default)]
pub struct PostStatusRegistry {
    pub statuses: PhpArray,
}

impl PostStatusRegistry {
    /// Initial `$wp_post_statuses` registered by WordPress 7.1.4 `create_initial_post_types()`.
    pub fn initial() -> Self {
        static INITIAL: std::sync::OnceLock<PostStatusRegistry> = std::sync::OnceLock::new();
        INITIAL.get_or_init(Self::build_initial).clone()
    }

    fn build_initial() -> Self {
        let mut r = Self::default();
        let mut insert_status = |name: &str,
                                 label: &str,
                                 lc_sing: Option<&str>,
                                 lc_plur: Option<&str>,
                                 public: bool,
                                 internal: bool,
                                 protected: bool,
                                 private: bool,
                                 exclude_from_search: bool,
                                 show_in_admin_status_list: bool,
                                 show_in_admin_all_list: bool,
                                 date_floating: bool| {
            let mut obj = PhpArray::new();
            obj.insert(
                Key::from_bytes("label".as_bytes().to_vec()),
                Value::String(label.as_bytes().to_vec()),
            );
            let lc = match (lc_sing, lc_plur) {
                (Some(s), Some(p)) => n_noop(s.as_bytes(), p.as_bytes()),
                _ => n_noop(label.as_bytes(), label.as_bytes()),
            };
            obj.insert(Key::from_bytes("label_count".as_bytes().to_vec()), lc);
            obj.insert(
                Key::from_bytes("exclude_from_search".as_bytes().to_vec()),
                Value::Bool(exclude_from_search),
            );
            obj.insert(
                Key::from_bytes("_builtin".as_bytes().to_vec()),
                Value::Bool(true),
            );
            obj.insert(
                Key::from_bytes("public".as_bytes().to_vec()),
                Value::Bool(public),
            );
            obj.insert(
                Key::from_bytes("internal".as_bytes().to_vec()),
                Value::Bool(internal),
            );
            obj.insert(
                Key::from_bytes("protected".as_bytes().to_vec()),
                Value::Bool(protected),
            );
            obj.insert(
                Key::from_bytes("private".as_bytes().to_vec()),
                Value::Bool(private),
            );
            obj.insert(
                Key::from_bytes("publicly_queryable".as_bytes().to_vec()),
                Value::Bool(public),
            );
            obj.insert(
                Key::from_bytes("show_in_admin_status_list".as_bytes().to_vec()),
                Value::Bool(show_in_admin_status_list),
            );
            obj.insert(
                Key::from_bytes("show_in_admin_all_list".as_bytes().to_vec()),
                Value::Bool(show_in_admin_all_list),
            );
            obj.insert(
                Key::from_bytes("date_floating".as_bytes().to_vec()),
                Value::Bool(date_floating),
            );
            obj.insert(
                Key::from_bytes("name".as_bytes().to_vec()),
                Value::String(name.as_bytes().to_vec()),
            );
            r.statuses
                .insert(Key::from_bytes(name.as_bytes().to_vec()), Value::Array(obj));
        };

        insert_status(
            "publish",
            "Published",
            Some("Published <span class=\"count\">(%s)</span>"),
            Some("Published <span class=\"count\">(%s)</span>"),
            true,
            false,
            false,
            false,
            false,
            true,
            true,
            false,
        );
        insert_status(
            "future",
            "Scheduled",
            Some("Scheduled <span class=\"count\">(%s)</span>"),
            Some("Scheduled <span class=\"count\">(%s)</span>"),
            false,
            false,
            true,
            false,
            false,
            true,
            true,
            false,
        );
        insert_status(
            "draft",
            "Draft",
            Some("Draft <span class=\"count\">(%s)</span>"),
            Some("Drafts <span class=\"count\">(%s)</span>"),
            false,
            false,
            true,
            false,
            false,
            true,
            true,
            true,
        );
        insert_status(
            "pending",
            "Pending",
            Some("Pending <span class=\"count\">(%s)</span>"),
            Some("Pending <span class=\"count\">(%s)</span>"),
            false,
            false,
            true,
            false,
            false,
            true,
            true,
            true,
        );
        insert_status(
            "private",
            "Private",
            Some("Private <span class=\"count\">(%s)</span>"),
            Some("Private <span class=\"count\">(%s)</span>"),
            false,
            false,
            false,
            true,
            false,
            true,
            true,
            false,
        );
        insert_status(
            "trash",
            "Trash",
            Some("Trash <span class=\"count\">(%s)</span>"),
            Some("Trash <span class=\"count\">(%s)</span>"),
            false,
            true,
            false,
            false,
            true,
            true,
            false,
            false,
        );
        insert_status(
            "auto-draft",
            "auto-draft",
            None,
            None,
            false,
            true,
            false,
            false,
            true,
            false,
            false,
            true,
        );
        insert_status(
            "inherit", "inherit", None, None, false, true, false, false, false, false, false, false,
        );
        insert_status(
            "request-pending",
            "Pending",
            Some("Pending <span class=\"count\">(%s)</span>"),
            Some("Pending <span class=\"count\">(%s)</span>"),
            false,
            true,
            false,
            false,
            false,
            false,
            false,
            false,
        );
        insert_status(
            "request-confirmed",
            "Confirmed",
            Some("Confirmed <span class=\"count\">(%s)</span>"),
            Some("Confirmed <span class=\"count\">(%s)</span>"),
            false,
            true,
            false,
            false,
            false,
            false,
            false,
            false,
        );
        insert_status(
            "request-failed",
            "Failed",
            Some("Failed <span class=\"count\">(%s)</span>"),
            Some("Failed <span class=\"count\">(%s)</span>"),
            false,
            true,
            false,
            false,
            false,
            false,
            false,
            false,
        );
        insert_status(
            "request-completed",
            "Completed",
            Some("Completed <span class=\"count\">(%s)</span>"),
            Some("Completed <span class=\"count\">(%s)</span>"),
            false,
            true,
            false,
            false,
            false,
            false,
            false,
            false,
        );
        r
    }
}

/// wp-includes/post.php::register_post_status( $post_status, $args = array() ).
pub fn register_post_status<C: HookContext>(
    ctx: &mut C,
    registry: &mut PostStatusRegistry,
    post_status: &[u8],
    args: &Value,
) -> PhpArray {
    let mut defaults = PhpArray::new();
    defaults.insert(
        Key::from_bytes("label".as_bytes().to_vec()),
        Value::Bool(false),
    );
    defaults.insert(
        Key::from_bytes("label_count".as_bytes().to_vec()),
        Value::Bool(false),
    );
    defaults.insert(
        Key::from_bytes("exclude_from_search".as_bytes().to_vec()),
        Value::Null,
    );
    defaults.insert(
        Key::from_bytes("_builtin".as_bytes().to_vec()),
        Value::Bool(false),
    );
    defaults.insert(Key::from_bytes("public".as_bytes().to_vec()), Value::Null);
    defaults.insert(Key::from_bytes("internal".as_bytes().to_vec()), Value::Null);
    defaults.insert(
        Key::from_bytes("protected".as_bytes().to_vec()),
        Value::Null,
    );
    defaults.insert(Key::from_bytes("private".as_bytes().to_vec()), Value::Null);
    defaults.insert(
        Key::from_bytes("publicly_queryable".as_bytes().to_vec()),
        Value::Null,
    );
    defaults.insert(
        Key::from_bytes("show_in_admin_status_list".as_bytes().to_vec()),
        Value::Null,
    );
    defaults.insert(
        Key::from_bytes("show_in_admin_all_list".as_bytes().to_vec()),
        Value::Null,
    );
    defaults.insert(
        Key::from_bytes("date_floating".as_bytes().to_vec()),
        Value::Null,
    );

    let mut parsed = wp_parse_args(ctx, args, &Value::Array(defaults));
    let sanitized = sanitize_key(ctx, post_status).to_string_bytes();
    parsed.insert(
        Key::from_bytes("name".as_bytes().to_vec()),
        Value::String(sanitized.clone()),
    );

    let is_null = |a: &PhpArray, k: &str| {
        matches!(
            a.get(&Key::from_bytes(k.as_bytes().to_vec())),
            None | Some(Value::Null)
        )
    };

    if is_null(&parsed, "public")
        && is_null(&parsed, "internal")
        && is_null(&parsed, "protected")
        && is_null(&parsed, "private")
    {
        parsed.insert(
            Key::from_bytes("internal".as_bytes().to_vec()),
            Value::Bool(true),
        );
    }
    if is_null(&parsed, "public") {
        parsed.insert(
            Key::from_bytes("public".as_bytes().to_vec()),
            Value::Bool(false),
        );
    }
    if is_null(&parsed, "private") {
        parsed.insert(
            Key::from_bytes("private".as_bytes().to_vec()),
            Value::Bool(false),
        );
    }
    if is_null(&parsed, "protected") {
        parsed.insert(
            Key::from_bytes("protected".as_bytes().to_vec()),
            Value::Bool(false),
        );
    }
    if is_null(&parsed, "internal") {
        parsed.insert(
            Key::from_bytes("internal".as_bytes().to_vec()),
            Value::Bool(false),
        );
    }

    let public_val = parsed
        .get(&Key::from_bytes("public".as_bytes().to_vec()))
        .cloned()
        .unwrap_or(Value::Bool(false));
    let internal_val = parsed
        .get(&Key::from_bytes("internal".as_bytes().to_vec()))
        .cloned()
        .unwrap_or(Value::Bool(false));

    if is_null(&parsed, "publicly_queryable") {
        parsed.insert(
            Key::from_bytes("publicly_queryable".as_bytes().to_vec()),
            public_val,
        );
    }
    if is_null(&parsed, "exclude_from_search") {
        parsed.insert(
            Key::from_bytes("exclude_from_search".as_bytes().to_vec()),
            internal_val.clone(),
        );
    }
    if is_null(&parsed, "show_in_admin_all_list") {
        parsed.insert(
            Key::from_bytes("show_in_admin_all_list".as_bytes().to_vec()),
            Value::Bool(!internal_val.to_bool()),
        );
    }
    if is_null(&parsed, "show_in_admin_status_list") {
        parsed.insert(
            Key::from_bytes("show_in_admin_status_list".as_bytes().to_vec()),
            Value::Bool(!internal_val.to_bool()),
        );
    }
    if is_null(&parsed, "date_floating") {
        parsed.insert(
            Key::from_bytes("date_floating".as_bytes().to_vec()),
            Value::Bool(false),
        );
    }
    if matches!(
        parsed.get(&Key::from_bytes("label".as_bytes().to_vec())),
        Some(Value::Bool(false))
    ) {
        parsed.insert(
            Key::from_bytes("label".as_bytes().to_vec()),
            Value::String(sanitized.clone()),
        );
    }
    if matches!(
        parsed.get(&Key::from_bytes("label_count".as_bytes().to_vec())),
        Some(Value::Bool(false))
    ) {
        let label_bytes = parsed
            .get(&Key::from_bytes("label".as_bytes().to_vec()))
            .map(Value::to_string_bytes)
            .unwrap_or_default();
        parsed.insert(
            Key::from_bytes("label_count".as_bytes().to_vec()),
            n_noop(&label_bytes, &label_bytes),
        );
    }

    registry
        .statuses
        .insert(Key::from_bytes(sanitized), Value::Array(parsed.clone()));
    parsed
}

/// wp-includes/post.php::get_post_status_object( $post_status ).
pub fn get_post_status_object(
    registry: &PostStatusRegistry,
    post_status: &Value,
) -> Option<PhpArray> {
    let Value::String(name) = post_status else {
        return None;
    };
    match registry.statuses.get(&Key::from_bytes(name.clone())) {
        Some(Value::Array(a)) if !a.is_empty() => Some(a.clone()),
        _ => None,
    }
}

/// wp-includes/post.php::get_post_stati( $args = array(), $output = 'names', $operator = 'and' ).
pub fn get_post_stati(
    registry: &PostStatusRegistry,
    args: &PhpArray,
    output: &[u8],
    operator: &[u8],
) -> PhpArray {
    let field = if output == b"names" {
        Value::String("name".as_bytes().to_vec())
    } else {
        Value::Bool(false)
    };
    wp_filter_object_list(
        &Value::Array(registry.statuses.clone()),
        args,
        operator,
        &field,
    )
}

/// wp-includes/post.php::get_post_statuses().
pub fn get_post_statuses() -> PhpArray {
    let mut a = PhpArray::new();
    a.insert(
        Key::from_bytes("draft".as_bytes().to_vec()),
        Value::String("Draft".as_bytes().to_vec()),
    );
    a.insert(
        Key::from_bytes("pending".as_bytes().to_vec()),
        Value::String("Pending Review".as_bytes().to_vec()),
    );
    a.insert(
        Key::from_bytes("private".as_bytes().to_vec()),
        Value::String("Private".as_bytes().to_vec()),
    );
    a.insert(
        Key::from_bytes("publish".as_bytes().to_vec()),
        Value::String("Published".as_bytes().to_vec()),
    );
    a
}

/// wp-includes/post.php::get_page_statuses().
pub fn get_page_statuses() -> PhpArray {
    let mut a = PhpArray::new();
    a.insert(
        Key::from_bytes("draft".as_bytes().to_vec()),
        Value::String("Draft".as_bytes().to_vec()),
    );
    a.insert(
        Key::from_bytes("private".as_bytes().to_vec()),
        Value::String("Private".as_bytes().to_vec()),
    );
    a.insert(
        Key::from_bytes("publish".as_bytes().to_vec()),
        Value::String("Published".as_bytes().to_vec()),
    );
    a
}

/// wp-includes/post.php::is_post_status_viewable( $post_status ).
pub fn is_post_status_viewable<C: HookContext>(
    ctx: &mut C,
    registry: &PostStatusRegistry,
    post_status: &Value,
) -> bool {
    let obj = match post_status {
        Value::String(_) => match get_post_status_object(registry, post_status) {
            Some(o) => o,
            None => return false,
        },
        Value::Array(a) => a.clone(),
        _ => return false,
    };

    let internal = obj
        .get(&Key::from_bytes("internal".as_bytes().to_vec()))
        .is_some_and(Value::to_bool);
    let protected = obj
        .get(&Key::from_bytes("protected".as_bytes().to_vec()))
        .is_some_and(Value::to_bool);
    if internal || protected {
        return false;
    }

    let publicly_queryable = obj
        .get(&Key::from_bytes("publicly_queryable".as_bytes().to_vec()))
        .is_some_and(Value::to_bool);
    let builtin = obj
        .get(&Key::from_bytes("_builtin".as_bytes().to_vec()))
        .is_some_and(Value::to_bool);
    let public = obj
        .get(&Key::from_bytes("public".as_bytes().to_vec()))
        .is_some_and(Value::to_bool);

    let is_viewable = publicly_queryable || (builtin && public);
    let filtered = apply_filters(
        ctx,
        "is_post_status_viewable",
        Value::Bool(is_viewable),
        &[Value::Array(obj)],
    );
    matches!(filtered, Value::Bool(true))
}

// ---------------------------------------------------------------------------
// Post Meta Registration Wrappers
// ---------------------------------------------------------------------------

/// wp-includes/post.php::register_post_meta( $post_type, $meta_key, array $args ).
pub fn register_post_meta<C: MetaApiContext + 'static>(
    ctx: &mut C,
    post_type_name: &str,
    meta_key: &str,
    args: &PhpArray,
) -> bool {
    let mut merged = args.clone();
    merged.insert(
        Key::from_bytes("object_subtype".as_bytes().to_vec()),
        Value::String(post_type_name.as_bytes().to_vec()),
    );
    register_meta(
        ctx,
        "post",
        meta_key,
        Value::Array(merged),
        false,
        Value::Null,
        false,
    )
}

/// wp-includes/post.php::unregister_post_meta( $post_type, $meta_key ).
pub fn unregister_post_meta<C: MetaApiContext>(
    ctx: &mut C,
    post_type_name: &str,
    meta_key: &str,
) -> bool {
    unregister_meta_key(ctx, "post", meta_key, post_type_name)
}

// ---------------------------------------------------------------------------
// Post MIME Types, Matching, and SQL
// ---------------------------------------------------------------------------

fn mime_group_entry(adj: &str, manage: &str, sing: &str, plur: &str) -> Value {
    let mut a = PhpArray::new();
    a.insert(Key::Int(0), Value::String(adj.as_bytes().to_vec()));
    a.insert(Key::Int(1), Value::String(manage.as_bytes().to_vec()));
    a.insert(Key::Int(2), n_noop(sing.as_bytes(), plur.as_bytes()));
    Value::Array(a)
}

/// wp-includes/post.php::get_post_mime_types().
pub fn get_post_mime_types<C: HookContext>(ctx: &mut C) -> PhpArray {
    let mut post_mime_types = PhpArray::new();
    post_mime_types.insert(
        Key::from_bytes("image".as_bytes().to_vec()),
        mime_group_entry(
            "Images",
            "Manage Images",
            "Image <span class=\"count\">(%s)</span>",
            "Images <span class=\"count\">(%s)</span>",
        ),
    );
    post_mime_types.insert(
        Key::from_bytes("audio".as_bytes().to_vec()),
        mime_group_entry(
            "Audio",
            "Manage Audio",
            "Audio <span class=\"count\">(%s)</span>",
            "Audio <span class=\"count\">(%s)</span>",
        ),
    );
    post_mime_types.insert(
        Key::from_bytes("video".as_bytes().to_vec()),
        mime_group_entry(
            "Video",
            "Manage Video",
            "Video <span class=\"count\">(%s)</span>",
            "Video <span class=\"count\">(%s)</span>",
        ),
    );

    let extra_groups = [
        (
            "document",
            mime_group_entry(
                "Documents",
                "Manage Documents",
                "Document <span class=\"count\">(%s)</span>",
                "Documents <span class=\"count\">(%s)</span>",
            ),
        ),
        (
            "spreadsheet",
            mime_group_entry(
                "Spreadsheets",
                "Manage Spreadsheets",
                "Spreadsheet <span class=\"count\">(%s)</span>",
                "Spreadsheets <span class=\"count\">(%s)</span>",
            ),
        ),
        (
            "archive",
            mime_group_entry(
                "Archives",
                "Manage Archives",
                "Archive <span class=\"count\">(%s)</span>",
                "Archives <span class=\"count\">(%s)</span>",
            ),
        ),
    ];

    for (group, labels) in extra_groups {
        let Some((_, exts_for_group)) = EXT_TYPES.iter().find(|(g, _)| *g == group) else {
            continue;
        };
        let mut group_mimes: Vec<&'static str> = Vec::new();
        for &extension in *exts_for_group {
            for &(exts, mime) in MIME_TYPES {
                if exts.split('|').any(|e| e.eq_ignore_ascii_case(extension)) {
                    if !group_mimes.contains(&mime) {
                        group_mimes.push(mime);
                    }
                    break;
                }
            }
        }
        let key = group_mimes.join(",");
        post_mime_types.insert(Key::from_bytes(key.into_bytes()), labels);
    }

    match apply_filters(ctx, "post_mime_types", Value::Array(post_mime_types), &[]) {
        Value::Array(a) => a,
        _ => PhpArray::new(),
    }
}

fn php_trim_ascii(b: &[u8]) -> &[u8] {
    let is_ws = |c: &u8| matches!(c, b' ' | b'\n' | b'\r' | b'\t' | b'\x0b' | b'\0');
    let start = b.iter().position(|c| !is_ws(c)).unwrap_or(b.len());
    let end = b
        .iter()
        .rposition(|c| !is_ws(c))
        .map(|i| i + 1)
        .unwrap_or(start);
    &b[start..end]
}

fn value_to_string_list(v: &Value) -> Vec<Vec<u8>> {
    match v {
        Value::String(s) => s
            .split(|&b| b == b',')
            .map(|part| php_trim_ascii(part).to_vec())
            .collect(),
        Value::Array(a) => a.iter().map(|(_, item)| item.to_string_bytes()).collect(),
        Value::Null => Vec::new(),
        other => vec![other.to_string_bytes()],
    }
}

fn is_wild_char(b: u8) -> bool {
    b == b'-' || b == b'.' || b == b'_' || b.is_ascii_lowercase() || b.is_ascii_digit()
}

/// Match a mime wildcard pattern (from `wp_match_mime_types`) against `real`.
///
/// The pattern consists of literal segments separated by `*` (which matches
/// `[-._a-z0-9]*`), with optional `^` anchor at start and `$` or `/` at end.
fn match_mime_pattern(mime: &[u8], anchored_start: bool, suffix: Option<u8>, real: &[u8]) -> bool {
    let segments: Vec<&[u8]> = mime.split(|&b| b == b'*').collect();
    // Match `segments` starting at `pos` in `real`.
    fn match_at(
        segments: &[&[u8]],
        idx: usize,
        real: &[u8],
        pos: usize,
        suffix: Option<u8>,
    ) -> bool {
        let seg = segments[idx];
        if !real[pos..].starts_with(seg) {
            return false;
        }
        let after = pos + seg.len();
        if idx + 1 == segments.len() {
            return match suffix {
                Some(b'$') => after == real.len(),
                Some(b'/') => real.get(after) == Some(&b'/'),
                _ => true,
            };
        }
        // `*` matches 0 or more `[-._a-z0-9]` characters.
        let mut p = after;
        loop {
            if match_at(segments, idx + 1, real, p, suffix) {
                return true;
            }
            if p < real.len() && is_wild_char(real[p]) {
                p += 1;
            } else {
                return false;
            }
        }
    }

    if anchored_start {
        match_at(&segments, 0, real, 0, suffix)
    } else {
        for start in 0..=real.len() {
            if match_at(&segments, 0, real, start, suffix) {
                return true;
            }
        }
        false
    }
}

fn preg_quote_mime_pattern(mime: &[u8], anchored_start: bool, suffix: Option<u8>) -> Vec<u8> {
    let mut out = Vec::with_capacity(mime.len() * 2 + 4);
    if anchored_start {
        out.push(b'^');
    }
    for &b in mime {
        if b == b'*' {
            out.extend_from_slice(b"[-._a-z0-9]*");
        } else {
            // PHP preg_quote special chars: . \ + * ? [ ^ ] $ ( ) { } = ! < > | : - #
            if matches!(
                b,
                b'.' | b'\\'
                    | b'+'
                    | b'?'
                    | b'['
                    | b'^'
                    | b']'
                    | b'$'
                    | b'('
                    | b')'
                    | b'{'
                    | b'}'
                    | b'='
                    | b'!'
                    | b'<'
                    | b'>'
                    | b'|'
                    | b':'
                    | b'-'
                    | b'#'
            ) {
                out.push(b'\\');
            }
            out.push(b);
        }
    }
    if let Some(s) = suffix {
        out.push(s);
    }
    out
}

/// wp-includes/post.php::wp_match_mime_types( $wildcard_mime_types, $real_mime_types ).
pub fn wp_match_mime_types(wildcard_mime_types: &Value, real_mime_types: &Value) -> PhpArray {
    let wildcards = value_to_string_list(wildcard_mime_types);
    let reals = value_to_string_list(real_mime_types);

    struct PatEntry {
        type_key: Vec<u8>,
        mime: Vec<u8>,
        anchored_start: bool,
        suffix: Option<u8>,
        regex_str: Vec<u8>,
    }

    let mut patternses: Vec<PatEntry> = Vec::new();
    for wtype in &wildcards {
        for part in wtype.split(|&b| b == b',') {
            let mime = php_trim_ascii(part).to_vec();
            let has_slash = mime.contains(&b'/');
            let r1 = preg_quote_mime_pattern(&mime, true, Some(b'$'));
            patternses.push(PatEntry {
                type_key: wtype.clone(),
                mime: mime.clone(),
                anchored_start: true,
                suffix: Some(b'$'),
                regex_str: r1,
            });
            if !has_slash {
                let r2 = preg_quote_mime_pattern(&mime, true, Some(b'/'));
                patternses.push(PatEntry {
                    type_key: wtype.clone(),
                    mime: mime.clone(),
                    anchored_start: true,
                    suffix: Some(b'/'),
                    regex_str: r2,
                });
                let r3 = preg_quote_mime_pattern(&mime, false, None);
                patternses.push(PatEntry {
                    type_key: wtype.clone(),
                    mime,
                    anchored_start: false,
                    suffix: None,
                    regex_str: r3,
                });
            }
        }
    }

    // Replicate PHP's `asort( $patternses )`:
    // Comparing `[$k1 => $v1]` vs `[$k2 => $v2]` in PHP compares `$v1 <=> $v2`
    // when `$k1 == $k2`, and otherwise returns `1` (left > right).
    // PHP's `zend_sort` uses insertion sort for small arrays (<= 16), which
    // moves later entries with different keys ahead of earlier ones.
    for i in 1..patternses.len() {
        let mut j = i;
        while j > 0 {
            let gt = if patternses[j - 1].type_key == patternses[j].type_key {
                patternses[j - 1].regex_str > patternses[j].regex_str
            } else {
                true
            };
            if gt {
                patternses.swap(j - 1, j);
                j -= 1;
            } else {
                break;
            }
        }
    }

    let mut matches = PhpArray::new();
    for entry in &patternses {
        for real in &reals {
            if match_mime_pattern(&entry.mime, entry.anchored_start, entry.suffix, real) {
                let k = Key::from_bytes(entry.type_key.clone());
                let mut list = match matches.get(&k) {
                    Some(Value::Array(a)) => a.clone(),
                    _ => PhpArray::new(),
                };
                let already = list
                    .iter()
                    .any(|(_, v)| matches!(v, Value::String(s) if s == real));
                if !already {
                    let next_idx = list.iter().count() as i64;
                    list.insert(Key::Int(next_idx), Value::String(real.clone()));
                    matches.insert(k, Value::Array(list));
                }
            }
        }
    }
    matches
}

/// wp-includes/post.php::wp_post_mime_type_where( $post_mime_types, $table_alias = '' ).
pub fn wp_post_mime_type_where(post_mime_types: &Value, table_alias: &[u8]) -> Vec<u8> {
    let list = value_to_string_list(post_mime_types);
    let mut where_clauses: Vec<Vec<u8>> = Vec::new();

    for raw in list {
        // preg_replace('/\s/', '', $mime_type)
        let mime_type: Vec<u8> = raw
            .into_iter()
            .filter(|b| !matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' | b'\x0b'))
            .collect();

        let mime_pattern: Vec<u8> = if let Some(slashpos) =
            mime_type.iter().position(|&b| b == b'/')
        {
            let mime_group: Vec<u8> = mime_type[..slashpos]
                .iter()
                .copied()
                .filter(|&b| b == b'-' || b == b'*' || b == b'.' || b.is_ascii_alphanumeric())
                .collect();
            let mime_subgroup: Vec<u8> = mime_type[slashpos + 1..]
                .iter()
                .copied()
                .filter(|&b| {
                    b == b'-' || b == b'*' || b == b'.' || b == b'+' || b.is_ascii_alphanumeric()
                })
                .collect();
            let mut pat = mime_group;
            pat.push(b'/');
            if mime_subgroup.is_empty() {
                pat.push(b'*');
            } else {
                pat.extend_from_slice(&mime_subgroup);
            }
            pat
        } else {
            let mut pat: Vec<u8> = mime_type
                .iter()
                .copied()
                .filter(|&b| b == b'-' || b == b'*' || b == b'.' || b.is_ascii_alphanumeric())
                .collect();
            if !pat.contains(&b'*') {
                pat.extend_from_slice(b"/*");
            }
            pat
        };

        // preg_replace('/\*+/', '%', $mime_pattern)
        let mut collapsed = Vec::with_capacity(mime_pattern.len());
        let mut prev_star = false;
        for b in mime_pattern {
            if b == b'*' {
                if !prev_star {
                    collapsed.push(b'%');
                    prev_star = true;
                }
            } else {
                collapsed.push(b);
                prev_star = false;
            }
        }

        if mime_type.is_empty() || mime_type == b"%" || mime_type == b"%/%" {
            return Vec::new();
        }

        let mut clause = Vec::new();
        if !table_alias.is_empty() {
            clause.extend_from_slice(table_alias);
            clause.push(b'.');
        }
        if collapsed.contains(&b'%') {
            clause.extend_from_slice(b"post_mime_type LIKE '");
        } else {
            clause.extend_from_slice(b"post_mime_type = '");
        }
        clause.extend_from_slice(&collapsed);
        clause.push(b'\'');
        where_clauses.push(clause);
    }

    if where_clauses.is_empty() {
        return Vec::new();
    }
    let mut out = b" AND (".to_vec();
    for (i, clause) in where_clauses.iter().enumerate() {
        if i > 0 {
            out.extend_from_slice(b" OR ");
        }
        out.extend_from_slice(clause);
    }
    out.extend_from_slice(b") ");
    out
}

// ---------------------------------------------------------------------------
// Content, Slug, Upload Path, Date, Page Hierarchy, Cache
// ---------------------------------------------------------------------------

/// Emulate PHP's `preg_replace( '/^[\s]*(.*)[\s]*$/', '\\1', $s )` (no `/s` modifier).
fn pcre_trim_single_line(s: &[u8]) -> Vec<u8> {
    let is_ws = |b: u8| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' | b'\x0b');
    // `^[\s]*` skips all leading ASCII whitespace (including `\n`).
    let start = s.iter().position(|&b| !is_ws(b)).unwrap_or(s.len());
    if start == s.len() {
        return Vec::new();
    }
    // `(.*)` matches greedily up to the first `\n` (since `.` doesn't match `\n`).
    // Then `[\s]*$` must consume everything from there to the end of string.
    // So the regex matches iff every byte after the first `\n` (if any) from `start`
    // is whitespace!
    if let Some(rel_nl) = s[start..].iter().position(|&b| b == b'\n') {
        let nl_pos = start + rel_nl;
        if s[nl_pos..].iter().all(|&b| is_ws(b)) {
            s[start..nl_pos].to_vec()
        } else {
            // Regex does not match; preg_replace returns original string unchanged.
            s.to_vec()
        }
    } else {
        // No `\n` after `start`: `(.*)` greedily consumes everything to end of string!
        s[start..].to_vec()
    }
}

/// wp-includes/post.php::get_extended( $post ).
pub fn get_extended(post: &[u8]) -> PhpArray {
    // Match `/<!--more(.*?)?-->/` (without `/s`, so `.` does not match `\n`).
    let mut found: Option<(usize, usize, &[u8])> = None;
    let needle = b"<!--more";
    let mut search_from = 0;
    while let Some(rel) = post[search_from..]
        .windows(needle.len())
        .position(|w| w == needle)
    {
        let start = search_from + rel;
        let after_more = start + needle.len();
        // Search for `-->` without crossing a `\n`.
        let line_end = post[after_more..]
            .iter()
            .position(|&b| b == b'\n')
            .map(|i| after_more + i)
            .unwrap_or(post.len());
        if let Some(close_rel) = post[after_more..line_end]
            .windows(3)
            .position(|w| w == b"-->")
        {
            let close_start = after_more + close_rel;
            let close_end = close_start + 3;
            found = Some((start, close_end, &post[after_more..close_start]));
            break;
        }
        search_from = after_more;
    }

    let (main, extended, more_text) = if let Some((start, end, more)) = found {
        (&post[..start], &post[end..], more)
    } else {
        (post, b"".as_slice(), b"".as_slice())
    };

    let mut out = PhpArray::new();
    out.insert(
        Key::from_bytes("main".as_bytes().to_vec()),
        Value::String(pcre_trim_single_line(main)),
    );
    out.insert(
        Key::from_bytes("extended".as_bytes().to_vec()),
        Value::String(pcre_trim_single_line(extended)),
    );
    out.insert(
        Key::from_bytes("more_text".as_bytes().to_vec()),
        Value::String(pcre_trim_single_line(more_text)),
    );
    out
}

/// wp-includes/post.php::_wp_relative_upload_path( $path ).
pub fn _wp_relative_upload_path<C: HookContext>(ctx: &mut C, path: &[u8], basedir: &[u8]) -> Value {
    let mut new_path = path.to_vec();
    if !basedir.is_empty() && new_path.starts_with(basedir) {
        // str_replace( $uploads['basedir'], '', $new_path ) then ltrim( $new_path, '/' )
        let mut stripped = Vec::with_capacity(new_path.len());
        let mut i = 0;
        while i < new_path.len() {
            if new_path[i..].starts_with(basedir) {
                i += basedir.len();
            } else {
                stripped.push(new_path[i]);
                i += 1;
            }
        }
        let trim_start = stripped
            .iter()
            .position(|&b| b != b'/')
            .unwrap_or(stripped.len());
        new_path = stripped[trim_start..].to_vec();
    }
    apply_filters(
        ctx,
        "_wp_relative_upload_path",
        Value::String(new_path),
        &[Value::String(path.to_vec())],
    )
}

fn php_urldecode(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        match input[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < input.len() => {
                if let (Some(h), Some(l)) = (hex_val(input[i + 1]), hex_val(input[i + 2])) {
                    out.push((h << 4) | l);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    out
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// wp-includes/post.php::_truncate_post_slug( $slug, $length = 200 ).
pub fn _truncate_post_slug(slug: &[u8], length: i64) -> Vec<u8> {
    let mut out = if (slug.len() as i64) > length {
        let decoded = php_urldecode(slug);
        if decoded == slug {
            let take = length.max(0) as usize;
            slug[..take.min(slug.len())].to_vec()
        } else {
            utf8_uri_encode(&decoded, length, true)
        }
    } else {
        slug.to_vec()
    };
    while out.last() == Some(&b'-') {
        out.pop();
    }
    out
}

/// Minimal page node for `get_page_children`, `get_page_hierarchy`, and `_page_traverse_name`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageNode {
    pub id: i64,
    pub post_parent: i64,
    pub post_name: Vec<u8>,
}

/// wp-includes/post.php::get_page_children( $page_id, $pages ).
pub fn get_page_children(page_id: i64, pages: &[PageNode]) -> Vec<PageNode> {
    let mut children: HashMap<i64, Vec<&PageNode>> = HashMap::new();
    for p in pages {
        children.entry(p.post_parent).or_default().push(p);
    }

    let mut page_list = Vec::new();
    if let Some(immediate) = children.get(&page_id) {
        let mut to_look: Vec<&PageNode> = immediate.iter().rev().copied().collect();
        while let Some(p) = to_look.pop() {
            page_list.push(p.clone());
            if let Some(kids) = children.get(&p.id) {
                for &child in kids.iter().rev() {
                    to_look.push(child);
                }
            }
        }
    }
    page_list
}

/// wp-includes/post.php::_page_traverse_name( $page_id, &$children, &$result ).
pub fn _page_traverse_name(
    page_id: i64,
    children: &HashMap<i64, Vec<&PageNode>>,
    result: &mut PhpArray,
) {
    if let Some(kids) = children.get(&page_id) {
        for &child in kids {
            result.insert(Key::Int(child.id), Value::String(child.post_name.clone()));
            _page_traverse_name(child.id, children, result);
        }
    }
}

/// wp-includes/post.php::get_page_hierarchy( &$pages, $page_id = 0 ).
pub fn get_page_hierarchy(pages: &[PageNode], page_id: i64) -> PhpArray {
    if pages.is_empty() {
        return PhpArray::new();
    }
    let mut children: HashMap<i64, Vec<&PageNode>> = HashMap::new();
    for p in pages {
        children.entry(p.post_parent).or_default().push(p);
    }
    let mut result = PhpArray::new();
    _page_traverse_name(page_id, &children, &mut result);
    result
}

/// wp-includes/post.php::wp_resolve_post_date( $post_date = '', $post_date_gmt = '' ).
pub fn wp_resolve_post_date(
    post_date: &[u8],
    post_date_gmt: &[u8],
    site_zone: SiteZone,
    gmt_offset: f64,
    now: i64,
) -> Value {
    let resolved: Vec<u8> = if post_date.is_empty() || post_date == b"0000-00-00 00:00:00" {
        if post_date_gmt.is_empty() || post_date_gmt == b"0000-00-00 00:00:00" {
            current_time(b"mysql", false, site_zone, gmt_offset, now).to_string_bytes()
        } else {
            get_date_from_gmt(post_date_gmt, "Y-m-d H:i:s", site_zone).unwrap_or_default()
        }
    } else {
        post_date.to_vec()
    };

    // preg_match('/^(\d{4})-(\d{1,2})-(\d{1,2})/', $post_date, $matches)
    let Some((year, month, day)) = parse_leading_ymd(&resolved) else {
        return Value::Bool(false);
    };

    if !wp_checkdate(
        &Value::String(month.to_vec()),
        &Value::String(day.to_vec()),
        &Value::String(year.to_vec()),
    ) {
        return Value::Bool(false);
    }
    Value::String(resolved)
}

fn parse_leading_ymd(s: &[u8]) -> Option<(&[u8], &[u8], &[u8])> {
    if s.len() < 8 {
        return None;
    }
    if !s[..4].iter().all(u8::is_ascii_digit) || s[4] != b'-' {
        return None;
    }
    let year = &s[..4];
    let rest = &s[5..];
    let m_len = rest
        .iter()
        .take(2)
        .take_while(|b| b.is_ascii_digit())
        .count();
    if m_len == 0 || rest.get(m_len) != Some(&b'-') {
        return None;
    }
    let month = &rest[..m_len];
    let rest2 = &rest[m_len + 1..];
    let d_len = rest2
        .iter()
        .take(2)
        .take_while(|b| b.is_ascii_digit())
        .count();
    if d_len == 0 {
        return None;
    }
    let day = &rest2[..d_len];
    Some((year, month, day))
}

/// wp-includes/post.php::wp_cache_set_posts_last_changed().
pub fn wp_cache_set_posts_last_changed<C: HookContext>(
    ctx: &mut C,
    time: Vec<u8>,
    get_prev: impl FnOnce(&[u8]) -> Value,
    set_val: impl FnOnce(&[u8], Value),
) -> Vec<u8> {
    wp_cache_set_last_changed(ctx, b"posts", time, get_prev, set_val)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_post_type_helpers() {
        assert!(post_type_exists(&Value::String("post".as_bytes().to_vec())));
        assert!(post_type_exists(&Value::String("page".as_bytes().to_vec())));
        assert!(!post_type_exists(&Value::String(
            "nonexistent".as_bytes().to_vec()
        )));
        assert!(!post_type_exists(&Value::Null));
        assert!(is_post_type_hierarchical(&Value::String(
            "page".as_bytes().to_vec()
        )));
        assert!(!is_post_type_hierarchical(&Value::String(
            "post".as_bytes().to_vec()
        )));
    }

    #[test]
    fn test_get_extended_basic() {
        let res = get_extended(b"  intro  <!--more Read on-->  body  ");
        assert_eq!(
            res.get(&Key::from_bytes("main".as_bytes().to_vec())),
            Some(&Value::String("intro  ".as_bytes().to_vec()))
        );
        assert_eq!(
            res.get(&Key::from_bytes("more_text".as_bytes().to_vec())),
            Some(&Value::String("Read on".as_bytes().to_vec()))
        );
        assert_eq!(
            res.get(&Key::from_bytes("extended".as_bytes().to_vec())),
            Some(&Value::String("body  ".as_bytes().to_vec()))
        );
    }

    #[test]
    fn test_truncate_post_slug() {
        assert_eq!(_truncate_post_slug(b"hello-world-", 200), b"hello-world");
        assert_eq!(_truncate_post_slug(b"hello-world", 6), b"hello");
    }

    #[test]
    fn test_wp_post_mime_type_where() {
        assert_eq!(
            wp_post_mime_type_where(&Value::String("image".as_bytes().to_vec()), b""),
            b" AND (post_mime_type LIKE 'image/%') "
        );
        assert_eq!(
            wp_post_mime_type_where(&Value::String("image/jpeg".as_bytes().to_vec()), b"p"),
            b" AND (p.post_mime_type = 'image/jpeg') "
        );
        assert_eq!(
            wp_post_mime_type_where(&Value::String("%".as_bytes().to_vec()), b""),
            b""
        );
    }
}
