//! WP_REST_Posts_Controller view-context reads of the `post` and `page` types
//! for a logged-out request: get_items with default collection parameters and
//! get_item, including prepare_item_for_response and prepare_links.
use crate::url::{add_query_arg, rest_url};
use crate::{
    Links, Matched, Outcome, RestContext, RestError, RestErrorResponse, RestResponse, add_link,
    assoc, for_collection, list, require_unhooked, string_of, text, unsupported,
};
use std::sync::Arc;
use wprs_feeds::content;
use wprs_hooks::{Callback, apply_filters};
use wprs_php::{Key, PhpArray, Value};
use wprs_query::Row;
use wprs_query::wp_query::{WpQuery, post_field, post_id};

fn field(row: &Row, name: &str) -> Vec<u8> {
    post_field(row, name).unwrap_or_default().to_vec()
}
fn int(bytes: &[u8]) -> i64 {
    Value::String(bytes.to_vec()).to_int()
}

/// A database row as a plain object value (WP_Term, WP_User, ...).
pub(crate) fn row_object(row: &Row, class: &str) -> Value {
    let mut properties = PhpArray::new();
    for (name, value) in row {
        properties.insert(
            Key::from_bytes(name.as_bytes().to_vec()),
            value.clone().map_or(Value::Null, Value::String),
        );
    }
    Value::Object {
        class: class.into(),
        properties,
    }
}

/// The registration facts of a core post type that its controller reads.
pub(crate) struct PostType {
    pub name: &'static str,
    pub rest_base: &'static str,
    pub hierarchical: bool,
    /// post_type_supports('post-formats') and the sticky/format fields.
    pub formats: bool,
    /// get_object_taxonomies, with each REST route ('' when not in REST).
    pub taxonomies: &'static [(&'static str, &'static str)],
    /// WP_REST_Attachments_Controller: no content/excerpt/password fields,
    /// the media fields, and no revisions or attachment links.
    pub media: bool,
    /// post_type_supports( 'author' ): the author field, link and action.
    pub author: bool,
    /// post_type_supports( 'thumbnail' ): the featured_media field.
    pub thumbnail: bool,
    /// post_type_supports( 'comments' ): comment/ping status and replies.
    pub comments: bool,
    /// is_post_type_viewable(): class_list and the permalink fields.
    pub viewable: bool,
    /// WP_REST_Blocks_Controller: raw-only title/content and
    /// wp_pattern_sync_status lifted out of meta.
    pub synced_pattern: bool,
    /// A plugin-registered type: its registration (supports, taxonomies).
    pub registered: Option<&'static crate::RegisteredPostType>,
}
impl PostType {
    /// post_type_supports( 'excerpt' ) and ( 'custom-fields' ): every ported
    /// type but wp_navigation (title, editor and revisions only).
    pub(crate) fn excerpt(&self) -> bool {
        match self.registered {
            Some(registered) => registered.supports.iter().any(|f| f == "excerpt"),
            None => self.name != "wp_navigation",
        }
    }
    pub(crate) fn custom_fields(&self) -> bool {
        match self.registered {
            Some(registered) => registered.supports.iter().any(|f| f == "custom-fields"),
            None => self.name != "wp_navigation",
        }
    }
    /// post_type_supports( $name, $feature ) for a plugin-registered type.
    pub(crate) fn registered_supports(&self, feature: &str) -> bool {
        self.registered
            .is_some_and(|registered| registered.supports.iter().any(|f| f == feature))
    }
}
pub(crate) const POST: PostType = PostType {
    name: "post",
    rest_base: "posts",
    hierarchical: false,
    formats: true,
    taxonomies: &[
        ("category", "/wp/v2/categories"),
        ("post_tag", "/wp/v2/tags"),
        ("post_format", ""),
    ],
    media: false,
    author: true,
    thumbnail: true,
    comments: true,
    viewable: true,
    synced_pattern: false,
    registered: None,
};
pub(crate) const PAGE: PostType = PostType {
    name: "page",
    rest_base: "pages",
    hierarchical: true,
    formats: false,
    taxonomies: &[],
    media: false,
    author: true,
    thumbnail: true,
    comments: true,
    viewable: true,
    synced_pattern: false,
    registered: None,
};
/// The wp_block (synced pattern) post type, for its collection's checks.
pub(crate) const WP_BLOCK: PostType = PostType {
    name: "wp_block",
    rest_base: "blocks",
    hierarchical: false,
    formats: false,
    taxonomies: &[("wp_pattern_category", "/wp/v2/wp_pattern_category")],
    media: false,
    author: false,
    thumbnail: false,
    comments: false,
    viewable: false,
    synced_pattern: true,
    registered: None,
};
/// The site editor's post types (internal, not viewable).
pub(crate) const fn site_type(
    name: &'static str,
    rest_base: &'static str,
    taxonomies: &'static [(&'static str, &'static str)],
    author: bool,
) -> PostType {
    PostType {
        name,
        rest_base,
        hierarchical: false,
        formats: false,
        taxonomies,
        media: false,
        author,
        thumbnail: false,
        comments: false,
        viewable: false,
        synced_pattern: false,
        registered: None,
    }
}
pub(crate) const WP_GLOBAL_STYLES: PostType = site_type(
    "wp_global_styles",
    "global-styles",
    &[("wp_theme", "")],
    false,
);
/// The block template post types, for wp_insert_post.
pub(crate) const WP_TEMPLATE: PostType =
    site_type("wp_template", "templates", &[("wp_theme", "")], true);
pub(crate) const WP_TEMPLATE_PART: PostType = site_type(
    "wp_template_part",
    "template-parts",
    &[("wp_theme", ""), ("wp_template_part_area", "")],
    true,
);
/// register_post_type( 'wp_navigation' ): title, editor and revisions.
pub(crate) const WP_NAVIGATION: PostType = site_type("wp_navigation", "navigation", &[], false);
/// register_post_type( 'nav_menu_item' ): title and editor, the nav_menu
/// taxonomy.
pub(crate) const NAV_MENU_ITEM: PostType = site_type(
    "nav_menu_item",
    "menu-items",
    &[("nav_menu", "/wp/v2/menus")],
    false,
);
/// register_post_type( 'wp_font_family' ): title only (no revisions).
pub(crate) const WP_FONT_FAMILY: PostType =
    site_type("wp_font_family", "font-families", &[], false);
pub(crate) const WP_FONT_FACE: PostType = site_type("wp_font_face", "font-faces", &[], false);
pub(crate) const ATTACHMENT: PostType = PostType {
    name: "attachment",
    rest_base: "media",
    hierarchical: false,
    formats: false,
    taxonomies: &[],
    media: true,
    author: true,
    thumbnail: true,
    comments: true,
    viewable: true,
    synced_pattern: false,
    registered: None,
};

/// A term attached to a post, in wp_get_object_terms name order.
struct Term {
    id: i64,
    slug: Vec<u8>,
    taxonomy: Vec<u8>,
    object: i64,
}

/// update_object_term_cache / get_the_terms for the post type's taxonomies.
fn object_terms<C: RestContext>(
    ctx: &mut C,
    ty: &PostType,
    ids: &[i64],
) -> Result<Vec<Term>, RestError> {
    for name in [
        "get_object_terms",
        "wp_get_object_terms",
        "get_the_terms",
        "wp_get_object_terms_args",
    ] {
        require_unhooked(ctx, name)?;
    }
    if ids.is_empty() || ty.taxonomies.is_empty() {
        return Ok(Vec::new());
    }
    let taxonomies = ty
        .taxonomies
        .iter()
        .map(|(t, _)| format!("'{t}'"))
        .collect::<Vec<_>>()
        .join(", ");
    let prefix = ctx.table_prefix();
    let joined = ids
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let rows = ctx.query_rows(&format!(
        "SELECT DISTINCT t.term_id, tr.object_id, t.slug, tt.taxonomy FROM {prefix}terms AS t INNER JOIN {prefix}term_taxonomy AS tt ON t.term_id = tt.term_id INNER JOIN {prefix}term_relationships AS tr ON tr.term_taxonomy_id = tt.term_taxonomy_id WHERE tt.taxonomy IN ({taxonomies}) AND tr.object_id IN ({joined}) ORDER BY t.name ASC"
    ))?;
    Ok(rows
        .iter()
        .map(|row| Term {
            id: int(&field(row, "term_id")),
            slug: field(row, "slug"),
            taxonomy: field(row, "taxonomy"),
            object: int(&field(row, "object_id")),
        })
        .collect())
}

/// Request-local data for one post: its meta and terms.
struct PostData {
    meta: Vec<(Vec<u8>, Vec<u8>)>,
    terms: Vec<Term>,
    latest_revision: Option<(i64, i64)>,
}
impl PostData {
    fn meta(&self, key: &[u8]) -> Option<&[u8]> {
        self.meta
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_slice())
    }
    fn terms(&self, taxonomy: &[u8]) -> impl Iterator<Item = &Term> {
        self.terms.iter().filter(move |t| t.taxonomy == taxonomy)
    }
}

fn post_data<C: RestContext>(
    ctx: &mut C,
    id: i64,
    terms: Vec<Term>,
) -> Result<PostData, RestError> {
    require_unhooked(ctx, "get_post_metadata")?;
    let meta = wprs_query::cache::get_meta_all(ctx, wprs_query::cache::MetaGroup::Post, id)?;
    Ok(PostData {
        meta,
        terms,
        latest_revision: None,
    })
}

pub(crate) fn get_post<C: RestContext>(ctx: &mut C, id: i64) -> Result<Option<Row>, RestError> {
    Ok(wprs_query::cache::get_post(ctx, id)?)
}

