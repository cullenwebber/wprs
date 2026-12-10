//! class-wp-rest-posts-controller.php::delete_item, post.php::wp_trash_post
//! and wp_delete_post for draft, pending, private, published and trashed
//! posts without children (trashing refuses posts with comments).
use crate::post_writes::{field, model_error, param, row_fields, set, site_time};
use crate::{
    Matched, Outcome, RestContext, RestError, RestErrorResponse, RestResponse, assoc, posts,
    unsupported,
};
use wprs_db::Field;
use wprs_php::{PhpArray, Value};

pub(crate) fn force(args: &PhpArray) -> Result<bool, RestError> {
    match param(args, "force") {
        None | Some(Value::Bool(false)) | Some(Value::Int(0)) => Ok(false),
        Some(Value::Bool(true)) | Some(Value::Int(1)) => Ok(true),
        Some(Value::String(value)) if value == b"0" || value.eq_ignore_ascii_case(b"false") => {
            Ok(false)
        }
        Some(Value::String(value)) if value == b"1" || value.eq_ignore_ascii_case(b"true") => {
            Ok(true)
        }
        _ => unsupported("REST force argument outside booleans"),
    }
}

fn add_meta<C: RestContext>(
    ctx: &mut C,
    id: i64,
    key: &str,
    value: Vec<u8>,
) -> Result<(), RestError> {
    ctx.insert_row(
        "postmeta",
        &[
            ("post_id", Field::Int(id)),
            ("meta_key", Field::text(key)),
            ("meta_value", Field::Text(value)),
        ],
    )
    .map_err(model_error)?;
    Ok(())
}

pub(crate) fn delete<C: RestContext + 'static>(
    ctx: &mut C,
    ty: &posts::PostType,
    matched: &Matched,
    args: &PhpArray,
) -> Outcome {
    let id = Value::String(matched.param("id").unwrap_or_default().to_vec()).to_int();
    let mut post = posts::get_post(ctx, id)?.ok_or(RestError::Database)?;
    let force = force(args)?;
    // rest_{type}_trashable runs before the already-trashed check.
    crate::require_unhooked(ctx, &format!("rest_{}_trashable", ty.name))?;
    crate::require_unhooked(ctx, &format!("rest_delete_{}", ty.name))?;
    let status = field(&post, "post_status");
    if !force && status == b"trash" {
        return Ok(Err(RestErrorResponse {
            code: "rest_already_trashed",
            message: "The post has already been deleted.",
            status: 410,
        }));
    }
    // Published, private, future and auto-draft posts (and published patterns,
    // deleted with force from the Patterns screens) are deleted or trashed too.
    if !matches!(
        status.as_slice(),
        b"draft" | b"pending" | b"trash" | b"publish" | b"private" | b"future" | b"auto-draft"
    ) {
        return unsupported(
            "REST deletion outside draft/pending/private/publish/future/auto-draft/trash posts",
        );
    }
    delete_checks_with(ctx, ty, id, &status, true)?;
    if force {
        crate::require_unhooked(ctx, "pre_delete_post")?;
        let previous = posts::written_response(ctx, ty, id)?.data;
        reset_settings_for_post(ctx, ty, id, true)?;
        // delete_rows() recounts the terms the post leaves.
        delete_rows(ctx, id)?;
        return Ok(Ok(RestResponse::new(assoc(vec![
            ("deleted", Value::Bool(true)),
            ("previous", previous),
        ]))));
    }
    if !trash(ctx, ty, id, &mut post, status)? {
        return unsupported("REST trash short-circuited by pre_trash_post");
    }
    Ok(Ok(posts::written_response(ctx, ty, id)?))
}

/// The core post types wp_delete_post deletes without callbacks of their
/// own; only the name is read (for the hooks that must stay unhooked).
const REVISION: posts::PostType = posts::site_type("revision", "", &[], true);
const OEMBED_CACHE: posts::PostType = posts::site_type("oembed_cache", "", &[], false);
const USER_REQUEST: posts::PostType = posts::site_type("user_request", "", &[], false);
const NAV_MENU_ITEM: posts::PostType = posts::site_type("nav_menu_item", "", &[], false);
const CUSTOMIZE_CHANGESET: posts::PostType =
    posts::site_type("customize_changeset", "", &[], false);

/// The refusals of force-deleting a menu item, without any write.
pub(crate) fn menu_item_delete_checks<C: RestContext>(
    ctx: &mut C,
    item: i64,
) -> Result<(), RestError> {
    let status = match posts::get_post(ctx, item)? {
        Some(post) => field(&post, "post_status"),
        None => return Ok(()),
    };
    delete_checks_with(ctx, &NAV_MENU_ITEM, item, &status, true)
}

