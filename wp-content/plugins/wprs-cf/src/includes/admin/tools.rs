//! Native SCF Tools (`edit.php?post_type=acf-field-group&page=acf-tools`) and
//! Settings (`edit.php?post_type=acf-field-group&page=acf-settings-tab-general`).

use super::{qstr, scf_admin_head};
use crate::includes::acf_field_functions::acf_get_fields;
use crate::includes::acf_field_group_functions::{
    acf_get_field_group, acf_get_field_groups, acf_import_field_group,
    acf_prepare_field_group_for_export,
};
use crate::includes::acf_internal_post_type_functions::{
    acf_determine_internal_post_type, acf_import_internal_post_type,
};
use crate::includes::api::api_helpers::{acf_get_setting, acf_json_encode};
use crate::includes::render::esc;
use crate::wp::php::{self, Value, s};
use crate::wp::{ScfContext, options};
use wprs_sdk::{AdminPageRequest, AdminPageResponse};

/// SCF Tools screen: Export JSON, Generate PHP, Import JSON.
pub fn handle_tools<C: ScfContext>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    let mut php_output = String::new();
    let mut notice = String::new();

    if req.method == "POST" {
        let nonce = qstr(&req.post, "_acf_tools_nonce");
        if !cx.host_verify_nonce(&nonce, "acf_tools") {
            return AdminPageResponse::Error {
                status: 403,
                message: "Security check failed.".into(),
            };
        }
        let tool_action = qstr(&req.post, "acf_tool_action");
        match tool_action.as_str() {
            "export_json" | "generate_php" => {
                let keys = req
                    .post
                    .get_bytes(b"keys")
                    .map(php::values)
                    .unwrap_or_default();
                let mut exported = Vec::new();
                for k in &keys {
                    let mut group = acf_get_field_group(cx, k);
                    if !group.to_bool() {
                        continue;
                    }
                    let fields = acf_get_fields(cx, &group);
                    php::set(&mut group, "fields", fields);
                    exported.push(acf_prepare_field_group_for_export(cx, group));
                }
                if tool_action == "export_json" {
                    let json = acf_json_encode(&php::list(exported));
                    return AdminPageResponse::Download {
                        content_type: "application/json; charset=utf-8".into(),
                        filename: "scf-export.json".into(),
                        body: json.into_bytes(),
                    };
                } else {
                    let mut code = String::from(
                        "add_action( 'acf/include_fields', function() {\n\tif ( ! function_exists( 'acf_add_local_field_group' ) ) {\n\t\treturn;\n\t}\n\n",
                    );
                    for item in &exported {
                        code.push_str("\tacf_add_local_field_group( ");
                        code.push_str(&php_var_export(item, 1));
                        code.push_str(" );\n");
                    }
                    code.push_str("} );\n");
                    php_output = code;
                }
            }
            "import_json" => {
                let raw = qstr(&req.post, "import_json");
                match serde_json::from_str::<serde_json::Value>(&raw) {
                    Ok(parsed) => {
                        let items = match parsed {
                            serde_json::Value::Array(arr) => arr,
                            obj @ serde_json::Value::Object(_) => vec![obj],
                            _ => Vec::new(),
                        };
                        let mut count = 0usize;
                        for item in items {
                            let val = crate::legacy::integrations::json_to_php(&item);
                            let key = php::at(&val, "key");
                            match acf_determine_internal_post_type(cx, &key) {
                                Some("acf-field-group") | None => {
                                    acf_import_field_group(cx, val);
                                    count += 1;
                                }
                                Some(pt) => {
                                    acf_import_internal_post_type(cx, val, pt);
                                    count += 1;
                                }
                            }
                        }
                        notice = format!(
                            "<div class=\"notice notice-success is-dismissible\"><p>Imported {count} item(s).</p></div>"
                        );
                    }
                    Err(e) => {
                        notice = format!(
                            "<div class=\"notice notice-error\"><p>Invalid JSON: {}</p></div>",
                            esc(&e.to_string())
                        );
                    }
                }
            }
            _ => {}
        }
    }

    let groups = php::values(&acf_get_field_groups(cx, &php::empty_array()));
    let mut checkboxes = String::new();
    for g in &groups {
        let key = php::at_str(g, "key");
        let title = php::at_str(g, "title");
        checkboxes.push_str(&format!(
            "<li><label><input type=\"checkbox\" name=\"keys[]\" value=\"{}\" checked /> {}</label></li>",
            esc(&key),
            esc(&title)
        ));
    }
    if checkboxes.is_empty() {
        checkboxes = "<li>No field groups to export.</li>".into();
    }

    let nonce = cx.host_create_nonce("acf_tools");
    let head = scf_admin_head(cx, "Tools", None, "");
    let php_box = if php_output.is_empty() {
        String::new()
    } else {
        format!(
            "<div class=\"postbox\" style=\"margin-top:16px;\"><div class=\"postbox-header\"><h2 class=\"hndle\">Generated PHP ({} bytes)</h2></div><div class=\"inside\"><textarea readonly rows=\"16\" class=\"large-text code\">{}</textarea></div></div>",
            php_output.len(),
            esc(&php_output)
        )
    };

    let html = format!(
        "{head}<div class=\"wrap acf-admin-wrap\">{notice}\
        <div class=\"scf-tools-grid\">\
            <div class=\"postbox\">\
                <div class=\"postbox-header\"><h2 class=\"hndle\">Export</h2></div>\
                <div class=\"inside\">\
                    <p>Select the field groups you would like to export and then select your export method.</p>\
                    <form method=\"post\">\
                        <input type=\"hidden\" name=\"_acf_tools_nonce\" value=\"{}\" />\
                        <ul class=\"acf-checkbox-list\">{checkboxes}</ul>\
                        <p class=\"acf-submit\">\
                            <button type=\"submit\" name=\"acf_tool_action\" value=\"export_json\" class=\"button button-primary\">Export As JSON</button>\
                            <button type=\"submit\" name=\"acf_tool_action\" value=\"generate_php\" class=\"button\">Generate PHP</button>\
                        </p>\
                    </form>\
                </div>\
            </div>\
            <div class=\"postbox\">\
                <div class=\"postbox-header\"><h2 class=\"hndle\">Import</h2></div>\
                <div class=\"inside\">\
                    <p>Paste an SCF / ACF JSON export below to import field groups, post types, taxonomies, or options pages.</p>\
                    <form method=\"post\">\
                        <input type=\"hidden\" name=\"_acf_tools_nonce\" value=\"{}\" />\
                        <input type=\"hidden\" name=\"acf_tool_action\" value=\"import_json\" />\
                        <textarea name=\"import_json\" rows=\"8\" class=\"large-text code\" placeholder=\"[{{&quot;key&quot;:&quot;group_...&quot;}}]\"></textarea>\
                        <p><button type=\"submit\" class=\"button button-primary\">Import JSON</button></p>\
                    </form>\
                </div>\
            </div>\
        </div>\
        {php_box}\
        </div>",
        esc(&nonce),
        esc(&nonce),
    );
    AdminPageResponse::Html(html)
}

