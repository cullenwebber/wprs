//! blocks/navigation-overlay-close.php and blocks/icon.php.
use crate::blocks::wrapper;
use crate::widgets::{attributes, get};
use crate::{ThemeContext, ThemeError};
use wprs_blocks::Block;
use wprs_php::Value;

const CLOSE_ICON: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" width=\"24\" height=\"24\" aria-hidden=\"true\" focusable=\"false\"><path d=\"M13 11.8l6.1-6.3-1.1-1-6.1 6.2-6.1-6.2-1.1 1 6.1 6.3-6.5 6.7 1.1 1 6.5-6.6 6.5 6.6 1.1-1z\" /></svg>";

/// render_block_core_navigation_overlay_close.
pub fn close<C: ThemeContext>(ctx: &mut C, block: &Block) -> Result<Vec<u8>, ThemeError> {
    let attrs = attributes(block)?;
    let close_label = wprs_feeds::i18n::translate(ctx, "Close")?;
    let text = get(&attrs, "text");
    let text = if text.to_bool() {
        crate::widgets::strval(&text)?
    } else {
        close_label.as_bytes().to_vec()
    };
    let mode = get(&attrs, "displayMode");
    let mode = if mode.to_bool() {
        crate::widgets::strval(&mode)?
    } else {
        b"icon".to_vec()
    };
    let show_icon = mode == b"both" || mode == b"icon";
    let show_text = mode == b"both" || mode == b"text";
    let mut button = Vec::new();
    if show_icon {
        button.extend(CLOSE_ICON);
    }
    if show_text {
        let text = crate::classic::general::wp_kses_post(ctx, &text)?;
        button.extend(b"<span class=\"wp-block-navigation-overlay-close__text\">");
        button.extend(&text);
        button.extend(b"</span>");
    }
    let wrapper = wrapper(ctx, block, b"")?;
    let aria = if show_text {
        Vec::new()
    } else {
        let esc_close = crate::blocks::escaped(ctx, close_label.as_bytes())?;
        [b"aria-label=\"".as_slice(), &esc_close, b"\""].concat()
    };
    Ok([
        b"<button ".as_slice(),
        &wrapper,
        b" type=\"button\" ",
        &aria,
        b" >",
        &button,
        b"</button>",
    ]
    .concat())
}

/// render_block_core_icon (WordPress 7.2 `wp-includes/blocks/icon.php`).
pub fn icon<C: ThemeContext>(ctx: &mut C, block: &Block) -> Result<Vec<u8>, ThemeError> {
    let icon_name = match crate::blocks::attribute(block, &["icon"]) {
        Some(Value::String(bytes)) if !bytes.is_empty() => {
            String::from_utf8_lossy(bytes).into_owned()
        }
        _ => return Ok(Vec::new()),
    };
    let aria_label = match crate::blocks::attribute(block, &["ariaLabel"]) {
        Some(Value::String(bytes)) => String::from_utf8_lossy(bytes).into_owned(),
        _ => String::new(),
    };
    let mut classes = Vec::new();
    if crate::blocks::attribute(block, &["flipHorizontal"]).is_some_and(|v| v.to_bool()) {
        classes.push("is-flip-horizontal");
    }
    if crate::blocks::attribute(block, &["flipVertical"]).is_some_and(|v| v.to_bool()) {
        classes.push("is-flip-vertical");
    }
    let class_str = classes.join(" ");
    let Some(mut svg) = ctx.public_icon_svg(&icon_name, &class_str, &aria_label) else {
        return Ok(Vec::new());
    };
    if svg.is_empty() {
        return Ok(Vec::new());
    }
    let rotation = crate::blocks::attribute(block, &["rotation"])
        .map(|v| v.to_int())
        .unwrap_or(0);
    if rotation != 0
        && let Some(pos) = svg.find("<svg")
    {
        let inject = format!(" style=\"rotate: {rotation}deg;\"");
        svg.insert_str(pos + 4, &inject);
    }
    let wrapper_attrs = wrapper(ctx, block, b"")?;
    let mut out = Vec::with_capacity(wrapper_attrs.len() + svg.len() + 16);
    out.extend_from_slice(b"<div ");
    out.extend_from_slice(&wrapper_attrs);
    out.extend_from_slice(b">");
    out.extend_from_slice(svg.as_bytes());
    out.extend_from_slice(b"</div>");
    Ok(out)
}

/// The dynamic blocks this module renders (their render_callback).
pub(crate) fn renderers<C: crate::ThemeContext>() -> Vec<crate::blocks::Renderer<C>> {
    use crate::blocks::Renderer;
    vec![
        Renderer::new(b"core/navigation-overlay-close", |ctx, block, _| {
            close(ctx, block)
        }),
        Renderer::new(b"core/icon", |ctx, block, _| icon(ctx, block)),
    ]
}
