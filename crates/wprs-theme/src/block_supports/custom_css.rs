//! block-supports/custom-css.php: per-block custom CSS (`style.css`) on the
//! front end. wp_render_custom_css_support_styles (render_block_data) adds a
//! `wp-custom-css-<hash>` class and the scoped CSS to the inline data of the
//! `wp-block-custom-css` handle, which wp_enqueue_block_custom_css queues at
//! wp_enqueue_scripts priority 1. wp_render_custom_css_class_name (the
//! render_block half) lives in wprs-blocks' core filter table.
use crate::{ThemeContext, ThemeError};
use md5::{Digest, Md5};
use wprs_blocks::registry;
use wprs_php::{Key, Value};

/// The `after` inline data of the `wp-block-custom-css` handle, in order.
#[derive(Debug, Default)]
pub struct CustomCssStyles {
    pub after: Vec<String>,
}

/// The handle wp_render_custom_css_support_styles registers.
pub const HANDLE: &str = "wp-block-custom-css";

fn key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}

fn get<'a>(value: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut current = value;
    for part in path {
        match current {
            Value::Array(fields) => current = fields.get(&key(part))?,
            _ => return None,
        }
    }
    Some(current)
}

/// PHP trim()'s default character list.
fn php_trim(bytes: &[u8]) -> &[u8] {
    const WS: &[u8] = b" \t\n\r\0\x0b";
    let start = bytes
        .iter()
        .position(|b| !WS.contains(b))
        .unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|b| !WS.contains(b))
        .map_or(start, |i| i + 1);
    &bytes[start..end]
}

/// `preg_match( '#</?\w+#', $css )`: `\w` without /u is ASCII word bytes.
fn has_markup(css: &[u8]) -> bool {
    let word = |b: Option<&u8>| b.is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_');
    css.iter().enumerate().any(|(i, b)| {
        *b == b'<'
            && (word(css.get(i + 1)) || (css.get(i + 1) == Some(&b'/') && word(css.get(i + 2))))
    })
}

/// A parsed-block value as serde JSON, for wp_json_encode() with its
/// default flags (through json_encode_decoded). Arrays become objects;
/// json_encode_decoded prints packed keys as lists.
fn to_json(value: &Value) -> Result<serde_json::Value, ThemeError> {
    let refuse = |what: &str| Err(ThemeError::Unsupported(format!("wp_json_encode of {what}")));
    Ok(match value {
        Value::Null => serde_json::Value::Null,
        Value::Bool(b) => serde_json::Value::Bool(*b),
        Value::Int(i) => serde_json::Value::from(*i),
        Value::Float(f) => match serde_json::Number::from_f64(*f) {
            Some(n) => serde_json::Value::Number(n),
            None => return refuse("a non-finite float"),
        },
        Value::String(s) => match std::str::from_utf8(s) {
            Ok(s) => serde_json::Value::String(s.to_owned()),
            Err(_) => return refuse("invalid UTF-8"),
        },
        Value::Array(fields) => {
            let mut map = serde_json::Map::new();
            for (k, v) in fields.iter() {
                let k = match k {
                    Key::Int(i) => i.to_string(),
                    Key::String(s) => match std::str::from_utf8(s) {
                        Ok(s) => s.to_owned(),
                        Err(_) => return refuse("an invalid UTF-8 key"),
                    },
                };
                map.insert(k, to_json(v)?);
            }
            serde_json::Value::Object(map)
        }
        Value::Object { .. } => return refuse("an object"),
    })
}

/// functions.php::wp_unique_id_from_values.
fn unique_id_from_values(data: &Value, prefix: &str) -> Result<String, ThemeError> {
    if matches!(data, Value::Array(a) if a.is_empty()) {
        return Err(ThemeError::Unsupported(
            "wp_unique_id_from_values with empty data".into(),
        ));
    }
    let serialized =
        wprs_php::functions::json_encode_decoded(&to_json(data)?).ok_or_else(|| {
            ThemeError::Unsupported("wp_json_encode of a float PHP prints differently".into())
        })?;
    let hash = format!("{:x}", Md5::digest(serialized.as_bytes()));
    Ok(format!("{prefix}{}", &hash[..8]))
}

/// `custom-css.php::wp_custom_css_has_value` (WordPress 7.2).
pub fn has_value(style_node: &Value) -> bool {
    matches!(
        get(style_node, &["css"]),
        Some(Value::String(css)) if !php_trim(css).is_empty()
    )
}

/// One custom CSS entry across default, pseudo-selector, and viewport states
/// (WordPress 7.2 `wp_get_custom_css_state_entries`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomCssStateEntry {
    pub css: Vec<u8>,
    pub pseudo: Option<String>,
    pub media_query: Option<String>,
}

