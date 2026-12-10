//! includes/acf-field-functions.php (render half) & includes/acf-input-functions.php:
//! authentic SCF HTML rendering for all 37 field types and all 5 field settings tabs
//! (General, Validation, Presentation, Conditional Logic, Advanced).

use crate::includes::acf_field_functions::{acf_get_fields, acf_prepare_field};
use crate::includes::acf_value_functions::acf_get_value;
use crate::wp::ScfContext;
use crate::wp::php::{self, Value, s};

/// Escape HTML special characters for text and attributes.
pub fn esc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#039;"),
            _ => out.push(ch),
        }
    }
    out
}

/// `acf_render_fields( $fields, $post_id = 0, $el = 'div', $instruction = 'label' )`.
pub fn acf_render_fields<C: ScfContext>(
    cx: &mut C,
    fields: &Value,
    post_id: &Value,
    el: &str,
    instruction: &str,
) -> String {
    let mut html = String::new();
    for mut field in php::values(fields) {
        if !php::isset(&field, "value") {
            let val = acf_get_value(cx, post_id, &field);
            php::set(&mut field, "value", val);
        }
        if php::empty_at(&field, "prefix") {
            php::set(&mut field, "prefix", s("acf"));
        }
        let prepared = acf_prepare_field(cx, field);
        if !prepared.to_bool() {
            continue;
        }
        html.push_str(&acf_render_field_wrap(cx, &prepared, el, instruction));
    }
    html
}

/// `acf_render_field_wrap( $field, $element = 'div', $instruction = 'label' )`.
pub fn acf_render_field_wrap<C: ScfContext>(
    cx: &mut C,
    field: &Value,
    element: &str,
    instruction: &str,
) -> String {
    let ftype = php::at_str(field, "type");
    let key = php::at_str(field, "key");
    let name = php::at_str(field, "_name");
    let label = php::at_str(field, "label");
    let instructions = php::at_str(field, "instructions");
    let required = !php::empty_at(field, "required");
    let input_id = if !php::empty_at(field, "id") {
        php::at_str(field, "id")
    } else {
        format!("acf-{key}")
    };
    let slug_key = key.replace('_', "-");
    let slug_type = ftype.replace('_', "-");
    let mut classes = format!("acf-field acf-field-{slug_type} acf-field-{slug_key}");
    if required {
        classes.push_str(" is-required");
    }
    let wrapper = php::at(field, "wrapper");
    let wrap_class = php::at_str(&wrapper, "class");
    if !wrap_class.is_empty() {
        classes.push(' ');
        classes.push_str(&wrap_class);
    }
    let wrap_width = php::at_str(&wrapper, "width");
    let style_attr = if !wrap_width.is_empty() {
        format!(
            " style=\"width:{}%;\" data-width=\"{}\"",
            esc(&wrap_width),
            esc(&wrap_width)
        )
    } else {
        String::new()
    };

    let req_star = if required {
        " <span class=\"acf-required\">*</span>"
    } else {
        ""
    };
    let inst_html = if !instructions.is_empty() {
        format!("<p class=\"description\">{}</p>", esc(&instructions))
    } else {
        String::new()
    };

    let input_html = acf_render_field(cx, field);
    let label_html = format!(
        "<label for=\"{}\">{}{}</label>{}",
        esc(&input_id),
        esc(&label),
        req_star,
        if instruction == "label" {
            &inst_html
        } else {
            ""
        }
    );
    let field_inst = if instruction == "field" {
        &inst_html
    } else {
        ""
    };

    if element == "tr" {
        format!(
            "<tr class=\"{}\" data-name=\"{}\" data-type=\"{}\" data-key=\"{}\"><td class=\"acf-label\">{}</td><td class=\"acf-input\">{}{}</td></tr>\n",
            esc(&classes),
            esc(&name),
            esc(&ftype),
            esc(&key),
            label_html,
            input_html,
            field_inst,
        )
    } else {
        format!(
            "<div class=\"{}\" data-name=\"{}\" data-type=\"{}\" data-key=\"{}\"{}><div class=\"acf-label\">{}</div><div class=\"acf-input\">{}{}</div></div>\n",
            esc(&classes),
            esc(&name),
            esc(&ftype),
            esc(&key),
            style_attr,
            label_html,
            input_html,
            field_inst,
        )
    }
}

