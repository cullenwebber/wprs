//! blocks/gallery.php::block_core_gallery_render for galleries of inner
//! image blocks: the unique gallery class and the
//! `--wp--style--unstable-gallery-gap` block-supports rule.
//!
//! Viewport (`@mobile`/`@tablet`) gaps follow `settings.viewport`; dynamic
//! galleries (`dynamicContent`) resolve `core/attached-media`; lightbox state
//! refuses in the image renderer.
use crate::blocks::attribute;
use crate::widgets::unsupported;
use crate::{ThemeContext, ThemeError};
use serde_json::Value as Json;
use wprs_blocks::Block;
use wprs_html::tag_processor::TagProcessor;
use wprs_php::{Key, PhpArray, Value};

const FALLBACK_GAP: &str = "var( --wp--style--gallery-gap-default, var( --gallery-block--gutter-size, var( --wp--style--block-gap, 0.5em ) ) )";

/// serde_json to PHP for the global styles values read here.
fn php(value: &Json) -> Value {
    match value {
        Json::Null => Value::Null,
        Json::Bool(b) => Value::Bool(*b),
        Json::Number(n) => n
            .as_i64()
            .map_or_else(|| Value::Float(n.as_f64().unwrap_or(0.0)), Value::Int),
        Json::String(s) => Value::String(s.as_bytes().to_vec()),
        Json::Array(items) => {
            let mut array = PhpArray::new();
            for (i, item) in items.iter().enumerate() {
                array.insert(Key::Int(i as i64), php(item));
            }
            Value::Array(array)
        }
        Json::Object(map) => {
            let mut array = PhpArray::new();
            for (k, v) in map {
                array.insert(Key::from_bytes(k.as_bytes().to_vec()), php(v));
            }
            Value::Array(array)
        }
    }
}

/// block_core_gallery_get_column_gap_value.
fn column_gap(gap: &Value) -> Result<Vec<u8>, ThemeError> {
    let gap = match gap {
        Value::Array(gap) => gap
            .get(&Key::from_bytes(b"left".to_vec()))
            .filter(|v| !matches!(v, Value::Null))
            .cloned()
            .unwrap_or_else(|| Value::String(FALLBACK_GAP.as_bytes().to_vec())),
        other => other.clone(),
    };
    let gap = match gap {
        Value::String(s) => s,
        _ => Vec::new(),
    };
    // preg_match( '%[\\\(&=}]|/\*%', $gap ).
    let unsafe_value =
        gap.iter().any(|c| b"\\(&=}".contains(c)) || gap.windows(2).any(|w| w == b"/*");
    let mut gap = if Value::String(gap.clone()).to_bool() && unsafe_value {
        None
    } else {
        Some(gap)
    };
    if let Some(value) = &gap
        && let Some(at) = value.windows(19).position(|w| w == b"var:preset|spacing|")
    {
        let _ = at;
        let index = value.iter().rposition(|c| *c == b'|').map_or(0, |i| i + 1);
        let slug = crate::style_engine::kebab_case(&value[index..])?;
        gap = Some([b"var(--wp--preset--spacing--".as_slice(), &slug, b")"].concat());
    }
    let column = match gap {
        Some(value) if !value.is_empty() => value,
        _ => FALLBACK_GAP.as_bytes().to_vec(),
    };
    Ok(if column == b"0" {
        b"0px".to_vec()
    } else {
        column
    })
}

fn has_block_gap(style: Option<&Value>) -> bool {
    match style {
        Some(Value::Array(style)) => matches!(
            style.get(&Key::from_bytes(b"spacing".to_vec())),
            Some(Value::Array(spacing)) if spacing.get(&Key::from_bytes(b"blockGap".to_vec())).is_some()
        ),
        _ => false,
    }
}

/// `block_core_gallery_is_valid_aspect_ratio` (WordPress 7.2).
pub(crate) fn is_valid_aspect_ratio(value: &Value) -> bool {
    let Value::String(bytes) = value else {
        return false;
    };
    let Ok(s) = std::str::from_utf8(bytes) else {
        return false;
    };
    let trimmed = s.trim();
    if trimmed == "auto" {
        return true;
    }
    static RATIO: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RATIO.get_or_init(|| {
        regex::Regex::new(r"^\d+(\.\d+)?(\s*/\s*\d+(\.\d+)?)?$").expect("aspect ratio regex")
    });
    re.is_match(trimmed)
}