/// wp_delete_post( $id, $force ), as WP-CLI's
/// `wp post delete` calls it: without force a post that is not in the
/// trash is trashed (EMPTY_TRASH_DAYS is 30); otherwise its rows go.
/// Ok(false) is the null wp_delete_post returns for a missing post.
pub fn wp_delete_post<C: RestContext>(
    ctx: &mut C,
    id: i64,
    force: bool,
) -> Result<bool, RestError> {
    let Some(mut post) = posts::get_post(ctx, id)? else {
        return Ok(false);
    };
    // Only posts and pages are trashed without force; every other type is
    // deleted outright. Attachments (wp_delete_attachment, files) and font
    // types (their before/after delete callbacks) stay unported.
    let ty = match field(&post, "post_type").as_slice() {
        b"post" => &posts::POST,
        b"page" => &posts::PAGE,
        b"wp_block" => &posts::WP_BLOCK,
        b"wp_navigation" => &posts::WP_NAVIGATION,
        b"wp_template" => &posts::WP_TEMPLATE,
        b"wp_template_part" => &posts::WP_TEMPLATE_PART,
        b"revision" => &REVISION,
        b"oembed_cache" => &OEMBED_CACHE,
        b"user_request" => &USER_REQUEST,
        b"customize_changeset" => &CUSTOMIZE_CHANGESET,
        b"nav_menu_item" => &NAV_MENU_ITEM,
        // wp_delete_attachment(): MEDIA_TRASH is off, so it always deletes.
        b"attachment" => {
            return crate::media_writes::wp_delete_attachment(ctx, id);
        }
        // The font types run their own before/after delete callbacks.
        b"wp_font_family" | b"wp_font_face" => {
            return unsupported("wp_delete_post for font post types");
        }
        // Any other type is deleted outright, like the core types above:
        // not trashed, its rows removed generically by delete_rows().
        other if let Some(ty) = posts::registered_type(ctx, other) => ty,
        other => {
            let name = String::from_utf8(other.to_vec())
                .map_err(|_| RestError::Unsupported("non-UTF-8 post types".into()))?;
            let name: &'static str = Box::leak(name.into_boxed_str());
            &*Box::leak(Box::new(posts::site_type(name, "", &[], false)))
        }
    };
    let status = field(&post, "post_status");
    let trashable = ty.name == "post" || ty.name == "page";
    // An auto-draft is only ever force-deleted (wp_delete_auto_drafts).
    let force_only = status == b"auto-draft" && force;
    if trashable
        && !force_only
        && !matches!(
            status.as_slice(),
            b"draft" | b"pending" | b"trash" | b"publish" | b"private" | b"future"
        )
    {
        return unsupported(
            "wp_delete_post outside draft/pending/private/publish/future/trash posts",
        );
    }
    let trashing = trashable && !force && status != b"trash";
    if ty.registered.is_some() && !trashing {
        // A plugin type deleted outright: delete_rows() fires every hook.
        delete_checks_rows(ctx, id)?;
    } else {
        delete_checks_with(ctx, ty, id, &status, true)?;
    }
    if !trashing {
        // apply_filters( 'pre_delete_post', null, $post, $force_delete ).
        let post_value = wprs_query::post_functions::wp_post_value(&post);
        let check = wprs_hooks::apply_filters(
            ctx,
            "pre_delete_post",
            Value::Null,
            &[post_value, Value::Bool(force)],
        );
        if !matches!(check, Value::Null) {
            return Ok(check.to_bool());
        }
        reset_settings_for_post(ctx, ty, id, true)?;
        delete_rows(ctx, id)?;
        return Ok(true);
    }
    trash(ctx, ty, id, &mut post, status)
}

/// wp_update_post() re-saves the post's `page_template`; PHP resets a template the
/// theme does not offer to `default`, which needs the theme's template list.
fn page_template_needs_theme<C: RestContext>(
    ctx: &mut C,
    id: i64,
    why: &'static str,
) -> Result<(), RestError> {
    let prefix = ctx.table_prefix();
    let value = ctx
        .query_column(&format!(
            "SELECT meta_value FROM {prefix}postmeta WHERE post_id = {id} AND meta_key = '_wp_page_template' ORDER BY meta_id ASC LIMIT 1"
        ))?
        .into_iter()
        .next()
        .unwrap_or_default();
    if !value.is_empty() && value != b"0" && value != b"default" {
        return unsupported(why);
    }
    Ok(())
}

