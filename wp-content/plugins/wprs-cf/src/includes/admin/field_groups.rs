//! Native SCF Field Groups list (`edit.php?post_type=acf-field-group`) and
//! Field Group Editor (`post-new.php?post_type=acf-field-group`, `post.php?post=<id>&action=edit`).

use super::{qint, qstr, scf_admin_head};
use crate::includes::acf_field_functions::{acf_delete_field, acf_get_fields, acf_update_field};
use crate::includes::acf_field_group_functions::{
    acf_delete_field_group, acf_duplicate_field_group, acf_get_field_group, acf_get_field_groups,
    acf_import_field_group, acf_trash_field_group, acf_untrash_field_group, acf_update_field_group,
    acf_update_field_group_active_status,
};
use crate::includes::fields::acf_get_grouped_field_types;
use crate::includes::local_json;
use crate::includes::locations::acf_get_location_rule_types;
use crate::includes::render::{FIELD_SETTINGS_TABS, esc};
use crate::wp::php::{self, Value, s};
use crate::wp::{ScfContext, db};
use wprs_sdk::{AdminPageRequest, AdminPageResponse};

/// List screen: `edit.php?post_type=acf-field-group`.
pub fn handle_list<C: ScfContext>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    // Handle quick row actions (duplicate, activate, deactivate, trash, untrash, delete, sync).
    let action = qstr(&req.query, "acf_action");
    if !action.is_empty() {
        let nonce = qstr(&req.query, "_wpnonce");
        if !cx.host_verify_nonce(&nonce, "acf_fg_action") {
            return AdminPageResponse::Error {
                status: 403,
                message: "Security check failed.".into(),
            };
        }
        let id = qint(&req.query, "post");
        let notice = match action.as_str() {
            "duplicate" if id > 0 => {
                acf_duplicate_field_group(cx, &Value::Int(id), 0);
                "duplicated"
            }
            "activate" if id > 0 => {
                acf_update_field_group_active_status(cx, &Value::Int(id), true);
                "activated"
            }
            "deactivate" if id > 0 => {
                acf_update_field_group_active_status(cx, &Value::Int(id), false);
                "deactivated"
            }
            "trash" if id > 0 => {
                acf_trash_field_group(cx, &Value::Int(id));
                "trashed"
            }
            "untrash" if id > 0 => {
                acf_untrash_field_group(cx, &Value::Int(id));
                "restored"
            }
            "delete" if id > 0 => {
                acf_delete_field_group(cx, &Value::Int(id));
                "deleted"
            }
            "sync" => {
                let key = qstr(&req.query, "key");
                let files = local_json::scan_field_groups(cx);
                let file = php::at_str(&files, &key);
                if !file.is_empty()
                    && let Ok(raw) = std::fs::read_to_string(&file)
                    && let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&raw)
                {
                    let val = crate::legacy::integrations::json_to_php(&parsed);
                    acf_import_field_group(cx, val);
                }
                "synced"
            }
            _ => "",
        };
        let dest = cx.host_admin_url(&format!(
            "edit.php?post_type=acf-field-group&acf_notice={notice}"
        ));
        return AdminPageResponse::Redirect(dest);
    }

    let status_filter = qstr(&req.query, "post_status");
    let notice = match qstr(&req.query, "acf_notice").as_str() {
        "saved" => {
            "<div class=\"notice notice-success is-dismissible\"><p>Field group saved.</p></div>"
        }
        "duplicated" => {
            "<div class=\"notice notice-success is-dismissible\"><p>Field group duplicated.</p></div>"
        }
        "activated" => {
            "<div class=\"notice notice-success is-dismissible\"><p>Field group activated.</p></div>"
        }
        "deactivated" => {
            "<div class=\"notice notice-success is-dismissible\"><p>Field group deactivated.</p></div>"
        }
        "trashed" => {
            "<div class=\"notice notice-success is-dismissible\"><p>Field group moved to the Trash.</p></div>"
        }
        "restored" => {
            "<div class=\"notice notice-success is-dismissible\"><p>Field group restored from the Trash.</p></div>"
        }
        "deleted" => {
            "<div class=\"notice notice-success is-dismissible\"><p>Field group permanently deleted.</p></div>"
        }
        "synced" => {
            "<div class=\"notice notice-success is-dismissible\"><p>Field group synchronized from Local JSON.</p></div>"
        }
        _ => "",
    };

    let all_groups = php::values(&acf_get_field_groups(cx, &php::empty_array()));
    let trashed_rows = db::rows(
        cx,
        &format!(
            "SELECT ID, post_title, post_name, post_excerpt FROM {} WHERE post_type = 'acf-field-group' AND post_status = 'trash' ORDER BY ID DESC",
            db::table(cx, "posts")
        ),
    );
    let json_files = local_json::scan_field_groups(cx);
    let sync_count = php::as_array(&json_files).len();

    let active_count = all_groups
        .iter()
        .filter(|g| !php::empty_at(g, "active") && php::at(g, "ID").to_int() > 0)
        .count();
    let inactive_count = all_groups
        .iter()
        .filter(|g| php::empty_at(g, "active") && php::at(g, "ID").to_int() > 0)
        .count();
    let db_count = active_count + inactive_count;
    let trash_count = trashed_rows.len();

    let nonce = cx.host_create_nonce("acf_fg_action");
    let add_new = cx.host_admin_url("post-new.php?post_type=acf-field-group");
    let list_base = cx.host_admin_url("edit.php?post_type=acf-field-group");

    let mut rows_html = String::new();
    if status_filter == "trash" {
        for r in &trashed_rows {
            let id = db::col(r, "ID");
            let title = db::col(r, "post_title");
            let key = db::col(r, "post_name").replace("__trashed", "");
            let restore_url = format!("{list_base}&acf_action=untrash&post={id}&_wpnonce={nonce}");
            let delete_url = format!("{list_base}&acf_action=delete&post={id}&_wpnonce={nonce}");
            rows_html.push_str(&format!(
                "<tr><td><strong>{}</strong><div class=\"row-actions\"><span class=\"untrash\"><a href=\"{}\">Restore</a> | </span><span class=\"delete\"><a href=\"{}\" class=\"submitdelete\">Delete Permanently</a></span></div></td><td>—</td><td><code>{}</code></td><td>—</td><td>0</td><td>Trash</td></tr>",
                esc(&title),
                esc(&restore_url),
                esc(&delete_url),
                esc(&key),
            ));
        }
    } else if status_filter == "sync" {
        for (k, fval) in php::as_array(&json_files).iter() {
            let key = match k {
                php::Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                php::Key::Int(n) => n.to_string(),
            };
            let path = php::str_of(fval);
            let sync_url = format!(
                "{list_base}&acf_action=sync&key={}&_wpnonce={nonce}",
                esc(&key)
            );
            rows_html.push_str(&format!(
                "<tr><td><strong>{}</strong><div class=\"row-actions\"><span class=\"sync\"><a href=\"{}\">Sync available</a></span></div></td><td>{}</td><td><code>{}</code></td><td>—</td><td>—</td><td>Local JSON</td></tr>",
                esc(&key),
                esc(&sync_url),
                esc(&path),
                esc(&key),
            ));
        }
    } else {
        for g in &all_groups {
            let id = php::at(g, "ID").to_int();
            if id <= 0 {
                continue;
            }
            let active = !php::empty_at(g, "active");
            if status_filter == "publish" && !active {
                continue;
            }
            if status_filter == "acf-disabled" && active {
                continue;
            }
            let title = php::at_str(g, "title");
            let desc = php::at_str(g, "description");
            let key = php::at_str(g, "key");
            let field_count = php::values(&acf_get_fields(cx, g)).len();
            let loc_summary = summarize_locations(&php::at(g, "location"));
            let edit_url = cx.host_admin_url(&format!("post.php?post={id}&action=edit"));
            let dup_url = format!("{list_base}&acf_action=duplicate&post={id}&_wpnonce={nonce}");
            let toggle_act = if active { "deactivate" } else { "activate" };
            let toggle_lbl = if active { "Deactivate" } else { "Activate" };
            let toggle_url =
                format!("{list_base}&acf_action={toggle_act}&post={id}&_wpnonce={nonce}");
            let trash_url = format!("{list_base}&acf_action=trash&post={id}&_wpnonce={nonce}");
            let badge = if active {
                "<span class=\"acf-status-active\" style=\"color:#008a20;font-weight:600;\">Active</span>"
            } else {
                "<span class=\"acf-status-inactive\" style=\"color:#646970;\">Inactive</span>"
            };
            rows_html.push_str(&format!(
                "<tr id=\"post-{id}\">\
                <td class=\"title column-title has-row-actions column-primary\">\
                    <strong><a class=\"row-title\" href=\"{}\">{}</a></strong>\
                    <div class=\"row-actions\">\
                        <span class=\"edit\"><a href=\"{}\">Edit</a> | </span>\
                        <span class=\"acf-duplicate-field-group\"><a href=\"{}\">Duplicate</a> | </span>\
                        <span class=\"acf-toggle\"><a href=\"{}\">{toggle_lbl}</a> | </span>\
                        <span class=\"trash\"><a href=\"{}\" class=\"submitdelete\">Trash</a></span>\
                    </div>\
                </td>\
                <td>{}</td>\
                <td><code>{}</code></td>\
                <td>{}</td>\
                <td>{field_count}</td>\
                <td>{badge}</td>\
                </tr>",
                esc(&edit_url),
                esc(&title),
                esc(&edit_url),
                esc(&dup_url),
                esc(&toggle_url),
                esc(&trash_url),
                esc(&desc),
                esc(&key),
                esc(&loc_summary),
            ));
        }
    }

    if rows_html.is_empty() {
        rows_html = format!(
            "<tr><td colspan=\"6\">No field groups found. <a href=\"{}\">Add New Field Group</a>.</td></tr>",
            esc(&add_new)
        );
    }

    let head = scf_admin_head(cx, "Field Groups", Some(&add_new), "Add New");
    let sync_tab = if sync_count > 0 {
        format!(
            " | <li class=\"sync\"><a href=\"{}&post_status=sync\">Sync available <span class=\"count\">({sync_count})</span></a></li>",
            esc(&list_base)
        )
    } else {
        String::new()
    };

    let html = format!(
        "{head}<div class=\"wrap acf-admin-wrap\">\
        {notice}\
        <ul class=\"subsubsub\">\
            <li class=\"all\"><a href=\"{}\"{}>All <span class=\"count\">({db_count})</span></a> |</li>\
            <li class=\"publish\"><a href=\"{}&post_status=publish\"{}>Active <span class=\"count\">({active_count})</span></a> |</li>\
            <li class=\"acf-disabled\"><a href=\"{}&post_status=acf-disabled\"{}>Inactive <span class=\"count\">({inactive_count})</span></a> |</li>\
            <li class=\"trash\"><a href=\"{}&post_status=trash\"{}>Trash <span class=\"count\">({trash_count})</span></a></li>\
            {sync_tab}\
        </ul>\
        <div class=\"scf-table-wrap\"><table class=\"wp-list-table widefat fixed striped table-view-list posts\">\
            <thead><tr>\
                <th scope=\"col\" class=\"manage-column column-title column-primary\">Title</th>\
                <th scope=\"col\" class=\"manage-column\">Description</th>\
                <th scope=\"col\" class=\"manage-column\">Key</th>\
                <th scope=\"col\" class=\"manage-column\">Location</th>\
                <th scope=\"col\" class=\"manage-column\">Fields</th>\
                <th scope=\"col\" class=\"manage-column\">Status</th>\
            </tr></thead>\
            <tbody id=\"the-list\">{rows_html}</tbody>\
        </table></div>\
        </div>",
        esc(&list_base),
        if status_filter.is_empty() {
            " class=\"current\""
        } else {
            ""
        },
        esc(&list_base),
        if status_filter == "publish" {
            " class=\"current\""
        } else {
            ""
        },
        esc(&list_base),
        if status_filter == "acf-disabled" {
            " class=\"current\""
        } else {
            ""
        },
        esc(&list_base),
        if status_filter == "trash" {
            " class=\"current\""
        } else {
            ""
        },
    );
    AdminPageResponse::Html(html)
}