/// A compiled gallery responsive CSS rule: `(selector, rules_group, declarations, important)`.
pub(crate) type GalleryStyleRule = (String, String, Vec<(Vec<u8>, Vec<u8>)>, bool);

/// `block_core_gallery_get_responsive_aspect_ratio_style_rules` (WordPress 7.2).
pub(crate) fn responsive_aspect_ratio_rules(
    selector: &str,
    viewport_style: Option<&Value>,
    media_query: &str,
) -> Vec<GalleryStyleRule> {
    let Some(Value::Array(vp)) = viewport_style else {
        return Vec::new();
    };
    let Some(ratio_val) = vp.get(&key("aspectRatio")) else {
        return Vec::new();
    };
    if !is_valid_aspect_ratio(ratio_val) {
        return Vec::new();
    }
    let Value::String(bytes) = ratio_val else {
        return Vec::new();
    };
    let trimmed = std::str::from_utf8(bytes).unwrap_or("").trim();
    let declarations = if trimmed == "auto" {
        vec![(b"aspect-ratio".to_vec(), b"revert-layer".to_vec())]
    } else {
        vec![
            (b"aspect-ratio".to_vec(), trimmed.as_bytes().to_vec()),
            (b"object-fit".to_vec(), b"cover".to_vec()),
        ]
    };
    vec![(
        format!(
            "{selector}.wp-block-gallery.has-nested-images figure.wp-block-image:not(#individual-image) img"
        ),
        media_query.to_owned(),
        declarations,
        true,
    )]
}

/// `block_core_gallery_get_responsive_flex_style_rules` (WordPress 7.2).
pub(crate) fn responsive_flex_rules(
    selector: &str,
    viewport_style: Option<&Value>,
    media_query: &str,
) -> Vec<GalleryStyleRule> {
    let Some(Value::Array(vp)) = viewport_style else {
        return Vec::new();
    };
    let mut rules: Vec<GalleryStyleRule> = Vec::new();
    let gallery_selector =
        format!("{selector}.wp-block-gallery.has-nested-images:where(.is-layout-flex)");
    let image_selector = format!("{gallery_selector} figure.wp-block-image:not(#individual-image)");

    if let Some(Value::Int(columns)) = vp.get(&key("columns"))
        && (1..=8).contains(columns)
    {
        let width = if *columns == 1 {
            "100%".to_owned()
        } else {
            format!(
                "calc((100% - (var(--wp--style--unstable-gallery-gap, 16px) * {})) / {})",
                columns - 1,
                columns
            )
        };
        rules.push((
            image_selector.clone(),
            media_query.to_owned(),
            vec![(b"width".to_vec(), width.into_bytes())],
            true,
        ));
    }

    let Some(Value::Bool(image_crop)) = vp.get(&key("imageCrop")) else {
        return rules;
    };

    rules.push((
        image_selector.clone(),
        media_query.to_owned(),
        if *image_crop {
            vec![
                (b"align-self".to_vec(), b"inherit".to_vec()),
                (b"margin-bottom".to_vec(), b"0".to_vec()),
            ]
        } else {
            vec![
                (b"align-self".to_vec(), b"auto".to_vec()),
                (b"margin-top".to_vec(), b"0".to_vec()),
                (b"margin-bottom".to_vec(), b"auto".to_vec()),
            ]
        },
        true,
    ));
    rules.push((
        format!("{image_selector} > div:not(.components-drop-zone)"),
        media_query.to_owned(),
        vec![(
            b"display".to_vec(),
            if *image_crop {
                b"flex".to_vec()
            } else {
                b"block".to_vec()
            },
        )],
        true,
    ));
    rules.push((
        format!("{image_selector} > a"),
        media_query.to_owned(),
        vec![(
            b"display".to_vec(),
            if *image_crop {
                b"flex".to_vec()
            } else {
                b"inline-block".to_vec()
            },
        )],
        true,
    ));
    rules.push((
        format!("{image_selector} a,{image_selector} img"),
        media_query.to_owned(),
        if *image_crop {
            vec![
                (b"width".to_vec(), b"100%".to_vec()),
                (b"flex".to_vec(), b"1 0 0%".to_vec()),
                (b"height".to_vec(), b"100%".to_vec()),
                (b"object-fit".to_vec(), b"cover".to_vec()),
            ]
        } else {
            vec![
                (b"width".to_vec(), b"auto".to_vec()),
                (b"flex".to_vec(), b"0 1 auto".to_vec()),
                (b"height".to_vec(), b"auto".to_vec()),
                (b"object-fit".to_vec(), b"fill".to_vec()),
            ]
        },
        true,
    ));

    rules
}