/// WP_REST_Posts_Controller::check_read_permission for a logged-out user.
pub(crate) fn check_read_permission<C: RestContext>(
    ctx: &mut C,
    post: &Row,
) -> Result<bool, RestError> {
    check_read_permission_depth(ctx, post, 0)
}

/// The recursion over inherited parents. A parent cycle recurses until PHP
/// exhausts its memory limit (a fatal error), which is not reproduced.
fn check_read_permission_depth<C: RestContext>(
    ctx: &mut C,
    post: &Row,
    depth: usize,
) -> Result<bool, RestError> {
    if depth > 64 {
        return unsupported("cyclic inherited post parents (a PHP fatal error)");
    }
    // check_is_post_type_allowed: the post's type must be in REST.
    let post_type = field(post, "post_type");
    if !crate::users::REST_POST_TYPES
        .iter()
        .any(|t| t.as_bytes() == post_type.as_slice())
    {
        return Ok(false);
    }
    // WP_REST_Blocks_Controller::check_read_permission: read_post first
    // (mapped to edit_posts for wp_block).
    if post_type == b"wp_block" && !crate::can(ctx, b"read_post", &[Value::Int(post_id(post))])? {
        return Ok(false);
    }
    let status = field(post, "post_status");
    if status == b"publish" || crate::can(ctx, b"read_post", &[Value::Int(post_id(post))])? {
        return Ok(true);
    }
    match wprs_model::registry::post_status(&status) {
        Some(object) if object.public => return Ok(true),
        Some(_) => {}
        None if status == b"inherit" => {}
        None => return unsupported("unregistered post statuses"),
    }
    if status == b"inherit" {
        let parent = int(&field(post, "post_parent"));
        if parent > 0
            && let Some(parent) = get_post(ctx, parent)?
        {
            return check_read_permission_depth(ctx, &parent, depth + 1);
        }
        return Ok(true);
    }
    Ok(false)
}

/// The post type's `create_posts` capability (edit_posts / edit_pages).
fn create_cap(ty: &PostType) -> &'static [u8] {
    match ty.name {
        "page" => b"edit_pages",
        // The attachment type's create_posts capability.
        "attachment" => b"upload_files",
        // register_post_type( 'wp_block' ): create_posts => publish_posts.
        "wp_block" => b"publish_posts",
        "wp_navigation" | "nav_menu_item" => b"edit_theme_options",
        _ => b"edit_posts",
    }
}

pub(crate) fn get_items_permission<C: RestContext>(
    ctx: &mut C,
    ty: &PostType,
    q: &crate::params::Query,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    // `$post_type->cap->edit_posts`.
    if q.edit && !crate::can(ctx, type_cap(ty, "edit_posts")?.as_bytes(), &[])? {
        return Ok(Err(RestErrorResponse {
            code: "rest_forbidden_context",
            message: "Sorry, you are not allowed to edit posts in this post type.",
            status: crate::auth_required_code(ctx),
        }));
    }
    Ok(Ok(()))
}

/// The `status` collection parameter's default ('inherit' for attachments).
fn default_status(ty: &PostType) -> &'static [u8] {
    if ty.media { b"inherit" } else { b"publish" }
}

pub(crate) fn sanitize_statuses<C: RestContext>(
    ctx: &mut C,
    ty: &PostType,
    q: &crate::params::Query,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    for status in q.statuses.iter().flatten() {
        if status == default_status(ty) || crate::can(ctx, create_cap(ty), &[])? {
            continue;
        }
        if status == b"private"
            && crate::can(ctx, type_cap(ty, "read_private_posts")?.as_bytes(), &[])?
        {
            continue;
        }
        return Ok(Err(RestErrorResponse {
            code: "rest_forbidden_status",
            message: "Status is forbidden.",
            status: crate::auth_required_code(ctx),
        }));
    }
    Ok(Ok(()))
}

/// create_item_permissions_check for a request without id/author/sticky/terms.
pub(crate) fn create_permission<C: RestContext>(
    ctx: &mut C,
    ty: &PostType,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    if crate::can(ctx, create_cap(ty), &[])? {
        return Ok(Ok(()));
    }
    Ok(Err(RestErrorResponse {
        code: "rest_cannot_create",
        message: "Sorry, you are not allowed to create posts as this user.",
        status: crate::auth_required_code(ctx),
    }))
}

/// update_/delete_item_permissions_check for a request without author,
/// sticky or term arguments.
pub(crate) fn write_permission<C: RestContext>(
    ctx: &mut C,
    ty: &PostType,
    matched: &Matched,
    delete: bool,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    let Some(post) = controller_post(ctx, ty, matched)? else {
        return Ok(Err(invalid_id()));
    };
    let id = post_id(&post);
    let (cap, code, message): (&[u8], _, _) = if delete {
        (
            b"delete_post",
            "rest_cannot_delete",
            "Sorry, you are not allowed to delete this post.",
        )
    } else {
        (
            b"edit_post",
            "rest_cannot_edit",
            "Sorry, you are not allowed to edit this post.",
        )
    };
    if crate::can(ctx, cap, &[Value::Int(id)])? {
        return Ok(Ok(()));
    }
    Ok(Err(RestErrorResponse {
        code,
        message,
        status: crate::auth_required_code(ctx),
    }))
}

fn invalid_id() -> RestErrorResponse {
    RestErrorResponse {
        code: "rest_post_invalid_id",
        message: "Invalid post ID.",
        status: 404,
    }
}

/// WP_REST_Posts_Controller::get_post.
fn controller_post<C: RestContext>(
    ctx: &mut C,
    ty: &PostType,
    matched: &Matched,
) -> Result<Option<Row>, RestError> {
    let id = int(matched.param("id").unwrap_or_default());
    if id <= 0 {
        return Ok(None);
    }
    Ok(get_post(ctx, id)?.filter(|p| field(p, "post_type") == ty.name.as_bytes()))
}

pub(crate) fn get_item_permission<C: RestContext>(
    ctx: &mut C,
    ty: &PostType,
    matched: &Matched,
    q: &crate::params::Query,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    let Some(post) = controller_post(ctx, ty, matched)? else {
        return Ok(Err(invalid_id()));
    };
    if q.edit && !crate::can(ctx, b"edit_post", &[Value::Int(post_id(&post))])? {
        return Ok(Err(RestErrorResponse {
            code: "rest_forbidden_context",
            message: "Sorry, you are not allowed to edit this post.",
            status: crate::auth_required_code(ctx),
        }));
    }
    // get_query_params()['password']: a non-empty password must match.
    if let Some(password) = request_password(q)?
        && !wprs_auth::cookie::constant_time_eq(&password, &field(&post, "post_password"))
    {
        return Ok(Err(RestErrorResponse {
            code: "rest_post_incorrect_password",
            message: "Incorrect post password.",
            status: 403,
        }));
    }
    if check_read_permission(ctx, &post)? {
        Ok(Ok(()))
    } else {
        let mut error = crate::forbidden();
        error.status = crate::auth_required_code(ctx);
        Ok(Err(error))
    }
}

/// `$request['password']` when `! empty()` (neither '' nor '0'). Collections
/// do not register the argument, so the raw query value is read there too.
pub(crate) fn request_password(q: &crate::params::Query) -> Result<Option<Vec<u8>>, RestError> {
    match q.raw.get(&Key::from_bytes(b"password".to_vec())) {
        None => Ok(None),
        Some(Value::String(p)) if p.is_empty() || p == b"0" => Ok(None),
        Some(Value::String(p)) => Ok(Some(p.clone())),
        Some(v) if !v.to_bool() => Ok(None),
        Some(_) => unsupported("non-string password arguments (hash_equals TypeError)"),
    }
}

/// is_sticky.
fn is_sticky<C: RestContext>(ctx: &mut C, id: i64) -> Result<bool, RestError> {
    let sticky = match wprs_options::get(ctx, "sticky_posts", None)? {
        Value::Array(ids) => ids.iter().any(|(_, v)| v.to_int() == id),
        _ => false,
    };
    Ok(apply_filters(ctx, "is_sticky", Value::Bool(sticky), &[Value::Int(id)]).to_bool())
}

/// get_post_thumbnail_id.
fn thumbnail_id<C: RestContext>(
    ctx: &mut C,
    post: &Row,
    data: &PostData,
) -> Result<i64, RestError> {
    let id = data.meta(b"_thumbnail_id").map_or(0, int);
    Ok(apply_filters(
        ctx,
        "post_thumbnail_id",
        Value::Int(id),
        &[content::post_value(post)],
    )
    .to_int())
}

/// get_post_format (false when the post has no post_format term).
fn post_format(data: &PostData) -> Option<Vec<u8>> {
    data.terms(b"post_format").next().map(|t| {
        let slug = &t.slug;
        crate::url::replace_all(slug, b"post-format-", b"")
    })
}

/// formatting.php::sanitize_html_class.
pub(crate) fn sanitize_html_class<C: RestContext>(
    ctx: &mut C,
    class: &[u8],
    fallback: &[u8],
) -> Result<Vec<u8>, RestError> {
    let stripped = wprs_php::pcre::preg_replace(b"|%[a-fA-F0-9][a-fA-F0-9]|", b"", class, None)?.0;
    let sanitized: Vec<u8> = stripped
        .into_iter()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        .collect();
    if sanitized.is_empty() && !fallback.is_empty() && fallback != b"0" {
        return sanitize_html_class(ctx, fallback, b"");
    }
    string_of(
        apply_filters(
            ctx,
            "sanitize_html_class",
            text(&sanitized),
            &[text(class), text(fallback)],
        ),
        "sanitize_html_class",
    )
}