/// wp_trash_post( $id ) once delete_checks passed: `pre_trash_post`, the
/// `wp_trash_post` action (with its core callback, the front-page settings
/// reset), the update to the trash, the comments and `trashed_post`.
/// `Ok(false)` when `pre_trash_post` short-circuits.
pub(crate) fn trash<C: RestContext>(
    ctx: &mut C,
    ty: &posts::PostType,
    id: i64,
    post: &mut wprs_query::Row,
    status: Vec<u8>,
) -> Result<bool, RestError> {
    let post_value = wprs_query::post_functions::wp_post_value(post);
    let check = wprs_hooks::apply_filters(
        ctx,
        "pre_trash_post",
        Value::Null,
        &[post_value, Value::String(status.clone())],
    );
    if !matches!(check, Value::Null) {
        return Ok(false);
    }
    reset_settings_for_post(ctx, ty, id, false)?;
    wprs_hooks::do_action(
        ctx,
        "wp_trash_post",
        &[Value::Int(id), Value::String(status.clone())],
    );
    let prefix = ctx.table_prefix();
    if !ctx
        .query_column(&format!(
            "SELECT meta_id FROM {prefix}postmeta WHERE post_id = {id} AND meta_key IN ('footnotes', '_wp_ignored_hooked_blocks') LIMIT 1"
        ))?
        .is_empty()
    {
        return unsupported("REST trash with revisioned metadata");
    }
    page_template_needs_theme(ctx, id, "trashing a post with a page template")?;
    let mut slug = field(post, "post_name");
    let desired = slug.clone();
    let add_suffix = !slug.ends_with(b"__trashed");
    if add_suffix {
        if slug.len() > 191 {
            return unsupported("REST trash slug truncation");
        }
        slug.extend_from_slice(b"__trashed");
    }
    // wp_insert_post: wp_unique_post_slug( $post_name, ..., 'trash', ... ).
    let parent = Value::String(field(post, "post_parent")).to_int();
    let slug = crate::post_save::unique_post_slug(ctx, slug, id, b"trash", ty, parent)?;
    let now = wprs_auth::cookie::AuthContext::now(ctx);
    let was_publish = status == b"publish";
    let previous = status.clone();
    add_meta(ctx, id, "_wp_trash_meta_status", status)?;
    add_meta(ctx, id, "_wp_trash_meta_time", now.to_string().into_bytes())?;
    if add_suffix {
        add_meta(ctx, id, "_wp_desired_post_slug", desired)?;
    }
    crate::post_writes::sanitize_saved_row(ctx, post)?;
    set(post, "post_status", b"trash".to_vec());
    set(post, "post_name", slug);
    if field(post, "post_date_gmt") == b"0000-00-00 00:00:00" {
        set(post, "post_date", site_time(ctx, now)?);
        set(
            post,
            "post_date_gmt",
            wprs_php::date::gmdate_mysql(now).into_bytes(),
        );
    }
    set(post, "post_modified", site_time(ctx, now)?);
    set(
        post,
        "post_modified_gmt",
        wprs_php::date::gmdate_mysql(now).into_bytes(),
    );
    ctx.update_rows("posts", &row_fields(post), &[("ID", Field::Int(id))])
        .map_err(model_error)?;
    // _update_term_count_on_transition_post_status: leaving publish
    // recounts the post's terms.
    if was_publish {
        for (taxonomy, _) in ty.taxonomies {
            let tt_ids = crate::post_save::object_tt_ids(ctx, id, taxonomy)?;
            crate::post_save::update_term_count(ctx, &tt_ids, taxonomy)?;
        }
    }
    // wp_insert_post(): a post without categories gets the default one
    // (an auto-draft had none; the trashed post is no longer one).
    for hook in [
        "default_category_post_types",
        "set_object_terms",
        "added_term_relationship",
    ] {
        crate::require_unhooked(ctx, hook)?;
    }
    if ty.name == "post" && crate::post_save::object_tt_ids(ctx, id, "category")?.is_empty() {
        let default = wprs_options::get(ctx, "default_category", None)?.to_int();
        if default != 0 {
            crate::post_save::set_object_terms(ctx, id, &[default], "category")?;
        }
    }
    crate::post_updates::save_revision(ctx, id, post)?;
    crate::post_api_writes::wp_trash_post_comments(ctx, id)?;
    wprs_hooks::do_action(
        ctx,
        "trashed_post",
        &[Value::Int(id), Value::String(previous)],
    );
    Ok(true)
}