fn is_flex_layout(block: &Block) -> bool {
    match attribute(block, &["layout", "type"]) {
        Some(Value::String(t)) if !t.is_empty() => t == b"flex",
        _ => true,
    }
}

pub fn render<C: ThemeContext>(
    ctx: &mut C,
    block: &Block,
    content: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    let is_flex = is_flex_layout(block);
    let dynamic;
    let content = match attribute(block, &["dynamicContent"]) {
        Some(source) if !matches!(source, Value::Null) && source.to_bool() => {
            let source = source.clone();
            match dynamic_content(ctx, block, &source, content, is_flex)? {
                Some(markup) => {
                    dynamic = markup;
                    dynamic.as_slice()
                }
                None => return Ok(Vec::new()),
            }
        }
        _ => content,
    };
    let style = match attribute(block, &["style"]) {
        Some(Value::Array(style)) => style.clone(),
        _ => PhpArray::new(),
    };
    let mut tags = TagProcessor::new(content.to_vec());
    tags.next_tag(None);

    let data = crate::global_styles::data(ctx)?;
    // WP_Theme_JSON::get_viewport_media_queries( $global_settings['viewport'] ).
    let queries = crate::theme_json::viewport_media_queries(&data["settings"]["viewport"], false);

    let has_viewport_aspect_ratio = queries.iter().any(|(breakpoint, _)| {
        matches!(
            style.get(&Key::from_bytes(breakpoint.as_bytes().to_vec())),
            Some(Value::Array(vp)) if vp.get(&key("aspectRatio")).is_some_and(is_valid_aspect_ratio)
        )
    });
    let should_generate_gap_styles =
        is_flex && !crate::theme_info::current_theme_supports(ctx, "disable-layout-styles")?;

    if should_generate_gap_styles || has_viewport_aspect_ratio {
        ctx.theme_state().unique_id += 1;
        let class = format!("wp-block-gallery-{}", ctx.theme_state().unique_id);
        tags.add_class(class.as_bytes());
        let global = &data["styles"]["blocks"]["core/gallery"];
        let mut rules: Vec<GalleryStyleRule> = Vec::new();
        let block_has_gap = has_block_gap(Some(&Value::Array(style.clone())));

        if should_generate_gap_styles {
            let global_gap = match global["spacing"].get("blockGap") {
                Some(gap) => php(gap),
                None => Value::String(FALLBACK_GAP.as_bytes().to_vec()),
            };
            let gap = if block_has_gap {
                registry_get(&style, &["spacing", "blockGap"])
            } else {
                global_gap
            };
            let gap = column_gap(&gap)?;
            rules.push((
                format!(".wp-block-gallery.{class}"),
                String::new(),
                vec![(b"--wp--style--unstable-gallery-gap".to_vec(), gap)],
                false,
            ));
        }

        let selector = format!(".{class}");
        for (breakpoint, media_query) in queries.iter().map(|(b, q)| (*b, q.as_str())) {
            let viewport_style = style.get(&Key::from_bytes(breakpoint.as_bytes().to_vec()));
            if should_generate_gap_styles {
                let global_viewport = global[breakpoint]["spacing"].is_object()
                    && global[breakpoint]["spacing"].get("blockGap").is_some();
                let viewport_gap = if has_block_gap(viewport_style) {
                    match viewport_style {
                        Some(Value::Array(viewport)) => {
                            registry_get(viewport, &["spacing", "blockGap"])
                        }
                        _ => Value::Null,
                    }
                } else if !block_has_gap && global_viewport {
                    php(&global[breakpoint]["spacing"]["blockGap"])
                } else {
                    Value::Null
                };
                if !matches!(viewport_gap, Value::Null) {
                    rules.push((
                        format!(".wp-block-gallery.{class}"),
                        media_query.to_owned(),
                        vec![(
                            b"--wp--style--unstable-gallery-gap".to_vec(),
                            column_gap(&viewport_gap)?,
                        )],
                        false,
                    ));
                }
                rules.extend(responsive_flex_rules(
                    &selector,
                    viewport_style,
                    media_query,
                ));
            }
            rules.extend(responsive_aspect_ratio_rules(
                &selector,
                viewport_style,
                media_query,
            ));
        }

        for (rule_selector, rules_group, decls, important) in rules {
            if important {
                crate::style_engine::store_important_rule(
                    ctx,
                    &rule_selector,
                    &rules_group,
                    &decls,
                )?;
            } else {
                crate::style_engine::store_grouped_rule(ctx, &rule_selector, &rules_group, &decls)?;
            }
        }
    }
    let mut updated = tags.get_updated_html();
    if attribute(block, &["randomOrder"]).is_some_and(|v| !matches!(v, Value::Null) && v.to_bool())
    {
        // The image figures (not the gallery's own figure), shuffle()d and
        // put back in match order: '/<figure[^>]*\bwp-block-image\b[^>]*>.*?<\/figure>/s'.
        static FIGURE: std::sync::OnceLock<regex::bytes::Regex> = std::sync::OnceLock::new();
        let figure = FIGURE.get_or_init(|| {
            regex::bytes::Regex::new(r"(?s-u)<figure[^>]*\bwp-block-image\b[^>]*>.*?</figure>")
                .expect("gallery figure pattern")
        });
        let mut images: Vec<Vec<u8>> = figure
            .find_iter(&updated)
            .map(|m| m.as_bytes().to_vec())
            .collect();
        // shuffle(): uniform Fisher-Yates from the system CSPRNG.
        for i in (1..images.len()).rev() {
            let mut bytes = [0u8; 8];
            getrandom::fill(&mut bytes).map_err(|_| {
                ThemeError::Unsupported("no random source for gallery shuffle".into())
            })?;
            let bound = (i + 1) as u64;
            let zone = u64::MAX - u64::MAX % bound;
            let mut value = u64::from_le_bytes(bytes);
            while value >= zone {
                getrandom::fill(&mut bytes).map_err(|_| {
                    ThemeError::Unsupported("no random source for gallery shuffle".into())
                })?;
                value = u64::from_le_bytes(bytes);
            }
            images.swap(i, (value % bound) as usize);
        }
        let mut next = images.into_iter();
        updated = figure
            .replace_all(&updated, |_: &regex::bytes::Captures| {
                next.next().unwrap_or_default()
            })
            .into_owned();
    }
    Ok(updated)
}