/// post-template.php::get_post_class(array(), $post_id), with is_home() false (the main query has not run on REST requests).
fn post_class<C: RestContext>(
    ctx: &mut C,
    ty: &PostType,
    post: &Row,
    data: &PostData,
) -> Result<Value, RestError> {
    let id = post_id(post);
    let post_type = field(post, "post_type");
    let mut classes: Vec<Vec<u8>> = vec![format!("post-{id}").into_bytes()];
    // The post type class is added outside the admin only.
    if !ctx.is_admin() {
        classes.push(post_type.clone());
    }
    classes.push([b"type-".as_slice(), &post_type].concat());
    classes.push([b"status-".as_slice(), &field(post, "post_status")].concat());
    if ty.formats {
        match post_format(data) {
            Some(format) if !format.is_empty() && format != b"0" => {
                let class = sanitize_html_class(ctx, &format, b"")?;
                classes.push([b"format-".as_slice(), &class].concat());
            }
            _ => classes.push(b"format-standard".to_vec()),
        }
    }
    let password_required = content::post_password_required(ctx, post);
    if password_required {
        classes.push(b"post-password-required".to_vec());
    } else if !field(post, "post_password").is_empty() {
        classes.push(b"post-password-protected".to_vec());
    }
    // current_theme_supports( 'post-thumbnails' ) && has_post_thumbnail(
    // $post->ID ) && ! is_attachment() (never in REST) && !
    // $post_password_required.
    if wprs_theme::theme_info::current_theme_supports(ctx, "post-thumbnails")? {
        let thumbnail = thumbnail_id(ctx, post, data)?;
        let has_thumbnail = apply_filters(
            ctx,
            "has_post_thumbnail",
            Value::Bool(thumbnail != 0),
            &[Value::Int(id), Value::Int(thumbnail)],
        )
        .to_bool();
        if has_thumbnail && !password_required {
            classes.push(b"has-post-thumbnail".to_vec());
        }
    }
    // is_sticky adds a class on the home page (never a REST request) or,
    // as status-sticky, in the admin.
    if is_sticky(ctx, id)? && ctx.is_admin() {
        classes.push(b"status-sticky".to_vec());
    }
    classes.push(b"hentry".to_vec());
    // get_taxonomies(['public' => true]), the post_class_taxonomies filter,
    // then is_object_in_taxonomy over the type's registrations.
    let mut public = PhpArray::new();
    for name in ["category", "post_tag", "post_format"] {
        public.insert(
            wprs_php::Key::String(name.as_bytes().to_vec()),
            text(name.as_bytes()),
        );
    }
    let current = list(classes.iter().map(|c| text(c)).collect());
    let names = match apply_filters(
        ctx,
        "post_class_taxonomies",
        Value::Array(public),
        &[Value::Int(id), current, list(Vec::new())],
    ) {
        Value::Array(names) => names.iter().map(|(_, v)| v.clone()).collect(),
        Value::Null => Vec::new(),
        other => vec![other],
    };
    let mut taxonomies: Vec<&'static [u8]> = Vec::new();
    for name in names {
        let Value::String(name) = name else {
            return unsupported("non-string post_class_taxonomies entries");
        };
        let known = [
            "category",
            "post_tag",
            "post_format",
            "nav_menu",
            "link_category",
            "wp_theme",
            "wp_template_part_area",
            "wp_pattern_category",
        ];
        if !known.iter().any(|k| k.as_bytes() == name.as_slice()) {
            return unsupported("post_class_taxonomies with a custom taxonomy");
        }
        if let Some((t, _)) = ty
            .taxonomies
            .iter()
            .find(|(t, _)| t.as_bytes() == name.as_slice())
        {
            taxonomies.push(t.as_bytes());
        }
    }
    for taxonomy in taxonomies {
        let terms: Vec<(i64, Vec<u8>)> = data
            .terms(taxonomy)
            .map(|t| (t.id, t.slug.clone()))
            .collect();
        for (term_id, slug) in terms {
            if slug.is_empty() || slug == b"0" {
                continue;
            }
            let mut term_class = sanitize_html_class(ctx, &slug, term_id.to_string().as_bytes())?;
            let dashless = term_class.iter().any(|c| *c != b'-');
            if Value::String(term_class.clone()).numeric_value().is_some() || !dashless {
                term_class = term_id.to_string().into_bytes();
            }
            if taxonomy == b"post_tag" {
                classes.push([b"tag-".as_slice(), &term_class].concat());
            } else {
                let class = [taxonomy, b"-", &term_class].concat();
                let fallback = [taxonomy, b"-", term_id.to_string().as_bytes()].concat();
                classes.push(sanitize_html_class(ctx, &class, &fallback)?);
            }
        }
    }
    let mut escaped = Vec::new();
    for class in classes {
        escaped.push(text(&content::esc_attr(ctx, &class)?));
    }
    let filtered = apply_filters(
        ctx,
        "post_class",
        list(escaped),
        &[list(Vec::new()), Value::Int(id)],
    );
    let Value::Array(filtered) = filtered else {
        return unsupported("non-array post_class filter result");
    };
    // array_unique keeps first occurrences and their keys.
    let mut seen: Vec<Vec<u8>> = Vec::new();
    let mut out = PhpArray::new();
    for (key, value) in filtered.iter() {
        let Value::String(s) = value else {
            return unsupported("non-string post classes");
        };
        if !seen.contains(s) {
            seen.push(s.clone());
            out.insert(key.clone(), value.clone());
        }
    }
    Ok(Value::Array(out))
}

/// mysql_to_rfc3339 for a well-formed MySQL datetime.
pub(crate) fn rfc3339(date: &[u8]) -> Result<Value, RestError> {
    let valid = date.len() == 19
        && date.iter().enumerate().all(|(i, c)| match i {
            4 | 7 => *c == b'-',
            10 => *c == b' ',
            13 | 16 => *c == b':',
            _ => c.is_ascii_digit(),
        });
    if !valid || date.starts_with(b"0000") {
        return unsupported("mysql_to_rfc3339 of zero or malformed dates");
    }
    let mut out = date.to_vec();
    out[10] = b'T';
    Ok(text(&out))
}

/// WP_REST_Posts_Controller::prepare_date_response for a GMT column.
fn gmt_date<C: RestContext>(ctx: &mut C, gmt: &[u8], local: &[u8]) -> Result<Value, RestError> {
    if gmt == b"0000-00-00 00:00:00" {
        let date = crate::post_writes::local_datetime(ctx, local)?;
        return rfc3339(
            date.with_timezone(&chrono::Utc)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
                .as_bytes(),
        );
    }
    rfc3339(gmt)
}

fn the_title_format_override<C: RestContext + 'static>(ctx: &mut C, add: bool) {
    for hook in ["protected_title_format", "private_title_format"] {
        if add {
            ctx.hooks().add(
                hook,
                "WP_REST_Posts_Controller::protected_title_format",
                10,
                Callback {
                    accepted_args: 1,
                    function: Arc::new(|_, _| text(b"%s")),
                },
            );
        } else {
            ctx.hooks()
                .remove(hook, "WP_REST_Posts_Controller::protected_title_format", 10);
        }
    }
}

