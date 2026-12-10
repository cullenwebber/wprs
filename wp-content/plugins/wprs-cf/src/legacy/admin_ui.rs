//! `wp-admin` Field Group Builder UI (`/wp-admin/admin.php?page=wprs-cf`),
//! modeled after Secure Custom Fields (SCF / ACF 6.x).
//!
//! Strictly gated behind `manage_options` capability and WordPress CSRF nonces,
//! with every user-provided string escaped via `esc_html` / `esc_attr`.

use crate::legacy::integrations::php_to_json;
use crate::legacy::model::{
    FieldDef, FieldGroup, FieldType, GroupSource, LocationOperator, LocationParam, LocationRule,
    ReturnFormat, export_group_json, format_choices_text, parse_acf_json, parse_choices_text,
    sanitize_field_name,
};
use crate::legacy::storage::{
    WprsCfContext, delete_field_group, load_all_field_groups, load_db_field_groups, safe_esc_attr,
    safe_esc_html, upsert_field_group,
};
use serde_json::Value as JsonValue;
use std::sync::Arc;
use wprs_php::{Key, PhpArray, Value as PhpValue};
use wprs_sdk::{
    AdminPageMeta, AdminPageRegistration, AdminPageRequest, AdminPageResponse, register_admin_page,
};

/// Admin page query slug (`/wp-admin/admin.php?page=wprs-cf`).
pub const ADMIN_PAGE_SLUG: &str = "wprs-cf";

/// Nonce action for all mutating operations on the Custom Fields admin screen.
pub const ADMIN_NONCE_ACTION: &str = "wprs_cf_manage_groups";

/// Register the top-level "Custom Fields" admin page.
pub fn register_cf_admin_page<C: WprsCfContext + 'static>(cx: &mut C) {
    register_admin_page(
        cx,
        AdminPageRegistration {
            meta: AdminPageMeta {
                slug: ADMIN_PAGE_SLUG.into(),
                parent_slug: None,
                page_title: "Custom Fields".into(),
                menu_title: "Custom Fields".into(),
                capability: "manage_options".into(),
                icon: "dashicons-welcome-widgets-menus".into(),
                position: 80,
                ..Default::default()
            },
            handler: Arc::new(|cx: &mut C, req: &AdminPageRequest| handle_admin_page(cx, req)),
        },
    );
}

/// Dispatch GET and POST requests to `/wp-admin/admin.php?page=wprs-cf`.
pub fn handle_admin_page<C: WprsCfContext>(
    cx: &mut C,
    req: &AdminPageRequest,
) -> AdminPageResponse {
    if !cx.cf_current_user_can("manage_options") {
        return AdminPageResponse::Error {
            status: 403,
            message: "Sorry, you are not allowed to manage Custom Fields.".into(),
        };
    }

    if req.is_post() {
        return handle_post(cx, req);
    }

    let action = req.get_str("action").unwrap_or_default();
    match action.as_str() {
        "new" => AdminPageResponse::Html(render_editor(cx, None, None)),
        "edit" => {
            let key = req.get_str("key").unwrap_or_default();
            let group = load_db_field_groups(cx).into_iter().find(|g| g.key == key);
            match group {
                Some(g) => AdminPageResponse::Html(render_editor(cx, Some(&g), None)),
                None => AdminPageResponse::Html(render_list(
                    cx,
                    Some(("error", "Field group not found or read-only (theme JSON).")),
                )),
            }
        }
        "tools" => {
            let notice = match req.get_str("notice").as_deref() {
                Some("imported") => Some(("success", "Field group(s) imported from JSON.")),
                _ => None,
            };
            AdminPageResponse::Html(render_tools(cx, notice))
        }
        "export" => {
            let key = req.get_str("key").unwrap_or_default();
            let group = load_all_field_groups(cx).into_iter().find(|g| g.key == key);
            match group {
                Some(g) => match export_group_json(&g) {
                    Ok(json) => AdminPageResponse::Download {
                        content_type: "application/json; charset=utf-8".into(),
                        filename: format!("{}.json", sanitize_field_name(&g.key)),
                        body: json.into_bytes(),
                    },
                    Err(err) => AdminPageResponse::Error {
                        status: 500,
                        message: safe_esc_html(cx, &err),
                    },
                },
                None => AdminPageResponse::Error {
                    status: 404,
                    message: "Field group not found.".into(),
                },
            }
        }
        _ => {
            let notice = match req.get_str("notice").as_deref() {
                Some("saved") => Some(("success", "Field group saved.")),
                Some("deleted") => Some(("success", "Field group deleted.")),
                Some("duplicated") => Some(("success", "Field group duplicated.")),
                Some("toggled") => Some(("success", "Field group status updated.")),
                Some("imported") => Some(("success", "Field group(s) imported from JSON.")),
                _ => None,
            };
            AdminPageResponse::Html(render_list(cx, notice))
        }
    }
}

fn handle_post<C: WprsCfContext>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    let sent_nonce = req.post_str("_wpnonce").unwrap_or_default();
    if !cx.cf_verify_nonce(&sent_nonce, ADMIN_NONCE_ACTION) {
        return AdminPageResponse::Error {
            status: 403,
            message: "Security check failed (invalid or expired CSRF nonce).".into(),
        };
    }

    let action = req.post_str("wprs_cf_action").unwrap_or_default();
    match action.as_str() {
        "save_group" => match parse_group_from_post(&req.post) {
            Ok(group) => match upsert_field_group(cx, group) {
                Ok(_) => AdminPageResponse::Redirect(
                    cx.cf_admin_url("admin.php?page=wprs-cf&notice=saved"),
                ),
                Err(err) => AdminPageResponse::Html(render_editor(cx, None, Some(&err))),
            },
            Err(err) => AdminPageResponse::Html(render_editor(cx, None, Some(&err))),
        },
        "delete_group" => {
            let key = req.post_str("group_key").unwrap_or_default();
            match delete_field_group(cx, &key) {
                Ok(true) => AdminPageResponse::Redirect(
                    cx.cf_admin_url("admin.php?page=wprs-cf&notice=deleted"),
                ),
                Ok(false) => AdminPageResponse::Html(render_list(
                    cx,
                    Some((
                        "error",
                        "Field group could not be deleted (missing or theme JSON).",
                    )),
                )),
                Err(err) => AdminPageResponse::Html(render_list(cx, Some(("error", &err)))),
            }
        }
        "toggle_group" => {
            let key = req.post_str("group_key").unwrap_or_default();
            if let Some(mut g) = load_db_field_groups(cx).into_iter().find(|g| g.key == key) {
                g.active = !g.active;
                match upsert_field_group(cx, g) {
                    Ok(_) => AdminPageResponse::Redirect(
                        cx.cf_admin_url("admin.php?page=wprs-cf&notice=toggled"),
                    ),
                    Err(err) => AdminPageResponse::Html(render_list(cx, Some(("error", &err)))),
                }
            } else {
                AdminPageResponse::Html(render_list(
                    cx,
                    Some(("error", "Field group not found or read-only (theme JSON).")),
                ))
            }
        }
        "duplicate_group" => {
            let key = req.post_str("group_key").unwrap_or_default();
            let existing = load_all_field_groups(cx);
            if let Some(src) = existing.iter().find(|g| g.key == key).cloned() {
                let mut copy = src;
                copy.title = format!("{} (Copy)", copy.title);
                let base_slug = sanitize_field_name(&copy.title);
                let mut candidate = format!("group_{base_slug}");
                let mut suffix = 2usize;
                while existing.iter().any(|g| g.key == candidate) {
                    candidate = format!("group_{base_slug}_{suffix}");
                    suffix += 1;
                }
                copy.key = candidate;
                copy.source = GroupSource::Database;
                for f in &mut copy.fields {
                    f.key.clear();
                }
                copy.normalize();
                match upsert_field_group(cx, copy) {
                    Ok(_) => AdminPageResponse::Redirect(
                        cx.cf_admin_url("admin.php?page=wprs-cf&notice=duplicated"),
                    ),
                    Err(err) => AdminPageResponse::Html(render_list(cx, Some(("error", &err)))),
                }
            } else {
                AdminPageResponse::Html(render_list(cx, Some(("error", "Field group not found."))))
            }
        }
        "export_selected" => {
            let selected: Vec<String> = match req.post.get(&Key::from_bytes(b"keys".to_vec())) {
                Some(val) => ordered_json_values(&php_to_json(val))
                    .into_iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect(),
                None => Vec::new(),
            };
            let groups: Vec<FieldGroup> = load_all_field_groups(cx)
                .into_iter()
                .filter(|g| selected.is_empty() || selected.contains(&g.key))
                .collect();
            if groups.is_empty() {
                return AdminPageResponse::Html(render_tools(
                    cx,
                    Some(("error", "Select at least one field group to export.")),
                ));
            }
            match serde_json::to_string_pretty(&groups) {
                Ok(json) => AdminPageResponse::Download {
                    content_type: "application/json; charset=utf-8".into(),
                    filename: "wprs-cf-export.json".into(),
                    body: json.into_bytes(),
                },
                Err(err) => AdminPageResponse::Error {
                    status: 500,
                    message: safe_esc_html(cx, &err.to_string()),
                },
            }
        }
        "import_json" => {
            let raw = req.post_str("import_json").unwrap_or_default();
            match parse_acf_json(&raw) {
                Ok(groups) if !groups.is_empty() => {
                    for g in groups {
                        if let Err(err) = upsert_field_group(cx, g) {
                            return AdminPageResponse::Html(render_tools(
                                cx,
                                Some(("error", &err)),
                            ));
                        }
                    }
                    AdminPageResponse::Redirect(
                        cx.cf_admin_url("admin.php?page=wprs-cf&notice=imported"),
                    )
                }
                Ok(_) => AdminPageResponse::Html(render_tools(
                    cx,
                    Some(("error", "No field groups found in JSON payload.")),
                )),
                Err(err) => AdminPageResponse::Html(render_tools(cx, Some(("error", &err)))),
            }
        }
        _ => AdminPageResponse::Error {
            status: 400,
            message: "Unknown Custom Fields action.".into(),
        },
    }
}

fn parse_group_from_post(post: &PhpArray) -> Result<FieldGroup, String> {
    let get_s = |k: &str| match post.get(&Key::from_bytes(k.as_bytes().to_vec())) {
        Some(PhpValue::String(b)) => String::from_utf8_lossy(b).trim().to_owned(),
        Some(PhpValue::Int(n)) => n.to_string(),
        _ => String::new(),
    };

    let title = get_s("group_title");
    if title.is_empty() {
        return Err("Field group title is required.".into());
    }
    let key = get_s("group_key");
    let description = get_s("group_description");
    let active = matches!(get_s("group_active").as_str(), "1" | "true" | "on");
    let show_in_rest = matches!(get_s("group_show_in_rest").as_str(), "1" | "true" | "on");
    let menu_order: i32 = get_s("group_menu_order").parse().unwrap_or(0);

    // Parse fields from `fields[idx][prop]`.
    let mut fields = Vec::new();
    if let Some(fields_val) = post.get(&Key::from_bytes(b"fields".to_vec())) {
        let json_fields = php_to_json(fields_val);
        let rows: Vec<&JsonValue> = ordered_json_values(&json_fields);
        for row in rows {
            let Some(obj) = row.as_object() else {
                continue;
            };
            let s = |k: &str| {
                obj.get(k)
                    .and_then(JsonValue::as_str)
                    .map(str::trim)
                    .unwrap_or("")
                    .to_owned()
            };
            let label = s("label");
            let name = s("name");
            if label.is_empty() && name.is_empty() {
                continue;
            }
            let ftype = FieldType::parse(&s("type")).unwrap_or(FieldType::Text);
            let mut def = FieldDef::new(
                if name.is_empty() { &label } else { &name },
                if label.is_empty() { &name } else { &label },
                ftype,
            );
            let fkey = s("key");
            if !fkey.is_empty() {
                def.key = fkey;
            }
            def.instructions = s("instructions");
            def.placeholder = s("placeholder");
            def.required = matches!(s("required").as_str(), "1" | "true" | "on");
            let dv = s("default_value");
            if !dv.is_empty() {
                def.default_value = Some(JsonValue::String(dv));
            }
            let choices_raw = s("choices");
            if !choices_raw.is_empty() {
                def.choices = parse_choices_text(&choices_raw);
            }
            let rf = s("return_format");
            if !rf.is_empty() {
                def.return_format = ReturnFormat::parse(&rf);
            }
            let sf_raw = s("sub_fields_json");
            if !sf_raw.is_empty() {
                let parsed: Vec<FieldDef> = serde_json::from_str(&sf_raw)
                    .map_err(|e| format!("Invalid sub-fields JSON for '{}': {e}", def.name))?;
                def.sub_fields = parsed;
            }
            fields.push(def);
        }
    }

    // Parse location rules from `location[group_idx][rule_idx][param|operator|value]`.
    let mut location: Vec<Vec<LocationRule>> = Vec::new();
    if let Some(loc_val) = post.get(&Key::from_bytes(b"location".to_vec())) {
        let json_loc = php_to_json(loc_val);
        let groups = ordered_json_values(&json_loc);
        for g_val in groups {
            let rules = ordered_json_values(g_val);
            let mut and_group = Vec::new();
            for r_val in rules {
                let Some(obj) = r_val.as_object() else {
                    continue;
                };
                let param_s = obj.get("param").and_then(JsonValue::as_str).unwrap_or("");
                let op_s = obj
                    .get("operator")
                    .and_then(JsonValue::as_str)
                    .unwrap_or("==");
                let val_s = obj
                    .get("value")
                    .and_then(JsonValue::as_str)
                    .unwrap_or("")
                    .trim();
                if let Some(param) = LocationParam::parse(param_s)
                    && !val_s.is_empty()
                {
                    and_group.push(LocationRule {
                        param,
                        operator: LocationOperator::parse(op_s),
                        value: val_s.to_owned(),
                    });
                }
            }
            if !and_group.is_empty() {
                location.push(and_group);
            }
        }
    }
    if location.is_empty() {
        location.push(vec![LocationRule {
            param: LocationParam::PostType,
            operator: LocationOperator::Equals,
            value: "post".into(),
        }]);
    }

    let mut group = FieldGroup {
        key,
        title,
        fields,
        location,
        active,
        menu_order,
        description,
        show_in_rest,
        source: GroupSource::Database,
    };
    group.normalize();
    Ok(group)
}