/// `custom-css.php::wp_get_custom_css_state_entries` (WordPress 7.2).
pub fn state_entries(
    style: &Value,
    block_name: &str,
    responsive_media_queries: &[(&str, String)],
) -> Vec<CustomCssStateEntry> {
    let mut entries = Vec::new();
    let Value::Array(_) = style else {
        return entries;
    };
    let c = crate::theme_json::constants();
    let supported_pseudo_states: Vec<&str> = c["VALID_BLOCK_PSEUDO_SELECTORS"][block_name]
        .as_array()
        .map(|arr| arr.iter().filter_map(serde_json::Value::as_str).collect())
        .unwrap_or_default();

    if has_value(style)
        && let Some(Value::String(css)) = get(style, &["css"])
    {
        entries.push(CustomCssStateEntry {
            css: css.clone(),
            pseudo: None,
            media_query: None,
        });
    }

    for pseudo_state in &supported_pseudo_states {
        if let Some(pseudo_style) = get(style, &[pseudo_state])
            && has_value(pseudo_style)
            && let Some(Value::String(css)) = get(pseudo_style, &["css"])
        {
            entries.push(CustomCssStateEntry {
                css: css.clone(),
                pseudo: Some((*pseudo_state).to_owned()),
                media_query: None,
            });
        }
    }

    for (breakpoint, media_query) in responsive_media_queries {
        let Some(bp_style) = get(style, &[breakpoint]) else {
            continue;
        };
        if !matches!(bp_style, Value::Array(_)) {
            continue;
        }
        if has_value(bp_style)
            && let Some(Value::String(css)) = get(bp_style, &["css"])
        {
            entries.push(CustomCssStateEntry {
                css: css.clone(),
                pseudo: None,
                media_query: Some(media_query.clone()),
            });
        }
        for pseudo_state in &supported_pseudo_states {
            if let Some(bp_pseudo_style) = get(bp_style, &[pseudo_state])
                && has_value(bp_pseudo_style)
                && let Some(Value::String(css)) = get(bp_pseudo_style, &["css"])
            {
                entries.push(CustomCssStateEntry {
                    css: css.clone(),
                    pseudo: Some((*pseudo_state).to_owned()),
                    media_query: Some(media_query.clone()),
                });
            }
        }
    }

    entries
}

/// `custom-css.php::wp_process_custom_css_state_entries` (WordPress 7.2).
pub fn process_state_entries(
    entries: &[CustomCssStateEntry],
    selector: &str,
) -> Result<String, ThemeError> {
    let mut processed_css = String::new();
    for entry in entries {
        if has_markup(&entry.css) {
            continue;
        }
        let Ok(css_str) = std::str::from_utf8(&entry.css) else {
            return Err(ThemeError::Unsupported("non-UTF-8 block custom CSS".into()));
        };
        let entry_selector = match &entry.pseudo {
            Some(pseudo) => format!("{selector}{pseudo}"),
            None => selector.to_owned(),
        };
        let entry_css = crate::stylesheet::blocks_custom_css(css_str, &entry_selector)?;
        if entry_css.is_empty() || entry_css == "0" {
            continue;
        }
        if let Some(media_query) = &entry.media_query {
            processed_css.push_str(media_query);
            processed_css.push('{');
            processed_css.push_str(&entry_css);
            processed_css.push('}');
        } else {
            processed_css.push_str(&entry_css);
        }
    }
    Ok(processed_css)
}

/// `custom-css.php::wp_strip_custom_css_from_style_array` (WordPress 7.2).
pub fn strip_custom_css_from_style_array(style: &Value) -> Value {
    let Value::Array(arr) = style else {
        return style.clone();
    };
    let mut out = arr.clone();
    out.remove(&key("css"));
    let state_keys: Vec<Key> = out
        .iter()
        .filter_map(|(k, v)| match (k, v) {
            (Key::String(bytes), Value::Array(_))
                if bytes.starts_with(b":") || bytes.starts_with(b"@") =>
            {
                Some(k.clone())
            }
            _ => None,
        })
        .collect();
    for state_key in state_keys {
        if let Some(nested) = out.get(&state_key).cloned() {
            let stripped = strip_custom_css_from_style_array(&nested);
            if matches!(&stripped, Value::Array(a) if a.is_empty()) {
                out.remove(&state_key);
            } else {
                out.insert(state_key, stripped);
            }
        }
    }
    Value::Array(out)
}