/// WP_REST_Posts_Controller::prepare_item_for_response in view context.
fn prepare_item<C: RestContext + 'static>(
    ctx: &mut C,
    ty: &PostType,
    post: &Row,
    data: &PostData,
    edit: bool,
    q_password: Option<&[u8]>,
    excerpt_length: Option<Value>,
) -> Result<RestResponse, RestError> {
    require_unhooked(ctx, &format!("rest_prepare_{}", ty.name))?;
    require_unhooked(ctx, "rest_block_hooks_post_types")?;
    // setup_postdata: the loop's global $post.
    ctx.feed_state().post = Some(post.clone());
    let id = post_id(post);
    let guid = apply_filters(
        ctx,
        "get_the_guid",
        text(&field(post, "guid")),
        &[Value::Int(id)],
    );
    let link = content::get_permalink(ctx, post)?;
    the_title_format_override(ctx, true);
    let title = content::get_the_title(ctx, post);
    the_title_format_override(ctx, false);
    let title = title?;
    let protected = !field(post, "post_password").is_empty();
    // can_access_password_content: edit context with edit_post, or a
    // matching `password` argument (hash_equals), which adds
    // check_password_required with the post marked as checked.
    let password_filter = protected
        && ((edit && crate::can(ctx, b"edit_post", &[Value::Int(id)])?)
            || q_password.is_some_and(|p| {
                wprs_auth::cookie::constant_time_eq(p, field(post, "post_password").as_slice())
            }));
    if password_filter {
        ctx.hooks().add(
            "post_password_required",
            "WP_REST_Posts_Controller::check_password_required",
            10,
            Callback {
                accepted_args: 2,
                function: Arc::new(|_, _| Value::Bool(false)),
            },
        );
    }
    if ty.media {
        crate::media::install_prepend_attachment(ctx);
    }
    let pw_required = content::post_password_required(ctx, post);
    let rendered_content = if pw_required {
        Vec::new()
    } else {
        content::the_content(ctx, &field(post, "post_content"))?
    };
    // isset( $request['excerpt_length'] ): a closure on excerpt_length at
    // PHP_INT_MAX around the excerpt filters.
    const OVERRIDE: &str = "WP_REST_Posts_Controller::override_excerpt_length";
    let overridden = excerpt_length.is_some();
    if let Some(length) = excerpt_length {
        ctx.hooks().add(
            "excerpt_length",
            OVERRIDE,
            i64::MAX,
            Callback {
                accepted_args: 1,
                function: Arc::new(move |_, _| length.clone()),
            },
        );
    }
    let excerpt = content::filter_raw_excerpt(ctx, post);
    let excerpt = match excerpt {
        Ok(excerpt) => content::the_excerpt(ctx, &excerpt),
        Err(error) => Err(error),
    };
    if overridden {
        ctx.hooks().remove("excerpt_length", OVERRIDE, i64::MAX);
    }
    let excerpt = excerpt?;
    let excerpt = if content::post_password_required(ctx, post) {
        Vec::new()
    } else {
        excerpt
    };
    // insert_hooked_blocks_into_rest_response() for the content-like post
    // types: with content.raw in the response (the edit context) and a
    // non-empty rendered content, the_content runs again on the raw content
    // after the rest of the response, and its output replaces the first
    // render (counters such as gallery instances advance twice).
    let rendered_content = if edit
        && matches!(ty.name, "post" | "page" | "wp_block" | "wp_navigation")
        && !ty.synced_pattern
        && !field(post, "post_content").is_empty()
        && !rendered_content.is_empty()
    {
        content::the_content(ctx, &field(post, "post_content"))?
    } else {
        rendered_content
    };
    if password_filter {
        ctx.hooks().remove(
            "post_password_required",
            "WP_REST_Posts_Controller::check_password_required",
            10,
        );
    }
    let featured = thumbnail_id(ctx, post, data)?;
    let sticky = ty.formats && is_sticky(ctx, id)?;
    let template = match data.meta(b"_wp_page_template") {
        Some(t) if !t.is_empty() && t != b"0" && t != b"default" => t.to_vec(),
        _ => Vec::new(),
    };
    let format = post_format(data)
        .filter(|f| !f.is_empty() && f != b"0")
        .unwrap_or_else(|| b"standard".to_vec());
    require_unhooked(ctx, "default_post_metadata")?;
    // get_post_meta( $id, 'footnotes', true ): the decoded stored value.
    let footnotes = match data.meta(b"footnotes") {
        None => Vec::new(),
        Some(raw) => match wprs_php::decode_stored(raw) {
            Value::String(text) => text,
            _ => return unsupported("non-string footnotes meta"),
        },
    };
    let term_ids = |taxonomy: &[u8]| list(data.terms(taxonomy).map(|t| Value::Int(t.id)).collect());
    let class_list = if ty.viewable {
        post_class(ctx, ty, post, data)?
    } else {
        Value::Null
    };
    let raw_guid = text(&field(post, "guid"));
    let raw_content = field(post, "post_content");
    let mut fields = vec![
        ("id", Value::Int(id)),
        ("date", rfc3339(&field(post, "post_date"))?),
        (
            "date_gmt",
            gmt_date(
                ctx,
                &field(post, "post_date_gmt"),
                &field(post, "post_date"),
            )?,
        ),
        (
            "guid",
            if edit {
                assoc(vec![("rendered", guid), ("raw", raw_guid)])
            } else {
                assoc(vec![("rendered", guid)])
            },
        ),
        ("modified", rfc3339(&field(post, "post_modified"))?),
        (
            "modified_gmt",
            gmt_date(
                ctx,
                &field(post, "post_modified_gmt"),
                &field(post, "post_modified"),
            )?,
        ),
    ];
    if edit && !ty.media {
        fields.push(("password", text(&field(post, "post_password"))));
    }
    fields.extend([
        ("slug", text(&field(post, "post_name"))),
        ("status", text(&field(post, "post_status"))),
        ("type", text(&field(post, "post_type"))),
        ("link", text(&link)),
        (
            "title",
            if edit && ty.synced_pattern {
                // WP_REST_Blocks_Controller::filter_response_by_context.
                assoc(vec![("raw", text(&field(post, "post_title")))])
            } else if edit {
                assoc(vec![
                    ("raw", text(&field(post, "post_title"))),
                    ("rendered", text(&title)),
                ])
            } else if ty.synced_pattern {
                // The schema gives title.raw the view context too.
                assoc(vec![("raw", text(&field(post, "post_title")))])
            } else {
                assoc(vec![("rendered", text(&title))])
            },
        ),
        ("content", {
            let exposed_raw: &[u8] = if pw_required { &[] } else { &raw_content };
            if edit && ty.synced_pattern {
                assoc(vec![
                    ("raw", text(exposed_raw)),
                    ("protected", Value::Bool(protected)),
                    (
                        "block_version",
                        Value::Int(i64::from(wprs_blocks::render::has_blocks(exposed_raw))),
                    ),
                ])
            } else if ty.synced_pattern {
                assoc(vec![
                    ("raw", text(exposed_raw)),
                    ("protected", Value::Bool(protected)),
                ])
            } else if edit {
                assoc(vec![
                    ("raw", text(exposed_raw)),
                    ("rendered", text(&rendered_content)),
                    ("protected", Value::Bool(protected)),
                    (
                        "block_version",
                        Value::Int(i64::from(wprs_blocks::render::has_blocks(exposed_raw))),
                    ),
                ])
            } else {
                assoc(vec![
                    ("rendered", text(&rendered_content)),
                    ("protected", Value::Bool(protected)),
                ])
            }
        }),
        (
            "excerpt",
            if edit {
                assoc(vec![
                    ("raw", text(&field(post, "post_excerpt"))),
                    ("rendered", text(&excerpt)),
                    ("protected", Value::Bool(protected)),
                ])
            } else {
                assoc(vec![
                    ("rendered", text(&excerpt)),
                    ("protected", Value::Bool(protected)),
                ])
            },
        ),
        ("author", Value::Int(int(&field(post, "post_author")))),
        ("featured_media", Value::Int(featured)),
    ]);
    if !ty.author {
        fields.retain(|(name, _)| *name != "author");
    }
    if !ty.thumbnail {
        fields.retain(|(name, _)| *name != "featured_media");
    }
    if ty.media {
        fields.retain(|(name, _)| !matches!(*name, "content" | "excerpt"));
    }
    if !ty.excerpt() {
        fields.retain(|(name, _)| *name != "excerpt");
    }
    if ty.hierarchical {
        fields.push(("parent", Value::Int(int(&field(post, "post_parent")))));
        fields.push(("menu_order", Value::Int(int(&field(post, "menu_order")))));
    }
    if ty.comments {
        fields.push(("comment_status", text(&field(post, "comment_status"))));
        fields.push(("ping_status", text(&field(post, "ping_status"))));
    }
    if ty.formats {
        fields.push(("sticky", Value::Bool(sticky)));
    }
    fields.push(("template", text(&template)));
    if ty.formats {
        fields.push(("format", text(&format)));
    }
    if ty.media {
        // No meta is registered for attachments.
        fields.push(("meta", list(Vec::new())));
    } else if ty.custom_fields() {
        fields.push(("meta", assoc(vec![("footnotes", text(&footnotes))])));
    }
    for (taxonomy, route) in ty.taxonomies {
        if let Some(base) = route.strip_prefix("/wp/v2/") {
            fields.push((base, term_ids(taxonomy.as_bytes())));
        }
    }
    if ty.synced_pattern {
        // $data['meta']['wp_pattern_sync_status'] ?? '' as a top-level field.
        let status = data
            .meta(b"wp_pattern_sync_status")
            .unwrap_or_default()
            .to_vec();
        fields.push(("wp_pattern_sync_status", text(&status)));
    }
    if edit && ty.viewable {
        let (template, slug) = sample_permalink(ctx, ty, post)?;
        fields.push(("permalink_template", text(&template)));
        fields.push(("generated_slug", text(&slug)));
    }
    if ty.viewable {
        fields.push(("class_list", class_list));
    }
    if ty.media {
        let alt = data
            .meta(b"_wp_attachment_image_alt")
            .unwrap_or_default()
            .to_vec();
        fields.extend(crate::media::media_fields(
            ctx,
            post,
            rendered_content.clone(),
            excerpt.clone(),
            alt,
            edit,
        )?);
    }
    let mut body = assoc(fields);
    let extra_fields = ctx.plugin_rest_post_fields(id, ty.name)?;
    if !extra_fields.is_empty()
        && let Value::Array(ref mut map) = body
    {
        for (name, value) in extra_fields {
            if name == "meta"
                && let Value::Array(extra_meta) = value
            {
                let meta_key = Key::from_bytes(b"meta".to_vec());
                if let Some(Value::Array(existing_meta)) = map.get_mut(&meta_key) {
                    for (mk, mv) in extra_meta.iter() {
                        existing_meta.insert(mk.clone(), mv.clone());
                    }
                } else {
                    map.insert(meta_key, Value::Array(extra_meta));
                }
            } else {
                map.insert(Key::from_bytes(name.into_bytes()), value);
            }
        }
    }
    let mut response = RestResponse::new(body);
    response.links = prepare_links_with_revision(ctx, ty, post, featured, data.latest_revision)?;
    if edit {
        let self_href = response.links["self"][0].0.clone();
        for rel in available_actions(ctx, ty)? {
            add_link(&mut response.links, &rel, self_href.clone(), Vec::new());
        }
    }
    Ok(response)
}

pub(crate) fn type_cap(ty: &PostType, name: &str) -> Result<&'static str, RestError> {
    wprs_auth::capabilities::post_type(ty.name.as_bytes())
        .and_then(|caps| caps.get(name))
        .ok_or_else(|| RestError::Unsupported(format!("post type cap {name}")))
}