fn ordered_json_values(val: &JsonValue) -> Vec<&JsonValue> {
    match val {
        JsonValue::Array(arr) => arr.iter().collect(),
        JsonValue::Object(map) => {
            let mut pairs: Vec<(usize, &JsonValue)> = map
                .iter()
                .filter_map(|(k, v)| k.parse::<usize>().ok().map(|i| (i, v)))
                .collect();
            pairs.sort_by_key(|(i, _)| *i);
            pairs.into_iter().map(|(_, v)| v).collect()
        }
        _ => Vec::new(),
    }
}

/// Shared SCF-style top navigation bar across Field Groups, Editor, and Tools.
fn render_top_nav(active_tab: &str, out: &mut String) {
    let fg_cls = if active_tab == "groups" {
        "scf-nav-tab is-active"
    } else {
        "scf-nav-tab"
    };
    let tools_cls = if active_tab == "tools" {
        "scf-nav-tab is-active"
    } else {
        "scf-nav-tab"
    };
    out.push_str("<div class=\"scf-topbar\">");
    out.push_str("<div class=\"scf-topbar-inner\">");
    out.push_str("<a href=\"admin.php?page=wprs-cf\" class=\"scf-brand\">");
    out.push_str("<span class=\"scf-brand-mark\" aria-hidden=\"true\">CF</span>");
    out.push_str("<span class=\"scf-brand-name\">WPRS Custom Fields</span>");
    out.push_str("</a>");
    out.push_str("<nav class=\"scf-nav\" aria-label=\"Custom Fields Navigation\">");
    out.push_str(&format!(
        "<a href=\"admin.php?page=wprs-cf\" class=\"{fg_cls}\">Field Groups</a>"
    ));
    out.push_str(&format!(
        "<a href=\"admin.php?page=wprs-cf&amp;action=tools\" class=\"{tools_cls}\">Tools</a>"
    ));
    out.push_str("</nav>");
    out.push_str("</div></div>");
}

fn render_notice<C: WprsCfContext>(cx: &mut C, notice: Option<(&str, &str)>, out: &mut String) {
    if let Some((kind, msg)) = notice {
        let cls = if kind == "error" {
            "scf-notice scf-notice-error"
        } else {
            "scf-notice scf-notice-success"
        };
        let em = safe_esc_html(cx, msg);
        out.push_str(&format!(
            "<div class=\"{cls}\" role=\"status\"><span>{em}</span><button type=\"button\" class=\"scf-notice-close\" aria-label=\"Dismiss\" onclick=\"this.parentNode.remove()\">&times;</button></div>"
        ));
    }
}

fn render_list<C: WprsCfContext>(cx: &mut C, notice: Option<(&str, &str)>) -> String {
    let groups = load_all_field_groups(cx);
    let nonce = cx.cf_create_nonce(ADMIN_NONCE_ACTION);
    let esc_nonce = safe_esc_attr(cx, &nonce);

    let total_count = groups.len();
    let active_count = groups.iter().filter(|g| g.active).count();
    let inactive_count = total_count - active_count;

    let mut out = String::with_capacity(16 * 1024);
    out.push_str(ADMIN_STYLES);
    out.push_str("<div class=\"scf-shell\">");
    render_top_nav("groups", &mut out);

    // Header bar
    out.push_str("<div class=\"scf-headerbar\">");
    out.push_str("<div class=\"scf-headerbar-inner\">");
    out.push_str("<h1 class=\"scf-page-title\">Field Groups</h1>");
    out.push_str("<div class=\"scf-headerbar-actions\">");
    out.push_str(
        "<a href=\"admin.php?page=wprs-cf&amp;action=tools\" class=\"scf-btn scf-btn-secondary\">Import / Export</a>",
    );
    out.push_str(
        "<a href=\"admin.php?page=wprs-cf&amp;action=new\" class=\"scf-btn scf-btn-primary\"><span class=\"dashicons dashicons-plus-alt2\"></span> Add New</a>",
    );
    out.push_str("</div></div></div>");

    out.push_str("<div class=\"scf-content\">");
    render_notice(cx, notice, &mut out);

    if groups.is_empty() {
        out.push_str(
            "<div class=\"scf-empty-card\">\
             <div class=\"scf-empty-icon\"><span class=\"dashicons dashicons-welcome-widgets-menus\"></span></div>\
             <h2>Add Your First Field Group</h2>\
             <p>Field groups organize custom fields and control where they appear across your Posts, Pages, REST API, Shortcodes, and Block Bindings.</p>\
             <div class=\"scf-empty-actions\">\
               <a href=\"admin.php?page=wprs-cf&amp;action=new\" class=\"scf-btn scf-btn-primary scf-btn-lg\"><span class=\"dashicons dashicons-plus-alt2\"></span> Add Field Group</a>\
               <a href=\"admin.php?page=wprs-cf&amp;action=tools\" class=\"scf-btn scf-btn-secondary scf-btn-lg\">Import ACF / SCF JSON</a>\
             </div>\
             </div>",
        );
    } else {
        // Filter + search bar
        out.push_str("<div class=\"scf-list-toolbar\">");
        out.push_str(&format!(
            "<div class=\"scf-filter-pills\" role=\"tablist\">\
             <button type=\"button\" class=\"scf-pill is-active\" data-filter=\"all\">All <span class=\"scf-pill-count\">{total_count}</span></button>\
             <button type=\"button\" class=\"scf-pill\" data-filter=\"active\">Active <span class=\"scf-pill-count\">{active_count}</span></button>\
             <button type=\"button\" class=\"scf-pill\" data-filter=\"inactive\">Inactive <span class=\"scf-pill-count\">{inactive_count}</span></button>\
             </div>"
        ));
        out.push_str(
            "<div class=\"scf-search-wrap\">\
             <span class=\"dashicons dashicons-search\"></span>\
             <input type=\"search\" id=\"scf-group-search\" class=\"scf-search-input\" placeholder=\"Search field groups...\" />\
             </div>",
        );
        out.push_str("</div>");

        // Table card
        out.push_str("<div class=\"scf-card scf-table-card\">");
        out.push_str("<table class=\"scf-list-table\" id=\"scf-groups-table\">");
        out.push_str(
            "<thead><tr>\
             <th style=\"width:30%;\">Title</th>\
             <th style=\"width:24%;\">Location</th>\
             <th style=\"width:9%;text-align:center;\">Fields</th>\
             <th style=\"width:11%;\">Status</th>\
             <th style=\"width:10%;\">REST API</th>\
             <th style=\"width:16%;\">Key</th>\
             </tr></thead><tbody>",
        );

        for g in &groups {
            let title = safe_esc_html(cx, &g.title);
            let key_html = safe_esc_html(cx, &g.key);
            let key_attr = safe_esc_attr(cx, &g.key);
            let desc_html = if g.description.is_empty() {
                String::new()
            } else {
                format!(
                    "<div class=\"scf-row-desc\">{}</div>",
                    safe_esc_html(cx, &g.description)
                )
            };
            let state_attr = if g.active { "active" } else { "inactive" };
            let search_hay = safe_esc_attr(
                cx,
                &format!("{} {} {}", g.title, g.key, g.location_summary()).to_ascii_lowercase(),
            );

            let source_badge = match &g.source {
                GroupSource::Database => String::new(),
                GroupSource::ThemeJson(file) => format!(
                    " <span class=\"scf-badge scf-badge-neutral\" title=\"Read-only theme JSON file\">Theme JSON: {}</span>",
                    safe_esc_html(cx, file)
                ),
            };

            let status_cell = if g.active {
                "<span class=\"scf-status scf-status-active\"><span class=\"scf-dot\"></span>Active</span>"
            } else {
                "<span class=\"scf-status scf-status-inactive\"><span class=\"scf-dot\"></span>Inactive</span>"
            };
            let rest_cell = if g.show_in_rest {
                "<span class=\"scf-badge scf-badge-blue\">Enabled</span>"
            } else {
                "<span class=\"scf-badge scf-badge-neutral\">Off</span>"
            };

            // Location chips
            let mut loc_chips = String::new();
            for (gi, and_group) in g.location.iter().enumerate() {
                if gi > 0 {
                    loc_chips.push_str("<span class=\"scf-loc-or-inline\">or</span>");
                }
                let text = and_group
                    .iter()
                    .map(|r| {
                        let p = match r.param {
                            LocationParam::PostType => "Post Type",
                            LocationParam::PageTemplate => "Page Template",
                            LocationParam::OptionsPage => "Options Page",
                        };
                        let op = if r.operator == LocationOperator::Equals {
                            "="
                        } else {
                            "≠"
                        };
                        format!("{p} {op} {}", r.value)
                    })
                    .collect::<Vec<_>>()
                    .join(" &amp; ");
                loc_chips.push_str(&format!(
                    "<span class=\"scf-loc-chip\">{}</span>",
                    safe_esc_html(cx, &text).replace("&amp;amp;", "&amp;")
                ));
            }

            out.push_str(&format!(
                "<tr class=\"scf-group-row\" data-status=\"{state_attr}\" data-search=\"{search_hay}\">"
            ));
            out.push_str("<td><div class=\"scf-row-title\">");
            if g.source.is_read_only() {
                out.push_str(&format!("<span>{title}</span>"));
            } else {
                out.push_str(&format!(
                    "<a href=\"admin.php?page=wprs-cf&amp;action=edit&amp;key={key_attr}\">{title}</a>"
                ));
            }
            out.push_str(&source_badge);
            out.push_str("</div>");
            out.push_str(&desc_html);

            // Row actions
            out.push_str("<div class=\"scf-row-actions\">");
            if !g.source.is_read_only() {
                out.push_str(&format!(
                    "<a href=\"admin.php?page=wprs-cf&amp;action=edit&amp;key={key_attr}\">Edit</a><span class=\"scf-sep\">|</span>"
                ));
                let toggle_lbl = if g.active { "Deactivate" } else { "Activate" };
                out.push_str(&format!(
                    "<form method=\"post\" action=\"admin.php?page=wprs-cf\" class=\"scf-inline-form\">\
                     <input type=\"hidden\" name=\"_wpnonce\" value=\"{esc_nonce}\" />\
                     <input type=\"hidden\" name=\"wprs_cf_action\" value=\"toggle_group\" />\
                     <input type=\"hidden\" name=\"group_key\" value=\"{key_attr}\" />\
                     <button type=\"submit\" class=\"scf-link-btn\">{toggle_lbl}</button>\
                     </form><span class=\"scf-sep\">|</span>"
                ));
            }
            out.push_str(&format!(
                "<form method=\"post\" action=\"admin.php?page=wprs-cf\" class=\"scf-inline-form\">\
                 <input type=\"hidden\" name=\"_wpnonce\" value=\"{esc_nonce}\" />\
                 <input type=\"hidden\" name=\"wprs_cf_action\" value=\"duplicate_group\" />\
                 <input type=\"hidden\" name=\"group_key\" value=\"{key_attr}\" />\
                 <button type=\"submit\" class=\"scf-link-btn\">Duplicate</button>\
                 </form><span class=\"scf-sep\">|</span>"
            ));
            out.push_str(&format!(
                "<a href=\"admin.php?page=wprs-cf&amp;action=export&amp;key={key_attr}\">Export JSON</a>"
            ));
            if !g.source.is_read_only() {
                out.push_str(&format!(
                    "<span class=\"scf-sep\">|</span>\
                     <form method=\"post\" action=\"admin.php?page=wprs-cf\" class=\"scf-inline-form\">\
                     <input type=\"hidden\" name=\"_wpnonce\" value=\"{esc_nonce}\" />\
                     <input type=\"hidden\" name=\"wprs_cf_action\" value=\"delete_group\" />\
                     <input type=\"hidden\" name=\"group_key\" value=\"{key_attr}\" />\
                     <button type=\"submit\" class=\"scf-link-btn scf-link-danger\" onclick=\"return confirm('Delete this field group? Existing post values remain in wp_postmeta.');\">Delete</button>\
                     </form>"
                ));
            }
            out.push_str("</div></td>");

            out.push_str(&format!(
                "<td><div class=\"scf-loc-chips\">{loc_chips}</div></td>"
            ));
            out.push_str(&format!(
                "<td style=\"text-align:center;\"><span class=\"scf-count-badge\">{}</span></td>",
                g.fields.len()
            ));
            out.push_str(&format!("<td>{status_cell}</td>"));
            out.push_str(&format!("<td>{rest_cell}</td>"));
            out.push_str(&format!(
                "<td><button type=\"button\" class=\"scf-copy-chip\" data-copy=\"{key_attr}\" title=\"Click to copy group key\"><code>{key_html}</code></button></td>"
            ));
            out.push_str("</tr>");
        }
        out.push_str("</tbody></table></div>");
    }

    out.push_str("</div>");
    out.push_str(LIST_SCRIPT);
    out.push_str("</div>");
    out
}

