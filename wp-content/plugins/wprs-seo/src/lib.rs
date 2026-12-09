#![forbid(unsafe_code)]
//! Public SEO tags for WPRS.
//!
//! Registers the `wprs_head_meta_tags` filter. The block-theme renderer applies
//! that filter inside `<head>` because it refuses extra `wp_head` callbacks.
//! Classic themes print the same filter from `wp_head`.
//!
//! Resolution order for a singular post or page:
//! - description: `_wprs_seo_description`, then `post_excerpt`, then plain `post_content`
//! - title: `_wprs_seo_title`, then the post title
//! - image: `_wprs_seo_image`, then the featured image
//!
//! On every other public view the description is the `wprs_seo_description`
//! option, then the tagline, then the site title. The Open Graph title is the
//! site title unless `wprs_seo_title` is set.

use wprs_sdk::hooks::{self, add_filter};
use wprs_sdk::{Plugin, PluginHost, PluginMeta};

const META_DESCRIPTION: &str = "_wprs_seo_description";
const META_TITLE: &str = "_wprs_seo_title";
const META_IMAGE: &str = "_wprs_seo_image";
const OPTION_DESCRIPTION: &str = "wprs_seo_description";
const OPTION_TITLE: &str = "wprs_seo_title";
const OPTION_IMAGE: &str = "wprs_seo_image";
const SNIPPET_CHARS: usize = 160;

/// Compiled-in WPRS SEO plugin (`wprs-seo/wprs-seo.php`).
#[derive(Debug, Default, Clone, Copy)]
pub struct WprsSeoPlugin;

impl WprsSeoPlugin {
    pub const SLUG: &'static str = "wprs-seo";
    pub const FILE: &'static str = "wprs-seo/wprs-seo.php";
    pub const VERSION: &'static str = "1.0.0";

    pub fn plugin_meta() -> PluginMeta {
        let mut meta = PluginMeta::new(Self::SLUG, "WPRS SEO", Self::VERSION)
            .with_file(Self::FILE)
            .with_author("WPRS Contributors")
            .with_description(
                "Meta description, Open Graph, and Twitter Card tags for public WPRS pages.",
            )
            .with_text_domain(Self::SLUG);
        meta.author_uri = "https://wordpress.org/".into();
        meta.plugin_uri = "https://wordpress.org/".into();
        meta
    }
}

impl<C: PluginHost + 'static> Plugin<C> for WprsSeoPlugin {
    fn meta(&self) -> PluginMeta {
        Self::plugin_meta()
    }

    fn load(&self, cx: &mut C) {
        add_filter(cx, hooks::WPRS_HEAD_META_TAGS, 10, render_head_meta);
    }
}

struct HeadMeta {
    description: String,
    title: String,
    url: String,
    site_name: String,
    image: String,
    kind: &'static str,
}

fn render_head_meta<C: PluginHost>(cx: &mut C, existing: String) -> String {
    let mut out = existing;
    if let Some(tags) = head_meta(cx) {
        out.push_str(&render_tags(&tags));
    }
    out
}

fn head_meta<C: PluginHost>(cx: &mut C) -> Option<HeadMeta> {
    let site_name = option_string(cx, "blogname");
    let tagline = option_string(cx, "blogdescription");
    let site_url = cx.host_site_url();
    if cx.host_is_singular()
        && let Some(post_id) = cx.host_current_post_id()
        && let Some(post) = cx.host_post_summary(post_id)
    {
        let description = first_nonempty([
            cx.host_get_post_meta(post_id, META_DESCRIPTION),
            cx.host_post_excerpt(post_id),
            cx.host_post_content(post_id)
                .map(|raw| plain_snippet(&raw, SNIPPET_CHARS)),
            nonempty(tagline.clone()),
            nonempty(site_name.clone()),
        ]);
        let title = first_nonempty([
            cx.host_get_post_meta(post_id, META_TITLE),
            nonempty(post.title.clone()),
            nonempty(site_name.clone()),
        ]);
        let image = image_url(cx, post_id);
        let url = if post.url.is_empty() {
            site_url
        } else {
            post.url
        };
        let kind = if post.post_type == "post" {
            "article"
        } else {
            "website"
        };
        return Some(HeadMeta {
            description,
            title,
            url,
            site_name,
            image,
            kind,
        });
    }
    let description = first_nonempty([
        nonempty(option_string(cx, OPTION_DESCRIPTION)),
        nonempty(tagline),
        nonempty(site_name.clone()),
    ]);
    let title = first_nonempty([
        nonempty(option_string(cx, OPTION_TITLE)),
        nonempty(site_name.clone()),
    ]);
    let image = option_string(cx, OPTION_IMAGE);
    Some(HeadMeta {
        description,
        title,
        url: site_url,
        site_name,
        image,
        kind: "website",
    })
}