/// WP_REST_Posts_Controller::get_available_actions in the edit context.
pub(crate) fn available_actions<C: RestContext>(
    ctx: &mut C,
    ty: &PostType,
) -> Result<Vec<String>, RestError> {
    let mut rels = Vec::new();
    if !ty.media && crate::can(ctx, type_cap(ty, "publish_posts")?.as_bytes(), &[])? {
        rels.push("https://api.w.org/action-publish".to_string());
    }
    if crate::can(ctx, b"unfiltered_html", &[])? {
        rels.push("https://api.w.org/action-unfiltered-html".to_string());
    }
    let edit_others = type_cap(ty, "edit_others_posts")?;
    if ty.name == "post"
        && crate::can(ctx, edit_others.as_bytes(), &[])?
        && crate::can(ctx, type_cap(ty, "publish_posts")?.as_bytes(), &[])?
    {
        rels.push("https://api.w.org/action-sticky".to_string());
    }
    if ty.author && crate::can(ctx, edit_others.as_bytes(), &[])? {
        rels.push("https://api.w.org/action-assign-author".to_string());
    }
    for (taxonomy, route) in ty.taxonomies {
        let Some(base) = route.strip_prefix("/wp/v2/") else {
            continue;
        };
        // The core term caps: edit_terms for hierarchical taxonomies, else assign_terms.
        let (edit_terms, assign_terms): (&[u8], &[u8]) = match *taxonomy {
            "category" => (b"edit_categories", b"assign_categories"),
            "post_tag" => (b"edit_post_tags", b"assign_post_tags"),
            // The default taxonomy capabilities.
            "wp_pattern_category" => (b"manage_categories", b"edit_posts"),
            // Every nav_menu term capability is edit_theme_options.
            "nav_menu" => (b"edit_theme_options", b"edit_theme_options"),
            _ => return unsupported("action links for other taxonomies"),
        };
        let create = if *taxonomy == "category" {
            edit_terms
        } else {
            assign_terms
        };
        if crate::can(ctx, create, &[])? {
            rels.push(format!("https://api.w.org/action-create-{base}"));
        }
        if crate::can(ctx, assign_terms, &[])? {
            rels.push(format!("https://api.w.org/action-assign-{base}"));
        }
    }
    Ok(rels)
}

/// wp-admin/includes/post.php::get_sample_permalink($id, $title, '') on plain
/// permalinks, with wp_unique_post_slug for a conflict-free slug.
fn sample_permalink<C: RestContext>(
    ctx: &mut C,
    ty: &PostType,
    post: &Row,
) -> Result<(Vec<u8>, Vec<u8>), RestError> {
    for name in ["editable_slug", "get_sample_permalink"] {
        require_unhooked(ctx, name)?;
    }
    let id = post_id(post);
    let mut status = field(post, "post_status");
    if matches!(
        status.as_slice(),
        b"auto-draft" | b"draft" | b"pending" | b"future"
    ) {
        status = b"publish".to_vec();
    }
    // An empty $name means the title is sanitized, with the ID as fallback.
    let slug =
        crate::post_writes::title_slug(ctx, &field(post, "post_title"), id.to_string().as_bytes())?;
    let parent = int(&field(post, "post_parent"));
    let slug = crate::post_save::unique_post_slug(ctx, slug, id, &status, ty, parent)?;
    // get_permalink($post, true) with the sample status ($leavename = true).
    let mut sample = post.clone();
    for (name, value) in sample.iter_mut() {
        if name == "post_status" {
            *value = Some(status.clone());
        }
    }
    let link = wprs_feeds::permalinks::get_permalink_leavename(ctx, &sample, true)?;
    Ok((link, slug))
}

/// wp_get_latest_revision_id_and_total_count.
pub(crate) fn latest_revision<C: RestContext>(
    ctx: &mut C,
    id: i64,
) -> Result<(i64, i64), RestError> {
    let mask = wprs_cache::SqlDepMask::single(wprs_cache::SharedGroup::Posts);
    let cache_key = ctx
        .cache()
        .shared_active()
        .then(|| format!("rest:latest_revision:{id}"));
    if let Some(key) = cache_key.as_deref()
        && let Some(wprs_cache::WpQueryCacheEntry::Ids { ids, found_posts }) =
            ctx.cache().get_wp_query(key, mask)
    {
        return Ok((ids.first().copied().unwrap_or(0), found_posts));
    }
    let stamp = cache_key.as_ref().and_then(|_| ctx.cache().dep_stamp(mask));
    let prefix = ctx.table_prefix();
    let latest = ctx.query_column(&format!(
        "SELECT SQL_CALC_FOUND_ROWS {prefix}posts.ID FROM {prefix}posts WHERE 1=1 AND {prefix}posts.post_parent = {id} AND {prefix}posts.post_type = 'revision' AND (({prefix}posts.post_status = 'inherit')) ORDER BY {prefix}posts.post_date DESC, {prefix}posts.ID DESC LIMIT 0, 1"
    ))?;
    // WP_Query::set_found_posts skips FOUND_ROWS() when no rows matched.
    let count = if latest.is_empty() {
        0
    } else {
        ctx.query_column("SELECT FOUND_ROWS()")?
            .first()
            .map_or(0, |n| int(n))
    };
    let latest_id = latest.first().map_or(0, |n| int(n));
    if let (Some(key), Some(expected)) = (cache_key, stamp) {
        let ids = if latest_id > 0 {
            vec![latest_id]
        } else {
            Vec::new()
        };
        ctx.cache().set_wp_query(
            key,
            wprs_cache::WpQueryCacheEntry::Ids {
                ids,
                found_posts: count,
            },
            expected,
        );
    }
    Ok((latest_id, count))
}

/// Batch-fetch `(latest_revision_id, revision_count)` for a slice of post IDs
/// in a single SQL query (and populate L2 shared cache when enabled).
fn batch_latest_revisions<C: RestContext>(
    ctx: &mut C,
    ids: &[i64],
) -> Result<std::collections::HashMap<i64, (i64, i64)>, RestError> {
    let mut out = std::collections::HashMap::with_capacity(ids.len());
    if ids.is_empty() {
        return Ok(out);
    }
    let mask = wprs_cache::SqlDepMask::single(wprs_cache::SharedGroup::Posts);
    let shared = ctx.cache().shared_active();
    let mut missing = Vec::new();
    for &id in ids {
        if id <= 0 || out.contains_key(&id) {
            continue;
        }
        if shared {
            let key = format!("rest:latest_revision:{id}");
            if let Some(wprs_cache::WpQueryCacheEntry::Ids {
                ids: rev_ids,
                found_posts,
            }) = ctx.cache().get_wp_query(&key, mask)
            {
                out.insert(id, (rev_ids.first().copied().unwrap_or(0), found_posts));
                continue;
            }
        }
        missing.push(id);
    }
    if missing.is_empty() {
        return Ok(out);
    }
    let stamp = shared.then(|| ctx.cache().dep_stamp(mask)).flatten();
    let prefix = ctx.table_prefix();
    let in_list = missing
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let rows = ctx.query_rows(&format!(
        "SELECT post_parent, ID FROM {prefix}posts WHERE post_parent IN ({in_list}) AND post_type = 'revision' AND post_status = 'inherit' ORDER BY post_date DESC, ID DESC"
    ))?;
    for &id in &missing {
        out.insert(id, (0, 0));
    }
    for row in rows {
        let parent = int(&field(&row, "post_parent"));
        let rev_id = int(&field(&row, "ID"));
        if let Some(entry) = out.get_mut(&parent) {
            if entry.0 == 0 {
                entry.0 = rev_id;
            }
            entry.1 += 1;
        }
    }
    if let Some(expected) = stamp {
        for &id in &missing {
            let (latest_id, count) = out.get(&id).copied().unwrap_or((0, 0));
            let rev_ids = if latest_id > 0 {
                vec![latest_id]
            } else {
                Vec::new()
            };
            ctx.cache().set_wp_query(
                format!("rest:latest_revision:{id}"),
                wprs_cache::WpQueryCacheEntry::Ids {
                    ids: rev_ids,
                    found_posts: count,
                },
                expected,
            );
        }
    }
    Ok(out)
}