/// wp_trash_post( $post_id ) as post.php has it, for callers outside the
/// REST and admin-ajax paths (the plugin host): `pre_trash_post`, the
/// `wp_trash_post` action, the trash meta, wp_update_post() (every save hook
/// fires), the comments and `trashed_post`. Returns the WP_Post, false or
/// null as PHP does. EMPTY_TRASH_DAYS is 30 (trash enabled).
pub fn wp_trash_post_api<C: RestContext>(ctx: &mut C, id: i64) -> Result<Value, RestError> {
    let Some(post) = posts::get_post(ctx, id)? else {
        return Ok(Value::Null);
    };
    let previous = field(&post, "post_status");
    if previous == b"trash" {
        return Ok(Value::Bool(false));
    }
    let post_value = wprs_query::post_functions::wp_post_value(&post);
    let check = wprs_hooks::apply_filters(
        ctx,
        "pre_trash_post",
        Value::Null,
        &[post_value.clone(), Value::String(previous.clone())],
    );
    if !matches!(check, Value::Null) {
        return Ok(check);
    }
    // The core wp_trash_post callback: _reset_front_page_settings_for_post().
    let post_type = field(&post, "post_type");
    let ty = match post_type.as_slice() {
        b"post" => Some(&posts::POST),
        b"page" => Some(&posts::PAGE),
        b"wp_block" => Some(&posts::WP_BLOCK),
        b"wp_navigation" => Some(&posts::WP_NAVIGATION),
        other => posts::registered_type(ctx, other),
    };
    if let Some(ty) = ty {
        reset_settings_for_post(ctx, ty, id, false)?;
    }
    wprs_hooks::do_action(
        ctx,
        "wp_trash_post",
        &[Value::Int(id), Value::String(previous.clone())],
    );
    let uid = u64::try_from(id).unwrap_or(0);
    let now = wprs_auth::cookie::AuthContext::now(ctx);
    for (key, value) in [
        ("_wp_trash_meta_status", Value::String(previous.clone())),
        ("_wp_trash_meta_time", Value::Int(now)),
    ] {
        wprs_model::meta::add(
            ctx,
            wprs_model::meta::MetaType::Post,
            uid,
            key.as_bytes(),
            value,
            false,
        )
        .map_err(model_error)?;
    }
    let mut update = PhpArray::new();
    update.insert(wprs_php::Key::from_bytes(b"ID".to_vec()), Value::Int(id));
    update.insert(
        wprs_php::Key::from_bytes(b"post_status".to_vec()),
        Value::String(b"trash".to_vec()),
    );
    if crate::post_save::wp_save_post_array(ctx, &update, true)?.is_err() {
        return Ok(Value::Bool(false));
    }
    crate::post_api_writes::wp_trash_post_comments(ctx, id)?;
    wprs_hooks::do_action(
        ctx,
        "trashed_post",
        &[Value::Int(id), Value::String(previous)],
    );
    Ok(post_value)
}

/// wp_untrash_post( $post_id ) as post.php has it, for callers outside the
/// REST and admin-ajax paths (the plugin host). Returns the WP_Post, false
/// or null as PHP does.
pub fn wp_untrash_post_api<C: RestContext>(ctx: &mut C, id: i64) -> Result<Value, RestError> {
    let Some(post) = posts::get_post(ctx, id)? else {
        return Ok(Value::Null);
    };
    if field(&post, "post_status") != b"trash" {
        return Ok(Value::Bool(false));
    }
    let uid = u64::try_from(id).unwrap_or(0);
    let previous = wprs_query::meta::get_metadata(ctx, "post", id, "_wp_trash_meta_status", true)?;
    let post_value = wprs_query::post_functions::wp_post_value(&post);
    let check = wprs_hooks::apply_filters(
        ctx,
        "pre_untrash_post",
        Value::Null,
        &[post_value.clone(), previous.clone()],
    );
    if !matches!(check, Value::Null) {
        return Ok(check);
    }
    wprs_hooks::do_action(ctx, "untrash_post", &[Value::Int(id), previous.clone()]);
    let new_status: &[u8] = if field(&post, "post_type") == b"attachment" {
        b"inherit"
    } else {
        b"draft"
    };
    let status = wprs_hooks::apply_filters(
        ctx,
        "wp_untrash_post_status",
        Value::String(new_status.to_vec()),
        &[Value::Int(id), previous.clone()],
    );
    for key in ["_wp_trash_meta_status", "_wp_trash_meta_time"] {
        wprs_model::meta::delete(ctx, wprs_model::meta::MetaType::Post, uid, key.as_bytes())
            .map_err(model_error)?;
    }
    let mut update = PhpArray::new();
    update.insert(wprs_php::Key::from_bytes(b"ID".to_vec()), Value::Int(id));
    update.insert(wprs_php::Key::from_bytes(b"post_status".to_vec()), status);
    if crate::post_save::wp_save_post_array(ctx, &update, true)?.is_err() {
        return Ok(Value::Bool(false));
    }
    crate::post_api_writes::wp_untrash_post_comments(ctx, id)?;
    wprs_hooks::do_action(ctx, "untrashed_post", &[Value::Int(id), previous]);
    Ok(post_value)
}

