//! Shared resolved style hierarchy, selected once per request from current user data.
use crate::theme_json::ResolvedData;
use crate::{ThemeContext, ThemeError};
use serde_json::Value;
use std::sync::Arc;

#[derive(Debug, Default)]
struct ResolvedState {
    data: Option<Arc<ResolvedData>>,
    merged: Option<Arc<ResolvedData>>,
}

pub(crate) fn resolved<C: ThemeContext>(ctx: &mut C) -> Result<Arc<ResolvedData>, ThemeError> {
    if let Some(data) = &ctx.theme_state().features.get_mut::<ResolvedState>().data {
        return Ok(Arc::clone(data));
    }
    let classic = crate::classic::loaded(ctx);
    let dropin = ctx.theme_state().dropin_stylesheet;
    let stylesheet = match classic {
        Some((stylesheet, _)) => stylesheet,
        None => match dropin {
            Some(stylesheet) => stylesheet,
            None => {
                crate::bundled::active(ctx)
                    .map_err(|_| {
                        ThemeError::Unsupported("global styles for unbundled or child theme".into())
                    })?
                    .stylesheet
            }
        },
    };
    let mut user_data = Value::Null;
    let posts = crate::template::published_theme_posts(ctx, stylesheet)?;
    if let Some(content) = posts
        .iter()
        .find(|row| wprs_query::wp_query::post_field(row, "post_type") == Some(b"wp_global_styles"))
        .and_then(|row| wprs_query::wp_query::post_field(row, "post_content"))
    {
        let user: Value = serde_json::from_slice(content)
            .map_err(|_| ThemeError::Unsupported("invalid user global styles JSON".into()))?;
        if user["isGlobalStylesUserThemeJSON"] == Value::Bool(true) {
            user_data = user;
        }
    }
    // This marker is removed by theme.json normalization. Remove it before
    // keying the cache so both style readers share the same resolved tree.
    if let Some(object) = user_data.as_object_mut() {
        object.shift_remove("isGlobalStylesUserThemeJSON");
    }
    let resolved = if classic.is_some() || dropin.is_some() {
        let supports = crate::classic::supports::theme_json_data(ctx)?;
        crate::theme_json::resolve_classic_data(supports, user_data)?
    } else {
        crate::theme_json::resolve_merged_data(crate::bundled::active(ctx)?, user_data)?
    };
    ctx.theme_state().global_data = Some(Arc::clone(resolved.data()));
    ctx.theme_state().features.get_mut::<ResolvedState>().data = Some(Arc::clone(&resolved));
    Ok(resolved)
}

pub fn data<C: ThemeContext>(ctx: &mut C) -> Result<Arc<Value>, ThemeError> {
    Ok(Arc::clone(resolved(ctx)?.data()))
}

/// WP_Duotone::get_all_global_style_block_names: block name => duotone
/// preset slug for every styles block node whose filter.duotone is a preset
/// reference ('var:preset|duotone|x' or 'var(--wp--preset--duotone--x)').
pub fn duotone_block_names<C: ThemeContext>(
    ctx: &mut C,
) -> Result<Arc<Vec<(String, String)>>, ThemeError> {
    if let Some(names) = &ctx.theme_state().duotone_block_names {
        return Ok(names.clone());
    }
    let names = resolved(ctx)?.duotone_block_names()?;
    ctx.theme_state().duotone_block_names = Some(names.clone());
    Ok(names)
}

/// Whether render_duotone_support's $has_global_styles_duotone holds for
/// the block.
pub fn has_global_duotone<C: ThemeContext>(ctx: &mut C, block: &str) -> Result<bool, ThemeError> {
    Ok(duotone_block_names(ctx)?
        .iter()
        .any(|(name, _)| name == block))
}

pub fn root_padding_aware<C: ThemeContext>(ctx: &mut C) -> Result<bool, ThemeError> {
    Ok(resolved(ctx)?.root_padding_aware())
}