fn registry_get(array: &PhpArray, path: &[&str]) -> Value {
    wprs_blocks::registry::array_get(array, path)
        .cloned()
        .unwrap_or(Value::Null)
}

/// The dynamic blocks this module renders (their render_callback).
pub(crate) fn renderers<C: crate::ThemeContext>() -> Vec<crate::blocks::Renderer<C>> {
    use crate::blocks::Renderer;
    vec![Renderer::new(b"core/gallery", render)]
}

fn key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}

fn text(value: &[u8]) -> Value {
    Value::String(value.to_vec())
}

/// An attribute with its block.json default (`$attributes[...] ?? default`).
fn attr_or(block: &Block, name: &str, default: Value) -> Value {
    match attribute(block, &[name]) {
        Some(Value::Null) | None => default,
        Some(value) => value.clone(),
    }
}

/// The dynamic-mode half of block_core_gallery_render: resolve the source,
/// render one image block per attachment and build the gallery figure. `None`
/// when nothing resolved (the callback returns '').
fn dynamic_content<C: ThemeContext>(
    ctx: &mut C,
    block: &Block,
    source: &Value,
    content: &[u8],
    is_flex: bool,
) -> Result<Option<Vec<u8>>, ThemeError> {
    let ids = resolve_dynamic_source(ctx, source)?;
    if ids.is_empty() {
        return Ok(None);
    }
    // _prime_post_caches() only warms caches.
    // $image_context: the gallery's context plus the provided values.
    let provided = vec![
        (
            key("allowResize"),
            attr_or(block, "allowResize", Value::Bool(false)),
        ),
        (
            key("imageCrop"),
            attr_or(block, "imageCrop", Value::Bool(true)),
        ),
        (
            key("fixedHeight"),
            attr_or(block, "fixedHeight", Value::Bool(true)),
        ),
        (
            key("navigationButtonType"),
            attr_or(block, "navigationButtonType", text(b"icon")),
        ),
    ];
    let mut images = Vec::new();
    for id in ids {
        images.extend(render_dynamic_image(ctx, block, id, &provided)?);
    }
    let mut classes = b"wp-block-gallery has-nested-images".to_vec();
    if is_flex {
        match attribute(block, &["columns"]) {
            Some(Value::Null) | None => classes.extend(b" columns-default"),
            Some(columns) => classes.extend(format!(" columns-{}", columns.to_int()).as_bytes()),
        }
        if attr_or(block, "imageCrop", Value::Bool(true)).to_bool() {
            classes.extend(b" is-cropped");
        }
    }
    let wrapper = crate::blocks::wrapper(ctx, block, &classes)?;
    Ok(Some(
        [
            b"<figure ".as_slice(),
            &wrapper,
            b">",
            &images,
            content,
            b"</figure>",
        ]
        .concat(),
    ))
}