fn image_url<C: PluginHost>(cx: &mut C, post_id: i64) -> String {
    if let Some(raw) = cx.host_get_post_meta(post_id, META_IMAGE) {
        if let Some(url) = resolve_image(cx, &raw) {
            return url;
        }
    }
    if let Some(raw) = cx.host_get_post_meta(post_id, "_thumbnail_id")
        && let Some(url) = resolve_image(cx, &raw)
    {
        return url;
    }
    let fallback = option_string(cx, OPTION_IMAGE);
    resolve_image(cx, &fallback).unwrap_or_default()
}

fn resolve_image<C: PluginHost>(cx: &mut C, raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    if raw.starts_with("http://") || raw.starts_with("https://") {
        return Some(raw.to_owned());
    }
    let id: i64 = raw.parse().ok()?;
    cx.host_attachment_info(id)
        .map(|info| info.url)
        .filter(|url| !url.is_empty())
}

fn option_string<C: PluginHost>(cx: &mut C, name: &str) -> String {
    match wprs_sdk::options::get_option(cx, name, None) {
        Ok(wprs_sdk::php::Value::String(bytes)) => {
            String::from_utf8_lossy(&bytes).trim().to_owned()
        }
        _ => String::new(),
    }
}

fn nonempty(value: String) -> Option<String> {
    let value = value.trim().to_owned();
    if value.is_empty() { None } else { Some(value) }
}

fn first_nonempty(candidates: impl IntoIterator<Item = Option<String>>) -> String {
    candidates
        .into_iter()
        .flatten()
        .map(|value| plain_snippet(&value, SNIPPET_CHARS))
        .find(|value| !value.is_empty())
        .unwrap_or_default()
}

fn render_tags(meta: &HeadMeta) -> String {
    let mut out = String::new();
    meta_tag(&mut out, "name", "description", &meta.description);
    meta_tag(&mut out, "property", "og:title", &meta.title);
    meta_tag(&mut out, "property", "og:description", &meta.description);
    meta_tag(&mut out, "property", "og:url", &meta.url);
    meta_tag(&mut out, "property", "og:type", meta.kind);
    meta_tag(&mut out, "property", "og:site_name", &meta.site_name);
    meta_tag(&mut out, "property", "og:image", &meta.image);
    let card = if meta.image.is_empty() {
        "summary"
    } else {
        "summary_large_image"
    };
    meta_tag(&mut out, "name", "twitter:card", card);
    meta_tag(&mut out, "name", "twitter:title", &meta.title);
    meta_tag(&mut out, "name", "twitter:description", &meta.description);
    meta_tag(&mut out, "name", "twitter:image", &meta.image);
    out
}

fn meta_tag(out: &mut String, attr: &str, name: &str, content: &str) {
    let content = content.trim();
    if content.is_empty() {
        return;
    }
    out.push_str("<meta ");
    out.push_str(attr);
    out.push_str("=\"");
    out.push_str(&esc_attr(name));
    out.push_str("\" content=\"");
    out.push_str(&esc_attr(content));
    out.push_str("\" />\n");
}

fn esc_attr(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#039;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Drop block comments and tags, collapse whitespace, and cap the snippet.
pub fn plain_snippet(raw: &str, max_chars: usize) -> String {
    let stripped = strip_comments(raw);
    let text = wprs_sdk::formatting::wp_strip_all_tags(&stripped, true);
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max_chars {
        return collapsed;
    }
    let mut out = String::new();
    for word in collapsed.split_whitespace() {
        let next = if out.is_empty() {
            word.chars().count()
        } else {
            out.chars().count() + 1 + word.chars().count()
        };
        if next > max_chars.saturating_sub(1) {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    if out.is_empty() {
        out.extend(collapsed.chars().take(max_chars.saturating_sub(1)));
    }
    out.push('…');
    out
}

fn strip_comments(input: &str) -> String {
    let mut rest = input;
    let mut out = String::new();
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        match rest[start..].find("-->") {
            Some(end) => rest = &rest[start + end + 3..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snippet_drops_block_markup() {
        let raw = "<!-- wp:paragraph -->\n<p>Welcome to WPRS. This is your first post.</p>\n<!-- /wp:paragraph -->";
        assert_eq!(
            plain_snippet(raw, 200),
            "Welcome to WPRS. This is your first post."
        );
    }

    #[test]
    fn tags_cover_description_open_graph_and_twitter() {
        let html = render_tags(&HeadMeta {
            description: "Welcome".into(),
            title: "Hello world!".into(),
            url: "http://127.0.0.1:8080/?p=1".into(),
            site_name: "My Site".into(),
            image: String::new(),
            kind: "article",
        });
        for needle in [
            "name=\"description\"",
            "property=\"og:title\"",
            "property=\"og:description\"",
            "property=\"og:url\"",
            "property=\"og:type\" content=\"article\"",
            "name=\"twitter:card\" content=\"summary\"",
            "name=\"twitter:title\"",
            "name=\"twitter:description\"",
        ] {
            assert!(html.contains(needle), "missing {needle} in {html}");
        }
        assert!(!html.contains("twitter:image"));
        assert!(!html.contains("og:image"));
    }
}