fn render_tools<C: WprsCfContext>(cx: &mut C, notice: Option<(&str, &str)>) -> String {
    let groups = load_all_field_groups(cx);
    let nonce = cx.cf_create_nonce(ADMIN_NONCE_ACTION);
    let esc_nonce = safe_esc_attr(cx, &nonce);

    let mut out = String::with_capacity(12 * 1024);
    out.push_str(ADMIN_STYLES);
    out.push_str("<div class=\"scf-shell\">");
    render_top_nav("tools", &mut out);

    out.push_str("<div class=\"scf-headerbar\"><div class=\"scf-headerbar-inner\">");
    out.push_str("<h1 class=\"scf-page-title\">Tools</h1>");
    out.push_str("<div class=\"scf-headerbar-actions\"><a href=\"admin.php?page=wprs-cf\" class=\"scf-btn scf-btn-secondary\">&larr; Back to Field Groups</a></div>");
    out.push_str("</div></div>");

    out.push_str("<div class=\"scf-content\">");
    render_notice(cx, notice, &mut out);

    out.push_str("<div class=\"scf-tools-grid\">");

    // Export Card
    out.push_str("<div class=\"scf-card\">");
    out.push_str("<div class=\"scf-card-head\"><h2>Export Field Groups</h2><p>Select field groups to export as an ACF / SCF-compatible JSON file for version control or migration.</p></div>");
    out.push_str("<div class=\"scf-card-body\">");
    if groups.is_empty() {
        out.push_str("<p class=\"scf-muted\">No field groups to export yet.</p>");
    } else {
        out.push_str("<form method=\"post\" action=\"admin.php?page=wprs-cf\">");
        out.push_str(&format!(
            "<input type=\"hidden\" name=\"_wpnonce\" value=\"{esc_nonce}\" />"
        ));
        out.push_str("<input type=\"hidden\" name=\"wprs_cf_action\" value=\"export_selected\" />");
        out.push_str("<div class=\"scf-export-list\">");
        out.push_str("<label class=\"scf-export-item scf-export-all\"><input type=\"checkbox\" id=\"scf-export-select-all\" checked /> <strong>Select All Field Groups</strong></label>");
        for g in &groups {
            let kt = safe_esc_html(cx, &g.title);
            let ka = safe_esc_attr(cx, &g.key);
            out.push_str(&format!(
                "<label class=\"scf-export-item\"><input type=\"checkbox\" name=\"keys[]\" value=\"{ka}\" class=\"scf-export-cb\" checked /> <span>{kt}</span> <span class=\"scf-muted\">({} fields)</span></label>",
                g.fields.len()
            ));
        }
        out.push_str("</div>");
        out.push_str("<div class=\"scf-card-actions\"><button type=\"submit\" class=\"scf-btn scf-btn-primary\"><span class=\"dashicons dashicons-download\"></span> Export JSON File</button></div>");
        out.push_str("</form>");
    }
    out.push_str("</div></div>");

    // Import Card
    out.push_str("<div class=\"scf-card\">");
    out.push_str("<div class=\"scf-card-head\"><h2>Import Field Groups</h2><p>Upload an ACF / SCF <code>.json</code> export file or paste JSON below. Existing groups with the same key will be updated.</p></div>");
    out.push_str("<div class=\"scf-card-body\">");
    out.push_str("<form method=\"post\" action=\"admin.php?page=wprs-cf\">");
    out.push_str(&format!(
        "<input type=\"hidden\" name=\"_wpnonce\" value=\"{esc_nonce}\" />"
    ));
    out.push_str("<input type=\"hidden\" name=\"wprs_cf_action\" value=\"import_json\" />");
    out.push_str(
        "<div class=\"scf-file-drop\" id=\"scf-json-drop\">\
         <input type=\"file\" id=\"scf-json-file\" accept=\".json,application/json\" />\
         <label for=\"scf-json-file\" class=\"scf-btn scf-btn-secondary\"><span class=\"dashicons dashicons-upload\"></span> Choose .json File</label>\
         <span class=\"scf-muted\" id=\"scf-json-filename\">or paste JSON directly below</span>\
         </div>",
    );
    out.push_str("<textarea name=\"import_json\" id=\"scf-import-textarea\" rows=\"9\" class=\"scf-textarea scf-code\" placeholder=\"Paste an ACF, SCF, or WPRS-CF JSON object or array here...\"></textarea>");
    out.push_str("<div class=\"scf-card-actions\"><button type=\"submit\" class=\"scf-btn scf-btn-primary\"><span class=\"dashicons dashicons-database-import\"></span> Import JSON</button></div>");
    out.push_str("</form></div></div>");

    out.push_str("</div></div>");
    out.push_str(TOOLS_SCRIPT);
    out.push_str("</div>");
    out
}

fn render_editor<C: WprsCfContext>(
    cx: &mut C,
    existing: Option<&FieldGroup>,
    error: Option<&str>,
) -> String {
    let nonce = cx.cf_create_nonce(ADMIN_NONCE_ACTION);
    let esc_nonce = safe_esc_attr(cx, &nonce);

    let default_group = FieldGroup::new("", Vec::new());
    let group = existing.unwrap_or(&default_group);
    let esc_title = safe_esc_attr(cx, &group.title);
    let esc_key = safe_esc_attr(cx, if existing.is_some() { &group.key } else { "" });
    let esc_desc = safe_esc_html(cx, &group.description);
    let active_chk = if group.active { " checked" } else { "" };
    let rest_chk = if group.show_in_rest { " checked" } else { "" };
    let save_label = if existing.is_some() {
        "Save Changes"
    } else {
        "Save Field Group"
    };

    let mut out = String::with_capacity(24 * 1024);
    out.push_str(ADMIN_STYLES);
    out.push_str("<div class=\"scf-shell\">");
    render_top_nav("groups", &mut out);

    out.push_str(
        "<form method=\"post\" action=\"admin.php?page=wprs-cf\" id=\"wprs-cf-group-form\">",
    );
    out.push_str(&format!(
        "<input type=\"hidden\" name=\"_wpnonce\" value=\"{esc_nonce}\" />"
    ));
    out.push_str("<input type=\"hidden\" name=\"wprs_cf_action\" value=\"save_group\" />");

    // Sticky SCF-style Field Group Editor Header Bar
    out.push_str("<div class=\"scf-headerbar scf-headerbar-sticky\">");
    out.push_str("<div class=\"scf-headerbar-inner\">");
    out.push_str("<div class=\"scf-title-bar-left\">");
    out.push_str("<a href=\"admin.php?page=wprs-cf\" class=\"scf-back-btn\" title=\"Back to Field Groups\">&larr;</a>");
    out.push_str(&format!(
        "<input type=\"text\" id=\"group_title\" name=\"group_title\" value=\"{esc_title}\" class=\"scf-title-input\" placeholder=\"Field Group Title\" aria-label=\"Field Group Title\" required />"
    ));
    out.push_str("</div>");
    out.push_str("<div class=\"scf-headerbar-actions\">");
    out.push_str(&format!(
        "<label class=\"scf-switch-wrap\" title=\"Toggle whether this field group is active\">\
         <input type=\"checkbox\" id=\"group_active_top\" name=\"group_active\" value=\"1\" class=\"scf-switch-input\"{active_chk} />\
         <span class=\"scf-switch-track\"></span>\
         <span class=\"scf-switch-label\">Active</span>\
         </label>"
    ));
    out.push_str(&format!(
        "<button type=\"submit\" class=\"scf-btn scf-btn-primary\">{save_label}</button>"
    ));
    out.push_str("</div></div></div>");

    out.push_str("<div class=\"scf-content\">");
    if let Some(err) = error {
        render_notice(cx, Some(("error", err)), &mut out);
    }

    // 1. FIELDS CARD (SCF-style collapsible table)
    out.push_str(&format!(
        "<section class=\"scf-card scf-fields-card\" id=\"wprs-cf-fields-box\" data-next-field=\"{}\">",
        group.fields.len()
    ));
    out.push_str("<div class=\"scf-card-head scf-card-head-row\">");
    out.push_str("<div><h2>Fields</h2><p>Click any field row to configure its settings, or drag the handle to reorder.</p></div>");
    out.push_str("<button type=\"button\" class=\"scf-btn scf-btn-primary\" id=\"wprs-cf-add-field-top\"><span class=\"dashicons dashicons-plus-alt2\"></span> Add Field</button>");
    out.push_str("</div>");

    out.push_str(
        "<div class=\"scf-fields-header\">\
         <span class=\"scf-col-order\">#</span>\
         <span class=\"scf-col-label\">Label</span>\
         <span class=\"scf-col-name\">Name</span>\
         <span class=\"scf-col-type\">Type</span>\
         <span class=\"scf-col-toggle\"></span>\
         </div>",
    );

    out.push_str("<div id=\"wprs-cf-fields-list\" class=\"scf-fields-list\">");
    if group.fields.is_empty() {
        out.push_str(
            "<div class=\"scf-fields-empty\" id=\"scf-fields-empty\">\
             No fields yet. Click <strong>+ Add Field</strong> to add your first custom field.\
             </div>",
        );
    } else {
        for (idx, field) in group.fields.iter().enumerate() {
            render_builder_field_card(cx, idx, Some(field), false, &mut out);
        }
    }
    out.push_str("</div>");

    out.push_str("<template id=\"wprs-cf-field-template\">");
    render_builder_field_card(cx, usize::MAX, None, true, &mut out);
    out.push_str("</template>");

    out.push_str("<div class=\"scf-fields-footer\">");
    out.push_str("<span class=\"scf-muted\">Tip: Drag rows by the <strong>&#x22EE;&#x22EE;</strong> grip to reorder fields.</span>");
    out.push_str("<button type=\"button\" class=\"scf-btn scf-btn-primary\" id=\"wprs-cf-add-field\"><span class=\"dashicons dashicons-plus-alt2\"></span> Add Field</button>");
    out.push_str("</div>");
    out.push_str("</section>");

    // 2. SETTINGS CARD (SCF 6.x tabbed box: Location Rules | Presentation | Group Settings)
    out.push_str("<section class=\"scf-card scf-settings-card\">");
    out.push_str("<div class=\"scf-card-head\"><h2>Settings</h2></div>");
    out.push_str(
        "<div class=\"scf-tabs\" role=\"tablist\">\
         <button type=\"button\" class=\"scf-tab is-active\" data-settings-tab=\"location\">Location Rules</button>\
         <button type=\"button\" class=\"scf-tab\" data-settings-tab=\"presentation\">Presentation</button>\
         <button type=\"button\" class=\"scf-tab\" data-settings-tab=\"group\">Group Settings</button>\
         </div>",
    );

    // Tab 1: Location Rules
    let next_loc_group = group.location.len().max(1);
    out.push_str(&format!(
        "<div class=\"scf-tab-panel is-active\" data-settings-panel=\"location\" id=\"scf-location-panel\" data-next-group=\"{next_loc_group}\">"
    ));
    out.push_str("<div class=\"scf-setting-row scf-setting-row-stack\">");
    out.push_str("<div class=\"scf-setting-label\"><strong>Show this field group if</strong><p class=\"scf-muted\">Create rules to determine which edit screens show these fields.</p></div>");
    out.push_str("<div id=\"wprs-cf-locations\" class=\"scf-loc-groups\">");
    for (g_idx, and_group) in group.location.iter().enumerate() {
        render_location_group(cx, g_idx, and_group, &mut out);
    }
    out.push_str("</div>");
    out.push_str("<p style=\"margin:12px 0 0;\"><button type=\"button\" class=\"scf-btn scf-btn-secondary\" id=\"scf-add-loc-group\">+ Add rule group</button></p>");
    out.push_str("</div></div>");

    // Tab 2: Presentation
    out.push_str("<div class=\"scf-tab-panel\" data-settings-panel=\"presentation\">");
    out.push_str(&format!(
        "<div class=\"scf-setting-row\">\
         <div class=\"scf-setting-label\"><label for=\"group_menu_order\"><strong>Order No.</strong></label><p class=\"scf-muted\">Field groups with a lower number appear higher on the edit screen.</p></div>\
         <div class=\"scf-setting-input\"><input type=\"number\" id=\"group_menu_order\" name=\"group_menu_order\" value=\"{}\" class=\"scf-input scf-input-sm\" /></div>\
         </div>",
        group.menu_order
    ));
    out.push_str(&format!(
        "<div class=\"scf-setting-row\">\
         <div class=\"scf-setting-label\"><label for=\"group_description\"><strong>Description</strong></label><p class=\"scf-muted\">Shown in the Field Groups list and above fields on the edit screen.</p></div>\
         <div class=\"scf-setting-input\"><textarea id=\"group_description\" name=\"group_description\" rows=\"3\" class=\"scf-textarea\" placeholder=\"Optional description of what these fields are for...\">{esc_desc}</textarea></div>\
         </div>"
    ));
    out.push_str("</div>");

    // Tab 3: Group Settings
    out.push_str("<div class=\"scf-tab-panel\" data-settings-panel=\"group\">");
    out.push_str(&format!(
        "<div class=\"scf-setting-row\">\
         <div class=\"scf-setting-label\"><strong>Show in REST API</strong><p class=\"scf-muted\">Expose this group&#8217;s fields under <code>wprs_cf</code> and <code>acf</code> in <code>/wp/v2/posts</code> &amp; <code>/wp/v2/pages</code>.</p></div>\
         <div class=\"scf-setting-input\">\
           <label class=\"scf-switch-wrap\">\
             <input type=\"checkbox\" name=\"group_show_in_rest\" value=\"1\" class=\"scf-switch-input\"{rest_chk} />\
             <span class=\"scf-switch-track\"></span>\
             <span class=\"scf-switch-label\">Expose in REST API</span>\
           </label>\
         </div>\
         </div>"
    ));
    out.push_str(&format!(
        "<div class=\"scf-setting-row\">\
         <div class=\"scf-setting-label\"><label for=\"group_key\"><strong>Group Key</strong></label><p class=\"scf-muted\">Unique identifier used for JSON import/export. Leave blank to auto-generate from title.</p></div>\
         <div class=\"scf-setting-input\"><input type=\"text\" id=\"group_key\" name=\"group_key\" value=\"{esc_key}\" class=\"scf-input scf-code\" placeholder=\"group_auto_generated\" /></div>\
         </div>"
    ));
    out.push_str("</div>");

    out.push_str("</section>");

    // Bottom Save bar
    out.push_str("<div class=\"scf-bottom-bar\">");
    out.push_str(
        "<a href=\"admin.php?page=wprs-cf\" class=\"scf-btn scf-btn-secondary\">Cancel</a>",
    );
    out.push_str(&format!(
        "<button type=\"submit\" class=\"scf-btn scf-btn-primary scf-btn-lg\">{save_label}</button>"
    ));
    out.push_str("</div>");

    out.push_str("</div></form>");
    out.push_str(BUILDER_SCRIPT);
    out.push_str("</div>");
    out
}