/// `custom-css.php::wp_generate_custom_css_class_name` (WordPress 7.2).
pub fn generate_class_name<C: ThemeContext>(
    ctx: &mut C,
    parsed: &Value,
) -> Result<Option<String>, ThemeError> {
    let Some(style @ Value::Array(style_arr)) = get(parsed, &["attrs", "style"]) else {
        return Ok(None);
    };
    if style_arr.is_empty() {
        return Ok(None);
    }
    let block_name_bytes = match get(parsed, &["blockName"]) {
        Some(Value::String(name)) => name.as_slice(),
        _ => b"",
    };
    let block_type = if block_name_bytes.is_empty() {
        None
    } else {
        registry::get_registered(block_name_bytes)
    };
    if !registry::block_has_support(block_type, &["customCSS"], true) {
        return Ok(None);
    }
    let block_name = std::str::from_utf8(block_name_bytes).unwrap_or("");
    let data = crate::global_styles::data(ctx)?;
    let queries = crate::theme_json::viewport_media_queries(&data["settings"]["viewport"], false);
    let entries = state_entries(style, block_name, &queries);
    if entries.is_empty() {
        return Ok(None);
    }
    let class_name = unique_id_from_values(parsed, "wp-custom-css-")?;
    let processed = process_state_entries(&entries, &format!(".{class_name}"))?;
    if processed.is_empty() {
        return Ok(None);
    }
    let state = ctx.theme_state().features.get_mut::<CustomCssStyles>();
    if !state.after.contains(&processed) {
        state.after.push(processed);
    }
    Ok(Some(class_name))
}

/// custom-css.php::wp_render_custom_css_support_styles (render_block_data).
pub fn support_styles<C: ThemeContext>(ctx: &mut C, parsed: Value) -> Result<Value, ThemeError> {
    let Some(class_name) = generate_class_name(ctx, &parsed)? else {
        return Ok(parsed);
    };
    let updated = match get(&parsed, &["attrs", "className"]) {
        Some(Value::String(existing)) => {
            [existing.as_slice(), b" ", class_name.as_bytes()].concat()
        }
        _ => class_name.into_bytes(),
    };
    let mut parsed = parsed;
    if let Value::Array(block) = &mut parsed
        && let Some(Value::Array(attrs)) = block.get_mut(&key("attrs"))
    {
        attrs.insert(key("className"), Value::String(updated));
    } else {
        return Err(ThemeError::Unsupported(
            "custom CSS on non-array attrs".into(),
        ));
    }
    Ok(parsed)
}

/// The inline CSS block rendering added to the `wp-block-custom-css` handle.
pub fn styles<C: ThemeContext>(ctx: &mut C) -> Vec<String> {
    ctx.theme_state()
        .features
        .get::<CustomCssStyles>()
        .map(|s| s.after.clone())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_check_matches_pcre() {
        assert!(has_markup(b"a</style>"));
        assert!(has_markup(b"<b"));
        assert!(!has_markup(b"a < b"));
        assert!(!has_markup(b"</ x"));
        assert!(!has_markup(b"color:red"));
    }

    #[test]
    fn unique_id_hashes_wp_json_encode() {
        // md5('{"a":"x\/y","b":[1,2.5]}') first 8 hex digits.
        let value = Value::from_json(serde_json::json!({"a": "x/y", "b": [1, 2.5]}));
        let expected = format!("{:x}", Md5::digest(br#"{"a":"x\/y","b":[1,2.5]}"#));
        assert_eq!(
            unique_id_from_values(&value, "p-").unwrap(),
            format!("p-{}", &expected[..8])
        );
    }

    #[test]
    fn collects_and_processes_state_and_viewport_custom_css() {
        let style = Value::from_json(serde_json::json!({
            "css": "& { color: red; }",
            ":hover": { "css": "& { color: blue; }" },
            "@mobile": {
                "css": "& { padding: 4px; }",
                ":hover": { "css": "& { opacity: 0.8; }" }
            }
        }));
        let queries = vec![("@mobile", "@media (width <= 480px)".to_string())];
        let entries = state_entries(&style, "core/button", &queries);
        assert_eq!(entries.len(), 4);
        let css = process_state_entries(&entries, ".wp-custom-css-12345678").unwrap();
        assert!(css.contains(":root :where(.wp-custom-css-12345678){color: red;}"));
        assert!(css.contains(":root :where(.wp-custom-css-12345678:hover){color: blue;}"));
        assert!(css.contains(
            "@media (width <= 480px){:root :where(.wp-custom-css-12345678){padding: 4px;}}"
        ));
        assert!(css.contains(
            "@media (width <= 480px){:root :where(.wp-custom-css-12345678:hover){opacity: 0.8;}}"
        ));

        let stripped = strip_custom_css_from_style_array(&style);
        assert!(matches!(stripped, Value::Array(ref a) if a.is_empty()));
    }
}