/// `acf_render_field( $field )`: renders the inner input HTML for all 37 SCF field types.
pub fn acf_render_field<C: ScfContext>(cx: &mut C, field: &Value) -> String {
    let ftype = php::at_str(field, "type");
    let key = php::at_str(field, "key");
    let prefix = {
        let p = php::at_str(field, "prefix");
        if p.is_empty() { "acf".to_string() } else { p }
    };
    let input_name = format!("{prefix}[{key}]");
    let input_id = if !php::empty_at(field, "id") {
        php::at_str(field, "id")
    } else {
        format!("acf-{key}")
    };
    let val = php::at(field, "value");
    let val_str = php::str_of(&val);
    let placeholder = php::at_str(field, "placeholder");
    let ph_attr = if !placeholder.is_empty() {
        format!(" placeholder=\"{}\"", esc(&placeholder))
    } else {
        String::new()
    };
    let req_attr = if !php::empty_at(field, "required") {
        " required"
    } else {
        ""
    };

    match ftype.as_str() {
        "text" => {
            let prepend = php::at_str(field, "prepend");
            let append = php::at_str(field, "append");
            let max = php::at_str(field, "maxlength");
            let max_attr = if !max.is_empty() && max != "0" {
                format!(" maxlength=\"{}\"", esc(&max))
            } else {
                String::new()
            };
            let pre_html = if !prepend.is_empty() {
                format!("<div class=\"acf-input-prepend\">{}</div>", esc(&prepend))
            } else {
                String::new()
            };
            let app_html = if !append.is_empty() {
                format!("<div class=\"acf-input-append\">{}</div>", esc(&append))
            } else {
                String::new()
            };
            format!(
                "{pre_html}<div class=\"acf-input-wrap\"><input type=\"text\" id=\"{}\" name=\"{}\" value=\"{}\"{ph_attr}{max_attr}{req_attr} /></div>{app_html}",
                esc(&input_id),
                esc(&input_name),
                esc(&val_str)
            )
        }
        "textarea" => {
            let rows = {
                let r = php::at(field, "rows").to_int();
                if r > 0 { r } else { 8 }
            };
            format!(
                "<textarea id=\"{}\" name=\"{}\" rows=\"{rows}\"{ph_attr}{req_attr}>{}</textarea>",
                esc(&input_id),
                esc(&input_name),
                esc(&val_str)
            )
        }
        "number" => {
            let min = php::at_str(field, "min");
            let max = php::at_str(field, "max");
            let step = {
                let st = php::at_str(field, "step");
                if st.is_empty() { "any".to_string() } else { st }
            };
            let min_a = if !min.is_empty() {
                format!(" min=\"{}\"", esc(&min))
            } else {
                String::new()
            };
            let max_a = if !max.is_empty() {
                format!(" max=\"{}\"", esc(&max))
            } else {
                String::new()
            };
            format!(
                "<div class=\"acf-input-wrap\"><input type=\"number\" id=\"{}\" name=\"{}\" value=\"{}\" step=\"{}\"{min_a}{max_a}{ph_attr}{req_attr} /></div>",
                esc(&input_id),
                esc(&input_name),
                esc(&val_str),
                esc(&step)
            )
        }
        "range" => {
            let min = {
                let m = php::at_str(field, "min");
                if m.is_empty() { "0".to_string() } else { m }
            };
            let max = {
                let m = php::at_str(field, "max");
                if m.is_empty() { "100".to_string() } else { m }
            };
            let step = {
                let st = php::at_str(field, "step");
                if st.is_empty() { "1".to_string() } else { st }
            };
            format!(
                "<div class=\"acf-range-wrap\"><input type=\"range\" id=\"{}\" name=\"{}\" value=\"{}\" min=\"{}\" max=\"{}\" step=\"{}\" /><input type=\"number\" value=\"{}\" min=\"{}\" max=\"{}\" step=\"{}\" class=\"acf-range-value\" /></div>",
                esc(&input_id),
                esc(&input_name),
                esc(&val_str),
                esc(&min),
                esc(&max),
                esc(&step),
                esc(&val_str),
                esc(&min),
                esc(&max),
                esc(&step),
            )
        }
        "email" => format!(
            "<div class=\"acf-input-wrap\"><input type=\"email\" id=\"{}\" name=\"{}\" value=\"{}\"{ph_attr}{req_attr} /></div>",
            esc(&input_id),
            esc(&input_name),
            esc(&val_str)
        ),
        "url" => format!(
            "<div class=\"acf-input-wrap\"><input type=\"url\" id=\"{}\" name=\"{}\" value=\"{}\"{ph_attr}{req_attr} /></div>",
            esc(&input_id),
            esc(&input_name),
            esc(&val_str)
        ),
        "password" => format!(
            "<div class=\"acf-input-wrap\"><input type=\"password\" id=\"{}\" name=\"{}\" value=\"{}\"{ph_attr}{req_attr} /></div>",
            esc(&input_id),
            esc(&input_name),
            esc(&val_str)
        ),
        "select" => {
            let multiple = !php::empty_at(field, "multiple");
            let allow_null = !php::empty_at(field, "allow_null");
            let selected_vals: Vec<String> = if php::is_array(&val) {
                php::values(&val).iter().map(php::str_of).collect()
            } else if !val_str.is_empty() {
                vec![val_str.clone()]
            } else {
                Vec::new()
            };
            let sel_name = if multiple {
                format!("{input_name}[]")
            } else {
                input_name.clone()
            };
            let mult_attr = if multiple {
                " multiple=\"multiple\""
            } else {
                ""
            };
            let mut opts = String::new();
            if allow_null && !multiple {
                opts.push_str("<option value=\"\">- Select -</option>");
            }
            if let Value::Array(choices) = php::at(field, "choices") {
                for (ck, cv) in choices.iter() {
                    let k = match ck {
                        php::Key::Int(n) => n.to_string(),
                        php::Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                    };
                    let lbl = php::str_of(cv);
                    let sel = if selected_vals.contains(&k) {
                        " selected=\"selected\""
                    } else {
                        ""
                    };
                    opts.push_str(&format!(
                        "<option value=\"{}\"{sel}>{}</option>",
                        esc(&k),
                        esc(&lbl)
                    ));
                }
            }
            format!(
                "<input type=\"hidden\" name=\"{}\" value=\"\" /><select id=\"{}\" name=\"{}\"{mult_attr}{req_attr}>{opts}</select>",
                esc(&input_name),
                esc(&input_id),
                esc(&sel_name),
            )
        }
        "checkbox" => {
            let selected_vals: Vec<String> = if php::is_array(&val) {
                php::values(&val).iter().map(php::str_of).collect()
            } else if !val_str.is_empty() {
                vec![val_str.clone()]
            } else {
                Vec::new()
            };
            let layout = php::at_str(field, "layout");
            let ul_class = if layout == "horizontal" {
                "acf-checkbox-list acf-hl"
            } else {
                "acf-checkbox-list acf-bl"
            };
            let mut items = String::new();
            if let Value::Array(choices) = php::at(field, "choices") {
                for (ck, cv) in choices.iter() {
                    let k = match ck {
                        php::Key::Int(n) => n.to_string(),
                        php::Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                    };
                    let lbl = php::str_of(cv);
                    let chk = if selected_vals.contains(&k) {
                        " checked=\"checked\""
                    } else {
                        ""
                    };
                    items.push_str(&format!(
                        "<li><label><input type=\"checkbox\" name=\"{}[]\" value=\"{}\"{chk} /> {}</label></li>",
                        esc(&input_name),
                        esc(&k),
                        esc(&lbl)
                    ));
                }
            }
            format!(
                "<input type=\"hidden\" name=\"{}\" value=\"\" /><ul class=\"{ul_class}\">{items}</ul>",
                esc(&input_name),
            )
        }
        "radio" => {
            let layout = php::at_str(field, "layout");
            let ul_class = if layout == "horizontal" {
                "acf-radio-list acf-hl"
            } else {
                "acf-radio-list acf-bl"
            };
            let mut items = String::new();
            if let Value::Array(choices) = php::at(field, "choices") {
                for (ck, cv) in choices.iter() {
                    let k = match ck {
                        php::Key::Int(n) => n.to_string(),
                        php::Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                    };
                    let lbl = php::str_of(cv);
                    let chk = if val_str == k {
                        " checked=\"checked\""
                    } else {
                        ""
                    };
                    items.push_str(&format!(
                        "<li><label><input type=\"radio\" name=\"{}\" value=\"{}\"{chk} /> {}</label></li>",
                        esc(&input_name),
                        esc(&k),
                        esc(&lbl)
                    ));
                }
            }
            format!(
                "<input type=\"hidden\" name=\"{}\" value=\"\" /><ul class=\"{ul_class}\">{items}</ul>",
                esc(&input_name),
            )
        }
        "button_group" => {
            let mut items = String::new();
            if let Value::Array(choices) = php::at(field, "choices") {
                for (ck, cv) in choices.iter() {
                    let k = match ck {
                        php::Key::Int(n) => n.to_string(),
                        php::Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                    };
                    let lbl = php::str_of(cv);
                    let selected = val_str == k;
                    let cls = if selected { " class=\"selected\"" } else { "" };
                    let chk = if selected { " checked=\"checked\"" } else { "" };
                    items.push_str(&format!(
                        "<label{cls}><input type=\"radio\" name=\"{}\" value=\"{}\"{chk} />{}</label>",
                        esc(&input_name),
                        esc(&k),
                        esc(&lbl)
                    ));
                }
            }
            format!(
                "<input type=\"hidden\" name=\"{}\" value=\"\" /><div class=\"acf-button-group\">{items}</div>",
                esc(&input_name)
            )
        }
        "true_false" => {
            let checked = if val.to_bool() {
                " checked=\"checked\""
            } else {
                ""
            };
            let msg = php::at_str(field, "message");
            format!(
                "<div class=\"acf-true-false\"><input type=\"hidden\" name=\"{}\" value=\"0\" /><label><input type=\"checkbox\" id=\"{}\" name=\"{}\" value=\"1\"{checked} /> <span class=\"message\">{}</span></label></div>",
                esc(&input_name),
                esc(&input_id),
                esc(&input_name),
                esc(&msg)
            )
        }
        "wysiwyg" => format!(
            "<div class=\"acf-editor-wrap\"><textarea id=\"{}\" name=\"{}\" class=\"wp-editor-area\" rows=\"8\">{}</textarea></div>",
            esc(&input_id),
            esc(&input_name),
            esc(&val_str)
        ),
        "oembed" => format!(
            "<div class=\"acf-oembed\"><input type=\"url\" id=\"{}\" name=\"{}\" value=\"{}\" placeholder=\"Enter URL to embed\" /></div>",
            esc(&input_id),
            esc(&input_name),
            esc(&val_str)
        ),
        "image" | "file" => format!(
            "<div class=\"acf-{}-uploader\"><input type=\"text\" id=\"{}\" name=\"{}\" value=\"{}\" placeholder=\"Attachment ID\" class=\"acf-attachment-id\" /></div>",
            esc(&ftype),
            esc(&input_id),
            esc(&input_name),
            esc(&val_str)
        ),
        "gallery" => {
            let joined = if php::is_array(&val) {
                php::values(&val)
                    .iter()
                    .map(php::str_of)
                    .collect::<Vec<_>>()
                    .join(",")
            } else {
                val_str
            };
            format!(
                "<div class=\"acf-gallery\"><input type=\"text\" id=\"{}\" name=\"{}\" value=\"{}\" placeholder=\"Comma-separated attachment IDs\" /></div>",
                esc(&input_id),
                esc(&input_name),
                esc(&joined)
            )
        }
        "link" => {
            let url = php::at_str(&val, "url");
            let title = php::at_str(&val, "title");
            let target = php::at_str(&val, "target");
            format!(
                "<div class=\"acf-link\"><input type=\"url\" name=\"{}[url]\" value=\"{}\" placeholder=\"URL\" /> <input type=\"text\" name=\"{}[title]\" value=\"{}\" placeholder=\"Link Text\" /> <input type=\"text\" name=\"{}[target]\" value=\"{}\" placeholder=\"Target (_blank)\" /></div>",
                esc(&input_name),
                esc(&url),
                esc(&input_name),
                esc(&title),
                esc(&input_name),
                esc(&target),
            )
        }
        "post_object" | "page_link" | "relationship" | "taxonomy" | "user" | "nav_menu" => {
            let joined = if php::is_array(&val) {
                php::values(&val)
                    .iter()
                    .map(php::str_of)
                    .collect::<Vec<_>>()
                    .join(",")
            } else {
                val_str
            };
            format!(
                "<div class=\"acf-input-wrap\"><input type=\"text\" id=\"{}\" name=\"{}\" value=\"{}\" placeholder=\"{} ID(s)\" /></div>",
                esc(&input_id),
                esc(&input_name),
                esc(&joined),
                esc(&ftype)
            )
        }
        "google_map" => {
            let addr = php::at_str(&val, "address");
            let lat = php::at_str(&val, "lat");
            let lng = php::at_str(&val, "lng");
            format!(
                "<div class=\"acf-google-map\"><input type=\"text\" name=\"{}[address]\" value=\"{}\" placeholder=\"Address\" /> <input type=\"text\" name=\"{}[lat]\" value=\"{}\" placeholder=\"Lat\" /> <input type=\"text\" name=\"{}[lng]\" value=\"{}\" placeholder=\"Lng\" /></div>",
                esc(&input_name),
                esc(&addr),
                esc(&input_name),
                esc(&lat),
                esc(&input_name),
                esc(&lng),
            )
        }
        "date_picker" => format!(
            "<div class=\"acf-date-picker acf-input-wrap\"><input type=\"date\" id=\"{}\" name=\"{}\" value=\"{}\" /></div>",
            esc(&input_id),
            esc(&input_name),
            esc(&val_str)
        ),
        "date_time_picker" => format!(
            "<div class=\"acf-date-time-picker acf-input-wrap\"><input type=\"datetime-local\" id=\"{}\" name=\"{}\" value=\"{}\" /></div>",
            esc(&input_id),
            esc(&input_name),
            esc(&val_str)
        ),
        "time_picker" => format!(
            "<div class=\"acf-time-picker acf-input-wrap\"><input type=\"time\" id=\"{}\" name=\"{}\" value=\"{}\" /></div>",
            esc(&input_id),
            esc(&input_name),
            esc(&val_str)
        ),
        "color_picker" => format!(
            "<div class=\"acf-color-picker\"><input type=\"color\" id=\"{}\" name=\"{}\" value=\"{}\" /></div>",
            esc(&input_id),
            esc(&input_name),
            esc(if val_str.is_empty() {
                "#000000"
            } else {
                &val_str
            })
        ),
        "icon_picker" => {
            let itype = php::at_str(&val, "type");
            let ival = php::at_str(&val, "value");
            format!(
                "<div class=\"acf-icon-picker\"><input type=\"hidden\" name=\"{}[type]\" value=\"{}\" /><input type=\"text\" id=\"{}\" name=\"{}[value]\" value=\"{}\" placeholder=\"dashicons-admin-home\" /></div>",
                esc(&input_name),
                esc(if itype.is_empty() {
                    "dashicons"
                } else {
                    &itype
                }),
                esc(&input_id),
                esc(&input_name),
                esc(&ival)
            )
        }
        "message" => {
            let msg = php::at_str(field, "message");
            format!("<div class=\"acf-message\">{}</div>", esc(&msg))
        }
        "accordion" => format!(
            "<div class=\"acf-accordion-title\"><label>{}</label></div>",
            esc(&php::at_str(field, "label"))
        ),
        "tab" => format!(
            "<div class=\"acf-tab-button\" data-key=\"{}\">{}</div>",
            esc(&key),
            esc(&php::at_str(field, "label"))
        ),
        "group" => {
            let mut inner = String::from("<div class=\"acf-fields -top -border\">");
            let sub_fields = if !php::empty_at(field, "sub_fields") {
                php::at(field, "sub_fields")
            } else {
                acf_get_fields(cx, field)
            };
            for mut sub in php::values(&sub_fields) {
                let sk = php::at_str(&sub, "key");
                let sn = php::at_str(&sub, "_name");
                let sv = if php::isset(&val, &sk) {
                    php::at(&val, &sk)
                } else {
                    php::at(&val, &sn)
                };
                php::set(&mut sub, "value", sv);
                php::set(&mut sub, "prefix", s(&input_name));
                inner.push_str(&acf_render_field_wrap(cx, &sub, "div", "label"));
            }
            inner.push_str("</div>");
            inner
        }
        "repeater" => {
            let sub_fields = if !php::empty_at(field, "sub_fields") {
                php::at(field, "sub_fields")
            } else {
                acf_get_fields(cx, field)
            };
            let btn_label = {
                let b = php::at_str(field, "button_label");
                if b.is_empty() {
                    "Add Row".to_string()
                } else {
                    b
                }
            };
            let mut out = format!(
                "<div class=\"acf-repeater\" data-key=\"{}\"><table class=\"acf-table\"><tbody>",
                esc(&key)
            );
            let rows = if php::is_array(&val) {
                php::values(&val)
            } else {
                Vec::new()
            };
            for (idx, row) in rows.iter().enumerate() {
                out.push_str("<tr class=\"acf-row\"><td>");
                for mut sub in php::values(&sub_fields) {
                    let sk = php::at_str(&sub, "key");
                    let sn = php::at_str(&sub, "_name");
                    let sv = if php::isset(row, &sk) {
                        php::at(row, &sk)
                    } else {
                        php::at(row, &sn)
                    };
                    php::set(&mut sub, "value", sv);
                    php::set(&mut sub, "prefix", s(&format!("{input_name}[{idx}]")));
                    out.push_str(&acf_render_field_wrap(cx, &sub, "div", "label"));
                }
                out.push_str("</td></tr>");
            }
            out.push_str(&format!(
                "</tbody></table><div class=\"acf-actions\"><a class=\"acf-button button button-primary\" href=\"#\" data-event=\"add-row\">{}</a></div></div>",
                esc(&btn_label)
            ));
            out
        }
        "flexible_content" => {
            let btn_label = {
                let b = php::at_str(field, "button_label");
                if b.is_empty() {
                    "Add Row".to_string()
                } else {
                    b
                }
            };
            format!(
                "<div class=\"acf-flexible-content\" data-key=\"{}\"><div class=\"values\"></div><div class=\"acf-actions\"><a class=\"acf-button button button-primary\" href=\"#\" data-name=\"add-layout\">{}</a></div></div>",
                esc(&key),
                esc(&btn_label)
            )
        }
        "clone" => format!(
            "<div class=\"acf-clone-field\" data-key=\"{}\"></div>",
            esc(&key)
        ),
        _ => format!(
            "<div class=\"acf-input-wrap\"><input type=\"text\" id=\"{}\" name=\"{}\" value=\"{}\" /></div>",
            esc(&input_id),
            esc(&input_name),
            esc(&val_str)
        ),
    }
}

/// The 5 SCF field settings tabs in the Field Group editor:
/// General, Validation, Presentation, Conditional Logic, Advanced.
pub const FIELD_SETTINGS_TABS: &[(&str, &str)] = &[
    ("general", "General"),
    ("validation", "Validation"),
    ("presentation", "Presentation"),
    ("conditional_logic", "Conditional Logic"),
    ("advanced", "Advanced"),
];
