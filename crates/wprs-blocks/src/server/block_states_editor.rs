//! WordPress 7.1.4 block-supports/states.php, block-editor.php, core block
//! helpers, and `WP_Theme::__wakeup`:
//! - `block-supports/states.php`: `wp_normalize_state_preset_vars`,
//!   `wp_normalize_state_style_for_css_output`,
//!   `wp_get_state_declarations_with_fallback_border_styles`,
//!   `wp_get_state_declarations_with_background_resets`,
//!   `wp_get_state_style_with_fallback_dimension_styles`,
//!   `wp_add_state_style_group`, `wp_get_state_style_groups`,
//!   `wp_get_root_state_style`, `wp_get_block_state_element_selectors`
//! - `block-editor.php`: `get_default_block_categories`, `get_block_categories`,
//!   `get_allowed_block_types`, `get_legacy_widget_block_editor_settings`,
//!   `wp_get_first_block`, `wp_initialize_site_preview_hooks`
//! - `blocks/archives.php`: `block_core_archives_build_dropdown_script`
//! - `blocks/categories.php`: `build_dropdown_script_block_core_categories`
//! - `blocks/comments.php`: `comments_block_form_defaults`
//! - `blocks/navigation.php`: `block_core_navigation_block_contains_core_navigation`
//! - `blocks/navigation-link.php`: `block_core_navigation_link_build_css_font_sizes`
//! - `blocks/widget-group.php`: `note_sidebar_being_rendered`, `discard_sidebar_being_rendered`
//! - `class-wp-theme.php`: `WP_Theme::__wakeup`

use wprs_hooks::{HookContext, apply_filters, do_action};
use wprs_html::tag_processor::TagProcessor;
use wprs_php::{Key, PhpArray, Value};

fn key(s: &str) -> Key {
    Key::from_bytes(s.as_bytes().to_vec())
}

fn s_val(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn arr_push(arr: &mut PhpArray, v: Value) {
    let idx = arr.iter().count() as i64;
    arr.insert(Key::Int(idx), v);
}

fn php_trim(bytes: &[u8]) -> &[u8] {
    let is_ws = |b: &u8| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x00 | 0x0b);
    let start = bytes.iter().position(|b| !is_ws(b)).unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|b| !is_ws(b))
        .map_or(start, |i| i + 1);
    &bytes[start..end]
}