/// Native SCF Field Group Editor (`post-new.php?post_type=acf-field-group` & `post.php?post=<id>&action=edit`).
pub fn handle_editor<C: ScfContext>(
    cx: &mut C,
    req: &AdminPageRequest,
    is_new: bool,
) -> AdminPageResponse {
    if req.method == "POST" {
        return save_field_group_post(cx, req);
    }

    let post_id = if is_new { 0 } else { qint(&req.query, "post") };
    let group = if post_id > 0 {
        let g = acf_get_field_group(cx, &Value::Int(post_id));
        if g.to_bool() { g } else { default_new_group() }
    } else {
        default_new_group()
    };
    let fields = if post_id > 0 {
        php::values(&acf_get_fields(cx, &group))
    } else {
        Vec::new()
    };

    let title = php::at_str(&group, "title");
    let key = php::at_str(&group, "key");
    let active = !php::empty_at(&group, "active");
    let show_in_rest = !php::empty_at(&group, "show_in_rest");
    let position = {
        let p = php::at_str(&group, "position");
        if p.is_empty() { "normal".into() } else { p }
    };
    let style = {
        let st = php::at_str(&group, "style");
        if st.is_empty() { "default".into() } else { st }
    };
    let label_placement = {
        let lp = php::at_str(&group, "label_placement");
        if lp.is_empty() { "top".into() } else { lp }
    };
    let instruction_placement = {
        let ip = php::at_str(&group, "instruction_placement");
        if ip.is_empty() { "label".into() } else { ip }
    };
    let menu_order = php::at(&group, "menu_order").to_int();
    let description = php::at_str(&group, "description");
    let display_title = php::at_str(&group, "display_title");
    let enable_abilities = !php::empty_at(&group, "enable_acf_abilities");
    let ai_description = php::at_str(&group, "ai_description");

    let all_types = acf_get_grouped_field_types(cx);
    let type_options_html = render_type_options(&all_types, "text");
    let rule_types = acf_get_location_rule_types(cx);
    let rule_param_options = render_location_param_options(&rule_types, "post_type");

    let mut fields_html = String::new();
    for (idx, f) in fields.iter().enumerate() {
        fields_html.push_str(&render_field_editor_card(idx, f, &all_types));
    }

    let locations_html = render_location_groups(&php::at(&group, "location"), &rule_types);
    let nonce = cx.host_create_nonce("acf_save_field_group");
    let form_action = if post_id > 0 {
        cx.host_admin_url(&format!("post.php?post={post_id}&action=edit"))
    } else {
        cx.host_admin_url("post-new.php?post_type=acf-field-group")
    };
    let page_heading = if is_new || post_id == 0 {
        "Add New Field Group"
    } else {
        "Edit Field Group"
    };
    let head = scf_admin_head(cx, page_heading, None, "");
    let saved_notice = if qstr(&req.query, "message") == "1" {
        "<div class=\"notice notice-success is-dismissible\"><p>Field group saved.</p></div>"
    } else {
        ""
    };

    let html = format!(
        "{head}<div class=\"wrap acf-field-group-editor\">\
        {saved_notice}\
        <form id=\"post\" method=\"post\" action=\"{}\">\
        <input type=\"hidden\" name=\"post_type\" value=\"acf-field-group\" />\
        <input type=\"hidden\" name=\"post_ID\" value=\"{post_id}\" />\
        <input type=\"hidden\" name=\"acf_field_group[ID]\" value=\"{post_id}\" />\
        <input type=\"hidden\" name=\"acf_field_group[key]\" value=\"{}\" />\
        <input type=\"hidden\" name=\"_acf_fg_nonce\" value=\"{}\" />\
        <div id=\"titlediv\" class=\"scf-titlediv\">\
            <input type=\"text\" name=\"post_title\" id=\"title\" value=\"{}\" placeholder=\"Field Group Title\" required />\
            <button type=\"submit\" class=\"button button-primary button-large acf-btn\">Save Changes</button>\
        </div>\
        <div class=\"postbox\" id=\"acf-field-group-fields\">\
            <div class=\"postbox-header\">\
                <h2 class=\"hndle\">Fields (<span id=\"scf-field-count\">{}</span>)</h2>\
                <button type=\"button\" id=\"scf-add-field-top\" class=\"button button-primary add-field\">+ Add Field</button>\
            </div>\
            <div class=\"inside\">\
                <div id=\"scf-field-list\" class=\"acf-field-list\">{fields_html}</div>\
                <p style=\"margin-top:12px;\"><button type=\"button\" id=\"scf-add-field-bottom\" class=\"button button-primary add-field\">+ Add Field</button></p>\
            </div>\
        </div>\
        <div class=\"postbox\" id=\"acf-field-group-options\">\
            <div class=\"postbox-header\"><h2 class=\"hndle\">Settings</h2></div>\
            <div class=\"inside\">\
                <div class=\"acf-tab-wrap\">\
                    <button type=\"button\" class=\"button scf-group-tab is-active\" data-tab=\"location\">Location Rules</button>\
                    <button type=\"button\" class=\"button scf-group-tab\" data-tab=\"presentation\">Presentation</button>\
                    <button type=\"button\" class=\"button scf-group-tab\" data-tab=\"group_settings\">Group Settings</button>\
                    <button type=\"button\" class=\"button scf-group-tab\" data-tab=\"scf_ai\">SCF AI</button>\
                </div>\
                <div class=\"scf-group-panel\" data-panel=\"location\">\
                    <p>Show this field group if:</p>\
                    <div id=\"scf-location-groups\">{locations_html}</div>\
                    <p><button type=\"button\" id=\"scf-add-loc-group\" class=\"button\">+ Add rule group</button></p>\
                </div>\
                <div class=\"scf-group-panel\" data-panel=\"presentation\" style=\"display:none;\">\
                    <table class=\"form-table\">\
                        <tr><th>Position</th><td><select name=\"acf_field_group[position]\"><option value=\"acf_after_title\"{}>High (after title)</option><option value=\"normal\"{}>Normal (after content)</option><option value=\"side\"{}>Side</option></select></td></tr>\
                        <tr><th>Style</th><td><select name=\"acf_field_group[style]\"><option value=\"default\"{}>Standard (WP metabox)</option><option value=\"seamless\"{}>Seamless (no metabox)</option></select></td></tr>\
                        <tr><th>Label placement</th><td><select name=\"acf_field_group[label_placement]\"><option value=\"top\"{}>Top aligned</option><option value=\"left\"{}>Left aligned</option></select></td></tr>\
                        <tr><th>Instruction placement</th><td><select name=\"acf_field_group[instruction_placement]\"><option value=\"label\"{}>Below labels</option><option value=\"field\"{}>Below fields</option></select></td></tr>\
                        <tr><th>Order No.</th><td><input type=\"number\" name=\"acf_field_group[menu_order]\" value=\"{menu_order}\" /></td></tr>\
                    </table>\
                </div>\
                <div class=\"scf-group-panel\" data-panel=\"group_settings\" style=\"display:none;\">\
                    <table class=\"form-table\">\
                        <tr><th>Active</th><td><label><input type=\"checkbox\" name=\"acf_field_group[active]\" value=\"1\"{} /> Active</label></td></tr>\
                        <tr><th>Show in REST API</th><td><label><input type=\"checkbox\" name=\"acf_field_group[show_in_rest]\" value=\"1\"{} /> Expose field group in WP REST API</label></td></tr>\
                        <tr><th>Description</th><td><textarea name=\"acf_field_group[description]\" rows=\"3\" class=\"large-text\">{}</textarea></td></tr>\
                        <tr><th>Display Title</th><td><input type=\"text\" name=\"acf_field_group[display_title]\" value=\"{}\" class=\"regular-text\" /></td></tr>\
                    </table>\
                </div>\
                <div class=\"scf-group-panel\" data-panel=\"scf_ai\" style=\"display:none;\">\
                    <table class=\"form-table\">\
                        <tr><th>Enable SCF Abilities</th><td><label><input type=\"checkbox\" name=\"acf_field_group[enable_acf_abilities]\" value=\"1\"{} /> Allow AI &amp; WordPress Abilities access</label></td></tr>\
                        <tr><th>AI Description</th><td><textarea name=\"acf_field_group[ai_description]\" rows=\"3\" class=\"large-text\">{}</textarea></td></tr>\
                    </table>\
                </div>\
            </div>\
        </div>\
        </form>\
        <template id=\"scf-field-template\">{}</template>\
        <template id=\"scf-loc-param-options\">{rule_param_options}</template>\
        <script>{}</script>\
        </div>",
        esc(&form_action),
        esc(&key),
        esc(&nonce),
        esc(&title),
        fields.len(),
        if position == "acf_after_title" {
            " selected"
        } else {
            ""
        },
        if position == "normal" {
            " selected"
        } else {
            ""
        },
        if position == "side" { " selected" } else { "" },
        if style == "default" { " selected" } else { "" },
        if style == "seamless" { " selected" } else { "" },
        if label_placement == "top" {
            " selected"
        } else {
            ""
        },
        if label_placement == "left" {
            " selected"
        } else {
            ""
        },
        if instruction_placement == "label" {
            " selected"
        } else {
            ""
        },
        if instruction_placement == "field" {
            " selected"
        } else {
            ""
        },
        if active { " checked" } else { "" },
        if show_in_rest { " checked" } else { "" },
        esc(&description),
        esc(&display_title),
        if enable_abilities { " checked" } else { "" },
        esc(&ai_description),
        render_field_template(&type_options_html),
        FIELD_GROUP_EDITOR_JS,
    );
    AdminPageResponse::Html(html)
}