/// The checks of [`wp_delete_post_unforced`] without any write, so a
/// caller deleting several posts can refuse before the first one.
pub fn wp_delete_post_unforced_check<C: RestContext>(
    ctx: &mut C,
    id: i64,
) -> Result<(), RestError> {
    unforced_checks(ctx, id).map(|_| ())
}

fn unforced_checks<C: RestContext>(
    ctx: &mut C,
    id: i64,
) -> Result<(&'static posts::PostType, wprs_query::Row, Vec<u8>), RestError> {
    let post = posts::get_post(ctx, id)?.ok_or(RestError::Database)?;
    let ty = match field(&post, "post_type").as_slice() {
        b"post" => &posts::POST,
        b"page" => &posts::PAGE,
        _ => return unsupported("deleting user content other than posts and pages"),
    };
    let status = field(&post, "post_status");
    if !matches!(
        status.as_slice(),
        b"draft" | b"pending" | b"auto-draft" | b"trash"
    ) {
        return unsupported("deleting user posts outside draft/pending/auto-draft/trash");
    }
    delete_checks(ctx, ty, id, &status)?;
    if status != b"trash" {
        let prefix = ctx.table_prefix();
        if !ctx
            .query_column(&format!(
                "SELECT meta_id FROM {prefix}postmeta WHERE post_id = {id} AND meta_key IN ('footnotes', '_wp_ignored_hooked_blocks') LIMIT 1"
            ))?
            .is_empty()
        {
            return unsupported("REST trash with revisioned metadata");
        }
        if field(&post, "post_name").len() > 191 {
            return unsupported("REST trash slug truncation");
        }
    }
    Ok((ty, post, status))
}

/// wp_delete_post( $id ) without force for a post or page, as
/// wp_delete_user() calls it: draft and pending posts without comments go
/// to the trash; a trashed one is deleted. Other statuses refuse.
pub fn wp_delete_post_unforced<C: RestContext>(ctx: &mut C, id: i64) -> Result<(), RestError> {
    let (ty, mut post, status) = unforced_checks(ctx, id)?;
    if status == b"trash" {
        crate::require_unhooked(ctx, "pre_delete_post")?;
        return delete_rows(ctx, id);
    }
    trash(ctx, ty, id, &mut post, status).map(|_| ())
}

/// wp_trash_post( $id ) for wp-admin and admin-ajax.php (`trash-post`, `delete-page`).
/// Returns `Ok(false)` when the post does not exist or is already in the trash.
pub fn wp_trash_post<C: RestContext>(ctx: &mut C, id: i64) -> Result<bool, RestError> {
    Ok(wp_trash_post_api(ctx, id)?.to_bool())
}

/// wp_untrash_post( $id ) for wp-admin and admin-ajax.php (`untrash-post`).
/// Returns `Ok(false)` when the post does not exist or is not in the trash.
pub fn wp_untrash_post<C: RestContext>(ctx: &mut C, id: i64) -> Result<bool, RestError> {
    Ok(wp_untrash_post_api(ctx, id)?.to_bool())
}

/// wp_delete_post( $id, false ) for admin-ajax.php (`delete-page`).
pub fn wp_delete_post_for_ajax<C: RestContext>(ctx: &mut C, id: i64) -> Result<bool, RestError> {
    let Some(post) = posts::get_post(ctx, id)? else {
        return Ok(false);
    };
    let status = field(&post, "post_status");
    if status != b"trash" {
        return wp_trash_post(ctx, id);
    }
    let ty = match field(&post, "post_type").as_slice() {
        b"post" => &posts::POST,
        b"page" => &posts::PAGE,
        _ => return unsupported("wp_delete_post outside posts and pages"),
    };
    delete_checks_with(ctx, ty, id, &status, true)?;
    crate::require_unhooked(ctx, "pre_delete_post")?;
    reset_settings_for_post(ctx, ty, id, true)?;
    delete_rows(ctx, id)?;
    Ok(true)
}

/// The cases wp_trash_post/wp_delete_post leave to code that is not ported
/// (front-page and privacy settings, sticky posts, comments, children,
/// attachments, scheduled publishing) and the hooks they fire.
pub(crate) fn delete_checks<C: RestContext>(
    ctx: &mut C,
    ty: &posts::PostType,
    id: i64,
    status: &[u8],
) -> Result<(), RestError> {
    delete_checks_with(ctx, ty, id, status, false)
}

