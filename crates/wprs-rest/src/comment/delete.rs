//! comment.php::wp_delete_comment( $id, true ) and wp_update_comment_count_now,
//! with the core callbacks on the hooks they fire (none write the database).
use crate::post_writes::{field, model_error};
use crate::{RestContext, RestError, require_unhooked, unsupported};
use wprs_db::Field;
use wprs_php::Value;

/// wp_transition_comment_status() names for a stored comment_approved.
fn status_name(approved: &[u8]) -> String {
    match approved {
        b"0" => "unapproved".into(),
        b"1" => "approved".into(),
        other => String::from_utf8_lossy(other).into_owned(),
    }
}

/// Refuses the hooks wp_delete_comment fires when a callback is attached.
pub(crate) fn delete_checks<C: RestContext>(
    ctx: &mut C,
    comment: &wprs_query::Row,
) -> Result<(), RestError> {
    let old = status_name(&field(comment, "comment_approved"));
    let kind = String::from_utf8_lossy(&field(comment, "comment_type")).into_owned();
    for hook in [
        "delete_comment".to_string(),
        "deleted_comment".to_string(),
        "clean_comment_cache".to_string(),
        "delete_comment_metadata".to_string(),
        "delete_comment_meta".to_string(),
        "deleted_comment_meta".to_string(),
        "wp_set_comment_status".to_string(),
        "transition_comment_status".to_string(),
        format!("comment_{old}_to_delete"),
        format!("comment_delete_{kind}"),
        "pre_wp_update_comment_count_now".to_string(),
        "wp_update_comment_count".to_string(),
        "edit_post".to_string(),
    ] {
        require_unhooked(ctx, &hook)?;
    }
    Ok(())
}

fn comment_row<C: RestContext>(ctx: &mut C, id: i64) -> Result<Option<wprs_query::Row>, RestError> {
    let prefix = ctx.table_prefix();
    Ok(ctx
        .query_rows(&format!(
            "SELECT * FROM {prefix}comments WHERE comment_ID = {id}"
        ))?
        .into_iter()
        .next())
}

/// wp_delete_comment( $id, true ). `count` is false while the caller defers
/// comment counting (wp_delete_post or wp_delete_attachment).
pub(crate) fn delete_comment<C: RestContext>(
    ctx: &mut C,
    id: i64,
    count: bool,
) -> Result<bool, RestError> {
    let Some(comment) = comment_row(ctx, id)? else {
        return Ok(false);
    };
    delete_checks(ctx, &comment)?;
    let prefix = ctx.table_prefix();
    let parent = Value::String(field(&comment, "comment_parent")).to_int();
    // `@since 7.2.0`: Delete a note's reactions rather than reparenting them.
    if field(&comment, "comment_type") == b"note" {
        let reaction_ids: Vec<i64> = ctx
            .query_column(&format!(
                "SELECT comment_ID FROM {prefix}comments \
                 WHERE comment_parent = {id} AND comment_type = 'reaction'"
            ))?
            .into_iter()
            .map(|v| Value::String(v).to_int())
            .collect();
        for reaction_id in reaction_ids {
            delete_comment(ctx, reaction_id, count)?;
        }
    }
    // Move children up a level.
    ctx.query_column(&format!(
        "UPDATE {prefix}comments SET comment_parent = {parent} WHERE comment_parent = {id}"
    ))?;
    ctx.query_column(&format!(
        "DELETE FROM {prefix}commentmeta WHERE comment_id = {id}"
    ))?;
    ctx.query_column(&format!(
        "DELETE FROM {prefix}comments WHERE comment_ID = {id}"
    ))?;
    wprs_query::cache::clean_comment_cache(ctx, &[id]);
    ctx.cache()
        .clean_meta_cache(wprs_cache::MetaGroup::Comment, id);
    let post_id = Value::String(field(&comment, "comment_post_ID")).to_int();
    if count && post_id != 0 && field(&comment, "comment_approved") == b"1" {
        update_comment_count_now(ctx, post_id)?;
    }
    Ok(true)
}