fn is_non_empty_decl(arr: &PhpArray, name: &str) -> bool {
    match arr.get(&key(name)) {
        Some(Value::Null) | None => false,
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

fn is_numeric_value(v: &Value) -> bool {
    match v {
        Value::Int(_) | Value::Float(_) => true,
        Value::String(s) => {
            let trimmed = php_trim(s);
            if trimmed.is_empty() {
                return false;
            }
            std::str::from_utf8(trimmed)
                .ok()
                .is_some_and(|st| st.parse::<f64>().is_ok())
        }
        _ => false,
    }
}

fn array_replace_recursive(mut base: PhpArray, replacement: &PhpArray) -> PhpArray {
    for (k, v) in replacement.iter() {
        match (base.get(k), v) {
            (Some(Value::Array(existing)), Value::Array(rep)) => {
                let merged = array_replace_recursive(existing.clone(), rep);
                base.insert(k.clone(), Value::Array(merged));
            }
            (_, val) => {
                base.insert(k.clone(), val.clone());
            }
        }
    }
    base
}

/// `block-supports/states.php::wp_normalize_state_preset_vars`.
pub fn wp_normalize_state_preset_vars(value: Value) -> Value {
    match value {
        Value::Array(arr) => {
            let mut out = PhpArray::new();
            for (k, v) in arr.iter() {
                out.insert(k.clone(), wp_normalize_state_preset_vars(v.clone()));
            }
            Value::Array(out)
        }
        Value::String(s) if s.starts_with(b"var:preset|") => {
            let unwrapped = &s[b"var:".len()..];
            let mut out = Vec::with_capacity(unwrapped.len() + 12);
            out.extend_from_slice(b"var(--wp--");
            for &b in unwrapped {
                if b == b'|' {
                    out.extend_from_slice(b"--");
                } else {
                    out.push(b);
                }
            }
            out.push(b')');
            Value::String(out)
        }
        other => other,
    }
}

/// `block-supports/states.php::wp_normalize_state_style_for_css_output`.
pub fn wp_normalize_state_style_for_css_output(mut style: PhpArray) -> PhpArray {
    style.remove(&key("layout"));
    match wp_normalize_state_preset_vars(Value::Array(style)) {
        Value::Array(a) => a,
        _ => unreachable!(),
    }
}

/// `block-supports/states.php::wp_get_state_declarations_with_fallback_border_styles`.
pub fn wp_get_state_declarations_with_fallback_border_styles(declarations: Value) -> Value {
    let Value::Array(mut decls) = declarations else {
        return declarations;
    };
    let has_border_style = is_non_empty_decl(&decls, "border-style");
    let has_border_color = is_non_empty_decl(&decls, "border-color");
    let has_border_width = is_non_empty_decl(&decls, "border-width");

    if !has_border_style && (has_border_color || has_border_width) {
        decls.insert(key("border-style"), s_val("solid"));
    }

    for side in ["top", "right", "bottom", "left"] {
        let style_prop = format!("border-{side}-style");
        let color_prop = format!("border-{side}-color");
        let width_prop = format!("border-{side}-width");

        let has_side_style = is_non_empty_decl(&decls, &style_prop);
        let has_side_color = is_non_empty_decl(&decls, &color_prop);
        let has_side_width = is_non_empty_decl(&decls, &width_prop);

        if !has_border_style && !has_side_style && (has_side_color || has_side_width) {
            decls.insert(key(&style_prop), s_val("solid"));
        }
    }

    Value::Array(decls)
}

/// `block-supports/states.php::wp_get_state_declarations_with_background_resets`.
pub fn wp_get_state_declarations_with_background_resets(declarations: Value) -> Value {
    let Value::Array(mut decls) = declarations else {
        return declarations;
    };
    let has_bg_color = is_non_empty_decl(&decls, "background-color");
    let has_bg = is_non_empty_decl(&decls, "background");
    let has_bg_image = is_non_empty_decl(&decls, "background-image");

    if has_bg_color && !has_bg && !has_bg_image {
        decls.insert(key("background-image"), s_val("unset"));
    }

    Value::Array(decls)
}

fn wp_is_explicit_aspect_ratio_value(val: Option<&Value>) -> bool {
    let Some(v) = val else {
        return false;
    };
    if !matches!(v, Value::String(_)) && !is_numeric_value(v) {
        return false;
    }
    let bytes = v.to_string_bytes();
    let trimmed = php_trim(&bytes);
    let lower: Vec<u8> = trimmed.iter().map(u8::to_ascii_lowercase).collect();
    !lower.is_empty() && lower != b"auto"
}

/// `block-supports/states.php::wp_get_state_style_with_fallback_dimension_styles`.
pub fn wp_get_state_style_with_fallback_dimension_styles(state_style: Value) -> Value {
    let Value::Array(arr) = state_style else {
        return state_style;
    };
    let Some(Value::Array(dimensions)) = arr.get(&key("dimensions")) else {
        return Value::Array(arr);
    };
    if dimensions.is_empty() {
        return Value::Array(arr);
    }

    if wp_is_explicit_aspect_ratio_value(dimensions.get(&key("aspectRatio"))) {
        let mut dim_rep = PhpArray::new();
        dim_rep.insert(key("minHeight"), s_val("unset"));
        dim_rep.insert(key("height"), s_val("unset"));
        let mut rep = PhpArray::new();
        rep.insert(key("dimensions"), Value::Array(dim_rep));
        return Value::Array(array_replace_recursive(arr, &rep));
    }

    let check_dim = |name: &str| -> bool {
        let Some(v) = dimensions.get(&key(name)) else {
            return false;
        };
        if matches!(v, Value::Null) {
            return false;
        }
        if !matches!(v, Value::String(_)) && !is_numeric_value(v) {
            return false;
        }
        !php_trim(&v.to_string_bytes()).is_empty()
    };

    if check_dim("minHeight") || check_dim("height") {
        let mut dim_rep = PhpArray::new();
        dim_rep.insert(key("aspectRatio"), s_val("unset"));
        let mut rep = PhpArray::new();
        rep.insert(key("dimensions"), Value::Array(dim_rep));
        return Value::Array(array_replace_recursive(arr, &rep));
    }

    Value::Array(arr)
}

/// `block-supports/states.php::wp_add_state_style_group`.
pub fn wp_add_state_style_group(groups: &mut PhpArray, selector: &Value, style: &PhpArray) {
    let k = match selector {
        Value::String(s) => Key::from_bytes(s.clone()),
        _ => key(""),
    };
    if groups.get(&k).is_none() || matches!(groups.get(&k), Some(Value::Null)) {
        let mut entry = PhpArray::new();
        entry.insert(key("selector"), selector.clone());
        entry.insert(key("style"), Value::Array(PhpArray::new()));
        groups.insert(k.clone(), Value::Array(entry));
    }
    if let Some(Value::Array(entry)) = groups.get_mut(&k) {
        let existing_style = match entry.get(&key("style")) {
            Some(Value::Array(a)) => a.clone(),
            _ => PhpArray::new(),
        };
        let merged = array_replace_recursive(existing_style, style);
        entry.insert(key("style"), Value::Array(merged));
    }
}

/// `block-supports/states.php::wp_get_state_style_groups`.
pub fn wp_get_state_style_groups(state_style: &PhpArray, block_selectors: &PhpArray) -> PhpArray {
    let mut groups = PhpArray::new();

    for (feature_key, feature_styles) in state_style.iter() {
        let feature_selectors = block_selectors.get(feature_key);

        if let Some(Value::String(_)) = feature_selectors {
            let mut frag = PhpArray::new();
            frag.insert(feature_key.clone(), feature_styles.clone());
            wp_add_state_style_group(&mut groups, feature_selectors.unwrap(), &frag);
            continue;
        }

        if let (Some(Value::Array(fs_map)), Value::Array(styles_map)) =
            (feature_selectors, feature_styles)
        {
            let mut remaining = styles_map.clone();
            for (sub_key, sub_selector) in fs_map.iter() {
                let is_root = matches!(sub_key, Key::String(s) if s == b"root");
                if is_root
                    || !matches!(sub_selector, Value::String(_))
                    || styles_map.get(sub_key).is_none()
                {
                    continue;
                }
                let mut inner = PhpArray::new();
                inner.insert(sub_key.clone(), styles_map.get(sub_key).unwrap().clone());
                let mut frag = PhpArray::new();
                frag.insert(feature_key.clone(), Value::Array(inner));
                wp_add_state_style_group(&mut groups, sub_selector, &frag);
                remaining.remove(sub_key);
            }
            if !remaining.is_empty() {
                let root_sel = fs_map
                    .get(&key("root"))
                    .filter(|v| !matches!(v, Value::Null))
                    .or_else(|| {
                        block_selectors
                            .get(&key("root"))
                            .filter(|v| !matches!(v, Value::Null))
                    })
                    .cloned()
                    .unwrap_or(Value::Null);
                let mut frag = PhpArray::new();
                frag.insert(feature_key.clone(), Value::Array(remaining));
                wp_add_state_style_group(&mut groups, &root_sel, &frag);
            }
            continue;
        }

        let root_sel = block_selectors
            .get(&key("root"))
            .filter(|v| !matches!(v, Value::Null))
            .cloned()
            .unwrap_or(Value::Null);
        let mut frag = PhpArray::new();
        frag.insert(feature_key.clone(), feature_styles.clone());
        wp_add_state_style_group(&mut groups, &root_sel, &frag);
    }

    let mut out = PhpArray::new();
    for (_, v) in groups.iter() {
        arr_push(&mut out, v.clone());
    }
    out
}

/// `block-supports/states.php::wp_get_root_state_style`.
pub fn wp_get_root_state_style(state_style: Value, nested_keys: &PhpArray) -> Value {
    let Value::Array(mut root) = state_style else {
        return state_style;
    };
    for (_, k_val) in nested_keys.iter() {
        let k = match k_val {
            Value::Int(i) => Key::Int(*i),
            other => Key::from_bytes(other.to_string_bytes()),
        };
        root.remove(&k);
    }
    Value::Array(root)
}

fn wp_split_selector_list(selector: &[u8]) -> Vec<Vec<u8>> {
    if !selector.contains(&b',') {
        return vec![selector.to_vec()];
    }
    let mut selectors = Vec::new();
    let mut current = Vec::new();
    let mut depth: usize = 0;
    for &b in selector {
        if b == b'(' {
            depth += 1;
        } else if b == b')' && depth > 0 {
            depth -= 1;
        } else if b == b',' && depth == 0 {
            selectors.push(current);
            current = Vec::new();
            continue;
        }
        current.push(b);
    }
    selectors.push(current);
    selectors
}

const THEME_JSON_ELEMENTS: &[(&str, &str)] = &[
    ("link", "a:where(:not(.wp-element-button))"),
    ("heading", "h1, h2, h3, h4, h5, h6"),
    ("h1", "h1"),
    ("h2", "h2"),
    ("h3", "h3"),
    ("h4", "h4"),
    ("h5", "h5"),
    ("h6", "h6"),
    ("button", ".wp-element-button, .wp-block-button__link"),
    (
        "caption",
        ".wp-element-caption, .wp-block-audio figcaption, .wp-block-embed figcaption, .wp-block-gallery figcaption, .wp-block-image figcaption, .wp-block-table figcaption, .wp-block-video figcaption",
    ),
    ("cite", "cite"),
    ("label", "label"),
    (
        "textInput",
        "textarea, input:where([type=email],[type=number],[type=password],[type=search],[type=text],[type=tel],[type=url])",
    ),
    ("select", "select"),
];

/// `block-supports/states.php::wp_get_block_state_element_selectors`.
pub fn wp_get_block_state_element_selectors(root_selector: &Value) -> PhpArray {
    let Value::String(raw) = root_selector else {
        return PhpArray::new();
    };
    if php_trim(raw).is_empty() {
        return PhpArray::new();
    }
    let block_selectors = wp_split_selector_list(raw);
    let mut out = PhpArray::new();

    for &(element_name, element_selector) in THEME_JSON_ELEMENTS {
        let elem_bytes = element_selector.as_bytes();
        let mut selectors: Vec<Vec<u8>> = Vec::new();

        for bs in &block_selectors {
            let trimmed = php_trim(bs);
            if trimmed.is_empty() {
                continue;
            }
            if trimmed == elem_bytes {
                selectors = vec![elem_bytes.to_vec()];
                break;
            }
            let mut prefix = trimmed.to_vec();
            prefix.push(b' ');
            if !elem_bytes.contains(&b',') {
                let mut combined = prefix;
                combined.extend_from_slice(elem_bytes);
                selectors.push(combined);
                continue;
            }
            let mut prepended: Vec<Vec<u8>> = Vec::new();
            for sub in wp_split_selector_list(elem_bytes) {
                let mut c = prefix.clone();
                c.extend_from_slice(&sub);
                prepended.push(c);
            }
            selectors.push(prepended.join(&b','));
        }

        if !selectors.is_empty() {
            out.insert(key(element_name), Value::String(selectors.join(&b',')));
        }
    }

    out
}

/// `block-editor.php::get_default_block_categories`.
pub fn get_default_block_categories<C: HookContext>(ctx: &mut C) -> PhpArray {
    let items = [
        ("text", "Text"),
        ("media", "Media"),
        ("design", "Design"),
        ("widgets", "Widgets"),
        ("theme", "Theme"),
        ("embed", "Embeds"),
        ("reusable", "Patterns"),
    ];
    let mut out = PhpArray::new();
    for (slug, title) in items {
        let translated = apply_filters(
            ctx,
            "gettext_with_context",
            s_val(title),
            &[s_val(title), s_val("block category"), s_val("default")],
        );
        let mut entry = PhpArray::new();
        entry.insert(key("slug"), s_val(slug));
        entry.insert(key("title"), translated);
        entry.insert(key("icon"), Value::Null);
        arr_push(&mut out, Value::Array(entry));
    }
    out
}

fn apply_filters_deprecated<C: HookContext>(
    ctx: &mut C,
    hook_name: &str,
    mut args: Vec<Value>,
    version: &str,
    replacement: &str,
) -> Value {
    if ctx.hooks().has(hook_name, None, None).to_bool() {
        do_action(
            ctx,
            "deprecated_hook_run",
            &[
                s_val(hook_name),
                s_val(replacement),
                s_val(version),
                s_val(""),
            ],
        );
        let first = args.remove(0);
        apply_filters(ctx, hook_name, first, &args)
    } else {
        args.into_iter().next().unwrap_or(Value::Null)
    }
}

/// `block-editor.php::get_block_categories`.
pub fn get_block_categories<C: HookContext>(
    ctx: &mut C,
    editor_context: Value,
    post: Option<Value>,
) -> Value {
    let defaults = Value::Array(get_default_block_categories(ctx));
    let mut cats = apply_filters(ctx, "block_categories_all", defaults, &[editor_context]);
    if let Some(p) = post {
        cats = apply_filters_deprecated(
            ctx,
            "block_categories",
            vec![cats, p],
            "5.8.0",
            "block_categories_all",
        );
    }
    cats
}

/// `block-editor.php::get_allowed_block_types`.
pub fn get_allowed_block_types<C: HookContext>(
    ctx: &mut C,
    editor_context: Value,
    post: Option<Value>,
) -> Value {
    let mut allowed = apply_filters(
        ctx,
        "allowed_block_types_all",
        Value::Bool(true),
        &[editor_context],
    );
    if let Some(p) = post {
        allowed = apply_filters_deprecated(
            ctx,
            "allowed_block_types",
            vec![allowed, p],
            "5.8.0",
            "allowed_block_types_all",
        );
    }
    allowed
}

/// `block-editor.php::get_legacy_widget_block_editor_settings`.
pub fn get_legacy_widget_block_editor_settings<C: HookContext>(ctx: &mut C) -> PhpArray {
    let mut default_widgets = PhpArray::new();
    for w in [
        "pages",
        "calendar",
        "archives",
        "media_audio",
        "media_image",
        "media_gallery",
        "media_video",
        "search",
        "text",
        "categories",
        "recent-posts",
        "recent-comments",
        "rss",
        "tag_cloud",
        "custom_html",
        "block",
    ] {
        arr_push(&mut default_widgets, s_val(w));
    }
    let filtered = apply_filters(
        ctx,
        "widget_types_to_hide_from_legacy_widget_block",
        Value::Array(default_widgets),
        &[],
    );
    let mut out = PhpArray::new();
    out.insert(key("widgetTypesToHideFromLegacyWidgetBlock"), filtered);
    out
}

/// `block-editor.php::get_default_block_editor_settings()` `image_size_names_choose` filter.
pub fn get_default_image_size_names<C: HookContext>(ctx: &mut C) -> PhpArray {
    let mut defaults = PhpArray::new();
    for (slug, label) in [
        ("thumbnail", "Thumbnail"),
        ("medium", "Medium"),
        ("large", "Large"),
        ("full", "Full Size"),
    ] {
        defaults.insert(key(slug), s_val(label));
    }
    match apply_filters(
        ctx,
        "image_size_names_choose",
        Value::Array(defaults.clone()),
        &[],
    ) {
        Value::Array(a) => a,
        _ => defaults,
    }
}

/// `block-editor.php::get_block_editor_settings()` filter pair:
/// `block_editor_settings_all` + deprecated `block_editor_settings` when post is set.
pub fn filter_block_editor_settings<C: HookContext>(
    ctx: &mut C,
    settings: Value,
    editor_context: Value,
    post: Option<Value>,
) -> Value {
    let mut out = apply_filters(
        ctx,
        "block_editor_settings_all",
        settings,
        &[editor_context],
    );
    if let Some(p) = post {
        out = apply_filters_deprecated(
            ctx,
            "block_editor_settings",
            vec![out, p],
            "5.8.0",
            "block_editor_settings_all",
        );
    }
    out
}

/// `block-editor.php::block_editor_rest_api_preload()` filter pair:
/// `block_editor_rest_api_preload_paths` + deprecated `block_editor_preload_paths` when post is set.
pub fn filter_block_editor_preload_paths<C: HookContext>(
    ctx: &mut C,
    paths: Value,
    editor_context: Value,
    post: Option<Value>,
) -> Value {
    let mut out = apply_filters(
        ctx,
        "block_editor_rest_api_preload_paths",
        paths,
        &[editor_context],
    );
    if let Some(p) = post {
        out = apply_filters_deprecated(
            ctx,
            "block_editor_preload_paths",
            vec![out, p],
            "5.8.0",
            "block_editor_rest_api_preload_paths",
        );
    }
    out
}

/// `block-editor.php::wp_get_first_block`.
pub fn wp_get_first_block(blocks: &PhpArray, block_name: &Value) -> PhpArray {
    for (_, block) in blocks.iter() {
        let Value::Array(b) = block else {
            continue;
        };
        if b.get(&key("blockName")) == Some(block_name) {
            return b.clone();
        }
        if let Some(Value::Array(inner)) = b.get(&key("innerBlocks"))
            && !inner.is_empty()
        {
            let found = wp_get_first_block(inner, block_name);
            if !found.is_empty() {
                return found;
            }
        }
    }
    PhpArray::new()
}

/// `block-editor.php::wp_initialize_site_preview_hooks`.
pub fn wp_initialize_site_preview_hooks(
    iframe_already_defined: bool,
    wp_site_preview: Option<&Value>,
    can_edit_theme_options: bool,
) -> bool {
    if !iframe_already_defined
        && let Some(v) = wp_site_preview
        && !matches!(v, Value::Null)
        && v.to_int() == 1
        && can_edit_theme_options
    {
        return true;
    }
    iframe_already_defined
}

fn json_encode_hex_tag_unescaped_slashes(a: &[u8], b: &[u8]) -> Vec<u8> {
    let items = vec![
        serde_json::Value::String(String::from_utf8_lossy(a).into_owned()),
        serde_json::Value::String(String::from_utf8_lossy(b).into_owned()),
    ];
    let raw = serde_json::to_string(&items).unwrap_or_default();
    let mut out = Vec::with_capacity(raw.len());
    for byte in raw.bytes() {
        match byte {
            b'<' => out.extend_from_slice(b"\\u003C"),
            b'>' => out.extend_from_slice(b"\\u003E"),
            other => out.push(other),
        }
    }
    out
}

fn wrap_inline_script_tag(data: &[u8]) -> Vec<u8> {
    let trimmed = {
        let is_ws = |b: &u8| matches!(b, b'\n' | b'\r' | b' ');
        let s = data.iter().position(|b| !is_ws(b)).unwrap_or(data.len());
        let e = data.iter().rposition(|b| !is_ws(b)).map_or(s, |i| i + 1);
        &data[s..e]
    };
    let mut inner = Vec::with_capacity(trimmed.len() + 2);
    inner.push(b'\n');
    inner.extend_from_slice(trimmed);
    inner.push(b'\n');

    let mut processor = TagProcessor::new(b"<script></script>");
    processor.next_token();
    if !processor.set_modifiable_text(&inner) {
        return Vec::new();
    }
    let mut html = processor.get_updated_html();
    html.push(b'\n');
    html
}

/// `blocks/archives.php::block_core_archives_build_dropdown_script`.
pub fn block_core_archives_build_dropdown_script(dropdown_id: &[u8], home_url: &[u8]) -> Vec<u8> {
    let exports = json_encode_hex_tag_unescaped_slashes(dropdown_id, home_url);
    let mut script = Vec::new();
    script.extend_from_slice(
        br#"( ( [ dropdownId, homeUrl ] ) => {
		const dropdown = document.getElementById( dropdownId );
		function onSelectChange() {
			setTimeout( () => {
				if ( 'escape' === dropdown.dataset.lastkey ) {
					return;
				}
				if ( dropdown.value ) {
					location.href = dropdown.value;
				}
			}, 250 );
		}
		function onKeyUp( event ) {
			if ( 'Escape' === event.key ) {
				dropdown.dataset.lastkey = 'escape';
			} else {
				delete dropdown.dataset.lastkey;
			}
		}
		function onClick() {
			delete dropdown.dataset.lastkey;
		}
		dropdown.addEventListener( 'keyup', onKeyUp );
		dropdown.addEventListener( 'click', onClick );
		dropdown.addEventListener( 'change', onSelectChange );
	} )( "#,
    );
    script.extend_from_slice(&exports);
    script.extend_from_slice(b" );\n//# sourceURL=block_core_archives_build_dropdown_script");
    wrap_inline_script_tag(&script)
}

/// `blocks/categories.php::build_dropdown_script_block_core_categories`.
pub fn build_dropdown_script_block_core_categories(dropdown_id: &[u8], home_url: &[u8]) -> Vec<u8> {
    let exports = json_encode_hex_tag_unescaped_slashes(dropdown_id, home_url);
    let mut script = Vec::new();
    script.extend_from_slice(
        br#"( ( [ dropdownId, homeUrl ] ) => {
		const dropdown = document.getElementById( dropdownId );
		function onSelectChange() {
			setTimeout( () => {
				if ( 'escape' === dropdown.dataset.lastkey ) {
					return;
				}
				// Only navigate if a valid term is selected (not the default "Select [taxonomy]" option)
				if ( dropdown.value && dropdown.value !== '-1' && dropdown instanceof HTMLSelectElement ) {
					const url = new URL( homeUrl );
					url.searchParams.set( dropdown.name, dropdown.value );
					location.href = url.href;
				}
			}, 250 );
		}
		function onKeyUp( event ) {
			if ( 'Escape' === event.key ) {
				dropdown.dataset.lastkey = 'escape';
			} else {
				delete dropdown.dataset.lastkey;
			}
		}
		function onClick() {
			delete dropdown.dataset.lastkey;
		}
		dropdown.addEventListener( 'keyup', onKeyUp );
		dropdown.addEventListener( 'click', onClick );
		dropdown.addEventListener( 'change', onSelectChange );
	} )( "#,
    );
    script.extend_from_slice(&exports);
    script.extend_from_slice(b" );\n//# sourceURL=build_dropdown_script_block_core_categories");
    wrap_inline_script_tag(&script)
}

