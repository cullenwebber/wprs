//! Native SCF admin screens for Post Types (`acf-post-type`),
//! Taxonomies (`acf-taxonomy`), and UI Options Pages (`acf-ui-options-page`).

use super::{qint, qstr, scf_admin_head};
use crate::includes::acf_internal_post_type_functions::{
    acf_delete_internal_post_type, acf_duplicate_internal_post_type, acf_get_internal_post_type,
    acf_get_internal_post_type_posts, acf_trash_internal_post_type, acf_untrash_internal_post_type,
    acf_update_internal_post_type, acf_update_internal_post_type_active_status,
};
use crate::includes::render::esc;
use crate::wp::php::{self, Value, s};
use crate::wp::{ScfContext, db};
use wprs_sdk::{AdminPageRequest, AdminPageResponse};

fn labels_for(post_type: &str) -> (&'static str, &'static str, &'static str) {
    match post_type {
        "acf-post-type" => ("Post Types", "Post Type", "post_type"),
        "acf-taxonomy" => ("Taxonomies", "Taxonomy", "taxonomy"),
        "acf-ui-options-page" => ("Options Pages", "Options Page", "menu_slug"),
        _ => ("Items", "Item", "key"),
    }
}

/// List screen for `acf-post-type`, `acf-taxonomy`, `acf-ui-options-page`.
pub fn handle_list<C: ScfContext>(
    cx: &mut C,
    req: &AdminPageRequest,
    post_type: &str,
) -> AdminPageResponse {
    let (plural, singular, slug_col) = labels_for(post_type);
    let action = qstr(&req.query, "acf_action");
    if !action.is_empty() {
        let nonce = qstr(&req.query, "_wpnonce");
        if !cx.host_verify_nonce(&nonce, "acf_ipt_action") {
            return AdminPageResponse::Error {
                status: 403,
                message: "Security check failed.".into(),
            };
        }
        let id = qint(&req.query, "post");
        let notice = match action.as_str() {
            "duplicate" if id > 0 => {
                acf_duplicate_internal_post_type(cx, &Value::Int(id), 0, post_type);
                "duplicated"
            }
            "activate" if id > 0 => {
                acf_update_internal_post_type_active_status(cx, &Value::Int(id), true, post_type);
                "activated"
            }
            "deactivate" if id > 0 => {
                acf_update_internal_post_type_active_status(cx, &Value::Int(id), false, post_type);
                "deactivated"
            }
            "trash" if id > 0 => {
                acf_trash_internal_post_type(cx, &Value::Int(id), post_type);
                "trashed"
            }
            "untrash" if id > 0 => {
                acf_untrash_internal_post_type(cx, &Value::Int(id), post_type);
                "restored"
            }
            "delete" if id > 0 => {
                acf_delete_internal_post_type(cx, &Value::Int(id), post_type);
                "deleted"
            }
            _ => "",
        };
        let dest = cx.host_admin_url(&format!(
            "edit.php?post_type={post_type}&acf_notice={notice}"
        ));
        return AdminPageResponse::Redirect(dest);
    }

    let items = php::values(&acf_get_internal_post_type_posts(
        cx,
        post_type,
        &php::empty_array(),
    ));
    let trashed = db::rows(
        cx,
        &format!(
            "SELECT ID, post_title, post_name FROM {} WHERE post_type = {} AND post_status = 'trash' ORDER BY ID DESC",
            db::table(cx, "posts"),
            db::quote(cx, post_type)
        ),
    );
    let status_filter = qstr(&req.query, "post_status");
    let list_base = cx.host_admin_url(&format!("edit.php?post_type={post_type}"));
    let add_new = cx.host_admin_url(&format!("post-new.php?post_type={post_type}"));
    let nonce = cx.host_create_nonce("acf_ipt_action");

    let mut rows_html = String::new();
    if status_filter == "trash" {
        for r in &trashed {
            let id = db::col(r, "ID");
            let title = db::col(r, "post_title");
            let key = db::col(r, "post_name").replace("__trashed", "");
            let restore_url = format!("{list_base}&acf_action=untrash&post={id}&_wpnonce={nonce}");
            let del_url = format!("{list_base}&acf_action=delete&post={id}&_wpnonce={nonce}");
            rows_html.push_str(&format!(
                "<tr><td><strong>{}</strong><div class=\"row-actions\"><a href=\"{}\">Restore</a> | <a href=\"{}\" class=\"submitdelete\">Delete Permanently</a></div></td><td><code>{}</code></td><td>Trash</td></tr>",
                esc(&title),
                esc(&restore_url),
                esc(&del_url),
                esc(&key),
            ));
        }
    } else {
        for item in &items {
            let id = php::at(item, "ID").to_int();
            if id <= 0 {
                continue;
            }
            let title = php::at_str(item, "title");
            let slug_val = php::at_str(item, slug_col);
            let active = !php::empty_at(item, "active");
            let edit_url = cx.host_admin_url(&format!("post.php?post={id}&action=edit"));
            let dup_url = format!("{list_base}&acf_action=duplicate&post={id}&_wpnonce={nonce}");
            let toggle_act = if active { "deactivate" } else { "activate" };
            let toggle_lbl = if active { "Deactivate" } else { "Activate" };
            let toggle_url =
                format!("{list_base}&acf_action={toggle_act}&post={id}&_wpnonce={nonce}");
            let trash_url = format!("{list_base}&acf_action=trash&post={id}&_wpnonce={nonce}");
            let extra_link = if post_type == "acf-ui-options-page" && active && !slug_val.is_empty()
            {
                let open_url = cx.host_admin_url(&format!("admin.php?page={slug_val}"));
                format!(" | <a href=\"{}\">Open Options Page</a>", esc(&open_url))
            } else {
                String::new()
            };
            rows_html.push_str(&format!(
                "<tr><td><strong><a href=\"{}\">{}</a></strong><div class=\"row-actions\"><a href=\"{}\">Edit</a> | <a href=\"{}\">Duplicate</a> | <a href=\"{}\">{toggle_lbl}</a> | <a href=\"{}\" class=\"submitdelete\">Trash</a>{extra_link}</div></td><td><code>{}</code></td><td>{}</td></tr>",
                esc(&edit_url),
                esc(&title),
                esc(&edit_url),
                esc(&dup_url),
                esc(&toggle_url),
                esc(&trash_url),
                esc(&slug_val),
                if active { "Active" } else { "Inactive" },
            ));
        }
    }
    if rows_html.is_empty() {
        rows_html = format!(
            "<tr><td colspan=\"3\">No {plural} found. <a href=\"{}\">Add New {singular}</a>.</td></tr>",
            esc(&add_new)
        );
    }

    let head = scf_admin_head(cx, plural, Some(&add_new), "Add New");
    let notice = if !qstr(&req.query, "acf_notice").is_empty() {
        format!(
            "<div class=\"notice notice-success is-dismissible\"><p>{singular} updated.</p></div>"
        )
    } else {
        String::new()
    };

    let html = format!(
        "{head}<div class=\"wrap acf-admin-wrap\">{notice}\
        <ul class=\"subsubsub\">\
            <li><a href=\"{}\"{}>All <span class=\"count\">({})</span></a> |</li>\
            <li><a href=\"{}&post_status=trash\"{}>Trash <span class=\"count\">({})</span></a></li>\
        </ul>\
        <div class=\"scf-table-wrap\"><table class=\"wp-list-table widefat fixed striped\">\
            <thead><tr><th>Title</th><th>Key / Slug</th><th>Status</th></tr></thead>\
            <tbody>{rows_html}</tbody>\
        </table></div></div>",
        esc(&list_base),
        if status_filter.is_empty() {
            " class=\"current\""
        } else {
            ""
        },
        items.len(),
        esc(&list_base),
        if status_filter == "trash" {
            " class=\"current\""
        } else {
            ""
        },
        trashed.len(),
    );
    AdminPageResponse::Html(html)
}