/// wp_delete_comment( $comment, true ).
pub fn force_delete_comment<C: RestContext>(ctx: &mut C, id: i64) -> Result<bool, RestError> {
    delete_comment(ctx, id, true)
}

/// wp_update_comment_count( $post_id ) outside deferred counting: false
/// for a zero ID or a missing post.
pub fn update_comment_count<C: RestContext>(ctx: &mut C, post_id: i64) -> Result<bool, RestError> {
    if post_id == 0 || crate::posts::get_post(ctx, post_id)?.is_none() {
        return Ok(false);
    }
    update_comment_count_now(ctx, post_id)?;
    Ok(true)
}

/// wp_update_comment_count_now( $post_id ).
pub(crate) fn update_comment_count_now<C: RestContext>(
    ctx: &mut C,
    post_id: i64,
) -> Result<(), RestError> {
    let Some(post) = crate::posts::get_post(ctx, post_id)? else {
        return Ok(());
    };
    let ty = String::from_utf8_lossy(&field(&post, "post_type")).into_owned();
    require_unhooked(ctx, &format!("edit_post_{ty}"))?;
    let prefix = ctx.table_prefix();
    let count = ctx
        .query_column(&format!("SELECT COUNT(*) FROM {prefix}comments WHERE comment_post_ID = {post_id} AND comment_approved = '1' AND comment_type NOT IN ( 'note', 'reaction' )"))?
        .into_iter()
        .next()
        .map(|n| Value::String(n).to_int())
        .unwrap_or(0);
    ctx.update_rows(
        "posts",
        &[("comment_count", Field::Int(count))],
        &[("ID", Field::Int(post_id))],
    )
    .map_err(model_error)?;
    Ok(())
}

/// wp_transition_comment_status() names for a requested or stored status.
fn transition_name(status: &[u8]) -> String {
    match status {
        b"0" | b"hold" => "unapproved".into(),
        b"1" | b"approve" => "approved".into(),
        other => String::from_utf8_lossy(other).into_owned(),
    }
}

fn comment_meta_hooks<C: RestContext>(ctx: &mut C) -> Result<(), RestError> {
    for hook in [
        "add_comment_metadata",
        "add_comment_meta",
        "added_comment_meta",
        "delete_comment_metadata",
        "delete_comment_meta",
        "deleted_comment_meta",
        "get_comment_metadata",
    ] {
        require_unhooked(ctx, hook)?;
    }
    Ok(())
}

fn delete_comment_meta<C: RestContext>(ctx: &mut C, id: i64, key: &str) -> Result<(), RestError> {
    let prefix = ctx.table_prefix();
    ctx.query_column(&format!(
        "DELETE FROM {prefix}commentmeta WHERE comment_id = {id} AND meta_key = '{key}'"
    ))?;
    Ok(())
}

fn add_comment_meta<C: RestContext>(
    ctx: &mut C,
    id: i64,
    key: &str,
    value: Vec<u8>,
) -> Result<(), RestError> {
    ctx.insert_row(
        "commentmeta",
        &[
            ("comment_id", Field::Int(id)),
            ("meta_key", Field::text(key)),
            ("meta_value", Field::Text(value)),
        ],
    )
    .map_err(model_error)?;
    Ok(())
}

/// get_comment_meta( $id, '_wp_trash_meta_status', true ) as a string.
fn trash_meta_status<C: RestContext>(ctx: &mut C, id: i64) -> Result<Vec<u8>, RestError> {
    let prefix = ctx.table_prefix();
    Ok(ctx
        .query_column(&format!("SELECT meta_value FROM {prefix}commentmeta WHERE comment_id = {id} AND meta_key = '_wp_trash_meta_status' ORDER BY meta_id LIMIT 1"))?
        .into_iter()
        .next()
        .unwrap_or_default())
}