/// [`delete_checks`]; with `resets`, the caller runs
/// [`reset_settings_for_post`], so site-setting pages and sticky posts pass.
fn delete_checks_with<C: RestContext>(
    ctx: &mut C,
    ty: &posts::PostType,
    id: i64,
    status: &[u8],
    resets: bool,
) -> Result<(), RestError> {
    // _reset_front_page_settings_for_post (wp_trash_post, before_delete_post)
    // and _reset_privacy_policy_page_for_post (before_delete_post).
    for option in [
        "page_on_front",
        "page_for_posts",
        "wp_page_for_privacy_policy",
    ] {
        if !resets && wprs_options::get(ctx, option, None)?.to_int() == id {
            return unsupported("deleting site-setting pages");
        }
    }
    if !resets
        && let Value::Array(sticky) = wprs_options::get(ctx, "sticky_posts", None)?
        && sticky.iter().any(|(_, value)| value.to_int() == id)
    {
        return unsupported("deleting sticky posts");
    }
    delete_checks_rows(ctx, id)?;
    for hook in [
        "delete_post_revision",
        "deleted_post_revision",
        "wp_delete_post_revision",
        "delete_postmeta",
        "deleted_postmeta",
        "delete_post_meta",
        "deleted_post_meta",
        "add_post_metadata",
        "add_post_meta",
        "added_post_meta",
        "delete_term_relationships",
        "deleted_term_relationships",
        "pre_post_update",
        "edit_post",
        "post_updated",
        "save_post",
        "wp_insert_post",
        "transition_post_status",
        "wp_insert_post_data",
        "wp_after_insert_post",
    ] {
        crate::require_unhooked(ctx, hook)?;
    }
    for hook in [
        format!("edit_post_{}", ty.name),
        format!("save_post_{}", ty.name),
        format!("trash_{}", ty.name),
        format!("{}_to_trash", String::from_utf8_lossy(status)),
        format!("wp_{}_revisions_to_keep", ty.name),
        "wp_revisions_to_keep".to_string(),
        "wp_save_post_revision_check_for_changes".to_string(),
        "wp_save_post_revision_post_has_changed".to_string(),
        "_wp_post_revision_fields".to_string(),
    ] {
        crate::require_unhooked(ctx, &hook)?;
    }
    Ok(())
}

/// The row checks of a delete: the post's comments, its menu items and a
/// scheduled publish_future_post event must all be deletable.
fn delete_checks_rows<C: RestContext>(ctx: &mut C, id: i64) -> Result<(), RestError> {
    let prefix = ctx.table_prefix();
    // wp_delete_post force-deletes the post's comments.
    for comment in ctx.query_rows(&format!(
        "SELECT * FROM {prefix}comments WHERE comment_post_ID = {id} ORDER BY comment_ID DESC"
    ))? {
        crate::comment_deletes::delete_checks(ctx, &comment)?;
    }
    // _wp_delete_post_menu_item (delete_post) deletes the post_type menu
    // items for the post when it is deleted (delete_rows).
    crate::term_writes::delete_post_menu_items_check(ctx, id)?;
    // A scheduled publish_future_post event would be cleared from cron.
    if let Value::Array(cron) = wprs_options::get(ctx, "cron", None)?
        && cron.iter().any(|(_, hooks)| {
            let Value::Array(hooks) = hooks else {
                return false;
            };
            let Some(Value::Array(events)) =
                hooks.get(&wprs_php::Key::from_bytes(b"publish_future_post".to_vec()))
            else {
                return false;
            };
            // wp_clear_scheduled_hook('publish_future_post', [$post_id]) only
            // matches events whose args are exactly [$post_id].
            events.iter().any(|(_, event)| {
                matches!(event, Value::Array(event)
                if matches!(
                    event.get(&wprs_php::Key::from_bytes(b"args".to_vec())),
                    Some(Value::Array(args))
                        if args.iter().count() == 1
                            && args.iter().all(|(_, arg)| arg.to_int() == id)
                ))
            })
        })
    {
        return unsupported("deleting posts with scheduled publish_future_post events");
    }
    Ok(())
}

/// The settings callbacks on wp_trash_post and before_delete_post:
/// _reset_front_page_settings_for_post() (a page shown on the front or as
/// the posts page, then unstick_post()), and, when deleting,
/// _reset_privacy_policy_page_for_post().
fn reset_settings_for_post<C: RestContext>(
    ctx: &mut C,
    ty: &posts::PostType,
    id: i64,
    deleting: bool,
) -> Result<(), RestError> {
    let int = |ctx: &mut C, name: &str| -> Result<i64, RestError> {
        Ok(wprs_options::get(ctx, name, None)?.to_int())
    };
    if ty.name == "page" {
        if int(ctx, "page_on_front")? == id {
            wprs_options::update(
                ctx,
                "show_on_front",
                Value::String(b"posts".to_vec()),
                &Value::Null,
            )?;
            wprs_options::update(ctx, "page_on_front", Value::Int(0), &Value::Null)?;
        }
        if int(ctx, "page_for_posts")? == id {
            wprs_options::update(ctx, "page_for_posts", Value::Int(0), &Value::Null)?;
        }
    }
    crate::post_api_writes::unstick_post(ctx, id)?;
    if deleting && ty.name == "page" && int(ctx, "wp_page_for_privacy_policy")? == id {
        wprs_options::update(
            ctx,
            "wp_page_for_privacy_policy",
            Value::Int(0),
            &Value::Null,
        )?;
    }
    Ok(())
}