pub(crate) fn merged_resolved<C: ThemeContext>(
    ctx: &mut C,
) -> Result<Arc<ResolvedData>, ThemeError> {
    if let Some(merged) = &ctx.theme_state().features.get_mut::<ResolvedState>().merged {
        return Ok(Arc::clone(merged));
    }
    if crate::classic::loaded(ctx).is_none() && ctx.theme_state().dropin_stylesheet.is_none() {
        crate::bundled::active(ctx).map_err(|_| {
            ThemeError::Unsupported("global styles for unbundled or child theme".into())
        })?;
    }
    for hook in [
        "wp_theme_json_data_default",
        "wp_theme_json_data_blocks",
        "wp_theme_json_data_theme",
        "wp_theme_json_data_user",
    ] {
        if ctx.hooks().has(hook, None, None).to_bool() {
            return Err(ThemeError::Unsupported(format!("{hook} callbacks")));
        }
    }
    let merged = resolved(ctx)?;
    ctx.theme_state().merged_data = Some(Arc::clone(merged.data()));
    ctx.theme_state().features.get_mut::<ResolvedState>().merged = Some(Arc::clone(&merged));
    Ok(merged)
}

/// WP_Theme_JSON_Resolver::get_merged_data()->get_raw_data() for the active
/// bundled theme, with the published wp_global_styles user data.
pub fn merged<C: ThemeContext>(ctx: &mut C) -> Result<Arc<Value>, ThemeError> {
    Ok(Arc::clone(merged_resolved(ctx)?.data()))
}

fn array_get<'a>(tree: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut current = tree;
    for key in path {
        match current {
            Value::Object(map) => current = map.get(*key)?,
            Value::Array(items) => {
                let idx: usize = key.parse().ok()?;
                current = items.get(idx)?;
            }
            _ => return None,
        }
    }
    Some(current)
}

/// Pure helper for `wp_get_global_settings( $path, $context )` on already-merged
/// theme.json data.
pub fn get_global_settings_from_data(
    merged_data: &Value,
    path: &[&str],
    block_name: Option<&str>,
) -> Value {
    let mut full_path: Vec<&str> = Vec::with_capacity(path.len() + 2);
    if let Some(block) = block_name
        && !block.is_empty()
    {
        full_path.push("blocks");
        full_path.push(block);
    }
    full_path.extend_from_slice(path);
    match merged_data.get("settings") {
        Some(settings) if !settings.is_null() => array_get(settings, &full_path)
            .cloned()
            .unwrap_or_else(|| settings.clone()),
        _ => serde_json::json!([]),
    }
}

/// Pure helper for `wp_get_global_styles( $path, $context )` on already-merged
/// theme.json data.
pub fn get_global_styles_from_data(
    merged_data: &Value,
    path: &[&str],
    block_name: Option<&str>,
    resolve_vars: bool,
) -> Result<Value, ThemeError> {
    let mut full_path: Vec<&str> = Vec::with_capacity(path.len() + 2);
    if let Some(block) = block_name
        && !block.is_empty()
    {
        full_path.push("blocks");
        full_path.push(block);
    }
    full_path.extend_from_slice(path);
    let owned;
    let data = if resolve_vars {
        owned = crate::stylesheet::resolve_variables(merged_data)?;
        &owned
    } else {
        merged_data
    };
    match data.get("styles") {
        Some(styles) => Ok(array_get(styles, &full_path)
            .cloned()
            .unwrap_or_else(|| styles.clone())),
        None => Ok(serde_json::json!([])),
    }
}

fn merged_for_origin<C: ThemeContext>(
    ctx: &mut C,
    origin: Option<&str>,
) -> Result<Arc<Value>, ThemeError> {
    if origin == Some("base") {
        if crate::classic::loaded(ctx).is_some() || ctx.theme_state().dropin_stylesheet.is_some() {
            return crate::theme_json::classic_theme_merged(ctx);
        }
        let theme = crate::bundled::active(ctx)?;
        return Ok(crate::theme_json::theme_merged_arc(theme));
    }
    merged(ctx)
}