/// wp_set_comment_status( $comment, $status ): false when the status is
/// unknown or the row did not change. Approving adds
/// wp_new_comment_notify_postauthor to the wp_set_comment_status action
/// (RestContext::comment_status_notify_check / comment_status_set).
pub fn set_comment_status<C: RestContext>(
    ctx: &mut C,
    id: i64,
    requested: &[u8],
) -> Result<bool, RestError> {
    let status: &[u8] = match requested {
        b"hold" | b"0" => b"0",
        b"approve" | b"1" => b"1",
        b"spam" => b"spam",
        b"trash" => b"trash",
        _ => return Ok(false),
    };
    let Some(old) = comment_row(ctx, id)? else {
        return Ok(false);
    };
    let kind = String::from_utf8_lossy(&field(&old, "comment_type")).into_owned();
    ctx.comment_status_notify_check(id, status, status == b"1")
        .map_err(RestError::Unsupported)?;
    let new_name = transition_name(requested);
    let old_name = transition_name(&field(&old, "comment_approved"));
    for hook in [
        "wp_set_comment_status".to_string(),
        "transition_comment_status".to_string(),
        "clean_comment_cache".to_string(),
        format!("comment_{old_name}_to_{new_name}"),
        format!("comment_{new_name}_{kind}"),
        "pre_wp_update_comment_count_now".to_string(),
        "wp_update_comment_count".to_string(),
        "edit_post".to_string(),
    ] {
        require_unhooked(ctx, &hook)?;
    }
    if field(&old, "comment_approved") == status {
        // $wpdb->update() changed no row.
        return Ok(false);
    }
    ctx.update_rows(
        "comments",
        &[("comment_approved", Field::Text(status.to_vec()))],
        &[("comment_ID", Field::Int(id))],
    )
    .map_err(model_error)?;
    // clean_comment_cache() clears this request's cache entry; then the
    // wp_set_comment_status action.
    wprs_query::cache::clean_comment_cache(ctx, &[id]);
    ctx.comment_status_set(id).map_err(RestError::Unsupported)?;
    let post_id = Value::String(field(&old, "comment_post_ID")).to_int();
    if post_id != 0 {
        update_comment_count_now(ctx, post_id)?;
    }
    Ok(true)
}

fn require_hooks<C: RestContext>(ctx: &mut C, hooks: &[&str]) -> Result<(), RestError> {
    comment_meta_hooks(ctx)?;
    for hook in hooks {
        require_unhooked(ctx, hook)?;
    }
    Ok(())
}

/// wp_trash_comment( $comment ) with EMPTY_TRASH_DAYS set.
pub fn trash_comment<C: RestContext>(ctx: &mut C, id: i64) -> Result<bool, RestError> {
    if ctx.unported_write_constant().is_some() {
        return unsupported("wp_trash_comment with a configured trash constant");
    }
    let Some(comment) = comment_row(ctx, id)? else {
        return Ok(false);
    };
    let is_top_note =
        field(&comment, "comment_type") == b"note" && field(&comment, "comment_parent") == b"0";
    require_hooks(ctx, &["trash_comment", "trashed_comment"])?;
    if is_top_note {
        // Pre-check hooks that trashing direct child notes may fire, so an
        // attached hook fails before writing the parent.
        for status in ["approved", "unapproved"] {
            require_unhooked(ctx, &format!("comment_{status}_to_trash"))?;
        }
    }
    if !set_comment_status(ctx, id, b"trash")? {
        return Ok(false);
    }
    delete_comment_meta(ctx, id, "_wp_trash_meta_status")?;
    delete_comment_meta(ctx, id, "_wp_trash_meta_time")?;
    add_comment_meta(
        ctx,
        id,
        "_wp_trash_meta_status",
        field(&comment, "comment_approved"),
    )?;
    let now = wprs_auth::cookie::AuthContext::now(ctx);
    add_comment_meta(ctx, id, "_wp_trash_meta_time", now.to_string().into_bytes())?;
    // `@since 7.2.0`: Trash a note's approved reactions with it.
    if field(&comment, "comment_type") == b"note" {
        let prefix = ctx.table_prefix();
        let reaction_ids: Vec<i64> = ctx
            .query_column(&format!(
                "SELECT comment_ID FROM {prefix}comments \
                 WHERE comment_approved = '1' \
                 AND comment_parent = {id} \
                 AND comment_type = 'reaction'"
            ))?
            .into_iter()
            .map(|v| Value::String(v).to_int())
            .collect();
        for reaction_id in reaction_ids {
            trash_comment(ctx, reaction_id)?;
        }
    }
    // For top-level 'note' type comments, also trash direct child notes
    // (WP_Comment::get_children(['fields' => 'ids', 'status' => 'all', 'type' => 'note'])).
    if is_top_note {
        let prefix = ctx.table_prefix();
        let children: Vec<i64> = ctx
            .query_column(&format!(
                "SELECT comment_ID FROM {prefix}comments \
                 WHERE ( comment_approved = '0' OR comment_approved = '1' ) \
                 AND comment_parent = {id} \
                 AND comment_type = 'note' \
                 ORDER BY comment_date_gmt DESC, comment_ID DESC"
            ))?
            .into_iter()
            .map(|v| Value::String(v).to_int())
            .collect();
        let mut success = true;
        for child_id in children {
            if !trash_comment(ctx, child_id)? {
                success = false;
            }
        }
        return Ok(success);
    }
    Ok(true)
}