/// WP_REST_Posts_Controller::prepare_links for the post type.
fn prepare_links_with_revision<C: RestContext>(
    ctx: &mut C,
    ty: &PostType,
    post: &Row,
    featured: i64,
    preloaded_revision: Option<(i64, i64)>,
) -> Result<Links, RestError> {
    let id = post_id(post);
    let mut links = Links::new();
    let base = format!("/wp/v2/{}", ty.rest_base);
    let self_url = rest_url(ctx, format!("{base}/{id}").as_bytes())?;
    add_link(&mut links, "self", self_url, Vec::new());
    let collection = rest_url(ctx, base.as_bytes())?;
    add_link(&mut links, "collection", collection, Vec::new());
    let about = rest_url(ctx, format!("wp/v2/types/{}", ty.name).as_bytes())?;
    add_link(&mut links, "about", about, Vec::new());
    let author = int(&field(post, "post_author"));
    if ty.author && author != 0 {
        let href = rest_url(ctx, format!("wp/v2/users/{author}").as_bytes())?;
        add_link(
            &mut links,
            "author",
            href,
            vec![("embeddable".into(), Value::Bool(true))],
        );
    }
    if ty.comments {
        let comments = rest_url(ctx, b"wp/v2/comments")?;
        let replies = add_query_arg(ctx, &[(b"post".to_vec(), Value::Int(id))], &comments)?;
        add_link(
            &mut links,
            "replies",
            replies,
            vec![("embeddable".into(), Value::Bool(true))],
        );
    }
    // post_type_supports( 'revisions' ): nav_menu_item posts have none.
    let revisions = !ty.media && ty.name != "nav_menu_item";
    let (latest, count) = if !revisions {
        (0, 0)
    } else if let Some(pair) = preloaded_revision {
        pair
    } else {
        latest_revision(ctx, id)?
    };
    if revisions {
        let history = rest_url(ctx, format!("{base}/{id}/revisions").as_bytes())?;
        add_link(
            &mut links,
            "version-history",
            history,
            vec![("count".into(), Value::Int(count))],
        );
    }
    if count > 0 {
        let href = rest_url(ctx, format!("{base}/{id}/revisions/{latest}").as_bytes())?;
        add_link(
            &mut links,
            "predecessor-version",
            href,
            vec![("id".into(), Value::Int(latest))],
        );
    }
    let parent = int(&field(post, "post_parent"));
    if ty.hierarchical && parent != 0 {
        // rest_get_route_for_post of the parent, which must be the same type.
        let Some(parent_post) = get_post(ctx, parent)? else {
            return unsupported("links to missing parents");
        };
        if field(&parent_post, "post_type") != ty.name.as_bytes() {
            return unsupported("links to parents of another post type");
        }
        let href = rest_url(ctx, format!("{base}/{parent}").as_bytes())?;
        add_link(
            &mut links,
            "up",
            href,
            vec![("embeddable".into(), Value::Bool(true))],
        );
    }
    if featured != 0 {
        // 'publish' === get_post_status( $featured_media ) or read_post.
        let attachment = get_post(ctx, featured)?;
        let public = match &attachment {
            Some(row) => wprs_feeds::permalinks::get_post_status(ctx, row)? == b"publish",
            None => false,
        };
        if public || crate::can(ctx, b"read_post", &[Value::Int(featured)])? {
            // rest_url( rest_get_route_for_post( $featured_media ) ).
            let route = crate::discovery::route_for_post(ctx, featured)?;
            let href = rest_url(ctx, &route)?;
            add_link(
                &mut links,
                "https://api.w.org/featuredmedia",
                href,
                vec![("embeddable".into(), Value::Bool(true))],
            );
        }
    }
    if ty.media {
        crate::media::attached_to_link(ctx, post, &mut links)?;
    } else if ty.name != "nav_menu_item" {
        let media = rest_url(ctx, b"/wp/v2/media")?;
        let attachments = add_query_arg(ctx, &[(b"parent".to_vec(), Value::Int(id))], &media)?;
        add_link(
            &mut links,
            "https://api.w.org/attachment",
            attachments,
            Vec::new(),
        );
    }
    for (taxonomy, route) in ty.taxonomies.iter().filter(|(_, r)| !r.is_empty()) {
        let base = rest_url(ctx, route.as_bytes())?;
        let href = add_query_arg(ctx, &[(b"post".to_vec(), Value::Int(id))], &base)?;
        add_link(
            &mut links,
            "https://api.w.org/term",
            href,
            vec![
                ("taxonomy".into(), text(taxonomy.as_bytes())),
                ("embeddable".into(), Value::Bool(true)),
            ],
        );
    }
    // get_available_actions only reports actions in the edit context.
    Ok(links)
}

/// WP_REST_Posts_Controller::get_item.
/// Fields the post controllers keep in the embed context.
const EMBED: &[(&str, &[&str])] = &[
    ("id", &[]),
    ("date", &[]),
    ("slug", &[]),
    ("type", &[]),
    ("link", &[]),
    ("title", &["rendered"]),
    ("author", &[]),
    ("excerpt", &["rendered", "protected"]),
    ("featured_media", &[]),
];

const NAVIGATION_EMBED: &[(&str, &[&str])] = &[
    ("id", &[]),
    ("date", &[]),
    ("slug", &[]),
    ("status", &[]),
    ("type", &[]),
    ("link", &[]),
    ("title", &["raw", "rendered"]),
    (
        "content",
        &["raw", "rendered", "protected", "block_version"],
    ),
];

fn prepare_for<C: RestContext + 'static>(
    ctx: &mut C,
    ty: &PostType,
    post: &Row,
    data: &PostData,
    q: &crate::params::Query,
) -> Result<RestResponse, RestError> {
    // WP_REST_Menu_Items_Controller::prepare_item_for_response: every
    // field but title.raw is in the view, edit and embed contexts.
    if ty.name == NAV_MENU_ITEM.name {
        return crate::menu_items::item_response(ctx, post_id(post), q.edit);
    }
    // WP_Navigation_Fallback::update_wp_navigation_post_schema (on
    // rest_wp_navigation_item_schema) adds the embed context to status,
    // content and its raw, rendered and block_version, and title.raw.
    let navigation_embed = q.embed && ty.name == "wp_navigation";
    let password = request_password(q)?;
    let mut response = prepare_item(
        ctx,
        ty,
        post,
        data,
        q.edit || navigation_embed,
        password.as_deref(),
        q.raw
            .get(&Key::from_bytes(b"excerpt_length".to_vec()))
            .filter(|v| !matches!(v, Value::Null))
            .cloned(),
    )?;
    if navigation_embed {
        response.data = crate::embed_view(response.data, NAVIGATION_EMBED);
        // The action links are added only in the edit context.
        response
            .links
            .retain(|rel, _| !rel.starts_with("https://api.w.org/action-"));
    } else if q.embed {
        let keep = if ty.media { crate::media::EMBED } else { EMBED };
        response.data = crate::embed_view(response.data, keep);
        if ty.synced_pattern
            && let Value::Array(data) = &mut response.data
        {
            // filter_response_by_context runs after the context filter; the
            // embed context has no meta, so the status is ''.
            data.insert(
                Key::from_bytes(b"wp_pattern_sync_status".to_vec()),
                text(b""),
            );
        }
    }
    Ok(response)
}

pub(crate) fn written_response<C: RestContext + 'static>(
    ctx: &mut C,
    ty: &PostType,
    id: i64,
) -> Result<RestResponse, RestError> {
    let post = get_post(ctx, id)?.ok_or(RestError::Database)?;
    let terms = object_terms(ctx, ty, &[id])?;
    let data = post_data(ctx, id, terms)?;
    let mut query = crate::params::Query::defaults(&PhpArray::new());
    query.edit = true;
    prepare_for(ctx, ty, &post, &data, &query)
}

/// prepare_item_for_response() in the default view context, as handlers
/// that do not set a context (edit_media_item) respond.
pub(crate) fn view_response<C: RestContext + 'static>(
    ctx: &mut C,
    ty: &PostType,
    id: i64,
) -> Result<RestResponse, RestError> {
    let post = get_post(ctx, id)?.ok_or(RestError::Database)?;
    let terms = object_terms(ctx, ty, &[id])?;
    let data = post_data(ctx, id, terms)?;
    let query = crate::params::Query::defaults(&PhpArray::new());
    prepare_for(ctx, ty, &post, &data, &query)
}

pub(crate) fn get_item<C: RestContext + 'static>(
    ctx: &mut C,
    ty: &PostType,
    matched: &Matched,
    q: &crate::params::Query,
) -> Outcome {
    let Some(post) = controller_post(ctx, ty, matched)? else {
        return Ok(Err(invalid_id()));
    };
    let id = post_id(&post);
    let terms = object_terms(ctx, ty, &[id])?;
    let data = post_data(ctx, id, terms)?;
    let mut response = prepare_for(ctx, ty, &post, &data, q)?;
    // is_post_type_viewable(): the alternate link.
    if ty.viewable {
        let link = content::get_permalink(ctx, &post)?;
        response.link_header("alternate", &link, &[("type", "text/html")]);
    }
    Ok(Ok(response))
}