/// `wp_get_global_settings( $path, $context )`.
pub fn get_global_settings<C: ThemeContext>(
    ctx: &mut C,
    path: &[&str],
    block_name: Option<&str>,
    origin: Option<&str>,
) -> Result<Value, ThemeError> {
    let data = merged_for_origin(ctx, origin)?;
    Ok(get_global_settings_from_data(&data, path, block_name))
}

/// `wp_get_global_styles( $path, $context )`.
pub fn get_global_styles<C: ThemeContext>(
    ctx: &mut C,
    path: &[&str],
    block_name: Option<&str>,
    origin: Option<&str>,
    resolve_vars: bool,
) -> Result<Value, ThemeError> {
    let data = merged_for_origin(ctx, origin)?;
    get_global_styles_from_data(&data, path, block_name, resolve_vars)
}

/// `wp_theme_has_theme_json()` and `WP_Theme_JSON_Resolver::theme_has_support()`.
pub fn theme_has_theme_json<C: ThemeContext>(ctx: &mut C) -> bool {
    if crate::classic::loaded(ctx).is_some() || ctx.theme_state().dropin_stylesheet.is_some() {
        return false;
    }
    crate::bundled::active(ctx).is_ok()
}

/// `wp_get_theme_data_custom_templates()`.
pub fn theme_data_custom_templates<C: ThemeContext>(ctx: &mut C) -> Result<Value, ThemeError> {
    if crate::classic::loaded(ctx).is_some() || ctx.theme_state().dropin_stylesheet.is_some() {
        return Ok(serde_json::json!([]));
    }
    let theme = crate::bundled::active(ctx)?;
    let raw = crate::theme_json::theme_raw_data_arc(theme)?;
    Ok(crate::theme_json::get_custom_templates(&raw))
}

/// `wp_get_theme_data_template_parts()`.
pub fn theme_data_template_parts<C: ThemeContext>(ctx: &mut C) -> Result<Value, ThemeError> {
    if crate::classic::loaded(ctx).is_some() || ctx.theme_state().dropin_stylesheet.is_some() {
        return Ok(serde_json::json!([]));
    }
    let theme = crate::bundled::active(ctx)?;
    let raw = crate::theme_json::theme_raw_data_arc(theme)?;
    Ok(crate::theme_json::get_template_parts(&raw))
}

/// `wp_get_theme_directory_pattern_slugs()`.
pub fn theme_directory_pattern_slugs<C: ThemeContext>(ctx: &mut C) -> Result<Value, ThemeError> {
    if crate::classic::loaded(ctx).is_some() || ctx.theme_state().dropin_stylesheet.is_some() {
        return Ok(serde_json::json!([]));
    }
    let theme = crate::bundled::active(ctx)?;
    let raw = crate::theme_json::theme_raw_data_arc(theme)?;
    Ok(crate::theme_json::get_patterns(&raw))
}

/// `WP_Theme_JSON_Resolver::get_user_global_styles_post_id()` (read-only lookup of
/// the published `wp_global_styles` CPT for the active theme).
pub fn get_user_global_styles_post_id<C: ThemeContext>(
    ctx: &mut C,
) -> Result<Option<i64>, ThemeError> {
    let stylesheet = match crate::classic::loaded(ctx) {
        Some((stylesheet, _)) => stylesheet,
        None => match ctx.theme_state().dropin_stylesheet {
            Some(stylesheet) => stylesheet,
            None => crate::bundled::active(ctx)?.stylesheet,
        },
    };
    let p = ctx.table_prefix();
    let rows = ctx.query_column(&format!(
        "SELECT p.ID FROM {p}posts p WHERE p.post_type = 'wp_global_styles' AND p.post_status = 'publish' AND p.ID IN (SELECT tr.object_id FROM {p}term_relationships tr INNER JOIN {p}term_taxonomy tt ON tr.term_taxonomy_id = tt.term_taxonomy_id INNER JOIN {p}terms t ON tt.term_id = t.term_id WHERE tt.taxonomy = 'wp_theme' AND t.name = '{stylesheet}') ORDER BY p.post_date DESC LIMIT 1"
    ))?;
    Ok(rows
        .first()
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .and_then(|s| s.parse::<i64>().ok()))
}