/// block_core_gallery_resolve_dynamic_source: the ordered image attachment IDs.
fn resolve_dynamic_source<C: ThemeContext>(
    ctx: &mut C,
    source: &Value,
) -> Result<Vec<i64>, ThemeError> {
    let Value::Array(source) = source else {
        return Ok(Vec::new());
    };
    let args = match source.get(&key("args")) {
        Some(Value::Array(args)) => args.clone(),
        _ => PhpArray::new(),
    };
    if !matches!(source.get(&key("source")), Some(Value::String(name)) if name == b"core/attached-media")
    {
        // Unknown or not-yet-implemented source type.
        return Ok(Vec::new());
    }
    // $block->context['postId'] ?? get_the_ID().
    let post_id = match ctx.render_state().context.get(&key("postId")).cloned() {
        Some(value) if !matches!(value, Value::Null) => value,
        _ => match ctx.feed_state().post.as_ref() {
            Some(post) => Value::Int(wprs_query::wp_query::post_id(post)),
            None => Value::Bool(false),
        },
    };
    if !post_id.to_bool() {
        return Ok(Vec::new());
    }
    let orderby = match args.get(&key("orderBy")) {
        None | Some(Value::Null) => b"date".to_vec(),
        Some(Value::String(value)) if value == b"date" || value == b"title" => value.clone(),
        Some(_) => b"date".to_vec(),
    };
    let order = match args.get(&key("order")) {
        None | Some(Value::Null) => b"DESC".as_slice(),
        Some(Value::String(value)) if value.eq_ignore_ascii_case(b"asc") => b"ASC",
        Some(Value::String(_) | Value::Int(_) | Value::Float(_) | Value::Bool(_)) => b"DESC",
        Some(_) => return unsupported("non-scalar dynamic gallery order"),
    };
    let mut vars = PhpArray::new();
    vars.insert(key("post_parent"), post_id);
    vars.insert(key("post_type"), text(b"attachment"));
    vars.insert(key("post_status"), text(b"inherit"));
    vars.insert(key("post_mime_type"), text(b"image"));
    vars.insert(key("orderby"), text(&orderby));
    vars.insert(key("order"), text(order));
    vars.insert(key("posts_per_page"), Value::Int(100));
    vars.insert(key("no_found_rows"), Value::Bool(true));
    let mut query = wprs_query::wp_query::WpQuery::default();
    query.query(ctx, vars)?;
    Ok(query
        .posts
        .iter()
        .map(wprs_query::wp_query::post_id)
        .collect())
}