fn field_type_options_html(selected: FieldType) -> String {
    let groups: &[(&str, &[FieldType])] = &[
        (
            "Basic",
            &[
                FieldType::Text,
                FieldType::Textarea,
                FieldType::Number,
                FieldType::Email,
                FieldType::Url,
            ],
        ),
        (
            "Content",
            &[FieldType::Image, FieldType::Wysiwyg, FieldType::Link],
        ),
        (
            "Choice",
            &[
                FieldType::Select,
                FieldType::Checkbox,
                FieldType::Radio,
                FieldType::TrueFalse,
            ],
        ),
        ("Relational", &[FieldType::PostObject]),
        ("Advanced", &[FieldType::Date, FieldType::Color]),
        ("Layout", &[FieldType::Group, FieldType::Repeater]),
    ];
    let mut out = String::new();
    for (label, types) in groups {
        out.push_str(&format!("<optgroup label=\"{label}\">"));
        for ft in *types {
            let sel = if *ft == selected { " selected" } else { "" };
            out.push_str(&format!(
                "<option value=\"{}\"{sel}>{}</option>",
                ft.as_str(),
                ft.label()
            ));
        }
        out.push_str("</optgroup>");
    }
    out
}

fn render_builder_field_card<C: WprsCfContext>(
    cx: &mut C,
    idx: usize,
    field: Option<&FieldDef>,
    start_open: bool,
    out: &mut String,
) {
    let idx_str = if idx == usize::MAX {
        "__FIDX__".to_owned()
    } else {
        idx.to_string()
    };
    let order_num = if idx == usize::MAX {
        "__NUM__".to_owned()
    } else {
        (idx + 1).to_string()
    };

    let raw_label = field.map(|f| f.label.as_str()).unwrap_or("");
    let raw_name = field.map(|f| f.name.as_str()).unwrap_or("");
    let display_label = if raw_label.is_empty() {
        "(no label)"
    } else {
        raw_label
    };
    let display_name = if raw_name.is_empty() {
        "field_name"
    } else {
        raw_name
    };
    let label = safe_esc_attr(cx, raw_label);
    let label_html = safe_esc_html(cx, display_label);
    let name = safe_esc_attr(cx, raw_name);
    let name_html = safe_esc_html(cx, display_name);
    let key = field.map(|f| safe_esc_attr(cx, &f.key)).unwrap_or_default();
    let instr = field
        .map(|f| safe_esc_attr(cx, &f.instructions))
        .unwrap_or_default();
    let ph = field
        .map(|f| safe_esc_attr(cx, &f.placeholder))
        .unwrap_or_default();
    let dv = field
        .and_then(|f| f.default_value.as_ref())
        .map(|v| safe_esc_attr(cx, &crate::legacy::storage::json_to_scalar_string(v)))
        .unwrap_or_default();
    let req_chk = if field.is_some_and(|f| f.required) {
        " checked"
    } else {
        ""
    };
    let req_star_cls = if field.is_some_and(|f| f.required) {
        "scf-req-star"
    } else {
        "scf-req-star is-hidden"
    };
    let cur_type = field.map(|f| f.field_type).unwrap_or(FieldType::Text);
    let cur_rf = field
        .map(|f| f.return_format)
        .unwrap_or(ReturnFormat::Value);
    let choices_txt = field
        .map(|f| safe_esc_html(cx, &format_choices_text(&f.choices)))
        .unwrap_or_default();
    let sub_fields_json = field
        .filter(|f| !f.sub_fields.is_empty())
        .and_then(|f| serde_json::to_string(&f.sub_fields).ok())
        .map(|s| safe_esc_attr(cx, &s))
        .unwrap_or_default();
    let touched_attr = if !raw_name.is_empty() {
        " data-touched=\"1\""
    } else {
        ""
    };
    let open_cls = if start_open {
        "wprs-cf-field-card scf-field-item is-open"
    } else {
        "wprs-cf-field-card scf-field-item"
    };

    out.push_str(&format!(
        "<div class=\"{open_cls}\" data-field-type=\"{}\" draggable=\"true\">",
        cur_type.as_str()
    ));
    out.push_str(&format!(
        "<input type=\"hidden\" name=\"fields[{idx_str}][key]\" value=\"{key}\" class=\"scf-field-key-input\" />"
    ));

    // Collapsed/Expanded Summary Header Bar
    out.push_str("<div class=\"scf-field-handle\">");
    out.push_str(&format!(
        "<div class=\"scf-col-order\">\
         <span class=\"scf-drag-grip\" title=\"Drag to reorder\" aria-hidden=\"true\">&#x22EE;&#x22EE;</span>\
         <span class=\"scf-order-num\">{order_num}</span>\
         </div>"
    ));
    out.push_str(&format!(
        "<div class=\"scf-col-label\">\
         <div class=\"scf-field-title-line\">\
           <strong class=\"scf-summary-label\">{label_html}</strong>\
           <span class=\"{req_star_cls}\" title=\"Required\">*</span>\
         </div>\
         <div class=\"scf-field-row-actions\">\
           <button type=\"button\" class=\"scf-link-btn scf-toggle-field\">Edit</button><span class=\"scf-sep\">|</span>\
           <button type=\"button\" class=\"scf-link-btn scf-dup-field\">Duplicate</button><span class=\"scf-sep\">|</span>\
           <button type=\"button\" class=\"scf-link-btn scf-move-up\" title=\"Move Up\">Move Up</button><span class=\"scf-sep\">|</span>\
           <button type=\"button\" class=\"scf-link-btn scf-move-down\" title=\"Move Down\">Move Down</button><span class=\"scf-sep\">|</span>\
           <button type=\"button\" class=\"scf-link-btn scf-link-danger wprs-cf-remove-field\">Delete</button>\
         </div>\
         </div>"
    ));
    out.push_str(&format!(
        "<div class=\"scf-col-name\"><code class=\"scf-summary-name\">{name_html}</code></div>"
    ));
    out.push_str(&format!(
        "<div class=\"scf-col-type\"><span class=\"scf-type-pill scf-summary-type\">{}</span></div>",
        cur_type.label()
    ));
    out.push_str(
        "<div class=\"scf-col-toggle\"><button type=\"button\" class=\"scf-chevron-btn scf-toggle-field\" aria-label=\"Toggle field settings\"><span class=\"dashicons dashicons-arrow-down-alt2\"></span></button></div>",
    );
    out.push_str("</div>");

    // Collapsible Field Settings Panel (SCF 6.x Tabs: General | Validation | Presentation | Usage)
    out.push_str("<div class=\"scf-field-settings\">");
    out.push_str(
        "<div class=\"scf-field-tabs\" role=\"tablist\">\
         <button type=\"button\" class=\"scf-ftab is-active\" data-ftab=\"general\">General</button>\
         <button type=\"button\" class=\"scf-ftab\" data-ftab=\"validation\">Validation</button>\
         <button type=\"button\" class=\"scf-ftab\" data-ftab=\"presentation\">Presentation</button>\
         <button type=\"button\" class=\"scf-ftab\" data-ftab=\"usage\">Usage</button>\
         </div>",
    );

    // Tab: General
    out.push_str("<div class=\"scf-ftab-panel is-active\" data-fpanel=\"general\">");

    out.push_str(&format!(
        "<div class=\"scf-fsetting\">\
         <div class=\"scf-fsetting-label\"><label>Field Type <span class=\"scf-req-star\">*</span></label><p class=\"scf-muted\">Choose what kind of data this field stores.</p></div>\
         <div class=\"scf-fsetting-input\"><select name=\"fields[{idx_str}][type]\" class=\"scf-select scf-type-select\">{}</select></div>\
         </div>",
        field_type_options_html(cur_type)
    ));

    out.push_str(&format!(
        "<div class=\"scf-fsetting\">\
         <div class=\"scf-fsetting-label\"><label>Field Label <span class=\"scf-req-star\">*</span></label><p class=\"scf-muted\">Shown to editors on the post edit screen.</p></div>\
         <div class=\"scf-fsetting-input\"><input type=\"text\" name=\"fields[{idx_str}][label]\" value=\"{label}\" class=\"scf-input wprs-cf-label-input\" placeholder=\"e.g. Hero Subtitle\" required /></div>\
         </div>"
    ));

    out.push_str(&format!(
        "<div class=\"scf-fsetting\">\
         <div class=\"scf-fsetting-label\"><label>Field Name <span class=\"scf-req-star\">*</span></label><p class=\"scf-muted\">Single word, no spaces. Used in shortcodes, Block Bindings, and REST API.</p></div>\
         <div class=\"scf-fsetting-input\"><input type=\"text\" name=\"fields[{idx_str}][name]\" value=\"{name}\" class=\"scf-input scf-code wprs-cf-name-input\" placeholder=\"e.g. hero_subtitle\"{touched_attr} /></div>\
         </div>"
    ));

    // Contextual: Choices (Select, Checkbox, Radio)
    out.push_str(&format!(
        "<div class=\"scf-fsetting\" data-show-types=\"select,checkbox,radio\">\
         <div class=\"scf-fsetting-label\"><label>Choices</label><p class=\"scf-muted\">Enter each choice on a new line.<br />Use <code>value : Label</code> for separate value &amp; label.</p></div>\
         <div class=\"scf-fsetting-input\"><textarea name=\"fields[{idx_str}][choices]\" rows=\"4\" class=\"scf-textarea scf-code\" placeholder=\"red : Red&#10;blue : Blue&#10;green : Green\">{choices_txt}</textarea></div>\
         </div>"
    ));

    // Contextual: Return Format (Select, Checkbox, Radio, Image, PostObject, Link)
    out.push_str(&format!(
        "<div class=\"scf-fsetting\" data-show-types=\"select,checkbox,radio,image,post_object,link\">\
         <div class=\"scf-fsetting-label\"><label>Return Format</label><p class=\"scf-muted\">Format returned by REST API and template helpers.</p></div>\
         <div class=\"scf-fsetting-input\"><select name=\"fields[{idx_str}][return_format]\" class=\"scf-select scf-rf-select\" data-current-rf=\"{}\">",
        cur_rf.as_str()
    ));
    for (rf, lbl) in [
        (ReturnFormat::Value, "Value"),
        (ReturnFormat::Array, "Array (Full Object)"),
        (ReturnFormat::Url, "URL"),
        (ReturnFormat::Id, "ID"),
        (ReturnFormat::Object, "Post Object"),
        (ReturnFormat::Label, "Label"),
        (ReturnFormat::Both, "Both (Value & Label)"),
    ] {
        let sel = if rf == cur_rf { " selected" } else { "" };
        out.push_str(&format!(
            "<option value=\"{}\"{sel}>{lbl}</option>",
            rf.as_str()
        ));
    }
    out.push_str("</select></div></div>");

    // Contextual: Default Value
    out.push_str(&format!(
        "<div class=\"scf-fsetting\" data-show-types=\"text,textarea,number,email,url,wysiwyg,select,radio,true_false,date,color\">\
         <div class=\"scf-fsetting-label\"><label>Default Value</label><p class=\"scf-muted\">Appears when creating a new post.</p></div>\
         <div class=\"scf-fsetting-input\"><input type=\"text\" name=\"fields[{idx_str}][default_value]\" value=\"{dv}\" class=\"scf-input\" placeholder=\"Optional default value\" /></div>\
         </div>"
    ));

    // Contextual: Visual Sub-Fields Builder (Group, Repeater)
    out.push_str(&format!(
        "<div class=\"scf-fsetting scf-fsetting-stack\" data-show-types=\"group,repeater\">\
         <div class=\"scf-fsetting-label\"><label>Sub Fields</label><p class=\"scf-muted\">Define the nested fields inside this Group or Repeater.</p></div>\
         <div class=\"scf-subfields-wrap\">\
           <input type=\"hidden\" name=\"fields[{idx_str}][sub_fields_json]\" value=\"{sub_fields_json}\" class=\"scf-subfields-hidden\" />\
           <div class=\"scf-subfields-head\"><span>Label</span><span>Name</span><span>Type</span><span></span></div>\
           <div class=\"scf-subfields-list\"></div>\
           <div class=\"scf-subfields-footer\">\
             <button type=\"button\" class=\"scf-btn scf-btn-secondary scf-btn-sm scf-add-subfield\">+ Add Sub Field</button>\
           </div>\
         </div>\
         </div>"
    ));

    out.push_str("</div>"); // end General panel

    // Tab: Validation
    out.push_str("<div class=\"scf-ftab-panel\" data-fpanel=\"validation\">");
    out.push_str(&format!(
        "<div class=\"scf-fsetting\">\
         <div class=\"scf-fsetting-label\"><label>Required</label><p class=\"scf-muted\">Require editors to enter a value before saving.</p></div>\
         <div class=\"scf-fsetting-input\">\
           <label class=\"scf-switch-wrap\">\
             <input type=\"checkbox\" name=\"fields[{idx_str}][required]\" value=\"1\" class=\"scf-switch-input scf-req-toggle\"{req_chk} />\
             <span class=\"scf-switch-track\"></span>\
             <span class=\"scf-switch-label\">Field is required</span>\
           </label>\
         </div>\
         </div>"
    ));
    out.push_str("</div>");

    // Tab: Presentation
    out.push_str("<div class=\"scf-ftab-panel\" data-fpanel=\"presentation\">");
    out.push_str(&format!(
        "<div class=\"scf-fsetting\">\
         <div class=\"scf-fsetting-label\"><label>Instructions</label><p class=\"scf-muted\">Helpful guidance displayed below the field on edit screens.</p></div>\
         <div class=\"scf-fsetting-input\"><input type=\"text\" name=\"fields[{idx_str}][instructions]\" value=\"{instr}\" class=\"scf-input\" placeholder=\"e.g. Displayed beneath the main headline\" /></div>\
         </div>"
    ));
    out.push_str(&format!(
        "<div class=\"scf-fsetting\" data-show-types=\"text,textarea,number,email,url\">\
         <div class=\"scf-fsetting-label\"><label>Placeholder Text</label><p class=\"scf-muted\">Appears inside the input when empty.</p></div>\
         <div class=\"scf-fsetting-input\"><input type=\"text\" name=\"fields[{idx_str}][placeholder]\" value=\"{ph}\" class=\"scf-input\" placeholder=\"e.g. Enter value...\" /></div>\
         </div>"
    ));
    out.push_str("</div>");

    // Tab: Usage
    out.push_str("<div class=\"scf-ftab-panel\" data-fpanel=\"usage\">");
    out.push_str(&format!(
        "<div class=\"scf-fsetting\">\
         <div class=\"scf-fsetting-label\"><label>Shortcode</label><p class=\"scf-muted\">Paste into any post, page, or Shortcode block.</p></div>\
         <div class=\"scf-fsetting-input\"><div class=\"scf-usage-row\"><code class=\"scf-usage-shortcode\">[wprs_cf field=\"{name_html}\"]</code> <button type=\"button\" class=\"scf-btn scf-btn-secondary scf-btn-sm scf-copy-prev\">Copy</button></div></div>\
         </div>"
    ));
    out.push_str(&format!(
        "<div class=\"scf-fsetting\">\
         <div class=\"scf-fsetting-label\"><label>Block Binding</label><p class=\"scf-muted\">Bind Paragraph, Heading, Image, or Button blocks in the Site Editor.</p></div>\
         <div class=\"scf-fsetting-input\"><div class=\"scf-usage-row\"><code class=\"scf-usage-binding\">source: wprs-cf/field &middot; key: {name_html}</code></div></div>\
         </div>"
    ));
    out.push_str(&format!(
        "<div class=\"scf-fsetting\">\
         <div class=\"scf-fsetting-label\"><label>REST API</label><p class=\"scf-muted\">Available on <code>/wp/v2/posts</code> &amp; <code>/wp/v2/pages</code> when enabled.</p></div>\
         <div class=\"scf-fsetting-input\"><div class=\"scf-usage-row\"><code class=\"scf-usage-rest\">wprs_cf.{name_html}</code></div></div>\
         </div>"
    ));
    out.push_str("</div>");

    out.push_str(
        "<div class=\"scf-field-settings-footer\">\
         <button type=\"button\" class=\"scf-btn scf-btn-secondary scf-btn-sm scf-toggle-field\">Close Field</button>\
         </div>",
    );
    out.push_str("</div></div>");
}

