//! Post-editor meta boxes (`post.php` / `post-new.php`) for all 17 field types,
//! styled after Secure Custom Fields (SCF / ACF 6.x), including `wp.media`
//! image picker, pill switches, nested `Group` panels, dynamic JS `Repeater`
//! rows, CSRF nonces, and `save_post` persistence.

use crate::legacy::integrations::php_to_json;
use crate::legacy::model::{FieldDef, FieldType, LocationTarget};
use crate::legacy::storage::{
    WprsCfContext, json_to_bool, json_to_scalar_string, matching_field_groups,
    matching_field_groups_for_post, read_typed_field, safe_esc_attr, safe_esc_html, safe_esc_url,
    write_typed_field,
};
use serde_json::{Map, Value as JsonValue};
use std::sync::Arc;
use wprs_php::{Key, PhpArray, Value as PhpValue};
use wprs_sdk::{MetaBoxPost, MetaBoxRegistration, register_meta_box};

/// Register the `wprs-cf` meta box on posts & pages with its `save_post` callback.
pub fn register_post_meta_box<C: WprsCfContext + 'static>(cx: &mut C) {
    register_meta_box(
        cx,
        MetaBoxRegistration {
            id: "wprs-cf-meta-box".into(),
            title: "Custom Fields".into(),
            post_types: vec!["post".into(), "page".into()],
            context: "normal".into(),
            render: Arc::new(|cx: &mut C, post: &MetaBoxPost| render_meta_box(cx, post)),
            save_post: Some(Arc::new(
                |cx: &mut C, post_id: i64, post_data: &PhpArray| {
                    let _ = handle_save_post(cx, post_id, post_data);
                },
            )),
        },
    );
}

/// Nonce action string for saving custom fields on `post_id`.
pub fn save_nonce_action(post_id: i64) -> String {
    format!("wprs_cf_save_post_{post_id}")
}

/// Render all active matching field groups for `post`.
///
/// Returns an empty string when no active field group matches `post`'s location rules.
pub fn render_meta_box<C: WprsCfContext>(cx: &mut C, post: &MetaBoxPost) -> String {
    let target = LocationTarget::for_post(&post.post_type, &post.page_template);
    let groups = matching_field_groups(cx, &target);
    if groups.is_empty() {
        return String::new();
    }

    let nonce = cx.cf_create_nonce(&save_nonce_action(post.id));
    let esc_nonce = safe_esc_attr(cx, &nonce);

    let mut out = String::with_capacity(8 * 1024);
    out.push_str("<div class=\"wprs-cf-metabox scf-mb\">");
    out.push_str(METABOX_STYLE);
    out.push_str(&format!(
        "<input type=\"hidden\" name=\"wprs_cf_nonce\" value=\"{esc_nonce}\" />"
    ));

    for group in &groups {
        let g_title = safe_esc_html(cx, &group.title);
        let g_key = safe_esc_attr(cx, &group.key);
        out.push_str(&format!(
            "<div class=\"wprs-cf-group scf-mb-group\" data-group-key=\"{g_key}\">"
        ));
        out.push_str("<div class=\"scf-mb-group-head\">");
        out.push_str(&format!(
            "<h3 class=\"wprs-cf-group-title scf-mb-group-title\">{g_title}</h3>"
        ));
        if !group.description.is_empty() {
            let desc = safe_esc_html(cx, &group.description);
            out.push_str(&format!("<p class=\"scf-mb-group-desc\">{desc}</p>"));
        }
        out.push_str("</div>");
        out.push_str("<div class=\"scf-mb-fields\">");
        for field in &group.fields {
            let val = read_typed_field(cx, field, &field.name, post.id);
            let input_name = format!("wprs_cf[{}]", field.name);
            let input_id = format!("wprs_cf_{}", field.name);
            render_field_row(cx, field, &input_name, &input_id, val.as_ref(), &mut out);
        }
        out.push_str("</div></div>");
    }

    out.push_str(
        "<div class=\"scf-mb-footer\">\
         <span class=\"scf-mb-hint\">Custom field values are saved to this post&#8217;s metadata.</span>\
         <button type=\"submit\" class=\"button button-primary\">Save Custom Fields</button>\
         </div>",
    );
    out.push_str(METABOX_SCRIPT);
    out.push_str("</div>");
    out
}