/// SCF Settings screen (`edit.php?post_type=acf-field-group&page=acf-settings-tab-general`).
pub fn handle_settings<C: ScfContext>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    let mut notice = String::new();
    let bool_settings = [
        (
            "enable_post_types",
            "Post Types & Taxonomies",
            "Enable the Post Types and Taxonomies registration UI.",
        ),
        (
            "enable_options_pages_ui",
            "Options Pages UI",
            "Enable the Options Pages registration UI.",
        ),
        (
            "enable_shortcode",
            "SCF Shortcode",
            "Allow the [acf] shortcode to render field values.",
        ),
        (
            "rest_api_enabled",
            "REST API",
            "Expose SCF fields in the WordPress REST API.",
        ),
        (
            "remove_wp_meta_box",
            "Remove WordPress Custom Fields Meta Box",
            "Hide the built-in WordPress Custom Fields meta box to improve performance.",
        ),
    ];

    if req.method == "POST" {
        let nonce = qstr(&req.post, "_acf_settings_nonce");
        if !cx.host_verify_nonce(&nonce, "acf_settings") {
            return AdminPageResponse::Error {
                status: 403,
                message: "Security check failed.".into(),
            };
        }
        for (name, _, _) in bool_settings {
            let enabled = !qstr(&req.post, name).is_empty();
            options::update_option(
                cx,
                &format!("acf_{name}"),
                Value::Bool(enabled),
                Value::Bool(true),
            );
        }
        let rest_fmt = qstr(&req.post, "rest_api_format");
        let rest_fmt = if rest_fmt == "standard" {
            "standard"
        } else {
            "light"
        };
        options::update_option(cx, "acf_rest_api_format", s(rest_fmt), Value::Bool(true));
        let gkey = qstr(&req.post, "google_api_key");
        options::update_option(cx, "acf_google_api_key", s(&gkey), Value::Bool(true));
        notice = "<div class=\"notice notice-success is-dismissible\"><p>Settings saved.</p></div>"
            .into();
    }

    let mut rows = String::new();
    for (name, label, desc) in bool_settings {
        let val = acf_get_setting(cx, name, Value::Bool(true)).to_bool();
        rows.push_str(&format!(
            "<tr><th scope=\"row\">{label}</th><td><label><input type=\"checkbox\" name=\"{name}\" value=\"1\"{} /> {desc}</label></td></tr>",
            if val { " checked" } else { "" }
        ));
    }
    let rest_fmt = php::str_of(&acf_get_setting(cx, "rest_api_format", s("light")));
    let gkey = php::str_of(&acf_get_setting(cx, "google_api_key", s("")));
    let nonce = cx.host_create_nonce("acf_settings");
    let head = scf_admin_head(cx, "Settings", None, "");

    let html = format!(
        "{head}<div class=\"wrap acf-admin-wrap\">{notice}\
        <form method=\"post\">\
        <input type=\"hidden\" name=\"_acf_settings_nonce\" value=\"{}\" />\
        <table class=\"form-table\">\
            {rows}\
            <tr><th scope=\"row\">REST API Format</th><td><select name=\"rest_api_format\"><option value=\"light\"{}>Light</option><option value=\"standard\"{}>Standard</option></select></td></tr>\
            <tr><th scope=\"row\">Google Maps API Key</th><td><input type=\"text\" name=\"google_api_key\" value=\"{}\" class=\"regular-text\" /></td></tr>\
        </table>\
        <p class=\"submit\"><button type=\"submit\" class=\"button button-primary\">Save Changes</button></p>\
        </form></div>",
        esc(&nonce),
        if rest_fmt != "standard" {
            " selected"
        } else {
            ""
        },
        if rest_fmt == "standard" {
            " selected"
        } else {
            ""
        },
        esc(&gkey),
    );
    AdminPageResponse::Html(html)
}

fn php_var_export(val: &Value, depth: usize) -> String {
    let indent = "\t".repeat(depth);
    let inner_indent = "\t".repeat(depth + 1);
    match val {
        Value::Null => "null".into(),
        Value::Bool(b) => if *b { "true" } else { "false" }.into(),
        Value::Int(n) => n.to_string(),
        Value::Float(f) => f.to_string(),
        Value::String(b) => {
            let text = String::from_utf8_lossy(b)
                .replace('\\', "\\\\")
                .replace('\'', "\\'");
            format!("'{text}'")
        }
        Value::Array(arr) => {
            if arr.is_empty() {
                return "array()".into();
            }
            let mut out = String::from("array(\n");
            for (k, v) in arr.iter() {
                let ks = match k {
                    php::Key::Int(n) => n.to_string(),
                    php::Key::String(b) => {
                        let t = String::from_utf8_lossy(b)
                            .replace('\\', "\\\\")
                            .replace('\'', "\\'");
                        format!("'{t}'")
                    }
                };
                out.push_str(&format!(
                    "{inner_indent}{ks} => {},\n",
                    php_var_export(v, depth + 1)
                ));
            }
            out.push_str(&format!("{indent})"));
            out
        }
        Value::Object { .. } => "array()".into(),
    }
}