/// `WP_Theme_JSON_Resolver::get_user_data_from_wp_global_styles()` (read-only lookup of
/// the published `wp_global_styles` post content for the active theme).
pub fn get_user_data_from_wp_global_styles<C: ThemeContext>(
    ctx: &mut C,
) -> Result<Option<String>, ThemeError> {
    let stylesheet = match crate::classic::loaded(ctx) {
        Some((stylesheet, _)) => stylesheet,
        None => match ctx.theme_state().dropin_stylesheet {
            Some(stylesheet) => stylesheet,
            None => crate::bundled::active(ctx)?.stylesheet,
        },
    };
    let p = ctx.table_prefix();
    let rows = ctx.query_column(&format!(
        "SELECT p.post_content FROM {p}posts p WHERE p.post_type = 'wp_global_styles' AND p.post_status = 'publish' AND p.ID IN (SELECT tr.object_id FROM {p}term_relationships tr INNER JOIN {p}term_taxonomy tt ON tr.term_taxonomy_id = tt.term_taxonomy_id INNER JOIN {p}terms t ON tt.term_id = t.term_id WHERE tt.taxonomy = 'wp_theme' AND t.name = '{stylesheet}') ORDER BY p.post_date DESC LIMIT 1"
    ))?;
    Ok(rows
        .first()
        .map(|bytes| String::from_utf8_lossy(bytes).into_owned()))
}

/// `wp_clean_theme_json_cache()` and `WP_Theme_JSON_Resolver::clean_cached_data()`.
pub fn clean_theme_json_cache<C: ThemeContext>(ctx: &mut C) {
    let state = ctx.theme_state();
    state.global_data = None;
    state.merged_data = None;
    state.duotone_block_names = None;
    let resolved = state.features.get_mut::<ResolvedState>();
    resolved.data = None;
    resolved.merged = None;
}

/// `wp_enqueue_global_styles_css_custom_properties()` (`wp-includes/script-loader.php`).
/// Registers `'global-styles-css-custom-properties'`, attaches the `variables`
/// global stylesheet as inline CSS, and enqueues it.
pub fn enqueue_global_styles_css_custom_properties<C: ThemeContext>(
    ctx: &mut C,
) -> Result<(bool, String), ThemeError> {
    let data = merged(ctx)?;
    enqueue_global_styles_css_custom_properties_for_data(&data)
}

/// Pure helper returning `(enqueued, inline_css)` for
/// `wp_enqueue_global_styles_css_custom_properties()` on already-merged data.
pub fn enqueue_global_styles_css_custom_properties_for_data(
    merged_data: &Value,
) -> Result<(bool, String), ThemeError> {
    let css = crate::stylesheet::variables(merged_data)?;
    let mut styles = crate::styles::Styles::default();
    let mut style = crate::styles::Styles::inline_only("global-styles-css-custom-properties");
    if !css.is_empty() {
        style.after.push(css);
    }
    styles.register(style);
    styles.enqueue("global-styles-css-custom-properties");
    let enqueued = styles
        .queue
        .iter()
        .any(|h| h == "global-styles-css-custom-properties");
    let inline = styles
        .get("global-styles-css-custom-properties")
        .map(|s| s.after.join("\n"))
        .unwrap_or_default();
    Ok((enqueued, inline))
}