/// wp_delete_post( $id, true ) once delete_checks passed: the revisions,
/// then the post, each with its meta and term relationships.
pub(crate) fn delete_rows<C: RestContext>(ctx: &mut C, id: i64) -> Result<(), RestError> {
    let prefix = ctx.table_prefix();
    let post_value = posts::get_post(ctx, id)?.map_or(Value::Null, |row| {
        wprs_query::post_functions::wp_post_value(&row)
    });
    let post_type = match &post_value {
        Value::Object { properties, .. } => properties
            .get(&wprs_php::Key::from_bytes(b"post_type".to_vec()))
            .map(Value::to_string_bytes)
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    let post_type = String::from_utf8_lossy(&post_type).into_owned();
    // Each revision goes through wp_delete_post() too, firing these hooks
    // for the revision first; only the post's own firing is ported.
    if !ctx
        .query_column(&format!(
            "SELECT ID FROM {prefix}posts WHERE post_parent = {id} AND post_type = 'revision' LIMIT 1"
        ))?
        .is_empty()
    {
        for hook in [
            "pre_delete_post",
            "before_delete_post",
            "delete_post",
            "deleted_post",
            "after_delete_post",
            "delete_post_revision",
            "deleted_post_revision",
            "clean_post_cache",
        ] {
            crate::require_unhooked(ctx, hook)?;
        }
    }
    let both = |id: i64, post: &Value| [Value::Int(id), post.clone()];
    wprs_hooks::do_action(ctx, "before_delete_post", &both(id, &post_value));
    // delete_post_meta( $postid, '_wp_trash_meta_status' / '_wp_trash_meta_time' ).
    let uid = u64::try_from(id).unwrap_or(0);
    for key in ["_wp_trash_meta_status", "_wp_trash_meta_time"] {
        wprs_model::meta::delete(ctx, wprs_model::meta::MetaType::Post, uid, key.as_bytes())
            .map_err(model_error)?;
    }
    // Comments go newest first, with comment counting deferred: the recount
    // lands on the post this then deletes.
    let comments = ctx.query_column(&format!(
        "SELECT comment_ID FROM {prefix}comments WHERE comment_post_ID = {id} ORDER BY comment_ID DESC"
    ))?;
    for comment in comments {
        crate::comment_deletes::delete_comment(ctx, Value::String(comment).to_int(), false)?;
    }
    // wp_delete_object_term_relationships(): each taxonomy's terms lose the
    // post and are recounted (a published post no longer counts).
    let taxonomies = ctx.query_column(&format!(
        "SELECT DISTINCT tt.taxonomy FROM {prefix}term_taxonomy AS tt INNER JOIN {prefix}term_relationships AS tr ON tt.term_taxonomy_id = tr.term_taxonomy_id WHERE tr.object_id = {id} ORDER BY tt.taxonomy"
    ))?;
    let mut recount = Vec::new();
    for taxonomy in taxonomies {
        let taxonomy = String::from_utf8(taxonomy)
            .map_err(|_| RestError::Unsupported("non-UTF-8 taxonomy names".into()))?;
        let tt_ids = crate::post_save::object_tt_ids(ctx, id, &taxonomy)?;
        recount.push((taxonomy, tt_ids));
    }
    ctx.query_column(&format!(
        "DELETE FROM {prefix}term_relationships WHERE object_id = {id}"
    ))?;
    for (taxonomy, tt_ids) in &recount {
        crate::post_save::update_term_count(ctx, tt_ids, taxonomy)?;
    }
    // Children of a hierarchical post (page) of the same type, then all
    // attachments, point to the post's parent (raw $wpdb->update calls).
    if let Some(row) = ctx
        .query_rows(&format!(
            "SELECT post_parent, post_type FROM {prefix}posts WHERE ID = {id}"
        ))?
        .into_iter()
        .next()
    {
        let field = |name: &str| {
            row.iter()
                .find(|(k, _)| k == name)
                .and_then(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        let parent = Value::String(field("post_parent")).to_int();
        let post_type = String::from_utf8(field("post_type"))
            .map_err(|_| RestError::Unsupported("non-UTF-8 post types".into()))?;
        // is_post_type_hierarchical(): of the core types only `page`.
        let hierarchical = post_type == "page"
            || posts::registered_type(ctx, post_type.as_bytes()).is_some_and(|ty| ty.hierarchical);
        if hierarchical {
            ctx.update_rows(
                "posts",
                &[("post_parent", wprs_db::Field::Int(parent))],
                &[
                    ("post_parent", wprs_db::Field::Int(id)),
                    ("post_type", wprs_db::Field::text(&post_type)),
                ],
            )
            .map_err(crate::post_writes::model_error)?;
        }
        ctx.update_rows(
            "posts",
            &[("post_parent", wprs_db::Field::Int(parent))],
            &[
                ("post_parent", wprs_db::Field::Int(id)),
                ("post_type", wprs_db::Field::text("attachment")),
            ],
        )
        .map_err(crate::post_writes::model_error)?;
    }
    let revisions = ctx.query_column(&format!(
        "SELECT ID FROM {prefix}posts WHERE post_parent = {id} AND post_type = 'revision'"
    ))?;
    let mut ids: Vec<i64> = revisions
        .into_iter()
        .map(|value| Value::String(value).to_int())
        .collect();
    ids.push(id);
    let post = id;
    for id in ids {
        if id == post {
            // foreach ( $post_meta_ids as $mid ) delete_metadata_by_mid( 'post', $mid ),
            // then do_action( 'delete_post' ): _wp_delete_post_menu_item().
            for mid in ctx.query_column(&format!(
                "SELECT meta_id FROM {prefix}postmeta WHERE post_id = {id} "
            ))? {
                wprs_model::meta::delete_by_mid(
                    ctx,
                    wprs_model::meta::MetaType::Post,
                    Value::String(mid).to_int(),
                )
                .map_err(model_error)?;
            }
            crate::term_writes::delete_post_menu_items(ctx, id)?;
            wprs_hooks::do_action(ctx, "delete_post", &both(id, &post_value));
            wprs_hooks::do_action(
                ctx,
                &format!("delete_post_{post_type}"),
                &both(id, &post_value),
            );
        }
        ctx.query_column(&format!(
            "DELETE FROM {prefix}postmeta WHERE post_id = {id}"
        ))?;
        ctx.query_column(&format!(
            "DELETE FROM {prefix}term_relationships WHERE object_id = {id}"
        ))?;
        ctx.query_column(&format!("DELETE FROM {prefix}posts WHERE ID = {id}"))?;
        if id == post {
            wprs_hooks::do_action(ctx, "deleted_post", &both(id, &post_value));
            wprs_hooks::do_action(
                ctx,
                &format!("deleted_post_{post_type}"),
                &both(id, &post_value),
            );
        }
    }
    wprs_hooks::do_action(ctx, "after_delete_post", &both(post, &post_value));
    Ok(())
}

/// This module's REST handlers (see `crate::handlers`).
pub(crate) fn handlers<C: RestContext + 'static>() -> Vec<crate::handlers::Handler<C>> {
    use crate::handlers::{DELETABLE, Handler};
    use crate::posts;
    vec![
        Handler::new(r"/wp/v2/posts/(?P<id>[\d]+)", DELETABLE, |ctx, c| {
            delete(ctx, &posts::POST, c.matched, c.args)
        }),
        Handler::new(r"/wp/v2/pages/(?P<id>[\d]+)", DELETABLE, |ctx, c| {
            delete(ctx, &posts::PAGE, c.matched, c.args)
        }),
        Handler::new(r"/wp/v2/blocks/(?P<id>[\d]+)", DELETABLE, |ctx, c| {
            delete(ctx, &posts::WP_BLOCK, c.matched, c.args)
        }),
        Handler::new(r"/wp/v2/navigation/(?P<id>[\d]+)", DELETABLE, |ctx, c| {
            delete(ctx, &posts::WP_NAVIGATION, c.matched, c.args)
        }),
    ]
}

/// The permission_callback of each endpoint.
pub(crate) fn permissions<C: RestContext>() -> Vec<crate::handlers::Permission<C>> {
    use crate::handlers::{DELETABLE, Permission};
    use crate::posts;
    vec![
        Permission::new(r"/wp/v2/posts/(?P<id>[\d]+)", DELETABLE, |ctx, c| {
            posts::write_permission(ctx, &posts::POST, c.matched, true)
        }),
        Permission::new(r"/wp/v2/pages/(?P<id>[\d]+)", DELETABLE, |ctx, c| {
            posts::write_permission(ctx, &posts::PAGE, c.matched, true)
        }),
        Permission::new(r"/wp/v2/blocks/(?P<id>[\d]+)", DELETABLE, |ctx, c| {
            posts::write_permission(ctx, &posts::WP_BLOCK, c.matched, true)
        }),
        Permission::new(r"/wp/v2/navigation/(?P<id>[\d]+)", DELETABLE, |ctx, c| {
            posts::write_permission(ctx, &posts::WP_NAVIGATION, c.matched, true)
        }),
    ]
}