/// wp_spam_comment( $comment ).
pub fn spam_comment<C: RestContext>(ctx: &mut C, id: i64) -> Result<bool, RestError> {
    let Some(comment) = comment_row(ctx, id)? else {
        return Ok(false);
    };
    require_hooks(ctx, &["spam_comment", "spammed_comment"])?;
    if !set_comment_status(ctx, id, b"spam")? {
        return Ok(false);
    }
    delete_comment_meta(ctx, id, "_wp_trash_meta_status")?;
    delete_comment_meta(ctx, id, "_wp_trash_meta_time")?;
    add_comment_meta(
        ctx,
        id,
        "_wp_trash_meta_status",
        field(&comment, "comment_approved"),
    )?;
    let now = wprs_auth::cookie::AuthContext::now(ctx);
    add_comment_meta(ctx, id, "_wp_trash_meta_time", now.to_string().into_bytes())?;
    Ok(true)
}

/// wp_untrash_comment( $comment ) and wp_unspam_comment( $comment ): back to
/// the stored status, or held when none was stored.
fn restore_comment<C: RestContext>(
    ctx: &mut C,
    id: i64,
    hooks: &[&str],
) -> Result<bool, RestError> {
    if comment_row(ctx, id)?.is_none() {
        return Ok(false);
    }
    require_hooks(ctx, hooks)?;
    let mut status = trash_meta_status(ctx, id)?;
    if status.is_empty() || status == b"0" {
        status = b"0".to_vec();
    }
    if !set_comment_status(ctx, id, &status)? {
        return Ok(false);
    }
    delete_comment_meta(ctx, id, "_wp_trash_meta_time")?;
    delete_comment_meta(ctx, id, "_wp_trash_meta_status")?;
    Ok(true)
}

pub fn untrash_comment<C: RestContext>(ctx: &mut C, id: i64) -> Result<bool, RestError> {
    restore_comment(ctx, id, &["untrash_comment", "untrashed_comment"])
}

pub fn unspam_comment<C: RestContext>(ctx: &mut C, id: i64) -> Result<bool, RestError> {
    restore_comment(ctx, id, &["unspam_comment", "unspammed_comment"])
}

/// wp_delete_comment( $comment ): trashes unless already in the trash or spam.
pub fn delete_or_trash_comment<C: RestContext>(ctx: &mut C, id: i64) -> Result<bool, RestError> {
    let Some(comment) = comment_row(ctx, id)? else {
        return Ok(false);
    };
    if ctx.unported_write_constant().is_some() {
        return unsupported("wp_delete_comment with a configured trash constant");
    }
    if !matches!(
        field(&comment, "comment_approved").as_slice(),
        b"trash" | b"spam"
    ) {
        return trash_comment(ctx, id);
    }
    delete_comment(ctx, id, true)
}