/// WP_REST_Posts_Controller::get_items with default parameters.
pub(crate) fn get_items<C: RestContext + 'static>(
    ctx: &mut C,
    ty: &PostType,
    q: &crate::params::Query,
) -> Outcome {
    require_unhooked(ctx, &format!("rest_{}_query", ty.name))?;
    let empty = || Value::Array(PhpArray::new());
    let ints = |name: &str| {
        q.ints(name).map_or_else(empty, |ids| {
            crate::list(ids.iter().map(|id| Value::Int(*id)).collect())
        })
    };
    // WP_REST_Menu_Items_Controller::get_collection_params: order asc,
    // orderby menu_order.
    let menu_items = ty.name == NAV_MENU_ITEM.name;
    let orderby = q
        .string("orderby")
        .unwrap_or(if menu_items { b"menu_order" } else { b"date" })
        .to_vec();
    if orderby == b"relevance" && q.string("search").is_none_or(|s| s.is_empty() || s == b"0") {
        return Ok(Err(RestErrorResponse {
            code: "rest_no_search_term_defined",
            message: "You need to define a search term to order by relevance.",
            status: 400,
        }));
    }
    if orderby == b"include" && q.ints("include").is_none_or(<[i64]>::is_empty) {
        return Ok(Err(RestErrorResponse {
            code: "rest_orderby_include_missing_include",
            message: "You need to define an include parameter to order by include.",
            status: 400,
        }));
    }
    // prepare_items_query's orderby mapping.
    let orderby = match orderby.as_slice() {
        b"id" => b"ID".to_vec(),
        b"include" => b"post__in".to_vec(),
        b"slug" => b"post_name".to_vec(),
        b"include_slugs" => b"post_name__in".to_vec(),
        _ => orderby,
    };
    // get_items' $parameter_mappings, in order: registered parameters that
    // the request (with its defaults) sets.
    let mut args: Vec<(&str, Value)> = vec![
        ("author__in", ints("author")),
        ("author__not_in", ints("author_exclude")),
        ("post__not_in", ints("exclude")),
        ("post__in", ints("include")),
    ];
    if ty.name == "post" {
        args.push((
            "ignore_sticky_posts",
            Value::Bool(q.bool("ignore_sticky").unwrap_or(true)),
        ));
    }
    if let Some(order) = q.ints("menu_order") {
        args.push(("menu_order", Value::Int(order[0])));
    }
    if let Some(offset) = q.ints("offset") {
        args.push(("offset", Value::Int(offset[0])));
    }
    args.extend([
        (
            "order",
            text(
                q.string("order")
                    .unwrap_or(if menu_items { b"asc" } else { b"desc" }),
            ),
        ),
        ("orderby", text(&orderby)),
        ("paged", Value::Int(q.page)),
    ]);
    if ty.hierarchical || ty.media {
        args.push(("post_parent__in", ints("parent")));
        args.push(("post_parent__not_in", ints("parent_exclude")));
    }
    if let Some(search) = q.string("search") {
        let search = wprs_formatting::text::sanitize_text_field(ctx, text(search))
            .map_err(|e| RestError::Unsupported(e.to_string()))?;
        args.push(("s", search));
    }
    if q.string("search_semantics") == Some(b"exact".as_slice()) {
        args.push(("exact", Value::Bool(true)));
    }
    args.push((
        "search_columns",
        q.list("search_columns").map_or_else(empty, |columns| {
            list(columns.iter().map(|column| text(column)).collect())
        }),
    ));
    if let Some(slugs) = &q.slugs {
        args.push((
            "post_name__in",
            list(slugs.iter().map(|slug| text(slug)).collect()),
        ));
    }
    args.extend([
        (
            "post_status",
            crate::list(q.statuses.as_ref().map_or_else(
                || vec![text(default_status(ty))],
                |statuses| statuses.iter().map(|status| text(status)).collect(),
            )),
        ),
        ("date_query", date_query(q)),
        ("posts_per_page", Value::Int(q.per_page)),
    ]);
    let arg = |args: &Vec<(&str, Value)>, name: &str| {
        args.iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.clone())
    };
    let set = |args: &mut Vec<(&str, Value)>, name: &'static str, value: Value| match args
        .iter_mut()
        .find(|(n, _)| *n == name)
    {
        Some(slot) => slot.1 = value,
        None => args.push((name, value)),
    };
    if ty.name == "post"
        && let Some(sticky) = q.bool("sticky")
    {
        let sticky_posts: Vec<Value> = match wprs_options::get(ctx, "sticky_posts", None)? {
            Value::Array(ids) => ids.iter().map(|(_, v)| v.clone()).collect(),
            _ => Vec::new(),
        };
        let post_in = arg(&args, "post__in").unwrap_or_else(empty);
        if sticky {
            // array_intersect( $sticky_posts, $args['post__in'] ) keeps keys.
            let mut kept = PhpArray::new();
            match &post_in {
                Value::Array(include) if !include.is_empty() => {
                    for (i, id) in sticky_posts.iter().enumerate() {
                        // (string) comparison of integer IDs.
                        if include.iter().any(|(_, v)| v.to_int() == id.to_int()) {
                            kept.insert(Key::Int(i as i64), id.clone());
                        }
                    }
                }
                _ => {
                    for (i, id) in sticky_posts.iter().enumerate() {
                        kept.insert(Key::Int(i as i64), id.clone());
                    }
                }
            }
            if kept.is_empty() {
                kept.insert(Key::Int(0), Value::Int(0));
            }
            set(&mut args, "post__in", Value::Array(kept));
        } else if !sticky_posts.is_empty() {
            let mut merged: Vec<Value> = match arg(&args, "post__not_in") {
                Some(Value::Array(ids)) => ids.iter().map(|(_, v)| v.clone()).collect(),
                _ => Vec::new(),
            };
            merged.extend(sticky_posts);
            set(&mut args, "post__not_in", list(merged));
        }
    }
    // A non-empty post__in unsets ignore_sticky_posts; prepare_items_query
    // then sets it to true again.
    if arg(&args, "post__in").is_some_and(|v| v.to_bool()) {
        args.retain(|(n, _)| *n != "ignore_sticky_posts");
    }
    // prepare_tax_query over the type's show_in_rest taxonomies.
    let mut tax_query: Vec<(Key, Value)> = Vec::new();
    if let Some(relation) = q.string("tax_relation") {
        tax_query.push((Key::from_bytes(b"relation".to_vec()), text(relation)));
    }
    for (taxonomy, route) in ty.taxonomies {
        let Some(base) = route.strip_prefix("/wp/v2/") else {
            continue;
        };
        for (param, operator) in [
            (base.to_string(), "IN"),
            (format!("{base}_exclude"), "NOT IN"),
        ] {
            let (terms, children, operator) =
                match q.term_objects.iter().find(|(n, ..)| *n == param) {
                    Some((_, terms, children, and)) => {
                        let operator = if *and && operator == "IN" {
                            "AND"
                        } else {
                            operator
                        };
                        (terms.as_slice(), *children, operator)
                    }
                    None => match q.ints(&param) {
                        Some(terms) => (terms, false, operator),
                        None => continue,
                    },
                };
            if terms.is_empty() {
                continue;
            }
            let next = Key::Int(
                tax_query
                    .iter()
                    .filter(|(k, _)| matches!(k, Key::Int(_)))
                    .count() as i64,
            );
            tax_query.push((
                next,
                crate::assoc(vec![
                    ("taxonomy", text(taxonomy.as_bytes())),
                    ("field", text(b"term_id")),
                    (
                        "terms",
                        list(terms.iter().map(|t| Value::Int(*t)).collect()),
                    ),
                    ("include_children", Value::Bool(children)),
                    ("operator", text(operator.as_bytes())),
                ]),
            ));
        }
    }
    // The `format` filter: an OR query of NOT EXISTS for `standard` and an
    // IN clause for the other formats, nested under AND beside other
    // taxonomy filters.
    if let Some(formats) = q.list("format") {
        let mut formats_query = PhpArray::new();
        formats_query.insert(Key::from_bytes(b"relation".to_vec()), text(b"OR"));
        let mut next = 0;
        if formats.iter().any(|f| f == b"standard") {
            formats_query.insert(
                Key::Int(next),
                crate::assoc(vec![
                    ("taxonomy", text(b"post_format")),
                    ("field", text(b"slug")),
                    ("operator", text(b"NOT EXISTS")),
                ]),
            );
            next += 1;
        }
        let terms: Vec<Value> = formats
            .iter()
            .filter(|f| f.as_slice() != b"standard")
            .map(|f| text(&[b"post-format-".as_slice(), f].concat()))
            .collect();
        if !terms.is_empty() {
            formats_query.insert(
                Key::Int(next),
                crate::assoc(vec![
                    ("taxonomy", text(b"post_format")),
                    ("field", text(b"slug")),
                    ("terms", list(terms)),
                    ("operator", text(b"IN")),
                ]),
            );
        }
        if tax_query.is_empty() {
            tax_query = formats_query
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
        } else {
            let next = Key::Int(
                tax_query
                    .iter()
                    .filter(|(k, _)| matches!(k, Key::Int(_)))
                    .count() as i64,
            );
            let mut nested = PhpArray::new();
            nested.insert(Key::from_bytes(b"relation".to_vec()), text(b"AND"));
            nested.insert(Key::Int(0), Value::Array(formats_query));
            tax_query.push((next, Value::Array(nested)));
        }
    }
    if !tax_query.is_empty() {
        let mut array = PhpArray::new();
        for (k, v) in tax_query {
            array.insert(k, v);
        }
        args.push(("tax_query", Value::Array(array)));
    }
    args.push(("post_type", text(ty.name.as_bytes())));
    if ty.media {
        // WP_REST_Attachments_Controller::prepare_items_query(): media_type and
        // mime_type limit post_mime_type to get_media_types() entries.
        let allowed =
            wprs_media::mime::allowed_mime_types(crate::can(ctx, b"unfiltered_html", &[])?);
        let mut media_types: Vec<(String, Vec<String>)> = Vec::new();
        for (_, mime) in &allowed {
            let top = mime.split('/').next().unwrap_or_default().to_string();
            match media_types.iter_mut().find(|(t, _)| *t == top) {
                Some((_, list)) => list.push((*mime).to_string()),
                None => media_types.push((top, vec![(*mime).to_string()])),
            }
        }
        let mut all: Vec<String> = Vec::new();
        for ty_name in q.list("media_type").unwrap_or_default() {
            if let Some((_, list)) = media_types
                .iter()
                .find(|(t, _)| t.as_bytes() == ty_name.as_slice())
            {
                all.extend(list.iter().cloned());
            }
        }
        for mime in q.list("mime_type").unwrap_or_default() {
            let mime = String::from_utf8_lossy(mime).into_owned();
            let top = mime.split('/').next().unwrap_or_default();
            if media_types
                .iter()
                .any(|(t, list)| t == top && list.contains(&mime))
            {
                all.push(mime);
            }
        }
        // array_values( array_unique( $all_mime_types ) ).
        let mut unique: Vec<String> = Vec::new();
        for mime in all {
            if !unique.contains(&mime) {
                unique.push(mime);
            }
        }
        if !unique.is_empty() {
            args.push((
                "post_mime_type",
                list(unique.iter().map(|m| text(m.as_bytes())).collect()),
            ));
        }
    }
    if !args.iter().any(|(n, _)| *n == "ignore_sticky_posts") {
        args.push(("ignore_sticky_posts", Value::Bool(true)));
    }
    // prepare_items_query's per-variable rest_query_var-{$key} filters.
    for (name, _) in &args {
        require_unhooked(ctx, &format!("rest_query_var-{name}"))?;
    }
    let mut vars = PhpArray::new();
    for (name, value) in args {
        vars.insert(Key::from_bytes(name.as_bytes().to_vec()), value);
    }
    let mut query = WpQuery::default();
    // isset( $query_args['s'] ) for attachments: wp_allow_query_attachment_by_filename.
    query.allow_query_attachment_by_filename =
        ty.media && vars.get(&Key::from_bytes(b"s".to_vec())).is_some();
    query.query(ctx, vars.clone())?;
    let ids: Vec<i64> = query.posts.iter().map(post_id).collect();
    let all_terms = object_terms(ctx, ty, &ids)?;
    let revisions_map = if !ty.media && ty.name != "nav_menu_item" && !ids.is_empty() {
        batch_latest_revisions(ctx, &ids)?
    } else {
        std::collections::HashMap::new()
    };
    let mut items = Vec::new();
    for post in query.posts.clone() {
        // check_update_permission in the edit context: the type's edit_post.
        let permitted = if q.edit {
            crate::can(ctx, b"edit_post", &[Value::Int(post_id(&post))])?
        } else {
            check_read_permission(ctx, &post)?
        };
        if !permitted {
            continue;
        }
        let id = post_id(&post);
        let terms = all_terms
            .iter()
            .filter(|t| t.object == id)
            .map(|t| Term {
                id: t.id,
                slug: t.slug.clone(),
                taxonomy: t.taxonomy.clone(),
                object: t.object,
            })
            .collect();
        let mut data = post_data(ctx, id, terms)?;
        data.latest_revision = revisions_map.get(&id).copied();
        let response = prepare_for(ctx, ty, &post, &data, q)?;
        items.push(for_collection(ctx, response)?);
    }
    let mut total = query.found_posts;
    if total < 1 && q.page > 1 {
        // Out of bounds: count again without paging.
        vars.remove(&Key::from_bytes(b"paged".to_vec()));
        let mut count = WpQuery::default();
        count.query(ctx, vars)?;
        total = count.found_posts;
    }
    let max_pages = (total + q.per_page - 1) / q.per_page;
    if q.page > max_pages && total > 0 {
        return Ok(Err(RestErrorResponse {
            code: "rest_post_invalid_page_number",
            message: "The page number requested is larger than the number of pages available.",
            status: 400,
        }));
    }
    let mut response = RestResponse::new(list(items));
    response.header("X-WP-Total", total.to_string(), true);
    response.header("X-WP-TotalPages", max_pages.to_string(), true);
    let route = format!("/wp/v2/{}", ty.rest_base);
    crate::pagination_links(ctx, &mut response, q, route.as_bytes(), q.page, max_pages)?;
    Ok(Ok(response))
}