fn render_field_row<C: WprsCfContext>(
    cx: &mut C,
    field: &FieldDef,
    input_name: &str,
    input_id: &str,
    value: Option<&JsonValue>,
    out: &mut String,
) {
    let esc_id = safe_esc_attr(cx, input_id);
    let esc_label = safe_esc_html(cx, &field.label);
    let req_mark = if field.required {
        " <span class=\"scf-mb-req\" aria-hidden=\"true\">*</span>"
    } else {
        ""
    };
    out.push_str(&format!(
        "<div class=\"wprs-cf-field scf-mb-field wprs-cf-type-{}\">",
        field.field_type.as_str()
    ));
    out.push_str("<div class=\"scf-mb-label\">");
    out.push_str(&format!(
        "<label for=\"{esc_id}\">{esc_label}{req_mark}</label>"
    ));
    if !field.instructions.is_empty() {
        let instr = safe_esc_html(cx, &field.instructions);
        out.push_str(&format!("<p class=\"scf-mb-instructions\">{instr}</p>"));
    }
    out.push_str("</div><div class=\"scf-mb-control\">");
    render_field_input(cx, field, input_name, input_id, value, out);
    out.push_str("</div></div>");
}

fn render_field_input<C: WprsCfContext>(
    cx: &mut C,
    field: &FieldDef,
    input_name: &str,
    input_id: &str,
    value: Option<&JsonValue>,
    out: &mut String,
) {
    let esc_name = safe_esc_attr(cx, input_name);
    let esc_id = safe_esc_attr(cx, input_id);
    let esc_ph = safe_esc_attr(cx, &field.placeholder);
    let req_attr = if field.required { " required" } else { "" };
    let scalar = value
        .or(field.default_value.as_ref())
        .map(json_to_scalar_string)
        .unwrap_or_default();

    match field.field_type {
        FieldType::Text => {
            let v = safe_esc_attr(cx, &scalar);
            out.push_str(&format!(
                "<input type=\"text\" id=\"{esc_id}\" name=\"{esc_name}\" value=\"{v}\" placeholder=\"{esc_ph}\" class=\"scf-mb-input\"{req_attr} />"
            ));
        }
        FieldType::Textarea => {
            let v = safe_esc_html(cx, &scalar);
            out.push_str(&format!(
                "<textarea id=\"{esc_id}\" name=\"{esc_name}\" rows=\"4\" placeholder=\"{esc_ph}\" class=\"scf-mb-textarea\"{req_attr}>{v}</textarea>"
            ));
        }
        FieldType::Number => {
            let v = safe_esc_attr(cx, &scalar);
            out.push_str(&format!(
                "<input type=\"number\" step=\"any\" id=\"{esc_id}\" name=\"{esc_name}\" value=\"{v}\" placeholder=\"{esc_ph}\" class=\"scf-mb-input scf-mb-input-num\"{req_attr} />"
            ));
        }
        FieldType::Email => {
            let v = safe_esc_attr(cx, &scalar);
            out.push_str(&format!(
                "<input type=\"email\" id=\"{esc_id}\" name=\"{esc_name}\" value=\"{v}\" placeholder=\"{esc_ph}\" class=\"scf-mb-input\"{req_attr} />"
            ));
        }
        FieldType::Url => {
            let v = safe_esc_attr(cx, &scalar);
            out.push_str(&format!(
                "<input type=\"url\" id=\"{esc_id}\" name=\"{esc_name}\" value=\"{v}\" placeholder=\"{esc_ph}\" class=\"scf-mb-input\"{req_attr} />"
            ));
        }
        FieldType::Wysiwyg => {
            let v = safe_esc_html(cx, &scalar);
            out.push_str(&format!(
                "<textarea id=\"{esc_id}\" name=\"{esc_name}\" rows=\"6\" class=\"scf-mb-textarea wprs-cf-wysiwyg\"{req_attr}>{v}</textarea>"
            ));
        }
        FieldType::Select => {
            let current = extract_choice_key(value).unwrap_or(scalar);
            out.push_str(&format!(
                "<select id=\"{esc_id}\" name=\"{esc_name}\" class=\"scf-mb-select\"{req_attr}>"
            ));
            out.push_str("<option value=\"\">&#8212; Select &#8212;</option>");
            for (k, label) in &field.choices {
                let ek = safe_esc_attr(cx, k);
                let el = safe_esc_html(cx, label);
                let sel = if *k == current { " selected" } else { "" };
                out.push_str(&format!("<option value=\"{ek}\"{sel}>{el}</option>"));
            }
            out.push_str("</select>");
        }
        FieldType::Checkbox => {
            let selected: Vec<String> = match value {
                Some(JsonValue::Array(arr)) => arr
                    .iter()
                    .filter_map(|v| extract_choice_key(Some(v)))
                    .collect(),
                _ => Vec::new(),
            };
            // Hidden marker ensures unchecking all boxes still submits an empty array.
            out.push_str(&format!(
                "<input type=\"hidden\" name=\"{esc_name}[]\" value=\"\" />"
            ));
            out.push_str("<fieldset class=\"wprs-cf-checkboxes scf-mb-choice-list\">");
            for (k, label) in &field.choices {
                let ek = safe_esc_attr(cx, k);
                let el = safe_esc_html(cx, label);
                let checked = if selected.iter().any(|s| s == k) {
                    " checked"
                } else {
                    ""
                };
                out.push_str(&format!(
                    "<label class=\"scf-mb-choice\"><input type=\"checkbox\" name=\"{esc_name}[]\" value=\"{ek}\"{checked} /> <span>{el}</span></label>"
                ));
            }
            out.push_str("</fieldset>");
        }
        FieldType::Radio => {
            let current = extract_choice_key(value).unwrap_or(scalar);
            out.push_str("<fieldset class=\"wprs-cf-radios scf-mb-choice-list\">");
            for (k, label) in &field.choices {
                let ek = safe_esc_attr(cx, k);
                let el = safe_esc_html(cx, label);
                let checked = if *k == current { " checked" } else { "" };
                out.push_str(&format!(
                    "<label class=\"scf-mb-choice\"><input type=\"radio\" name=\"{esc_name}\" value=\"{ek}\"{checked} /> <span>{el}</span></label>"
                ));
            }
            out.push_str("</fieldset>");
        }
        FieldType::TrueFalse => {
            let is_checked = value
                .or(field.default_value.as_ref())
                .is_some_and(json_to_bool);
            let checked = if is_checked { " checked" } else { "" };
            let state_text = if is_checked { "Yes" } else { "No" };
            out.push_str(&format!(
                "<input type=\"hidden\" name=\"{esc_name}\" value=\"0\" />\
                 <label class=\"scf-mb-switch\">\
                   <input type=\"checkbox\" id=\"{esc_id}\" name=\"{esc_name}\" value=\"1\" class=\"scf-mb-switch-in\"{checked} />\
                   <span class=\"scf-mb-switch-track\"></span>\
                   <span class=\"scf-mb-switch-text\">{state_text}</span>\
                 </label>"
            ));
        }
        FieldType::Date => {
            let v = safe_esc_attr(cx, &scalar);
            out.push_str(&format!(
                "<input type=\"date\" id=\"{esc_id}\" name=\"{esc_name}\" value=\"{v}\" class=\"scf-mb-input scf-mb-input-date\"{req_attr} />"
            ));
        }
        FieldType::Color => {
            let color_val = if scalar.starts_with('#') {
                scalar
            } else {
                "#2271b1".to_owned()
            };
            let v = safe_esc_attr(cx, &color_val);
            out.push_str(&format!(
                "<div class=\"scf-mb-color-wrap\">\
                   <input type=\"color\" id=\"{esc_id}\" name=\"{esc_name}\" value=\"{v}\" class=\"scf-mb-color-picker\" />\
                   <input type=\"text\" value=\"{v}\" class=\"scf-mb-input scf-mb-color-hex\" maxlength=\"7\" aria-label=\"Hex color code\" />\
                 </div>"
            ));
        }
        FieldType::Image => {
            let (id_str, preview_url, preview_alt) = match value {
                Some(JsonValue::Object(obj)) => {
                    let id = obj
                        .get("id")
                        .and_then(JsonValue::as_i64)
                        .map(|n| n.to_string())
                        .unwrap_or_default();
                    let url = obj
                        .get("url")
                        .and_then(JsonValue::as_str)
                        .unwrap_or("")
                        .to_owned();
                    let alt = obj
                        .get("alt")
                        .and_then(JsonValue::as_str)
                        .unwrap_or("")
                        .to_owned();
                    (id, url, alt)
                }
                _ => (scalar, String::new(), String::new()),
            };
            let eid = safe_esc_attr(cx, &id_str);
            let has_img = !preview_url.is_empty();
            let eu = safe_esc_url(cx, &preview_url);
            let ea = safe_esc_attr(cx, &preview_alt);
            let preview_cls = if has_img {
                "scf-mb-img-preview"
            } else {
                "scf-mb-img-preview is-empty"
            };
            let empty_cls = if has_img {
                "scf-mb-img-empty is-hidden"
            } else {
                "scf-mb-img-empty"
            };
            out.push_str(&format!(
                "<div class=\"scf-mb-image\">\
                   <input type=\"hidden\" id=\"{esc_id}\" name=\"{esc_name}\" value=\"{eid}\" class=\"scf-mb-img-id\" />\
                   <div class=\"{preview_cls}\">\
                     <img src=\"{eu}\" alt=\"{ea}\" class=\"scf-mb-img-thumb\" />\
                     <div class=\"scf-mb-img-actions\">\
                       <button type=\"button\" class=\"button button-small scf-mb-img-pick\">Replace</button>\
                       <button type=\"button\" class=\"button button-small button-link-delete scf-mb-img-clear\">Remove</button>\
                     </div>\
                   </div>\
                   <div class=\"{empty_cls}\">\
                     <span class=\"scf-mb-img-placeholder\">No image selected</span>\
                     <button type=\"button\" class=\"button scf-mb-img-pick\">Add Image</button>\
                   </div>\
                 </div>"
            ));
        }
        FieldType::Link => {
            let (url, title, target) = match value {
                Some(JsonValue::Object(obj)) => (
                    obj.get("url")
                        .and_then(JsonValue::as_str)
                        .unwrap_or("")
                        .to_owned(),
                    obj.get("title")
                        .and_then(JsonValue::as_str)
                        .unwrap_or("")
                        .to_owned(),
                    obj.get("target")
                        .and_then(JsonValue::as_str)
                        .unwrap_or("")
                        .to_owned(),
                ),
                _ => (String::new(), String::new(), String::new()),
            };
            let eu = safe_esc_attr(cx, &url);
            let et = safe_esc_attr(cx, &title);
            let blank_sel = if target == "_blank" { " selected" } else { "" };
            out.push_str(&format!(
                "<div class=\"wprs-cf-link-inputs scf-mb-link\">\
                 <input type=\"url\" id=\"{esc_id}\" name=\"{esc_name}[url]\" value=\"{eu}\" placeholder=\"https://example.com\" class=\"scf-mb-input\" />\
                 <input type=\"text\" name=\"{esc_name}[title]\" value=\"{et}\" placeholder=\"Link text\" class=\"scf-mb-input\" />\
                 <select name=\"{esc_name}[target]\" class=\"scf-mb-select\"><option value=\"\">Same window</option><option value=\"_blank\"{blank_sel}>Open in new tab</option></select>\
                 </div>"
            ));
        }
        FieldType::PostObject => {
            let current_id: i64 = match value {
                Some(JsonValue::Number(n)) => n.as_i64().unwrap_or(0),
                Some(JsonValue::Object(obj)) => {
                    obj.get("id").and_then(JsonValue::as_i64).unwrap_or(0)
                }
                _ => scalar.trim().parse().unwrap_or(0),
            };
            let posts = cx.cf_list_posts(100);
            out.push_str(&format!(
                "<select id=\"{esc_id}\" name=\"{esc_name}\" class=\"scf-mb-select\"{req_attr}>"
            ));
            out.push_str("<option value=\"\">&#8212; Select Post &#8212;</option>");
            for p in &posts {
                let sel = if p.id == current_id { " selected" } else { "" };
                let et = safe_esc_html(cx, &p.title);
                let ept = safe_esc_html(cx, &p.post_type);
                out.push_str(&format!(
                    "<option value=\"{}\"{sel}>{} ({ept} #{})</option>",
                    p.id, et, p.id
                ));
            }
            out.push_str("</select>");
        }
        FieldType::Group => {
            let obj = value.and_then(JsonValue::as_object);
            out.push_str("<div class=\"wprs-cf-group-fieldset scf-mb-subpanel\">");
            for sub in &field.sub_fields {
                let sub_val = obj.and_then(|m| m.get(&sub.name));
                let sub_name = format!("{input_name}[{}]", sub.name);
                let sub_id = format!("{input_id}_{}", sub.name);
                render_field_row(cx, sub, &sub_name, &sub_id, sub_val, out);
            }
            out.push_str("</div>");
        }
        FieldType::Repeater => {
            let rows = value
                .and_then(JsonValue::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            out.push_str(&format!(
                "<div class=\"wprs-cf-repeater scf-mb-repeater\" data-field-name=\"{esc_name}\" data-next-index=\"{}\">",
                rows.len()
            ));
            out.push_str("<table class=\"scf-mb-repeater-table wprs-cf-repeater-table\"><thead><tr><th class=\"scf-mb-rep-num\">#</th>");
            for sub in &field.sub_fields {
                let sl = safe_esc_html(cx, &sub.label);
                out.push_str(&format!("<th>{sl}</th>"));
            }
            out.push_str("<th class=\"scf-mb-rep-act\"></th></tr></thead><tbody>");
            for (idx, row) in rows.iter().enumerate() {
                let row_obj = row.as_object();
                out.push_str("<tr class=\"wprs-cf-repeater-row\">");
                out.push_str(&format!("<td class=\"scf-mb-rep-num\">{}</td>", idx + 1));
                for sub in &field.sub_fields {
                    let sub_val = row_obj.and_then(|m| m.get(&sub.name));
                    let sub_name = format!("{input_name}[{idx}][{}]", sub.name);
                    let sub_id = format!("{input_id}_{idx}_{}", sub.name);
                    out.push_str("<td>");
                    render_field_input(cx, sub, &sub_name, &sub_id, sub_val, out);
                    out.push_str("</td>");
                }
                out.push_str("<td class=\"scf-mb-rep-act\"><button type=\"button\" class=\"scf-mb-rep-rm wprs-cf-remove-row\" title=\"Remove row\" aria-label=\"Remove row\">&minus;</button></td></tr>");
            }
            out.push_str("</tbody></table>");
            out.push_str(
                "<template class=\"wprs-cf-repeater-template\"><tr class=\"wprs-cf-repeater-row\"><td class=\"scf-mb-rep-num\">__NUM__</td>",
            );
            for sub in &field.sub_fields {
                let sub_name = format!("{input_name}[__INDEX__][{}]", sub.name);
                let sub_id = format!("{input_id}___INDEX___{}", sub.name);
                out.push_str("<td>");
                render_field_input(cx, sub, &sub_name, &sub_id, None, out);
                out.push_str("</td>");
            }
            out.push_str("<td class=\"scf-mb-rep-act\"><button type=\"button\" class=\"scf-mb-rep-rm wprs-cf-remove-row\" title=\"Remove row\" aria-label=\"Remove row\">&minus;</button></td></tr></template>");
            out.push_str("<div class=\"scf-mb-rep-footer\"><button type=\"button\" class=\"button button-primary wprs-cf-add-row\">+ Add Row</button></div>");
            out.push_str("</div>");
        }
    }
}

fn extract_choice_key(value: Option<&JsonValue>) -> Option<String> {
    match value? {
        JsonValue::String(s) => Some(s.clone()),
        JsonValue::Object(map) => map
            .get("value")
            .and_then(JsonValue::as_str)
            .map(str::to_owned),
        JsonValue::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Handle `save_post` submission from `post.php` POST (or REST meta box payload).
///
/// Validates CSRF nonce (`wprs_cf_nonce`) and user capability before persisting
/// all submitted custom field values for matching active field groups.
pub fn handle_save_post<C: WprsCfContext>(
    cx: &mut C,
    post_id: i64,
    post_data: &PhpArray,
) -> Result<bool, String> {
    let Some(cf_raw) = post_data.get(&Key::from_bytes(b"wprs_cf".to_vec())) else {
        return Ok(false);
    };

    // Verify CSRF nonce submitted with the meta box.
    let sent_nonce = match post_data.get(&Key::from_bytes(b"wprs_cf_nonce".to_vec())) {
        Some(PhpValue::String(bytes)) => String::from_utf8_lossy(bytes).into_owned(),
        _ => return Err("Missing custom fields CSRF nonce.".into()),
    };
    if !cx.cf_verify_nonce(&sent_nonce, &save_nonce_action(post_id)) {
        return Err("Invalid custom fields CSRF nonce.".into());
    }

    let post_type = cx.cf_post_type(post_id).unwrap_or_else(|| "post".into());
    let cap = if post_type == "page" {
        "edit_pages"
    } else {
        "edit_posts"
    };
    if !cx.cf_current_user_can(cap) {
        return Err("Insufficient permissions to save custom fields.".into());
    }

    let submitted = match php_to_json(cf_raw) {
        JsonValue::Object(map) => map,
        _ => Map::new(),
    };

    let groups = matching_field_groups_for_post(cx, post_id);
    for group in &groups {
        for field in &group.fields {
            if let Some(raw_val) = submitted.get(&field.name) {
                let normalized = normalize_submitted_value(field, raw_val);
                write_typed_field(cx, field, &field.name, &normalized, post_id)?;
            } else if field.field_type == FieldType::Repeater {
                // All repeater rows removed -> write empty array.
                write_typed_field(
                    cx,
                    field,
                    &field.name,
                    &JsonValue::Array(Vec::new()),
                    post_id,
                )?;
            }
        }
    }
    Ok(true)
}

/// Normalize PHP form-submitted structures (such as repeater associative maps or
/// empty checkbox markers) into clean JSON values matching the field schema.
fn normalize_submitted_value(field: &FieldDef, raw: &JsonValue) -> JsonValue {
    match field.field_type {
        FieldType::Checkbox => match raw {
            JsonValue::Array(arr) => JsonValue::Array(
                arr.iter()
                    .filter(|v| !json_to_scalar_string(v).is_empty())
                    .cloned()
                    .collect(),
            ),
            JsonValue::Object(map) => JsonValue::Array(
                map.values()
                    .filter(|v| !json_to_scalar_string(v).is_empty())
                    .cloned()
                    .collect(),
            ),
            other => other.clone(),
        },
        FieldType::Repeater => {
            let raw_rows: Vec<&JsonValue> = match raw {
                JsonValue::Array(arr) => arr.iter().collect(),
                JsonValue::Object(map) => {
                    let mut indexed: Vec<(usize, &JsonValue)> = map
                        .iter()
                        .filter_map(|(k, v)| k.parse::<usize>().ok().map(|i| (i, v)))
                        .collect();
                    indexed.sort_by_key(|(i, _)| *i);
                    indexed.into_iter().map(|(_, v)| v).collect()
                }
                _ => Vec::new(),
            };
            let mut clean_rows = Vec::new();
            for row in raw_rows {
                if let JsonValue::Object(row_obj) = row {
                    let mut clean = Map::new();
                    for sub in &field.sub_fields {
                        if let Some(sv) = row_obj.get(&sub.name) {
                            clean.insert(sub.name.clone(), normalize_submitted_value(sub, sv));
                        }
                    }
                    clean_rows.push(JsonValue::Object(clean));
                }
            }
            JsonValue::Array(clean_rows)
        }
        FieldType::Group => {
            if let JsonValue::Object(obj) = raw {
                let mut clean = Map::new();
                for sub in &field.sub_fields {
                    if let Some(sv) = obj.get(&sub.name) {
                        clean.insert(sub.name.clone(), normalize_submitted_value(sub, sv));
                    }
                }
                JsonValue::Object(clean)
            } else {
                raw.clone()
            }
        }
        _ => raw.clone(),
    }
}

const METABOX_STYLE: &str = r#"<style>
.scf-mb * { box-sizing: border-box; }
.scf-mb-group { border: 1px solid #e2e4e7; border-radius: 6px; background: #fff; margin-bottom: 16px; overflow: hidden; }
.scf-mb-group-head { padding: 12px 16px; background: #f9f9fa; border-bottom: 1px solid #e2e4e7; }
.scf-mb-group-title { margin: 0; font-size: 13.5px; font-weight: 600; color: #1d2327; }
.scf-mb-group-desc { margin: 3px 0 0; font-size: 12px; color: #646970; }
.scf-mb-fields { display: flex; flex-direction: column; }
.scf-mb-field { padding: 14px 16px; border-bottom: 1px solid #f0f0f1; }
.scf-mb-field:last-child { border-bottom: none; }
.scf-mb-label { margin-bottom: 7px; }
.scf-mb-label label { display: block; font-size: 13px; font-weight: 600; color: #1d2327; }
.scf-mb-req { color: #d63638; font-weight: 700; }
.scf-mb-instructions { margin: 3px 0 0; font-size: 12px; color: #646970; line-height: 1.4; }
.scf-mb-input, .scf-mb-select, .scf-mb-textarea { width: 100%; padding: 6px 10px; border: 1px solid #c3c4c7; border-radius: 4px; font-size: 13px; color: #1d2327; background: #fff; }
.scf-mb-input:focus, .scf-mb-select:focus, .scf-mb-textarea:focus { border-color: #2271b1; box-shadow: 0 0 0 1px #2271b1; outline: none; }
.scf-mb-input-num, .scf-mb-input-date { max-width: 220px; }
.scf-mb-choice-list { display: flex; flex-direction: column; gap: 6px; margin: 0; padding: 0; border: none; }
.scf-mb-choice { display: inline-flex; align-items: center; gap: 6px; font-size: 13px; cursor: pointer; }
.scf-mb-switch { display: inline-flex; align-items: center; gap: 8px; cursor: pointer; user-select: none; }
.scf-mb-switch-in { position: absolute; opacity: 0; width: 0; height: 0; }
.scf-mb-switch-track { position: relative; width: 36px; height: 20px; background: #c3c4c7; border-radius: 999px; transition: background .15s; }
.scf-mb-switch-track::after { content: ""; position: absolute; top: 2px; left: 2px; width: 16px; height: 16px; border-radius: 50%; background: #fff; box-shadow: 0 1px 2px rgba(0,0,0,.2); transition: transform .15s; }
.scf-mb-switch-in:checked + .scf-mb-switch-track { background: #2271b1; }
.scf-mb-switch-in:checked + .scf-mb-switch-track::after { transform: translateX(16px); }
.scf-mb-switch-text { font-size: 12.5px; font-weight: 500; color: #3c434a; }
.scf-mb-color-wrap { display: inline-flex; align-items: center; gap: 8px; }
.scf-mb-color-picker { width: 38px; height: 32px; padding: 2px; border: 1px solid #c3c4c7; border-radius: 4px; background: #fff; cursor: pointer; }
.scf-mb-color-hex { width: 96px; font-family: ui-monospace, SFMono-Regular, Menlo, monospace; }
.scf-mb-img-preview { display: inline-flex; flex-direction: column; gap: 8px; padding: 8px; border: 1px solid #dcdcde; border-radius: 6px; background: #f9f9fa; }
.scf-mb-img-preview.is-empty, .scf-mb-img-empty.is-hidden { display: none; }
.scf-mb-img-thumb { max-width: 180px; max-height: 140px; object-fit: cover; border-radius: 4px; display: block; }
.scf-mb-img-actions { display: flex; gap: 6px; }
.scf-mb-img-empty { display: flex; align-items: center; gap: 10px; }
.scf-mb-img-placeholder { font-size: 12.5px; color: #646970; }
.scf-mb-link { display: grid; grid-template-columns: 1.4fr 1fr 160px; gap: 8px; }
@media (max-width: 782px) { .scf-mb-link { grid-template-columns: 1fr; } }
.scf-mb-subpanel { border: 1px solid #e2e4e7; border-radius: 6px; background: #fcfcfd; }
.scf-mb-repeater-table { width: 100%; border-collapse: collapse; border: 1px solid #dcdcde; border-radius: 4px; background: #fff; }
.scf-mb-repeater-table th { text-align: left; padding: 8px 10px; font-size: 12px; font-weight: 600; background: #f6f7f7; border-bottom: 1px solid #dcdcde; color: #3c434a; }
.scf-mb-repeater-table td { padding: 8px 10px; border-bottom: 1px solid #f0f0f1; vertical-align: top; }
.scf-mb-repeater-table tr:last-child td { border-bottom: none; }
.scf-mb-rep-num { width: 32px; text-align: center !important; color: #8c8f94; font-size: 12px; font-weight: 600; background: #f9f9fa; }
.scf-mb-rep-act { width: 36px; text-align: center !important; }
.scf-mb-rep-rm { width: 26px; height: 26px; border-radius: 50%; border: 1px solid #dcdcde; background: #fff; color: #646970; cursor: pointer; font-size: 15px; line-height: 1; }
.scf-mb-rep-rm:hover { border-color: #d63638; color: #d63638; background: #fcf0f1; }
.scf-mb-rep-footer { display: flex; justify-content: flex-end; margin-top: 8px; }
.scf-mb-footer { display: flex; align-items: center; justify-content: space-between; gap: 12px; padding-top: 8px; }
.scf-mb-hint { font-size: 12px; color: #646970; }
</style>"#;

const METABOX_SCRIPT: &str = r#"<script>
(function() {
  if (window.__wprsCfMetaboxInit) return;
  window.__wprsCfMetaboxInit = true;

  function renumberRepeater(wrap) {
    var rows = wrap.querySelectorAll('tbody > tr.wprs-cf-repeater-row');
    rows.forEach(function(tr, i) {
      var cell = tr.querySelector('.scf-mb-rep-num');
      if (cell) cell.textContent = String(i + 1);
    });
  }

  document.addEventListener('click', function(ev) {
    var addBtn = ev.target.closest('.wprs-cf-add-row');
    if (addBtn) {
      var wrap = addBtn.closest('.wprs-cf-repeater');
      if (!wrap) return;
      var tpl = wrap.querySelector('template.wprs-cf-repeater-template');
      var tbody = wrap.querySelector('tbody');
      if (!tpl || !tbody) return;
      var idx = parseInt(wrap.getAttribute('data-next-index') || '0', 10);
      wrap.setAttribute('data-next-index', String(idx + 1));
      var num = tbody.querySelectorAll('tr.wprs-cf-repeater-row').length + 1;
      var html = tpl.innerHTML.replace(/__INDEX__/g, String(idx)).replace(/__NUM__/g, String(num));
      var tmp = document.createElement('tbody');
      tmp.innerHTML = html;
      while (tmp.firstChild) { tbody.appendChild(tmp.firstChild); }
      renumberRepeater(wrap);
      return;
    }

    var rmBtn = ev.target.closest('.wprs-cf-remove-row');
    if (rmBtn) {
      var wrap2 = rmBtn.closest('.wprs-cf-repeater');
      var row = rmBtn.closest('tr.wprs-cf-repeater-row');
      if (row) row.remove();
      if (wrap2) renumberRepeater(wrap2);
      return;
    }

    var pickBtn = ev.target.closest('.scf-mb-img-pick');
    if (pickBtn) {
      var imgWrap = pickBtn.closest('.scf-mb-image');
      if (!imgWrap) return;
      if (window.wp && window.wp.media) {
        var frame = window.wp.media({
          title: 'Select Image',
          button: { text: 'Use Image' },
          library: { type: 'image' },
          multiple: false
        });
        frame.on('select', function() {
          var att = frame.state().get('selection').first().toJSON();
          var idIn = imgWrap.querySelector('.scf-mb-img-id');
          var thumb = imgWrap.querySelector('.scf-mb-img-thumb');
          var prev = imgWrap.querySelector('.scf-mb-img-preview');
          var empty = imgWrap.querySelector('.scf-mb-img-empty');
          if (idIn) idIn.value = String(att.id || '');
          var url = (att.sizes && att.sizes.medium && att.sizes.medium.url) || att.url || '';
          if (thumb) { thumb.src = url; thumb.alt = att.alt || att.title || ''; }
          if (prev) prev.classList.remove('is-empty');
          if (empty) empty.classList.add('is-hidden');
        });
        frame.open();
      } else {
        var entered = window.prompt('Enter Attachment ID:', imgWrap.querySelector('.scf-mb-img-id').value || '');
        if (entered !== null) { imgWrap.querySelector('.scf-mb-img-id').value = entered.trim(); }
      }
      return;
    }

    var clearBtn = ev.target.closest('.scf-mb-img-clear');
    if (clearBtn) {
      var imgWrap2 = clearBtn.closest('.scf-mb-image');
      if (!imgWrap2) return;
      var idIn2 = imgWrap2.querySelector('.scf-mb-img-id');
      var prev2 = imgWrap2.querySelector('.scf-mb-img-preview');
      var empty2 = imgWrap2.querySelector('.scf-mb-img-empty');
      if (idIn2) idIn2.value = '';
      if (prev2) prev2.classList.add('is-empty');
      if (empty2) empty2.classList.remove('is-hidden');
    }
  });

  document.addEventListener('change', function(ev) {
    if (ev.target.classList && ev.target.classList.contains('scf-mb-switch-in')) {
      var txt = ev.target.closest('.scf-mb-switch').querySelector('.scf-mb-switch-text');
      if (txt) txt.textContent = ev.target.checked ? 'Yes' : 'No';
    } else if (ev.target.classList && ev.target.classList.contains('scf-mb-color-picker')) {
      var hex = ev.target.closest('.scf-mb-color-wrap').querySelector('.scf-mb-color-hex');
      if (hex) hex.value = ev.target.value;
    }
  });

  document.addEventListener('input', function(ev) {
    if (ev.target.classList && ev.target.classList.contains('scf-mb-color-hex')) {
      var v = ev.target.value.trim();
      if (/^#[0-9a-fA-F]{6}$/.test(v)) {
        var pk = ev.target.closest('.scf-mb-color-wrap').querySelector('.scf-mb-color-picker');
        if (pk) pk.value = v;
      }
    }
  });
})();
</script>"#;