/// Add New / Edit screen for `acf-post-type`, `acf-taxonomy`, `acf-ui-options-page`.
pub fn handle_editor<C: ScfContext>(
    cx: &mut C,
    req: &AdminPageRequest,
    post_type: &str,
    is_new: bool,
) -> AdminPageResponse {
    let (_, singular, slug_col) = labels_for(post_type);
    if req.method == "POST" {
        let nonce = qstr(&req.post, "_acf_ipt_nonce");
        if !cx.host_verify_nonce(&nonce, "acf_save_ipt") {
            return AdminPageResponse::Error {
                status: 403,
                message: "Security check failed.".into(),
            };
        }
        let id = qint(&req.post, "post_ID");
        let mut item = if id > 0 {
            let existing = acf_get_internal_post_type(cx, &Value::Int(id), post_type);
            if existing.to_bool() {
                existing
            } else {
                php::empty_array()
            }
        } else {
            php::empty_array()
        };
        let title = qstr(&req.post, "title");
        let slug_val = qstr(&req.post, slug_col);
        php::set(&mut item, "ID", Value::Int(id));
        php::set(&mut item, "title", s(&title));
        php::set(&mut item, slug_col, s(&slug_val));
        php::set(
            &mut item,
            "active",
            Value::Bool(!qstr(&req.post, "active").is_empty()),
        );
        php::set(&mut item, "description", s(&qstr(&req.post, "description")));
        match post_type {
            "acf-post-type" => {
                php::set(
                    &mut item,
                    "public",
                    Value::Bool(!qstr(&req.post, "public").is_empty()),
                );
                php::set(
                    &mut item,
                    "hierarchical",
                    Value::Bool(!qstr(&req.post, "hierarchical").is_empty()),
                );
                php::set(
                    &mut item,
                    "show_in_rest",
                    Value::Bool(!qstr(&req.post, "show_in_rest").is_empty()),
                );
                php::set(
                    &mut item,
                    "labels",
                    php::assoc([
                        ("name", s(&title)),
                        ("singular_name", s(&qstr(&req.post, "singular_name"))),
                    ]),
                );
            }
            "acf-taxonomy" => {
                php::set(
                    &mut item,
                    "public",
                    Value::Bool(!qstr(&req.post, "public").is_empty()),
                );
                php::set(
                    &mut item,
                    "hierarchical",
                    Value::Bool(!qstr(&req.post, "hierarchical").is_empty()),
                );
                let obj = qstr(&req.post, "object_type");
                let types: Vec<Value> = obj
                    .split(',')
                    .map(str::trim)
                    .filter(|x| !x.is_empty())
                    .map(s)
                    .collect();
                php::set(&mut item, "object_type", php::list(types));
            }
            "acf-ui-options-page" => {
                php::set(&mut item, "page_title", s(&title));
                php::set(&mut item, "menu_title", s(&qstr(&req.post, "menu_title")));
                php::set(&mut item, "parent_slug", s(&qstr(&req.post, "parent_slug")));
                php::set(&mut item, "post_id", s(&qstr(&req.post, "options_post_id")));
                php::set(&mut item, "capability", s(&qstr(&req.post, "capability")));
            }
            _ => {}
        }
        let saved = acf_update_internal_post_type(cx, item, post_type);
        let saved_id = php::at(&saved, "ID").to_int();
        let dest = cx.host_admin_url(&format!("post.php?post={saved_id}&action=edit&message=1"));
        return AdminPageResponse::Redirect(dest);
    }

    let id = if is_new { 0 } else { qint(&req.query, "post") };
    let item = if id > 0 {
        acf_get_internal_post_type(cx, &Value::Int(id), post_type)
    } else {
        php::assoc([
            ("active", Value::Bool(true)),
            ("public", Value::Bool(true)),
            ("show_in_rest", Value::Bool(true)),
        ])
    };
    let title = php::at_str(&item, "title");
    let slug_val = php::at_str(&item, slug_col);
    let active = !php::empty_at(&item, "active");
    let desc = php::at_str(&item, "description");
    let nonce = cx.host_create_nonce("acf_save_ipt");
    let action_url = if id > 0 {
        cx.host_admin_url(&format!("post.php?post={id}&action=edit"))
    } else {
        cx.host_admin_url(&format!("post-new.php?post_type={post_type}"))
    };
    let heading = if id > 0 {
        format!("Edit {singular}")
    } else {
        format!("Add New {singular}")
    };
    let head = scf_admin_head(cx, &heading, None, "");
    let notice = if qstr(&req.query, "message") == "1" {
        format!(
            "<div class=\"notice notice-success is-dismissible\"><p>{singular} saved.</p></div>"
        )
    } else {
        String::new()
    };

    let extra_rows = match post_type {
        "acf-post-type" => {
            let sing = php::at_str(&php::at(&item, "labels"), "singular_name");
            let public = !php::empty_at(&item, "public");
            let hier = !php::empty_at(&item, "hierarchical");
            let rest = !php::empty_at(&item, "show_in_rest");
            format!(
                "<tr><th>Singular Label</th><td><input type=\"text\" name=\"singular_name\" value=\"{}\" class=\"regular-text\" /></td></tr>\
                <tr><th>Public</th><td><label><input type=\"checkbox\" name=\"public\" value=\"1\"{} /> Public</label></td></tr>\
                <tr><th>Hierarchical</th><td><label><input type=\"checkbox\" name=\"hierarchical\" value=\"1\"{} /> Hierarchical</label></td></tr>\
                <tr><th>Show in REST API</th><td><label><input type=\"checkbox\" name=\"show_in_rest\" value=\"1\"{} /> Show in REST API</label></td></tr>",
                esc(&sing),
                if public { " checked" } else { "" },
                if hier { " checked" } else { "" },
                if rest { " checked" } else { "" },
            )
        }
        "acf-taxonomy" => {
            let obj = php::values(&php::at(&item, "object_type"))
                .iter()
                .map(php::str_of)
                .collect::<Vec<_>>()
                .join(", ");
            let obj = if obj.is_empty() { "post".into() } else { obj };
            let public = !php::empty_at(&item, "public");
            let hier = !php::empty_at(&item, "hierarchical");
            format!(
                "<tr><th>Post Types (comma-separated)</th><td><input type=\"text\" name=\"object_type\" value=\"{}\" class=\"regular-text\" /></td></tr>\
                <tr><th>Public</th><td><label><input type=\"checkbox\" name=\"public\" value=\"1\"{} /> Public</label></td></tr>\
                <tr><th>Hierarchical</th><td><label><input type=\"checkbox\" name=\"hierarchical\" value=\"1\"{} /> Hierarchical</label></td></tr>",
                esc(&obj),
                if public { " checked" } else { "" },
                if hier { " checked" } else { "" },
            )
        }
        "acf-ui-options-page" => {
            let menu_title = php::at_str(&item, "menu_title");
            let parent_slug = php::at_str(&item, "parent_slug");
            let op_pid = {
                let p = php::at_str(&item, "post_id");
                if p.is_empty() { "options".into() } else { p }
            };
            let cap = {
                let c = php::at_str(&item, "capability");
                if c.is_empty() { "edit_posts".into() } else { c }
            };
            format!(
                "<tr><th>Menu Title</th><td><input type=\"text\" name=\"menu_title\" value=\"{}\" class=\"regular-text\" /></td></tr>\
                <tr><th>Parent Menu Slug</th><td><input type=\"text\" name=\"parent_slug\" value=\"{}\" placeholder=\"none (top-level)\" class=\"regular-text\" /></td></tr>\
                <tr><th>Options Post ID</th><td><input type=\"text\" name=\"options_post_id\" value=\"{}\" class=\"regular-text\" /></td></tr>\
                <tr><th>Capability</th><td><input type=\"text\" name=\"capability\" value=\"{}\" class=\"regular-text\" /></td></tr>",
                esc(&menu_title),
                esc(&parent_slug),
                esc(&op_pid),
                esc(&cap),
            )
        }
        _ => String::new(),
    };

    let html = format!(
        "{head}<div class=\"wrap acf-admin-wrap\">{notice}\
        <form method=\"post\" action=\"{}\">\
        <input type=\"hidden\" name=\"post_type\" value=\"{}\" />\
        <input type=\"hidden\" name=\"post_ID\" value=\"{id}\" />\
        <input type=\"hidden\" name=\"_acf_ipt_nonce\" value=\"{}\" />\
        <table class=\"form-table\">\
            <tr><th>Title / Plural Label</th><td><input type=\"text\" name=\"title\" value=\"{}\" class=\"regular-text\" required /></td></tr>\
            <tr><th>Key / Slug ({slug_col})</th><td><input type=\"text\" name=\"{slug_col}\" value=\"{}\" class=\"regular-text\" required /></td></tr>\
            {extra_rows}\
            <tr><th>Description</th><td><textarea name=\"description\" rows=\"3\" class=\"large-text\">{}</textarea></td></tr>\
            <tr><th>Active</th><td><label><input type=\"checkbox\" name=\"active\" value=\"1\"{} /> Active</label></td></tr>\
        </table>\
        <p class=\"submit\"><button type=\"submit\" class=\"button button-primary button-large\">Save Changes</button></p>\
        </form></div>",
        esc(&action_url),
        esc(post_type),
        esc(&nonce),
        esc(&title),
        esc(&slug_val),
        esc(&desc),
        if active { " checked" } else { "" },
    );
    AdminPageResponse::Html(html)
}