/// `blocks/comments.php::comments_block_form_defaults`.
pub fn comments_block_form_defaults(mut fields: PhpArray, is_block_theme: bool) -> PhpArray {
    if is_block_theme {
        fields.insert(
            key("submit_button"),
            s_val(
                r#"<input name="%1$s" type="submit" id="%2$s" class="%3$s wp-block-button__link wp-element-button" value="%4$s" />"#,
            ),
        );
        fields.insert(
            key("submit_field"),
            s_val(r#"<p class="form-submit wp-block-button">%1$s %2$s</p>"#),
        );
    }
    fields
}

fn block_tree_has_type(blocks: &PhpArray, target: &[u8]) -> bool {
    for (_, b) in blocks.iter() {
        let Value::Array(obj) = b else {
            continue;
        };
        if matches!(obj.get(&key("name")), Some(Value::String(n)) if n.as_slice() == target) {
            return true;
        }
        if let Some(Value::Array(inner)) = obj.get(&key("inner_blocks"))
            && !inner.is_empty()
            && block_tree_has_type(inner, target)
        {
            return true;
        }
    }
    false
}

/// `blocks/navigation.php::block_core_navigation_block_contains_core_navigation`.
pub fn block_core_navigation_block_contains_core_navigation<C: HookContext>(
    ctx: &mut C,
    inner_blocks: &PhpArray,
) -> bool {
    do_action(
        ctx,
        "deprecated_function_run",
        &[
            s_val("block_core_navigation_block_contains_core_navigation"),
            s_val("block_core_navigation_block_tree_has_block_type()"),
            s_val("7.0.0"),
        ],
    );
    block_tree_has_type(inner_blocks, b"core/navigation")
}

/// `blocks/navigation-link.php::block_core_navigation_link_build_css_font_sizes`.
pub fn block_core_navigation_link_build_css_font_sizes<C: HookContext>(
    ctx: &mut C,
    context: &PhpArray,
) -> PhpArray {
    do_action(
        ctx,
        "deprecated_function_run",
        &[
            s_val("block_core_navigation_link_build_css_font_sizes"),
            s_val(""),
            s_val("7.0.0"),
        ],
    );
    let mut css_classes = PhpArray::new();
    let mut inline_styles = Vec::new();

    if let Some(fs) = context.get(&key("fontSize")) {
        let mut cls = b"has-".to_vec();
        cls.extend_from_slice(&fs.to_string_bytes());
        cls.extend_from_slice(b"-font-size");
        arr_push(&mut css_classes, Value::String(cls));
    } else if let Some(Value::Array(style)) = context.get(&key("style"))
        && let Some(Value::Array(typo)) = style.get(&key("typography"))
        && let Some(size) = typo.get(&key("fontSize"))
        && !matches!(size, Value::Null)
    {
        inline_styles.extend_from_slice(b"font-size: ");
        inline_styles.extend_from_slice(&size.to_string_bytes());
        inline_styles.push(b';');
    }

    let mut out = PhpArray::new();
    out.insert(key("css_classes"), Value::Array(css_classes));
    out.insert(key("inline_styles"), Value::String(inline_styles));
    out
}

/// `blocks/widget-group.php::note_sidebar_being_rendered`.
pub fn note_sidebar_being_rendered(sidebar_being_rendered: &mut Option<Value>, index: Value) {
    *sidebar_being_rendered = Some(index);
}

/// `blocks/widget-group.php::discard_sidebar_being_rendered`.
///
/// Faithfully mirrors PHP's `global $_sidebar_being_rendered; unset( $_sidebar_being_rendered );`,
/// which only unsets the local reference and leaves `$GLOBALS['_sidebar_being_rendered']` unchanged.
pub fn discard_sidebar_being_rendered(_sidebar_being_rendered: &mut Option<Value>) {}

/// `class-wp-theme.php::WP_Theme::__wakeup`.
///
/// Returns `Ok(())` when the theme properties pass validation (and clears
/// `headers_sanitized`), or `Err("UnexpectedValueException")` otherwise.
pub fn wp_theme_wakeup(
    parent_is_null_or_falsy: bool,
    parent_is_wp_theme: bool,
    headers: &Value,
    headers_sanitized: &mut PhpArray,
) -> Result<(), &'static str> {
    if !parent_is_null_or_falsy && !parent_is_wp_theme {
        return Err("UnexpectedValueException");
    }
    let headers_truthy = match headers {
        Value::Array(a) => !a.is_empty(),
        other => other.to_bool(),
    };
    if headers_truthy && !matches!(headers, Value::Array(_)) {
        return Err("UnexpectedValueException");
    }
    if let Value::Array(arr) = headers {
        for (_, v) in arr.iter() {
            if !matches!(v, Value::String(_)) {
                return Err("UnexpectedValueException");
            }
        }
    }
    *headers_sanitized = PhpArray::new();
    Ok(())
}