fn default_new_group() -> Value {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    php::assoc([
        ("ID", Value::Int(0)),
        ("key", s(&format!("group_{:x}", ts & 0xffff_ffff_ffff))),
        ("title", s("")),
        ("active", Value::Bool(true)),
        ("show_in_rest", Value::Bool(false)),
        ("position", s("normal")),
        ("style", s("default")),
        ("label_placement", s("top")),
        ("instruction_placement", s("label")),
        ("menu_order", Value::Int(0)),
        ("description", s("")),
        ("display_title", s("")),
        ("enable_acf_abilities", Value::Bool(true)),
        ("ai_description", s("")),
        (
            "location",
            php::list([php::list([php::assoc([
                ("param", s("post_type")),
                ("operator", s("==")),
                ("value", s("post")),
            ])])]),
        ),
    ])
}

fn render_type_options(types: &[(String, String, &'static str)], selected: &str) -> String {
    let cats = [
        ("basic", "Basic"),
        ("content", "Content"),
        ("choice", "Choice"),
        ("relational", "Relational"),
        ("advanced", "Advanced"),
        ("layout", "Layout"),
    ];
    let mut out = String::new();
    for (cat_key, cat_label) in cats {
        out.push_str(&format!("<optgroup label=\"{cat_label}\">"));
        for (name, label, cat) in types {
            if *cat == cat_key {
                let sel = if name == selected { " selected" } else { "" };
                out.push_str(&format!(
                    "<option value=\"{}\"{sel}>{}</option>",
                    esc(name),
                    esc(label)
                ));
            }
        }
        out.push_str("</optgroup>");
    }
    out
}

fn render_location_param_options(rule_types: &Value, selected: &str) -> String {
    let mut out = String::new();
    if let Value::Array(groups) = rule_types {
        for (gk, gv) in groups.iter() {
            let glabel = match gk {
                php::Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                php::Key::Int(n) => n.to_string(),
            };
            out.push_str(&format!("<optgroup label=\"{}\">", esc(&glabel)));
            if let Value::Array(items) = gv {
                for (pk, pv) in items.iter() {
                    let pname = match pk {
                        php::Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                        php::Key::Int(n) => n.to_string(),
                    };
                    let plabel = php::str_of(pv);
                    let sel = if pname == selected { " selected" } else { "" };
                    out.push_str(&format!(
                        "<option value=\"{}\"{sel}>{}</option>",
                        esc(&pname),
                        esc(&plabel)
                    ));
                }
            }
            out.push_str("</optgroup>");
        }
    }
    out
}

fn render_location_groups(location: &Value, rule_types: &Value) -> String {
    let groups = php::values(location);
    let groups = if groups.is_empty() {
        vec![php::list([php::assoc([
            ("param", s("post_type")),
            ("operator", s("==")),
            ("value", s("post")),
        ])])]
    } else {
        groups
    };
    let mut out = String::new();
    for (gi, grp) in groups.iter().enumerate() {
        if gi > 0 {
            out.push_str("<p><strong>or</strong></p>");
        }
        out.push_str(&format!(
            "<div class=\"rule-group\" data-id=\"group_{gi}\">"
        ));
        for (ri, rule) in php::values(grp).iter().enumerate() {
            let param = {
                let p = php::at_str(rule, "param");
                if p.is_empty() { "post_type".into() } else { p }
            };
            let op = {
                let o = php::at_str(rule, "operator");
                if o.is_empty() { "==".into() } else { o }
            };
            let val = {
                let v = php::at_str(rule, "value");
                if v.is_empty() { "post".into() } else { v }
            };
            let opts = render_location_param_options(rule_types, &param);
            out.push_str(&format!(
                "<div class=\"rule-row\">\
                <select name=\"acf_field_group[location][{gi}][{ri}][param]\">{opts}</select>\
                <select name=\"acf_field_group[location][{gi}][{ri}][operator]\">\
                    <option value=\"==\"{}>is equal to</option>\
                    <option value=\"!=\"{}>is not equal to</option>\
                </select>\
                <input type=\"text\" name=\"acf_field_group[location][{gi}][{ri}][value]\" value=\"{}\" />\
                <button type=\"button\" class=\"button scf-add-and\">and</button>\
                <button type=\"button\" class=\"button scf-remove-rule\">-</button>\
                </div>",
                if op == "==" { " selected" } else { "" },
                if op == "!=" { " selected" } else { "" },
                esc(&val),
            ));
        }
        out.push_str("</div>");
    }
    out
}

fn render_field_editor_card(
    idx: usize,
    field: &Value,
    all_types: &[(String, String, &'static str)],
) -> String {
    let id = php::at(field, "ID").to_int();
    let key = php::at_str(field, "key");
    let label = php::at_str(field, "label");
    let name = php::at_str(field, "name");
    let ftype = {
        let t = php::at_str(field, "type");
        if t.is_empty() { "text".into() } else { t }
    };
    let instructions = php::at_str(field, "instructions");
    let required = !php::empty_at(field, "required");
    let default_val = php::at_str(field, "default_value");
    let placeholder = php::at_str(field, "placeholder");
    let min = php::at_str(field, "min");
    let max = php::at_str(field, "max");
    let step = php::at_str(field, "step");
    let return_format = php::at_str(field, "return_format");
    let allow_in_bindings = !php::empty_at(field, "allow_in_bindings");
    let wrapper = php::at(field, "wrapper");
    let w_width = php::at_str(&wrapper, "width");
    let w_class = php::at_str(&wrapper, "class");
    let w_id = php::at_str(&wrapper, "id");
    let choices_str = match php::at(field, "choices") {
        Value::Array(arr) => arr
            .iter()
            .map(|(k, v)| {
                let ks = match k {
                    php::Key::Int(n) => n.to_string(),
                    php::Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                };
                format!("{ks} : {}", php::str_of(v))
            })
            .collect::<Vec<_>>()
            .join("\n"),
        other => php::str_of(&other),
    };
    let type_opts = render_type_options(all_types, &ftype);
    let mut tab_btns = String::new();
    for (ti, (tk, tl)) in FIELD_SETTINGS_TABS.iter().enumerate() {
        let active_cls = if ti == 0 { " is-active" } else { "" };
        tab_btns.push_str(&format!(
            "<button type=\"button\" class=\"button scf-field-tab{active_cls}\" data-ftab=\"{tk}\">{tl}</button>"
        ));
    }

    format!(
        "<div class=\"acf-field-object\" data-index=\"{idx}\">\
        <input type=\"hidden\" name=\"acf_fields[{idx}][ID]\" value=\"{id}\" />\
        <input type=\"hidden\" name=\"acf_fields[{idx}][key]\" value=\"{}\" />\
        <input type=\"hidden\" name=\"acf_fields[{idx}][menu_order]\" value=\"{idx}\" />\
        <div class=\"handle\">\
            <div class=\"scf-field-meta\"><strong>{}</strong> <code>{}</code> <span style=\"color:#646970;\">({})</span></div>\
            <div class=\"scf-field-actions\"><button type=\"button\" class=\"button scf-toggle-field\">Edit</button> <button type=\"button\" class=\"button scf-delete-field\">Delete</button></div>\
        </div>\
        <div class=\"settings\">\
            <div class=\"acf-field-settings-tabs\">{tab_btns}</div>\
            <div class=\"scf-ftab-panel\" data-fpanel=\"general\">\
                <table class=\"form-table\">\
                    <tr><th>Field Type</th><td><select name=\"acf_fields[{idx}][type]\">{type_opts}</select></td></tr>\
                    <tr><th>Field Label</th><td><input type=\"text\" name=\"acf_fields[{idx}][label]\" value=\"{}\" class=\"regular-text\" /></td></tr>\
                    <tr><th>Field Name</th><td><input type=\"text\" name=\"acf_fields[{idx}][name]\" value=\"{}\" class=\"regular-text\" /></td></tr>\
                    <tr><th>Default Value</th><td><input type=\"text\" name=\"acf_fields[{idx}][default_value]\" value=\"{}\" class=\"regular-text\" /></td></tr>\
                    <tr><th>Choices (value : Label)</th><td><textarea name=\"acf_fields[{idx}][choices]\" rows=\"3\" class=\"large-text\">{}</textarea></td></tr>\
                    <tr><th>Return Format</th><td><input type=\"text\" name=\"acf_fields[{idx}][return_format]\" value=\"{}\" class=\"regular-text\" /></td></tr>\
                </table>\
            </div>\
            <div class=\"scf-ftab-panel\" data-fpanel=\"validation\" style=\"display:none;\">\
                <table class=\"form-table\">\
                    <tr><th>Required</th><td><label><input type=\"checkbox\" name=\"acf_fields[{idx}][required]\" value=\"1\"{} /> Required</label></td></tr>\
                    <tr><th>Min / Max / Step</th><td><div class=\"scf-inline-inputs\"><input type=\"text\" name=\"acf_fields[{idx}][min]\" value=\"{}\" placeholder=\"Min\" style=\"width:90px;\" /> <input type=\"text\" name=\"acf_fields[{idx}][max]\" value=\"{}\" placeholder=\"Max\" style=\"width:90px;\" /> <input type=\"text\" name=\"acf_fields[{idx}][step]\" value=\"{}\" placeholder=\"Step\" style=\"width:90px;\" /></div></td></tr>\
                </table>\
            </div>\
            <div class=\"scf-ftab-panel\" data-fpanel=\"presentation\" style=\"display:none;\">\
                <table class=\"form-table\">\
                    <tr><th>Instructions</th><td><textarea name=\"acf_fields[{idx}][instructions]\" rows=\"2\" class=\"large-text\">{}</textarea></td></tr>\
                    <tr><th>Placeholder</th><td><input type=\"text\" name=\"acf_fields[{idx}][placeholder]\" value=\"{}\" class=\"regular-text\" /></td></tr>\
                    <tr><th>Wrapper Attributes</th><td><div class=\"scf-inline-inputs\"><span>Width</span> <input type=\"text\" name=\"acf_fields[{idx}][wrapper][width]\" value=\"{}\" style=\"width:70px;\" /><span>%</span> <span>Class</span> <input type=\"text\" name=\"acf_fields[{idx}][wrapper][class]\" value=\"{}\" style=\"width:120px;\" /> <span>ID</span> <input type=\"text\" name=\"acf_fields[{idx}][wrapper][id]\" value=\"{}\" style=\"width:120px;\" /></div></td></tr>\
                </table>\
            </div>\
            <div class=\"scf-ftab-panel\" data-fpanel=\"conditional_logic\" style=\"display:none;\">\
                <p>Conditional logic rules evaluate dynamically based on other fields in this group.</p>\
            </div>\
            <div class=\"scf-ftab-panel\" data-fpanel=\"advanced\" style=\"display:none;\">\
                <table class=\"form-table\">\
                    <tr><th>Allow Access in Editor UI / Bindings</th><td><label><input type=\"checkbox\" name=\"acf_fields[{idx}][allow_in_bindings]\" value=\"1\"{} /> Allow access to value in Block Bindings &amp; Shortcode</label></td></tr>\
                </table>\
            </div>\
        </div></div>",
        esc(&key),
        esc(if label.is_empty() {
            "(no label)"
        } else {
            &label
        }),
        esc(&name),
        esc(&ftype),
        esc(&label),
        esc(&name),
        esc(&default_val),
        esc(&choices_str),
        esc(&return_format),
        if required { " checked" } else { "" },
        esc(&min),
        esc(&max),
        esc(&step),
        esc(&instructions),
        esc(&placeholder),
        esc(&w_width),
        esc(&w_class),
        esc(&w_id),
        if allow_in_bindings { " checked" } else { "" },
    )
}

fn render_field_template(type_opts: &str) -> String {
    let mut tab_btns = String::new();
    for (ti, (tk, tl)) in FIELD_SETTINGS_TABS.iter().enumerate() {
        let active_cls = if ti == 0 { " is-active" } else { "" };
        tab_btns.push_str(&format!(
            "<button type=\"button\" class=\"button scf-field-tab{active_cls}\" data-ftab=\"{tk}\">{tl}</button>"
        ));
    }
    format!(
        "<div class=\"acf-field-object\" data-index=\"__IDX__\">\
        <input type=\"hidden\" name=\"acf_fields[__IDX__][ID]\" value=\"0\" />\
        <input type=\"hidden\" name=\"acf_fields[__IDX__][key]\" value=\"field___KEY__\" />\
        <input type=\"hidden\" name=\"acf_fields[__IDX__][menu_order]\" value=\"__IDX__\" />\
        <div class=\"handle\">\
            <div class=\"scf-field-meta\"><strong>New Field</strong></div>\
            <div class=\"scf-field-actions\"><button type=\"button\" class=\"button scf-toggle-field\">Edit</button> <button type=\"button\" class=\"button scf-delete-field\">Delete</button></div>\
        </div>\
        <div class=\"settings\">\
            <div class=\"acf-field-settings-tabs\">{tab_btns}</div>\
            <div class=\"scf-ftab-panel\" data-fpanel=\"general\">\
                <table class=\"form-table\">\
                    <tr><th>Field Type</th><td><select name=\"acf_fields[__IDX__][type]\">{type_opts}</select></td></tr>\
                    <tr><th>Field Label</th><td><input type=\"text\" name=\"acf_fields[__IDX__][label]\" value=\"\" class=\"regular-text\" /></td></tr>\
                    <tr><th>Field Name</th><td><input type=\"text\" name=\"acf_fields[__IDX__][name]\" value=\"\" class=\"regular-text\" /></td></tr>\
                    <tr><th>Default Value</th><td><input type=\"text\" name=\"acf_fields[__IDX__][default_value]\" value=\"\" class=\"regular-text\" /></td></tr>\
                    <tr><th>Choices</th><td><textarea name=\"acf_fields[__IDX__][choices]\" rows=\"3\" class=\"large-text\"></textarea></td></tr>\
                </table>\
            </div>\
            <div class=\"scf-ftab-panel\" data-fpanel=\"validation\" style=\"display:none;\"><table class=\"form-table\"><tr><th>Required</th><td><label><input type=\"checkbox\" name=\"acf_fields[__IDX__][required]\" value=\"1\" /> Required</label></td></tr></table></div>\
            <div class=\"scf-ftab-panel\" data-fpanel=\"presentation\" style=\"display:none;\"><table class=\"form-table\"><tr><th>Instructions</th><td><textarea name=\"acf_fields[__IDX__][instructions]\" rows=\"2\" class=\"large-text\"></textarea></td></tr><tr><th>Placeholder</th><td><input type=\"text\" name=\"acf_fields[__IDX__][placeholder]\" value=\"\" class=\"regular-text\" /></td></tr></table></div>\
            <div class=\"scf-ftab-panel\" data-fpanel=\"conditional_logic\" style=\"display:none;\"><p>Conditional logic rules evaluate dynamically.</p></div>\
            <div class=\"scf-ftab-panel\" data-fpanel=\"advanced\" style=\"display:none;\"><table class=\"form-table\"><tr><th>Allow in Bindings</th><td><label><input type=\"checkbox\" name=\"acf_fields[__IDX__][allow_in_bindings]\" value=\"1\" /> Allow access in Block Bindings &amp; Shortcode</label></td></tr></table></div>\
        </div></div>"
    )
}

fn save_field_group_post<C: ScfContext>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    let nonce = qstr(&req.post, "_acf_fg_nonce");
    if !cx.host_verify_nonce(&nonce, "acf_save_field_group") {
        return AdminPageResponse::Error {
            status: 403,
            message: "Security check failed.".into(),
        };
    }
    let fg_raw = req
        .post
        .get_bytes(b"acf_field_group")
        .cloned()
        .unwrap_or_else(php::empty_array);
    let post_id = php::at(&fg_raw, "ID").to_int();
    let title = qstr(&req.post, "post_title");
    let mut group = if post_id > 0 {
        let g = acf_get_field_group(cx, &Value::Int(post_id));
        if g.to_bool() { g } else { fg_raw.clone() }
    } else {
        fg_raw.clone()
    };
    php::set(&mut group, "ID", Value::Int(post_id));
    php::set(&mut group, "title", s(&title));
    if php::empty_at(&group, "key") {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        php::set(
            &mut group,
            "key",
            s(&format!("group_{:x}", ts & 0xffff_ffff_ffff)),
        );
    }
    php::set(
        &mut group,
        "active",
        Value::Bool(!php::empty_at(&fg_raw, "active")),
    );
    php::set(
        &mut group,
        "show_in_rest",
        Value::Bool(!php::empty_at(&fg_raw, "show_in_rest")),
    );
    for k in [
        "position",
        "style",
        "label_placement",
        "instruction_placement",
        "description",
        "display_title",
        "ai_description",
    ] {
        if php::isset(&fg_raw, k) {
            php::set(&mut group, k, php::at(&fg_raw, k));
        }
    }
    php::set(
        &mut group,
        "menu_order",
        Value::Int(php::at(&fg_raw, "menu_order").to_int()),
    );
    php::set(
        &mut group,
        "enable_acf_abilities",
        Value::Bool(!php::empty_at(&fg_raw, "enable_acf_abilities")),
    );
    if php::isset(&fg_raw, "location") {
        php::set(&mut group, "location", php::at(&fg_raw, "location"));
    }

    let saved = acf_update_field_group(cx, group);
    let saved_id = php::at(&saved, "ID").to_int();

    // Sync fields: delete removed DB fields and save submitted ones.
    let existing_fields = php::values(&acf_get_fields(cx, &saved));
    let submitted_val = req
        .post
        .get_bytes(b"acf_fields")
        .cloned()
        .unwrap_or_else(php::empty_array);
    let mut kept_ids = Vec::new();
    for (order, mut f) in php::values(&submitted_val).into_iter().enumerate() {
        let fid = php::at(&f, "ID").to_int();
        if fid > 0 {
            kept_ids.push(fid);
        }
        php::set(&mut f, "parent", Value::Int(saved_id));
        php::set(&mut f, "menu_order", Value::Int(order as i64));
        let req_flag = i64::from(!php::empty_at(&f, "required"));
        let bind_flag = i64::from(!php::empty_at(&f, "allow_in_bindings"));
        php::set(&mut f, "required", Value::Int(req_flag));
        php::set(&mut f, "allow_in_bindings", Value::Int(bind_flag));
        if php::isset(&f, "choices") && php::is_string(&php::at(&f, "choices")) {
            let decoded = crate::includes::fields::class_acf_field_select::acf_decode_choices(
                &php::at(&f, "choices"),
                false,
            );
            php::set(&mut f, "choices", decoded);
        }
        acf_update_field(cx, f, &[]);
    }
    for old_f in existing_fields {
        let oid = php::at(&old_f, "ID").to_int();
        if oid > 0 && !kept_ids.contains(&oid) {
            acf_delete_field(cx, &Value::Int(oid));
        }
    }

    let redirect = cx.host_admin_url(&format!("post.php?post={saved_id}&action=edit&message=1"));
    AdminPageResponse::Redirect(redirect)
}

fn summarize_locations(location: &Value) -> String {
    let mut groups = Vec::new();
    for grp in php::values(location) {
        let rules: Vec<String> = php::values(&grp)
            .iter()
            .map(|r| {
                format!(
                    "{} {} {}",
                    php::at_str(r, "param"),
                    php::at_str(r, "operator"),
                    php::at_str(r, "value")
                )
            })
            .collect();
        if !rules.is_empty() {
            groups.push(rules.join(" AND "));
        }
    }
    if groups.is_empty() {
        "—".into()
    } else {
        groups.join(" OR ")
    }
}

const FIELD_GROUP_EDITOR_JS: &str = r#"
(function(){
  var list = document.getElementById('scf-field-list');
  var tpl = document.getElementById('scf-field-template');
  var countEl = document.getElementById('scf-field-count');
  function updateCount(){ if(countEl && list) countEl.textContent = list.querySelectorAll('.acf-field-object').length; }
  function addField(){
    if(!list || !tpl) return;
    var idx = list.querySelectorAll('.acf-field-object').length;
    var key = Math.random().toString(16).slice(2, 14);
    var html = tpl.innerHTML.replaceAll('__IDX__', String(idx)).replaceAll('__KEY__', key);
    var wrap = document.createElement('div');
    wrap.innerHTML = html;
    list.appendChild(wrap.firstElementChild);
    updateCount();
  }
  ['scf-add-field-top','scf-add-field-bottom'].forEach(function(id){
    var b = document.getElementById(id);
    if(b) b.addEventListener('click', addField);
  });
  document.addEventListener('click', function(e){
    if(e.target.classList.contains('scf-delete-field')){
      var card = e.target.closest('.acf-field-object');
      if(card){ card.remove(); updateCount(); }
    }
    if(e.target.classList.contains('scf-toggle-field')){
      var card = e.target.closest('.acf-field-object');
      var s = card && card.querySelector('.settings');
      if(s) s.style.display = s.style.display === 'none' ? '' : 'none';
    }
    if(e.target.classList.contains('scf-field-tab')){
      var card = e.target.closest('.acf-field-object');
      var tab = e.target.getAttribute('data-ftab');
      card.querySelectorAll('.scf-field-tab').forEach(function(b){ b.classList.toggle('is-active', b === e.target); });
      card.querySelectorAll('.scf-ftab-panel').forEach(function(p){ p.style.display = p.getAttribute('data-fpanel') === tab ? '' : 'none'; });
    }
    if(e.target.classList.contains('scf-group-tab')){
      var tab = e.target.getAttribute('data-tab');
      document.querySelectorAll('.scf-group-tab').forEach(function(b){ b.classList.toggle('is-active', b === e.target); });
      document.querySelectorAll('.scf-group-panel').forEach(function(p){ p.style.display = p.getAttribute('data-panel') === tab ? '' : 'none'; });
    }
    if(e.target.classList.contains('scf-add-and')){
      var grp = e.target.closest('.rule-group');
      var gi = Array.prototype.indexOf.call(document.querySelectorAll('#scf-location-groups .rule-group'), grp);
      var ri = grp.querySelectorAll('.rule-row').length;
      var row = e.target.closest('.rule-row').cloneNode(true);
      row.querySelectorAll('select,input').forEach(function(el){
        el.name = el.name.replace(/\[\d+\]\[\d+\]/, '['+gi+']['+ri+']');
      });
      grp.appendChild(row);
    }
    if(e.target.classList.contains('scf-remove-rule')){
      var row = e.target.closest('.rule-row');
      var grp = e.target.closest('.rule-group');
      if(grp.querySelectorAll('.rule-row').length > 1) row.remove();
    }
  });
  var addLoc = document.getElementById('scf-add-loc-group');
  if(addLoc) addLoc.addEventListener('click', function(){
    var cont = document.getElementById('scf-location-groups');
    var gi = cont.querySelectorAll('.rule-group').length;
    var first = cont.querySelector('.rule-group');
    if(!first) return;
    var orEl = document.createElement('p');
    orEl.innerHTML = '<strong>or</strong>';
    cont.appendChild(orEl);
    var clone = first.cloneNode(true);
    clone.querySelectorAll('.rule-row').forEach(function(r, idx){ if(idx > 0) r.remove(); });
    clone.querySelectorAll('select,input').forEach(function(el){
      el.name = el.name.replace(/\[\d+\]\[\d+\]/, '['+gi+'][0]');
    });
    cont.appendChild(clone);
  });
})();
"#;