fn render_location_group<C: WprsCfContext>(
    cx: &mut C,
    g_idx: usize,
    and_group: &[LocationRule],
    out: &mut String,
) {
    out.push_str(&format!(
        "<div class=\"scf-loc-group\" data-group-idx=\"{g_idx}\" data-next-rule=\"{}\">",
        and_group.len()
    ));
    if g_idx > 0 {
        out.push_str("<div class=\"scf-loc-or-divider\"><span>or</span></div>");
    }
    out.push_str("<div class=\"scf-loc-rows\">");
    for (r_idx, rule) in and_group.iter().enumerate() {
        render_location_rule_row(cx, g_idx, r_idx, rule, out);
    }
    out.push_str("</div></div>");
}

fn render_location_rule_row<C: WprsCfContext>(
    cx: &mut C,
    g_idx: usize,
    r_idx: usize,
    rule: &LocationRule,
    out: &mut String,
) {
    let val_attr = safe_esc_attr(cx, &rule.value);
    out.push_str("<div class=\"scf-loc-row\">");
    out.push_str(&format!(
        "<select name=\"location[{g_idx}][{r_idx}][param]\" class=\"scf-select scf-loc-param\">"
    ));
    for (p, lbl) in [
        (LocationParam::PostType, "Post Type"),
        (LocationParam::PageTemplate, "Page Template"),
        (LocationParam::OptionsPage, "Options Page"),
    ] {
        let sel = if rule.param == p { " selected" } else { "" };
        out.push_str(&format!(
            "<option value=\"{}\"{sel}>{lbl}</option>",
            p.as_str()
        ));
    }
    out.push_str("</select>");
    out.push_str(&format!(
        "<select name=\"location[{g_idx}][{r_idx}][operator]\" class=\"scf-select scf-loc-op\">"
    ));
    let eq_sel = if rule.operator == LocationOperator::Equals {
        " selected"
    } else {
        ""
    };
    let neq_sel = if rule.operator == LocationOperator::NotEquals {
        " selected"
    } else {
        ""
    };
    out.push_str(&format!(
        "<option value=\"==\"{eq_sel}>is equal to</option><option value=\"!=\"{neq_sel}>is not equal to</option></select>"
    ));

    // Smart value control: dropdown for Post Type (with custom fallback), text input otherwise
    out.push_str(&format!(
        "<div class=\"scf-loc-val-wrap\" data-initial-val=\"{val_attr}\">"
    ));
    if rule.param == LocationParam::PostType && matches!(rule.value.as_str(), "post" | "page") {
        let post_sel = if rule.value == "post" {
            " selected"
        } else {
            ""
        };
        let page_sel = if rule.value == "page" {
            " selected"
        } else {
            ""
        };
        out.push_str(&format!(
            "<select name=\"location[{g_idx}][{r_idx}][value]\" class=\"scf-select scf-loc-value\">\
             <option value=\"post\"{post_sel}>Post</option>\
             <option value=\"page\"{page_sel}>Page</option>\
             </select>"
        ));
    } else {
        let ph = match rule.param {
            LocationParam::PostType => "post, page...",
            LocationParam::PageTemplate => "default, page-no-title...",
            LocationParam::OptionsPage => "options",
        };
        out.push_str(&format!(
            "<input type=\"text\" name=\"location[{g_idx}][{r_idx}][value]\" value=\"{val_attr}\" class=\"scf-input scf-loc-value\" placeholder=\"{ph}\" />"
        ));
    }
    out.push_str("</div>");

    out.push_str(
        "<button type=\"button\" class=\"scf-btn scf-btn-secondary scf-btn-sm scf-loc-add-and\">and</button>",
    );
    out.push_str(
        "<button type=\"button\" class=\"scf-icon-btn scf-loc-remove\" title=\"Remove rule\" aria-label=\"Remove rule\">&minus;</button>",
    );
    out.push_str("</div>");
}