/// block_core_gallery_dynamic_image_link_attributes.
fn dynamic_image_link_attributes<C: ThemeContext>(
    ctx: &mut C,
    block: &Block,
    id: i64,
) -> Result<Vec<(&'static str, Value)>, ThemeError> {
    let link_to = attr_or(block, "linkTo", text(b"none"));
    let mut attrs: Vec<(&'static str, Value)> = Vec::new();
    match &link_to {
        Value::String(to) if to == b"media" || to == b"file" => {
            let url = crate::attachment::wp_get_attachment_url(ctx, id)?;
            attrs.push(("href", url.map_or(Value::Bool(false), Value::String)));
            attrs.push(("linkDestination", text(b"media")));
        }
        Value::String(to) if to == b"attachment" || to == b"post" => {
            let Some(post) = crate::comments::get_post(ctx, id)? else {
                return unsupported("attachment link for a missing attachment");
            };
            let link = wprs_feeds::permalinks::get_attachment_link(ctx, &post)?;
            attrs.push(("href", Value::String(link)));
            attrs.push(("linkDestination", text(b"attachment")));
        }
        Value::String(to) if to == b"lightbox" => {
            attrs.push(("linkDestination", text(b"none")));
            let mut lightbox = PhpArray::new();
            lightbox.insert(key("enabled"), Value::Bool(true));
            attrs.push(("lightbox", Value::Array(lightbox)));
        }
        Value::String(_) => {}
        _ => return unsupported("non-string gallery linkTo"),
    }
    let has_href = attrs
        .iter()
        .any(|(name, value)| *name == "href" && value.to_bool());
    if has_href
        && matches!(attribute(block, &["linkTarget"]), Some(Value::String(t)) if t == b"_blank")
    {
        attrs.push(("linkTarget", text(b"_blank")));
        attrs.push(("rel", text(b"noopener")));
    }
    Ok(attrs)
}

/// block_core_gallery_render_dynamic_image: one core/image block rendered
/// through the block pipeline with the gallery's image context.
fn render_dynamic_image<C: ThemeContext>(
    ctx: &mut C,
    block: &Block,
    id: i64,
    provided: &[(Key, Value)],
) -> Result<Vec<u8>, ThemeError> {
    let size_slug = match attr_or(block, "sizeSlug", text(b"large")) {
        Value::String(size) => size,
        _ => return unsupported("non-string gallery sizeSlug"),
    };
    let aspect_ratio = attr_or(block, "aspectRatio", text(b"auto"));
    let ratio = match &aspect_ratio {
        Value::String(ratio) if !ratio.is_empty() && ratio != b"0" && ratio != b"auto" => {
            Some(ratio.clone())
        }
        Value::String(_) | Value::Bool(false) => None,
        _ => return unsupported("non-string gallery aspectRatio"),
    };
    let mut img_attr = vec![(b"class".to_vec(), text(format!("wp-image-{id}").as_bytes()))];
    if let Some(ratio) = &ratio {
        let css = crate::style_engine::safecss(
            ctx,
            &[b"aspect-ratio:".as_slice(), ratio, b";object-fit:cover;"].concat(),
        )?;
        img_attr.push((b"style".to_vec(), Value::String(css)));
    }
    let mut markup =
        crate::attachment::wp_get_attachment_image_with(ctx, id, &size_slug, &img_attr, false)?;
    if markup.is_empty() {
        return Ok(Vec::new());
    }
    let mut attrs = PhpArray::new();
    attrs.insert(key("id"), Value::Int(id));
    attrs.insert(key("data-id"), text(id.to_string().as_bytes()));
    attrs.insert(key("sizeSlug"), Value::String(size_slug.clone()));
    for (name, value) in dynamic_image_link_attributes(ctx, block, id)? {
        attrs.insert(key(name), value);
    }
    if let Some(ratio) = &ratio {
        attrs.insert(key("aspectRatio"), Value::String(ratio.clone()));
        attrs.insert(key("scale"), text(b"cover"));
    }
    if let Some(href) = attrs.get(&key("href")).cloned()
        && href.to_bool()
    {
        let href = match href {
            Value::String(href) => href,
            _ => return unsupported("non-string gallery image href"),
        };
        let mut link = [
            b"<a href=\"".as_slice(),
            &wprs_feeds::content::esc_url(ctx, &href)?,
            b"\"",
        ]
        .concat();
        for (name, attr) in [("linkTarget", "target"), ("rel", "rel")] {
            if let Some(Value::String(value)) = attrs.get(&key(name)).cloned() {
                link.extend(
                    [
                        b" ".as_slice(),
                        attr.as_bytes(),
                        b"=\"",
                        &crate::blocks::escaped(ctx, &value)?,
                        b"\"",
                    ]
                    .concat(),
                );
            }
        }
        markup = [link.as_slice(), b">", &markup, b"</a>"].concat();
    }
    // The raw caption (post_excerpt), through wp_kses_post().
    let caption = match crate::comments::get_post(ctx, id)? {
        Some(post) => wprs_feeds::content::field(&post, "post_excerpt"),
        None => Vec::new(),
    };
    if !caption.is_empty() {
        let caption = crate::classic::general::wp_kses_post(ctx, &caption)?;
        markup.extend(
            [
                b"<figcaption class=\"wp-element-caption\">".as_slice(),
                &caption,
                b"</figcaption>",
            ]
            .concat(),
        );
    }
    let figure = [
        b"<figure class=\"wp-block-image size-".as_slice(),
        &crate::blocks::escaped(ctx, &size_slug)?,
        b"\">",
        &markup,
        b"</figure>",
    ]
    .concat();
    let image = Block {
        name: Some(b"core/image".to_vec()),
        attrs: Value::Array(attrs),
        inner_blocks: Vec::new(),
        inner_html: figure.clone(),
        inner_content: vec![Some(figure)],
    };
    // ( new WP_Block( $image_block, $context ) )->render().
    let saved = ctx.render_state().context.clone();
    for (name, value) in provided.iter() {
        ctx.render_state()
            .context
            .insert(name.clone(), value.clone());
    }
    let rendered = wprs_blocks::render::render(ctx, &image)
        .map_err(|error| ThemeError::Unsupported(error.to_string()));
    ctx.render_state().context = saved;
    rendered
}

#[cfg(test)]
mod wp72_tests {
    use super::*;

    #[test]
    fn validates_aspect_ratios_safely() {
        for valid in ["auto", "1", "4/3", "16 / 9", "1.5", " 3/4 "] {
            assert!(
                is_valid_aspect_ratio(&Value::String(valid.as_bytes().to_vec())),
                "expected valid: {valid}"
            );
        }
        for invalid in ["", "1/1; color: red", "1/1} body{display:none", "inherit"] {
            assert!(
                !is_valid_aspect_ratio(&Value::String(invalid.as_bytes().to_vec())),
                "expected invalid: {invalid}"
            );
        }
        assert!(!is_valid_aspect_ratio(&Value::Int(1)));
    }

    #[test]
    fn generates_responsive_aspect_ratio_and_flex_rules() {
        let vp_auto = Value::from_json(serde_json::json!({ "aspectRatio": "auto" }));
        let auto_rules = responsive_aspect_ratio_rules(
            ".wp-block-gallery-1",
            Some(&vp_auto),
            "@media (width <= 480px)",
        );
        assert_eq!(auto_rules.len(), 1);
        assert_eq!(
            auto_rules[0].2,
            vec![(b"aspect-ratio".to_vec(), b"revert-layer".to_vec())]
        );
        assert!(auto_rules[0].3);

        let vp_ratio = Value::from_json(serde_json::json!({
            "aspectRatio": "4/3",
            "columns": 2,
            "imageCrop": false
        }));
        let ratio_rules = responsive_aspect_ratio_rules(
            ".wp-block-gallery-1",
            Some(&vp_ratio),
            "@media (width <= 480px)",
        );
        assert_eq!(ratio_rules.len(), 1);
        assert_eq!(
            ratio_rules[0].2,
            vec![
                (b"aspect-ratio".to_vec(), b"4/3".to_vec()),
                (b"object-fit".to_vec(), b"cover".to_vec()),
            ]
        );

        let flex_rules = responsive_flex_rules(
            ".wp-block-gallery-1",
            Some(&vp_ratio),
            "@media (width <= 480px)",
        );
        assert_eq!(flex_rules.len(), 5);
        assert_eq!(
            flex_rules[0].2,
            vec![(
                b"width".to_vec(),
                b"calc((100% - (var(--wp--style--unstable-gallery-gap, 16px) * 1)) / 2)".to_vec()
            )]
        );
        assert_eq!(flex_rules[0].1, "@media (width <= 480px)");
        assert!(flex_rules[0].3);
    }
}