/// The posts controller's `date_query` from before/modified_before/after/
/// modified_after, in that order.
fn date_query(q: &crate::params::Query) -> Value {
    let mut clauses = Vec::new();
    for (param, bound, column) in [
        ("before", "before", "post_date"),
        ("modified_before", "before", "post_modified"),
        ("after", "after", "post_date"),
        ("modified_after", "after", "post_modified"),
    ] {
        if let Some(value) = q.string(param) {
            clauses.push(crate::assoc(vec![
                (bound, text(value)),
                ("column", text(column.as_bytes())),
            ]));
        }
    }
    list(clauses)
}

/// This module's REST handlers (see `crate::handlers`).
pub(crate) fn handlers<C: RestContext + 'static>() -> Vec<crate::handlers::Handler<C>> {
    use crate::handlers::{Handler, READABLE};
    vec![
        Handler::new("/wp/v2/posts", READABLE, |ctx, c| {
            get_items(ctx, &POST, c.query)
        }),
        Handler::new(r"/wp/v2/posts/(?P<id>[\d]+)", READABLE, |ctx, c| {
            get_item(ctx, &POST, c.matched, c.query)
        }),
        Handler::new("/wp/v2/pages", READABLE, |ctx, c| {
            get_items(ctx, &PAGE, c.query)
        }),
        Handler::new(r"/wp/v2/pages/(?P<id>[\d]+)", READABLE, |ctx, c| {
            get_item(ctx, &PAGE, c.matched, c.query)
        }),
        Handler::new("/wp/v2/media", READABLE, |ctx, c| {
            get_items(ctx, &ATTACHMENT, c.query)
        }),
        Handler::new(r"/wp/v2/media/(?P<id>[\d]+)", READABLE, |ctx, c| {
            get_item(ctx, &ATTACHMENT, c.matched, c.query)
        }),
        Handler::new("/wp/v2/blocks", READABLE, |ctx, c| {
            get_items(ctx, &WP_BLOCK, c.query)
        }),
        Handler::new(r"/wp/v2/blocks/(?P<id>[\d]+)", READABLE, |ctx, c| {
            get_item(ctx, &WP_BLOCK, c.matched, c.query)
        }),
        Handler::new("/wp/v2/navigation", READABLE, |ctx, c| {
            get_items(ctx, &WP_NAVIGATION, c.query)
        }),
        Handler::new(r"/wp/v2/navigation/(?P<id>[\d]+)", READABLE, |ctx, c| {
            get_item(ctx, &WP_NAVIGATION, c.matched, c.query)
        }),
    ]
}

/// The GET collection check: the `status` collection parameter's
/// sanitize_callback, which may refuse statuses the user cannot read.
pub(crate) fn status_validator<C: RestContext>(
    ctx: &mut C,
    ty: &PostType,
    v: &crate::handlers::Validate<'_>,
) -> Result<Option<RestResponse>, RestError> {
    let Err(error) = sanitize_statuses(ctx, ty, v.query)? else {
        return Ok(None);
    };
    let mut response = RestResponse::new(assoc(vec![
        ("code", text(b"rest_invalid_param")),
        ("message", text(b"Invalid parameter(s): status")),
        (
            "data",
            assoc(vec![
                ("status", Value::Int(400)),
                (
                    "params",
                    assoc(vec![("status", text(error.message.as_bytes()))]),
                ),
                (
                    "details",
                    assoc(vec![("status", error.into_response().data)]),
                ),
            ]),
        ),
    ]));
    response.status = 400;
    Ok(Some(response))
}

/// The argument check of each endpoint.
pub(crate) fn validators<C: RestContext>() -> Vec<crate::handlers::Validator<C>> {
    use crate::handlers::{READABLE, Validator};
    vec![
        Validator::new("/wp/v2/posts", READABLE, |ctx, v| {
            status_validator(ctx, &POST, v)
        }),
        Validator::new("/wp/v2/pages", READABLE, |ctx, v| {
            status_validator(ctx, &PAGE, v)
        }),
        Validator::new("/wp/v2/media", READABLE, |ctx, v| {
            status_validator(ctx, &ATTACHMENT, v)
        }),
        Validator::new("/wp/v2/navigation", READABLE, |ctx, v| {
            status_validator(ctx, &WP_NAVIGATION, v)
        }),
        Validator::new("/wp/v2/blocks", READABLE, |ctx, v| {
            status_validator(ctx, &WP_BLOCK, v)
        }),
    ]
}

/// The permission_callback of each endpoint.
pub(crate) fn permissions<C: RestContext>() -> Vec<crate::handlers::Permission<C>> {
    use crate::handlers::{Permission, READABLE};
    vec![
        Permission::new("/wp/v2/posts", READABLE, |ctx, c| {
            get_items_permission(ctx, &POST, c.query)
        }),
        Permission::new(r"/wp/v2/posts/(?P<id>[\d]+)", READABLE, |ctx, c| {
            get_item_permission(ctx, &POST, c.matched, c.query)
        }),
        Permission::new("/wp/v2/pages", READABLE, |ctx, c| {
            get_items_permission(ctx, &PAGE, c.query)
        }),
        Permission::new(r"/wp/v2/pages/(?P<id>[\d]+)", READABLE, |ctx, c| {
            get_item_permission(ctx, &PAGE, c.matched, c.query)
        }),
        Permission::new("/wp/v2/media", READABLE, |ctx, c| {
            get_items_permission(ctx, &ATTACHMENT, c.query)
        }),
        Permission::new(r"/wp/v2/media/(?P<id>[\d]+)", READABLE, |ctx, c| {
            get_item_permission(ctx, &ATTACHMENT, c.matched, c.query)
        }),
        Permission::new("/wp/v2/blocks", READABLE, |ctx, c| {
            get_items_permission(ctx, &WP_BLOCK, c.query)
        }),
        Permission::new(r"/wp/v2/blocks/(?P<id>[\d]+)", READABLE, |ctx, c| {
            get_item_permission(ctx, &WP_BLOCK, c.matched, c.query)
        }),
        Permission::new("/wp/v2/navigation", READABLE, |ctx, c| {
            get_items_permission(ctx, &WP_NAVIGATION, c.query)
        }),
        Permission::new(r"/wp/v2/navigation/(?P<id>[\d]+)", READABLE, |ctx, c| {
            get_item_permission(ctx, &WP_NAVIGATION, c.matched, c.query)
        }),
    ]
}

/// The write-path descriptor of a plugin-registered post type
/// (`register_post_type()` this request), interned so it lives as long as
/// the core descriptors. Core types and unknown names give None.
pub(crate) fn registered_type<C: crate::RestContext>(
    ctx: &mut C,
    name: &[u8],
) -> Option<&'static PostType> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static INTERNED: OnceLock<Mutex<HashMap<crate::RegisteredPostType, &'static PostType>>> =
        OnceLock::new();
    let registered = ctx.registered_post_type(name)?;
    let mut interned = INTERNED
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(ty) = interned.get(&registered) {
        return Some(ty);
    }
    let leak = |text: &str| -> &'static str { Box::leak(text.to_owned().into_boxed_str()) };
    let taxonomies: Vec<(&'static str, &'static str)> = registered
        .taxonomies
        .iter()
        .map(|taxonomy| (leak(taxonomy), ""))
        .collect();
    let info: &'static crate::RegisteredPostType = Box::leak(Box::new(registered.clone()));
    let supports = |feature: &str| info.supports.iter().any(|f| f == feature);
    let ty: &'static PostType = Box::leak(Box::new(PostType {
        name: leak(&info.name),
        rest_base: "",
        hierarchical: info.hierarchical,
        formats: supports("post-formats"),
        taxonomies: Box::leak(taxonomies.into_boxed_slice()),
        media: false,
        author: supports("author"),
        thumbnail: supports("thumbnail"),
        comments: supports("comments"),
        viewable: info.viewable,
        synced_pattern: false,
        registered: Some(info),
    }));
    interned.insert(registered, ty);
    Some(ty)
}