const ADMIN_STYLES: &str = r#"<style>
#wpbody-content { padding-bottom: 48px; }
.scf-shell { margin: 0 0 0 -20px; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, Oxygen-Sans, Ubuntu, Cantarell, "Helvetica Neue", sans-serif; color: #1d2327; }
@media (max-width: 782px) { .scf-shell { margin-left: -10px; } }
.scf-shell * { box-sizing: border-box; }

/* Top Brand Bar */
.scf-topbar { background: #fff; border-bottom: 1px solid #dcdcde; padding: 0 28px; }
.scf-topbar-inner { display: flex; align-items: center; gap: 28px; height: 52px; max-width: 1220px; }
.scf-brand { display: inline-flex; align-items: center; gap: 10px; text-decoration: none; color: #1d2327; font-weight: 600; font-size: 14px; }
.scf-brand:hover { color: #2271b1; }
.scf-brand-mark { display: inline-flex; align-items: center; justify-content: center; width: 28px; height: 28px; border-radius: 7px; background: #2271b1; color: #fff; font-weight: 700; font-size: 12px; letter-spacing: 0.03em; }
.scf-nav { display: flex; align-items: center; gap: 4px; height: 100%; }
.scf-nav-tab { display: inline-flex; align-items: center; height: 100%; padding: 0 14px; text-decoration: none; color: #50575e; font-size: 13px; font-weight: 500; border-bottom: 2px solid transparent; margin-bottom: -1px; transition: color .12s, border-color .12s; }
.scf-nav-tab:hover { color: #1d2327; }
.scf-nav-tab.is-active { color: #2271b1; border-bottom-color: #2271b1; font-weight: 600; }

/* Header Bar (Sticky on Editor) */
.scf-headerbar { background: #fff; border-bottom: 1px solid #dcdcde; padding: 14px 28px; }
.scf-headerbar-sticky { position: sticky; top: 32px; z-index: 40; box-shadow: 0 1px 3px rgba(0,0,0,.04); }
.scf-headerbar-inner { display: flex; align-items: center; justify-content: space-between; gap: 16px; max-width: 1220px; flex-wrap: wrap; }
.scf-page-title { margin: 0; font-size: 20px; font-weight: 600; line-height: 1.3; color: #1d2327; }
.scf-headerbar-actions { display: flex; align-items: center; gap: 12px; }
.scf-title-bar-left { display: flex; align-items: center; gap: 10px; flex: 1; min-width: 240px; }
.scf-back-btn { display: inline-flex; align-items: center; justify-content: center; width: 32px; height: 32px; border-radius: 6px; border: 1px solid #dcdcde; background: #f6f7f7; color: #2c3338; text-decoration: none; font-size: 16px; flex-shrink: 0; }
.scf-back-btn:hover { background: #f0f0f1; border-color: #8c8f94; color: #1d2327; }
.scf-title-input { flex: 1; max-width: 520px; font-size: 18px; font-weight: 600; padding: 6px 12px; border: 1px solid #dcdcde; border-radius: 6px; background: #fff; color: #1d2327; transition: border-color .15s, box-shadow .15s; }
.scf-title-input:focus { border-color: #2271b1; box-shadow: 0 0 0 1px #2271b1; outline: none; }

/* Main Content Area */
.scf-content { padding: 24px 28px; max-width: 1276px; }
.scf-muted { color: #646970; font-size: 12.5px; margin: 4px 0 0; line-height: 1.45; }
.scf-code { font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace; font-size: 12.5px; }

/* Notices */
.scf-notice { display: flex; align-items: center; justify-content: space-between; padding: 11px 16px; border-radius: 6px; margin-bottom: 18px; font-size: 13.5px; font-weight: 500; border: 1px solid; }
.scf-notice-success { background: #edfaef; border-color: #68de7c; color: #00450c; }
.scf-notice-error { background: #fcf0f1; border-color: #f86368; color: #8a2424; }
.scf-notice-close { background: none; border: none; font-size: 18px; line-height: 1; cursor: pointer; color: inherit; opacity: .7; padding: 0 4px; }
.scf-notice-close:hover { opacity: 1; }

/* Buttons */
.scf-btn { display: inline-flex; align-items: center; gap: 6px; padding: 7px 14px; border-radius: 6px; font-size: 13px; font-weight: 500; line-height: 1.4; cursor: pointer; text-decoration: none; border: 1px solid transparent; transition: background .12s, border-color .12s, color .12s; white-space: nowrap; }
.scf-btn .dashicons { font-size: 16px; width: 16px; height: 16px; line-height: 16px; }
.scf-btn-primary { background: #2271b1; color: #fff; border-color: #2271b1; }
.scf-btn-primary:hover, .scf-btn-primary:focus { background: #135e96; border-color: #135e96; color: #fff; }
.scf-btn-secondary { background: #fff; color: #2c3338; border-color: #c3c4c7; }
.scf-btn-secondary:hover, .scf-btn-secondary:focus { background: #f6f7f7; border-color: #8c8f94; color: #1d2327; }
.scf-btn-sm { padding: 4px 10px; font-size: 12px; }
.scf-btn-lg { padding: 9px 18px; font-size: 14px; }
.scf-icon-btn { display: inline-flex; align-items: center; justify-content: center; width: 30px; height: 30px; border-radius: 6px; border: 1px solid #dcdcde; background: #fff; color: #646970; cursor: pointer; font-size: 16px; }
.scf-icon-btn:hover { border-color: #d63638; color: #d63638; background: #fcf0f1; }

/* Toggle Switch */
.scf-switch-wrap { display: inline-flex; align-items: center; gap: 8px; cursor: pointer; user-select: none; }
.scf-switch-input { position: absolute; opacity: 0; width: 0; height: 0; }
.scf-switch-track { position: relative; width: 36px; height: 20px; background: #c3c4c7; border-radius: 999px; transition: background .15s; flex-shrink: 0; }
.scf-switch-track::after { content: ""; position: absolute; top: 2px; left: 2px; width: 16px; height: 16px; border-radius: 50%; background: #fff; box-shadow: 0 1px 2px rgba(0,0,0,.2); transition: transform .15s; }
.scf-switch-input:checked + .scf-switch-track { background: #2271b1; }
.scf-switch-input:checked + .scf-switch-track::after { transform: translateX(16px); }
.scf-switch-input:focus-visible + .scf-switch-track { box-shadow: 0 0 0 2px #fff, 0 0 0 4px #2271b1; }
.scf-switch-label { font-size: 13px; font-weight: 500; color: #2c3338; }

/* Cards */
.scf-card { background: #fff; border: 1px solid #dcdcde; border-radius: 8px; margin-bottom: 20px; box-shadow: 0 1px 2px rgba(0,0,0,.03); overflow: hidden; }
.scf-card-head { padding: 16px 20px; border-bottom: 1px solid #f0f0f1; }
.scf-card-head h2 { margin: 0; font-size: 15px; font-weight: 600; color: #1d2327; }
.scf-card-head p { margin: 4px 0 0; font-size: 12.5px; color: #646970; }
.scf-card-head-row { display: flex; align-items: center; justify-content: space-between; gap: 12px; }
.scf-card-body { padding: 20px; }
.scf-card-actions { margin-top: 16px; display: flex; gap: 10px; }

/* Empty State */
.scf-empty-card { background: #fff; border: 1px solid #dcdcde; border-radius: 10px; padding: 52px 24px; text-align: center; max-width: 620px; margin: 28px auto; }
.scf-empty-icon { width: 56px; height: 56px; border-radius: 14px; background: #f0f6fc; color: #2271b1; display: inline-flex; align-items: center; justify-content: center; margin-bottom: 16px; }
.scf-empty-icon .dashicons { font-size: 28px; width: 28px; height: 28px; }
.scf-empty-card h2 { margin: 0 0 8px; font-size: 20px; font-weight: 600; }
.scf-empty-card p { margin: 0 auto 22px; max-width: 460px; color: #646970; font-size: 14px; line-height: 1.55; }
.scf-empty-actions { display: flex; justify-content: center; gap: 10px; flex-wrap: wrap; }

/* List Toolbar & Table */
.scf-list-toolbar { display: flex; align-items: center; justify-content: space-between; gap: 12px; margin-bottom: 14px; flex-wrap: wrap; }
.scf-filter-pills { display: flex; gap: 6px; }
.scf-pill { display: inline-flex; align-items: center; gap: 6px; padding: 5px 12px; border-radius: 999px; border: 1px solid #dcdcde; background: #fff; color: #50575e; font-size: 12.5px; font-weight: 500; cursor: pointer; }
.scf-pill:hover { border-color: #8c8f94; color: #1d2327; }
.scf-pill.is-active { background: #2271b1; border-color: #2271b1; color: #fff; }
.scf-pill-count { opacity: .8; font-size: 11.5px; }
.scf-search-wrap { position: relative; display: flex; align-items: center; }
.scf-search-wrap .dashicons { position: absolute; left: 10px; color: #8c8f94; font-size: 16px; width: 16px; height: 16px; pointer-events: none; }
.scf-search-wrap input.scf-search-input { padding: 6px 12px 6px 34px; border: 1px solid #c3c4c7; border-radius: 6px; font-size: 13px; width: 240px; background: #fff; }
.scf-search-wrap input.scf-search-input:focus { border-color: #2271b1; box-shadow: 0 0 0 1px #2271b1; outline: none; }

.scf-list-table { width: 100%; border-collapse: collapse; }
.scf-list-table th { text-align: left; padding: 11px 16px; font-size: 12px; font-weight: 600; text-transform: uppercase; letter-spacing: .04em; color: #646970; background: #f9f9fa; border-bottom: 1px solid #dcdcde; }
.scf-list-table td { padding: 14px 16px; border-bottom: 1px solid #f0f0f1; vertical-align: top; font-size: 13px; }
.scf-list-table tr:last-child td { border-bottom: none; }
.scf-list-table tbody tr:hover { background: #fafbfc; }
.scf-row-title { font-size: 14px; font-weight: 600; margin-bottom: 2px; }
.scf-row-title a { color: #1d2327; text-decoration: none; }
.scf-row-title a:hover { color: #2271b1; }
.scf-row-desc { font-size: 12.5px; color: #646970; margin-top: 2px; }
.scf-row-actions { margin-top: 6px; font-size: 12px; color: #646970; display: flex; align-items: center; flex-wrap: wrap; gap: 2px; }
.scf-row-actions a, .scf-link-btn { color: #2271b1; text-decoration: none; background: none; border: none; padding: 0; font-size: 12px; cursor: pointer; font-family: inherit; }
.scf-row-actions a:hover, .scf-link-btn:hover { text-decoration: underline; }
.scf-link-danger { color: #b32d2e !important; }
.scf-inline-form { display: inline; margin: 0; }
.scf-sep { color: #c3c4c7; margin: 0 5px; }
.scf-count-badge { display: inline-flex; align-items: center; justify-content: center; min-width: 24px; height: 22px; padding: 0 7px; border-radius: 999px; background: #f0f0f1; color: #2c3338; font-weight: 600; font-size: 12px; }
.scf-status { display: inline-flex; align-items: center; gap: 6px; font-size: 12.5px; font-weight: 500; }
.scf-dot { width: 8px; height: 8px; border-radius: 50%; }
.scf-status-active { color: #006614; }
.scf-status-active .scf-dot { background: #00a32a; }
.scf-status-inactive { color: #646970; }
.scf-status-inactive .scf-dot { background: #a7aaad; }
.scf-badge { display: inline-block; padding: 2px 8px; border-radius: 999px; font-size: 11.5px; font-weight: 500; }
.scf-badge-blue { background: #e8f3fc; color: #135e96; }
.scf-badge-neutral { background: #f0f0f1; color: #50575e; }
.scf-loc-chips { display: flex; flex-wrap: wrap; align-items: center; gap: 4px; }
.scf-loc-chip { display: inline-block; padding: 2px 8px; border-radius: 4px; background: #f6f7f7; border: 1px solid #e2e4e7; font-size: 12px; color: #2c3338; }
.scf-loc-or-inline { font-size: 11px; font-weight: 600; text-transform: uppercase; color: #8c8f94; padding: 0 2px; }
.scf-copy-chip { background: #f6f7f7; border: 1px solid #e2e4e7; border-radius: 4px; padding: 2px 7px; cursor: pointer; color: #3c434a; }
.scf-copy-chip:hover { border-color: #2271b1; color: #2271b1; }
.scf-copy-chip code { background: none; padding: 0; font-size: 11.5px; }

/* Collapsible SCF Field Rows */
.scf-fields-header { display: grid; grid-template-columns: 64px 1.6fr 1.1fr 1fr 44px; padding: 10px 16px; background: #f9f9fa; border-bottom: 1px solid #dcdcde; font-size: 12px; font-weight: 600; text-transform: uppercase; letter-spacing: .04em; color: #646970; }
.scf-fields-empty { padding: 36px 20px; text-align: center; color: #646970; font-size: 13.5px; }
.scf-field-item { border-bottom: 1px solid #e2e4e7; background: #fff; }
.scf-field-item:last-child { border-bottom: none; }
.scf-field-item.is-dragging { opacity: .45; background: #f0f6fc; }
.scf-field-item.is-drag-over { border-top: 2px solid #2271b1; }
.scf-field-handle { display: grid; grid-template-columns: 64px 1.6fr 1.1fr 1fr 44px; align-items: center; padding: 12px 16px; cursor: pointer; transition: background .1s; }
.scf-field-handle:hover { background: #f9fbfd; }
.scf-field-item.is-open > .scf-field-handle { background: #f0f6fc; border-bottom: 1px solid #c5d9ed; }
.scf-col-order { display: flex; align-items: center; gap: 6px; }
.scf-drag-grip { color: #a7aaad; cursor: grab; font-size: 14px; letter-spacing: -2px; padding: 2px 3px; }
.scf-drag-grip:hover { color: #2271b1; }
.scf-order-num { display: inline-flex; align-items: center; justify-content: center; width: 24px; height: 24px; border-radius: 50%; border: 1px solid #dcdcde; background: #fff; font-size: 12px; font-weight: 600; color: #50575e; }
.scf-field-item.is-open .scf-order-num { background: #2271b1; border-color: #2271b1; color: #fff; }
.scf-field-title-line { display: flex; align-items: center; gap: 4px; font-size: 14px; }
.scf-req-star { color: #d63638; font-weight: 700; }
.scf-req-star.is-hidden { display: none; }
.scf-field-row-actions { margin-top: 3px; font-size: 12px; opacity: 0; transition: opacity .12s; display: flex; align-items: center; flex-wrap: wrap; }
.scf-field-handle:hover .scf-field-row-actions, .scf-field-item.is-open .scf-field-row-actions { opacity: 1; }
.scf-summary-name { background: #f0f0f1; padding: 2px 7px; border-radius: 4px; font-size: 12px; color: #3c434a; }
.scf-type-pill { display: inline-block; padding: 3px 9px; border-radius: 999px; background: #f6f7f7; border: 1px solid #dcdcde; font-size: 12px; font-weight: 500; color: #2c3338; }
.scf-chevron-btn { background: none; border: none; color: #646970; cursor: pointer; padding: 4px; border-radius: 4px; transition: transform .15s; }
.scf-field-item.is-open .scf-chevron-btn { transform: rotate(180deg); color: #2271b1; }

/* Expanded Field Settings + Sub-tabs */
.scf-field-settings { display: none; background: #fcfcfd; }
.scf-field-item.is-open > .scf-field-settings { display: block; }
.scf-field-tabs { display: flex; gap: 0; border-bottom: 1px solid #e2e4e7; background: #f6f7f7; padding: 0 20px; }
.scf-ftab { background: none; border: none; border-bottom: 2px solid transparent; padding: 10px 14px; font-size: 12.5px; font-weight: 500; color: #50575e; cursor: pointer; margin-bottom: -1px; }
.scf-ftab:hover { color: #1d2327; }
.scf-ftab.is-active { color: #2271b1; border-bottom-color: #2271b1; font-weight: 600; background: #fcfcfd; }
.scf-ftab-panel { display: none; padding: 6px 20px 12px; }
.scf-ftab-panel.is-active { display: block; }
.scf-fsetting { display: grid; grid-template-columns: 240px 1fr; gap: 20px; padding: 14px 0; border-bottom: 1px solid #f0f0f1; align-items: start; }
.scf-fsetting:last-child { border-bottom: none; }
.scf-fsetting.is-hidden { display: none !important; }
.scf-fsetting-stack { grid-template-columns: 1fr; gap: 10px; }
.scf-fsetting-label label { font-size: 13px; font-weight: 600; color: #1d2327; display: block; }
.scf-field-settings-footer { padding: 10px 20px; background: #f6f7f7; border-top: 1px solid #e2e4e7; display: flex; justify-content: flex-start; }
.scf-fields-footer { display: flex; align-items: center; justify-content: space-between; padding: 14px 20px; background: #f9f9fa; border-top: 1px solid #e2e4e7; }

/* Visual Sub-Fields Builder */
.scf-subfields-wrap { border: 1px solid #dcdcde; border-radius: 6px; background: #fff; overflow: hidden; }
.scf-subfields-head { display: grid; grid-template-columns: 1.2fr 1fr 1fr 36px; gap: 10px; padding: 8px 12px; background: #f6f7f7; border-bottom: 1px solid #e2e4e7; font-size: 11.5px; font-weight: 600; text-transform: uppercase; color: #646970; }
.scf-subfields-list { padding: 8px 12px; display: flex; flex-direction: column; gap: 8px; }
.scf-subfields-list:empty::after { content: "No sub-fields yet. Click '+ Add Sub Field' below."; color: #8c8f94; font-size: 12.5px; padding: 6px 0; display: block; }
.scf-subfield-row { display: grid; grid-template-columns: 1.2fr 1fr 1fr 36px; gap: 10px; align-items: center; }
.scf-subfields-footer { padding: 10px 12px; background: #f9f9fa; border-top: 1px solid #f0f0f1; }

/* Inputs */
.scf-input, .scf-select, .scf-textarea { width: 100%; max-width: 520px; padding: 7px 10px; border: 1px solid #c3c4c7; border-radius: 5px; font-size: 13px; color: #1d2327; background: #fff; line-height: 1.4; }
.scf-input-sm { max-width: 120px; }
.scf-input:focus, .scf-select:focus, .scf-textarea:focus { border-color: #2271b1; box-shadow: 0 0 0 1px #2271b1; outline: none; }
.scf-usage-row { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
.scf-usage-row code { padding: 5px 10px; border-radius: 5px; background: #f0f0f1; font-size: 12.5px; }

/* Group Settings Tabs */
.scf-tabs { display: flex; border-bottom: 1px solid #e2e4e7; background: #f9f9fa; padding: 0 20px; }
.scf-tab { background: none; border: none; border-bottom: 2px solid transparent; padding: 12px 16px; font-size: 13px; font-weight: 500; color: #50575e; cursor: pointer; margin-bottom: -1px; }
.scf-tab:hover { color: #1d2327; }
.scf-tab.is-active { color: #2271b1; border-bottom-color: #2271b1; font-weight: 600; background: #fff; }
.scf-tab-panel { display: none; padding: 8px 20px 18px; }
.scf-tab-panel.is-active { display: block; }
.scf-setting-row { display: grid; grid-template-columns: 240px 1fr; gap: 20px; padding: 16px 0; border-bottom: 1px solid #f0f0f1; align-items: start; }
.scf-setting-row:last-child { border-bottom: none; }
.scf-setting-row-stack { grid-template-columns: 1fr; gap: 12px; }

/* Location Rules */
.scf-loc-groups { display: flex; flex-direction: column; gap: 8px; }
.scf-loc-or-divider { display: flex; align-items: center; gap: 10px; margin: 6px 0 10px; }
.scf-loc-or-divider::before, .scf-loc-or-divider::after { content: ""; flex: 1; height: 1px; background: #e2e4e7; }
.scf-loc-or-divider span { font-size: 11px; font-weight: 700; text-transform: uppercase; color: #646970; background: #f0f0f1; padding: 2px 10px; border-radius: 999px; }
.scf-loc-rows { display: flex; flex-direction: column; gap: 8px; background: #f9f9fa; border: 1px solid #e2e4e7; border-radius: 6px; padding: 12px; }
.scf-loc-row { display: grid; grid-template-columns: 180px 160px 1fr auto auto; gap: 8px; align-items: center; }
.scf-loc-row .scf-select, .scf-loc-row .scf-input { max-width: none; }
.scf-loc-val-wrap { min-width: 140px; }

/* Bottom Save Bar */
.scf-bottom-bar { display: flex; justify-content: flex-end; gap: 10px; padding-top: 4px; }

/* Tools Grid */
.scf-tools-grid { display: grid; grid-template-columns: 1fr 1fr; gap: 20px; align-items: start; }
.scf-export-list { display: flex; flex-direction: column; gap: 8px; max-height: 300px; overflow-y: auto; border: 1px solid #e2e4e7; border-radius: 6px; padding: 12px; background: #f9f9fa; }
.scf-export-item { display: flex; align-items: center; gap: 8px; font-size: 13px; cursor: pointer; }
.scf-export-all { padding-bottom: 8px; border-bottom: 1px solid #e2e4e7; margin-bottom: 2px; }
.scf-file-drop { display: flex; align-items: center; gap: 12px; padding: 12px; border: 1px dashed #c3c4c7; border-radius: 6px; background: #f9f9fa; margin-bottom: 12px; }
.scf-file-drop input[type="file"] { display: none; }
#scf-import-textarea { max-width: none; }

@media (max-width: 960px) {
  .scf-tools-grid { grid-template-columns: 1fr; }
  .scf-fsetting, .scf-setting-row { grid-template-columns: 1fr; gap: 8px; }
  .scf-loc-row { grid-template-columns: 1fr 1fr; }
  .scf-fields-header, .scf-field-handle { grid-template-columns: 52px 1.4fr 1fr 90px 36px; }
}
</style>"#;

const LIST_SCRIPT: &str = r#"<script>
(function() {
  var rows = Array.prototype.slice.call(document.querySelectorAll('.scf-group-row'));
  var filter = 'all';
  var query = '';
  function applyFilter() {
    rows.forEach(function(tr) {
      var st = tr.getAttribute('data-status') || '';
      var hay = tr.getAttribute('data-search') || '';
      var okStatus = (filter === 'all') || (st === filter);
      var okQuery = !query || hay.indexOf(query) !== -1;
      tr.style.display = (okStatus && okQuery) ? '' : 'none';
    });
  }
  document.querySelectorAll('.scf-pill').forEach(function(btn) {
    btn.addEventListener('click', function() {
      document.querySelectorAll('.scf-pill').forEach(function(b) { b.classList.remove('is-active'); });
      btn.classList.add('is-active');
      filter = btn.getAttribute('data-filter') || 'all';
      applyFilter();
    });
  });
  var search = document.getElementById('scf-group-search');
  if (search) {
    search.addEventListener('input', function() {
      query = (search.value || '').trim().toLowerCase();
      applyFilter();
    });
  }
  document.addEventListener('click', function(ev) {
    var chip = ev.target.closest('.scf-copy-chip');
    if (chip && navigator.clipboard) {
      var txt = chip.getAttribute('data-copy') || '';
      navigator.clipboard.writeText(txt).then(function() {
        var orig = chip.innerHTML;
        chip.textContent = 'Copied!';
        setTimeout(function() { chip.innerHTML = orig; }, 1100);
      });
    }
  });
})();
</script>"#;

const TOOLS_SCRIPT: &str = r#"<script>
(function() {
  var allCb = document.getElementById('scf-export-select-all');
  if (allCb) {
    allCb.addEventListener('change', function() {
      document.querySelectorAll('.scf-export-cb').forEach(function(cb) { cb.checked = allCb.checked; });
    });
  }
  var fileInput = document.getElementById('scf-json-file');
  var ta = document.getElementById('scf-import-textarea');
  var fname = document.getElementById('scf-json-filename');
  if (fileInput && ta) {
    fileInput.addEventListener('change', function() {
      var file = fileInput.files && fileInput.files[0];
      if (!file) return;
      if (fname) fname.textContent = file.name;
      var reader = new FileReader();
      reader.onload = function() { ta.value = String(reader.result || ''); };
      reader.readAsText(file);
    });
  }
})();
</script>"#;

const BUILDER_SCRIPT: &str = r#"<script>
(function() {
  var list = document.getElementById('wprs-cf-fields-list');
  var box = document.getElementById('wprs-cf-fields-box');
  var tpl = document.getElementById('wprs-cf-field-template');
  var form = document.getElementById('wprs-cf-group-form');

  var RF_BY_TYPE = {
    select:      [['value','Value'],['label','Label'],['both','Both (Value & Label)']],
    checkbox:    [['value','Value'],['label','Label'],['both','Both (Value & Label)']],
    radio:       [['value','Value'],['label','Label'],['both','Both (Value & Label)']],
    image:       [['array','Image Array'],['url','Image URL'],['id','Image ID']],
    post_object: [['object','Post Object'],['id','Post ID']],
    link:        [['array','Link Array'],['url','Link URL']]
  };

  var SUBFIELD_TYPES = [
    ['text','Text'],['textarea','Text Area'],['number','Number'],['email','Email'],
    ['url','URL'],['wysiwyg','WYSIWYG'],['select','Select'],['checkbox','Checkbox'],
    ['radio','Radio'],['true_false','True / False'],['date','Date'],['color','Color'],
    ['image','Image'],['link','Link'],['post_object','Post Object']
  ];

  function slugify(s) {
    return String(s || '').toLowerCase().replace(/[^a-z0-9]+/g, '_').replace(/^_+|_+$/g, '');
  }

  function updateEmptyNotice() {
    var empty = document.getElementById('scf-fields-empty');
    var count = list ? list.querySelectorAll('.scf-field-item').length : 0;
    if (empty) empty.style.display = count > 0 ? 'none' : '';
  }

  function renumberFields() {
    if (!list) return;
    var items = list.querySelectorAll('.scf-field-item');
    items.forEach(function(item, i) {
      var num = item.querySelector('.scf-order-num');
      if (num) num.textContent = String(i + 1);
      item.querySelectorAll('[name^="fields["]').forEach(function(el) {
        el.name = el.name.replace(/^fields\[[^\]]+\]/, 'fields[' + i + ']');
      });
    });
    if (box) box.setAttribute('data-next-field', String(items.length));
    updateEmptyNotice();
  }

  function syncFieldVisibility(card) {
    var sel = card.querySelector('.scf-type-select');
    if (!sel) return;
    var ft = sel.value;
    card.setAttribute('data-field-type', ft);
    var sumType = card.querySelector('.scf-summary-type');
    if (sumType && sel.selectedOptions && sel.selectedOptions[0]) {
      sumType.textContent = sel.selectedOptions[0].textContent;
    }
    card.querySelectorAll('[data-show-types]').forEach(function(row) {
      var allowed = (row.getAttribute('data-show-types') || '').split(',');
      row.classList.toggle('is-hidden', allowed.indexOf(ft) === -1);
    });
    var rfSel = card.querySelector('.scf-rf-select');
    if (rfSel && RF_BY_TYPE[ft]) {
      var cur = rfSel.value || rfSel.getAttribute('data-current-rf') || RF_BY_TYPE[ft][0][0];
      rfSel.innerHTML = '';
      var matched = false;
      RF_BY_TYPE[ft].forEach(function(pair) {
        var opt = document.createElement('option');
        opt.value = pair[0];
        opt.textContent = pair[1];
        if (pair[0] === cur) { opt.selected = true; matched = true; }
        rfSel.appendChild(opt);
      });
      if (!matched && rfSel.options.length) rfSel.options[0].selected = true;
    }
  }

  function makeSubfieldRow(sf) {
    var row = document.createElement('div');
    row.className = 'scf-subfield-row';
    var lbl = document.createElement('input');
    lbl.type = 'text'; lbl.className = 'scf-input scf-sf-label'; lbl.placeholder = 'Sub-field label';
    lbl.value = (sf && sf.label) || '';
    var nm = document.createElement('input');
    nm.type = 'text'; nm.className = 'scf-input scf-code scf-sf-name'; nm.placeholder = 'sub_field_name';
    nm.value = (sf && sf.name) || '';
    if (nm.value) nm.dataset.touched = '1';
    var tp = document.createElement('select');
    tp.className = 'scf-select scf-sf-type';
    var curT = (sf && (sf.type || sf.field_type)) || 'text';
    SUBFIELD_TYPES.forEach(function(p) {
      var o = document.createElement('option'); o.value = p[0]; o.textContent = p[1];
      if (p[0] === curT) o.selected = true;
      tp.appendChild(o);
    });
    var rm = document.createElement('button');
    rm.type = 'button'; rm.className = 'scf-icon-btn scf-rm-subfield'; rm.innerHTML = '&minus;'; rm.title = 'Remove sub-field';
    row.appendChild(lbl); row.appendChild(nm); row.appendChild(tp); row.appendChild(rm);
    return row;
  }

  function hydrateSubfields(card) {
    var hidden = card.querySelector('.scf-subfields-hidden');
    var sfList = card.querySelector('.scf-subfields-list');
    if (!hidden || !sfList || sfList.dataset.hydrated) return;
    sfList.dataset.hydrated = '1';
    if (hidden.value) {
      try {
        var arr = JSON.parse(hidden.value);
        if (Array.isArray(arr)) {
          arr.forEach(function(sf) { sfList.appendChild(makeSubfieldRow(sf)); });
        }
      } catch (e) {}
    }
  }

  function serializeSubfields(card) {
    var hidden = card.querySelector('.scf-subfields-hidden');
    var sfList = card.querySelector('.scf-subfields-list');
    if (!hidden || !sfList) return;
    var ft = card.getAttribute('data-field-type');
    if (ft !== 'group' && ft !== 'repeater') { hidden.value = ''; return; }
    var out = [];
    sfList.querySelectorAll('.scf-subfield-row').forEach(function(r) {
      var l = (r.querySelector('.scf-sf-label').value || '').trim();
      var n = (r.querySelector('.scf-sf-name').value || '').trim() || slugify(l);
      var t = r.querySelector('.scf-sf-type').value || 'text';
      if (!l && !n) return;
      out.push({ key: 'field_' + n, name: n, label: l || n, type: t });
    });
    hidden.value = out.length ? JSON.stringify(out) : '';
  }

  function syncUsage(card) {
    var nm = (card.querySelector('.wprs-cf-name-input').value || '').trim() || 'field_name';
    var sn = card.querySelector('.scf-summary-name');
    if (sn) sn.textContent = nm;
    var sc = card.querySelector('.scf-usage-shortcode');
    if (sc) sc.textContent = '[wprs_cf field="' + nm + '"]';
    var bd = card.querySelector('.scf-usage-binding');
    if (bd) bd.textContent = 'source: wprs-cf/field \u00b7 key: ' + nm;
    var rs = card.querySelector('.scf-usage-rest');
    if (rs) rs.textContent = 'wprs_cf.' + nm;
  }

  function initCard(card) {
    syncFieldVisibility(card);
    hydrateSubfields(card);
    syncUsage(card);
  }

  if (list) {
    list.querySelectorAll('.scf-field-item').forEach(initCard);
  }

  function addNewField() {
    if (!list || !box || !tpl) return;
    var idx = list.querySelectorAll('.scf-field-item').length;
    var tmp = document.createElement('div');
    tmp.innerHTML = tpl.innerHTML.replace(/__FIDX__/g, String(idx)).replace(/__NUM__/g, String(idx + 1));
    var card = tmp.firstElementChild;
    if (!card) return;
    list.appendChild(card);
    initCard(card);
    renumberFields();
    var lblInput = card.querySelector('.wprs-cf-label-input');
    if (lblInput) lblInput.focus();
  }

  var addBtn = document.getElementById('wprs-cf-add-field');
  var addBtnTop = document.getElementById('wprs-cf-add-field-top');
  if (addBtn) addBtn.addEventListener('click', addNewField);
  if (addBtnTop) addBtnTop.addEventListener('click', addNewField);

  // Drag-and-drop field reordering
  var dragSrc = null;
  if (list) {
    list.addEventListener('dragstart', function(ev) {
      var card = ev.target.closest('.scf-field-item');
      if (!card || ev.target.closest('.scf-field-settings')) { ev.preventDefault(); return; }
      dragSrc = card;
      card.classList.add('is-dragging');
      ev.dataTransfer.effectAllowed = 'move';
    });
    list.addEventListener('dragover', function(ev) {
      if (!dragSrc) return;
      var over = ev.target.closest('.scf-field-item');
      if (!over || over === dragSrc) return;
      ev.preventDefault();
      list.querySelectorAll('.is-drag-over').forEach(function(el) { el.classList.remove('is-drag-over'); });
      over.classList.add('is-drag-over');
    });
    list.addEventListener('drop', function(ev) {
      if (!dragSrc) return;
      var over = ev.target.closest('.scf-field-item');
      if (over && over !== dragSrc) {
        ev.preventDefault();
        list.insertBefore(dragSrc, over);
        renumberFields();
      }
    });
    list.addEventListener('dragend', function() {
      if (dragSrc) dragSrc.classList.remove('is-dragging');
      dragSrc = null;
      list.querySelectorAll('.is-drag-over').forEach(function(el) { el.classList.remove('is-drag-over'); });
    });
  }

  // Location rule helpers
  function buildLocValueControl(param, name, curVal) {
    if (param === 'post_type') {
      var sel = document.createElement('select');
      sel.name = name; sel.className = 'scf-select scf-loc-value';
      [['post','Post'],['page','Page']].forEach(function(p) {
        var o = document.createElement('option'); o.value = p[0]; o.textContent = p[1];
        if (p[0] === curVal) o.selected = true;
        sel.appendChild(o);
      });
      return sel;
    }
    var inp = document.createElement('input');
    inp.type = 'text'; inp.name = name; inp.className = 'scf-input scf-loc-value';
    inp.value = curVal || (param === 'options_page' ? 'options' : 'default');
    inp.placeholder = param === 'page_template' ? 'default, page-no-title...' : 'options';
    return inp;
  }

  function makeLocationRow(gIdx, rIdx) {
    var row = document.createElement('div');
    row.className = 'scf-loc-row';
    row.innerHTML =
      '<select name="location[' + gIdx + '][' + rIdx + '][param]" class="scf-select scf-loc-param">' +
        '<option value="post_type" selected>Post Type</option>' +
        '<option value="page_template">Page Template</option>' +
        '<option value="options_page">Options Page</option>' +
      '</select>' +
      '<select name="location[' + gIdx + '][' + rIdx + '][operator]" class="scf-select scf-loc-op">' +
        '<option value="==" selected>is equal to</option>' +
        '<option value="!=">is not equal to</option>' +
      '</select>' +
      '<div class="scf-loc-val-wrap"></div>' +
      '<button type="button" class="scf-btn scf-btn-secondary scf-btn-sm scf-loc-add-and">and</button>' +
      '<button type="button" class="scf-icon-btn scf-loc-remove" title="Remove rule" aria-label="Remove rule">&minus;</button>';
    row.querySelector('.scf-loc-val-wrap').appendChild(
      buildLocValueControl('post_type', 'location[' + gIdx + '][' + rIdx + '][value]', 'post')
    );
    return row;
  }

  function renumberLocations() {
    var container = document.getElementById('wprs-cf-locations');
    if (!container) return;
    var groups = container.querySelectorAll('.scf-loc-group');
    groups.forEach(function(g, gi) {
      g.setAttribute('data-group-idx', String(gi));
      var div = g.querySelector('.scf-loc-or-divider');
      if (gi === 0 && div) div.remove();
      if (gi > 0 && !div) {
        var d = document.createElement('div');
        d.className = 'scf-loc-or-divider'; d.innerHTML = '<span>or</span>';
        g.insertBefore(d, g.firstChild);
      }
      g.querySelectorAll('.scf-loc-row').forEach(function(r, ri) {
        r.querySelector('.scf-loc-param').name = 'location[' + gi + '][' + ri + '][param]';
        r.querySelector('.scf-loc-op').name = 'location[' + gi + '][' + ri + '][operator]';
        r.querySelector('.scf-loc-value').name = 'location[' + gi + '][' + ri + '][value]';
      });
    });
  }

  var addLocGroupBtn = document.getElementById('scf-add-loc-group');
  if (addLocGroupBtn) {
    addLocGroupBtn.addEventListener('click', function() {
      var container = document.getElementById('wprs-cf-locations');
      if (!container) return;
      var gi = container.querySelectorAll('.scf-loc-group').length;
      var g = document.createElement('div');
      g.className = 'scf-loc-group';
      var rows = document.createElement('div');
      rows.className = 'scf-loc-rows';
      rows.appendChild(makeLocationRow(gi, 0));
      g.appendChild(rows);
      container.appendChild(g);
      renumberLocations();
    });
  }

  // Unified click delegation
  document.addEventListener('click', function(ev) {
    // Field remove
    var rm = ev.target.closest('.wprs-cf-remove-field');
    if (rm) {
      ev.stopPropagation();
      var card = rm.closest('.scf-field-item');
      if (card) { card.remove(); renumberFields(); }
      return;
    }
    // Field duplicate
    var dup = ev.target.closest('.scf-dup-field');
    if (dup) {
      ev.stopPropagation();
      var src = dup.closest('.scf-field-item');
      if (!src || !list) return;
      serializeSubfields(src);
      var clone = src.cloneNode(true);
      clone.classList.add('is-open');
      var k = clone.querySelector('.scf-field-key-input'); if (k) k.value = '';
      var l = clone.querySelector('.wprs-cf-label-input'); if (l && l.value) l.value += ' (Copy)';
      var n = clone.querySelector('.wprs-cf-name-input'); if (n && n.value) n.value += '_copy';
      var sfList = clone.querySelector('.scf-subfields-list'); if (sfList) { sfList.innerHTML = ''; delete sfList.dataset.hydrated; }
      list.insertBefore(clone, src.nextSibling);
      initCard(clone);
      renumberFields();
      return;
    }
    // Move Up / Down
    var up = ev.target.closest('.scf-move-up');
    if (up) {
      ev.stopPropagation();
      var c = up.closest('.scf-field-item');
      if (c && c.previousElementSibling && c.previousElementSibling.classList.contains('scf-field-item')) {
        list.insertBefore(c, c.previousElementSibling);
        renumberFields();
      }
      return;
    }
    var dn = ev.target.closest('.scf-move-down');
    if (dn) {
      ev.stopPropagation();
      var c2 = dn.closest('.scf-field-item');
      if (c2 && c2.nextElementSibling && c2.nextElementSibling.classList.contains('scf-field-item')) {
        list.insertBefore(c2.nextElementSibling, c2);
        renumberFields();
      }
      return;
    }
    // Toggle field open/closed
    var tog = ev.target.closest('.scf-toggle-field') || (ev.target.closest('.scf-field-handle') && !ev.target.closest('button'));
    if (tog) {
      var item = (tog.closest ? tog.closest('.scf-field-item') : null);
      if (item) item.classList.toggle('is-open');
      return;
    }
    // Field sub-tabs
    var ftab = ev.target.closest('.scf-ftab');
    if (ftab) {
      var fc = ftab.closest('.scf-field-settings');
      var target = ftab.getAttribute('data-ftab');
      fc.querySelectorAll('.scf-ftab').forEach(function(b) { b.classList.toggle('is-active', b === ftab); });
      fc.querySelectorAll('.scf-ftab-panel').forEach(function(p) { p.classList.toggle('is-active', p.getAttribute('data-fpanel') === target); });
      return;
    }
    // Group settings tabs
    var stab = ev.target.closest('.scf-tab');
    if (stab) {
      var sc = stab.closest('.scf-settings-card');
      var st = stab.getAttribute('data-settings-tab');
      sc.querySelectorAll('.scf-tab').forEach(function(b) { b.classList.toggle('is-active', b === stab); });
      sc.querySelectorAll('.scf-tab-panel').forEach(function(p) { p.classList.toggle('is-active', p.getAttribute('data-settings-panel') === st); });
      return;
    }
    // Add / Remove sub-field
    var addSf = ev.target.closest('.scf-add-subfield');
    if (addSf) {
      var cardSf = addSf.closest('.scf-field-item');
      var sfList2 = cardSf.querySelector('.scf-subfields-list');
      var r = makeSubfieldRow(null);
      sfList2.appendChild(r);
      r.querySelector('.scf-sf-label').focus();
      serializeSubfields(cardSf);
      return;
    }
    var rmSf = ev.target.closest('.scf-rm-subfield');
    if (rmSf) {
      var cardSf2 = rmSf.closest('.scf-field-item');
      rmSf.closest('.scf-subfield-row').remove();
      serializeSubfields(cardSf2);
      return;
    }
    // Location AND / Remove
    var addAnd = ev.target.closest('.scf-loc-add-and');
    if (addAnd) {
      var g = addAnd.closest('.scf-loc-group');
      var rows = g.querySelector('.scf-loc-rows');
      rows.appendChild(makeLocationRow(0, rows.children.length));
      renumberLocations();
      return;
    }
    var rmLoc = ev.target.closest('.scf-loc-remove');
    if (rmLoc) {
      var container = document.getElementById('wprs-cf-locations');
      var totalRows = container.querySelectorAll('.scf-loc-row').length;
      if (totalRows <= 1) return;
      var row = rmLoc.closest('.scf-loc-row');
      var grp = rmLoc.closest('.scf-loc-group');
      row.remove();
      if (grp.querySelectorAll('.scf-loc-row').length === 0) grp.remove();
      renumberLocations();
      return;
    }
    // Copy button in Usage tab
    var copyBtn = ev.target.closest('.scf-copy-prev');
    if (copyBtn && navigator.clipboard) {
      var codeEl = copyBtn.previousElementSibling;
      if (codeEl) {
        navigator.clipboard.writeText(codeEl.textContent || '').then(function() {
          copyBtn.textContent = 'Copied!';
          setTimeout(function() { copyBtn.textContent = 'Copy'; }, 1100);
        });
      }
    }
  });

  // Live input / change sync
  document.addEventListener('input', function(ev) {
    if (ev.target.classList && ev.target.classList.contains('wprs-cf-label-input')) {
      var card = ev.target.closest('.scf-field-item');
      if (!card) return;
      var sl = card.querySelector('.scf-summary-label');
      if (sl) sl.textContent = ev.target.value.trim() || '(no label)';
      var nameInput = card.querySelector('.wprs-cf-name-input');
      if (nameInput && !nameInput.dataset.touched) {
        nameInput.value = slugify(ev.target.value);
      }
      syncUsage(card);
    } else if (ev.target.classList && ev.target.classList.contains('wprs-cf-name-input')) {
      ev.target.dataset.touched = '1';
      var card2 = ev.target.closest('.scf-field-item');
      if (card2) syncUsage(card2);
    } else if (ev.target.classList && ev.target.classList.contains('scf-sf-label')) {
      var row = ev.target.closest('.scf-subfield-row');
      var nm = row && row.querySelector('.scf-sf-name');
      if (nm && !nm.dataset.touched) nm.value = slugify(ev.target.value);
      serializeSubfields(ev.target.closest('.scf-field-item'));
    } else if (ev.target.classList && ev.target.classList.contains('scf-sf-name')) {
      ev.target.dataset.touched = '1';
      serializeSubfields(ev.target.closest('.scf-field-item'));
    }
  });

  document.addEventListener('change', function(ev) {
    if (ev.target.classList && ev.target.classList.contains('scf-type-select')) {
      var card = ev.target.closest('.scf-field-item');
      if (card) { syncFieldVisibility(card); serializeSubfields(card); }
    } else if (ev.target.classList && ev.target.classList.contains('scf-req-toggle')) {
      var card2 = ev.target.closest('.scf-field-item');
      var star = card2 && card2.querySelector('.scf-req-star');
      if (star) star.classList.toggle('is-hidden', !ev.target.checked);
    } else if (ev.target.classList && ev.target.classList.contains('scf-sf-type')) {
      serializeSubfields(ev.target.closest('.scf-field-item'));
    } else if (ev.target.classList && ev.target.classList.contains('scf-loc-param')) {
      var row = ev.target.closest('.scf-loc-row');
      var wrap = row && row.querySelector('.scf-loc-val-wrap');
      var old = wrap && wrap.querySelector('.scf-loc-value');
      if (wrap && old) {
        wrap.innerHTML = '';
        wrap.appendChild(buildLocValueControl(ev.target.value, old.name, ''));
      }
    }
  });

  if (form) {
    form.addEventListener('submit', function() {
      renumberFields();
      if (list) list.querySelectorAll('.scf-field-item').forEach(serializeSubfields);
      renumberLocations();
    });
  }
})();
</script>"#;
