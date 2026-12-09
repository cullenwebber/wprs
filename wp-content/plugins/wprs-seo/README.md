# WPRS SEO

Public meta tags for WPRS pages. The plugin prints a description, Open Graph tags, and Twitter Card tags inside `<head>`.

It is a compiled Rust crate, `wprs-plugin-seo`, registered from `crates/wprs/src/main.rs`. `wprs-seo.php` is the plugin header only. WPRS does not execute PHP.

## Tags

On every public page that has a value, the plugin emits:

- `meta name="description"`
- `og:title`, `og:description`, `og:url`, `og:type`, `og:site_name`
- `og:image` when an image URL exists
- `twitter:card`, `twitter:title`, `twitter:description`
- `twitter:image` when an image URL exists

`og:type` is `article` for a post and `website` for a page, the home page, and archives. `twitter:card` is `summary_large_image` when an image URL exists, and `summary` otherwise. Empty values are omitted, so a page with no featured image has no image tags.

Text is passed through `plain_snippet`: block comments and HTML tags are removed, whitespace is collapsed, and the result is cut to 160 characters on a word boundary. A cut snippet ends with `…`.

## Technical solution

Block themes do not run `do_action("wp_head")`. `crates/wprs-theme/src/template_canvas.rs` calls `require_unhooked("wp_head")` and builds the head itself. A plugin that registers `wp_head` makes that render fail.

The head builder therefore applies a separate filter, `wprs_head_meta_tags`, after the canonical link. `filtered_head_meta` takes the filter's string and appends it. Classic themes print the same string from `crates/wprs-theme/src/classic/head.rs` after `wp_head`.

The filter constant is `WPRS_HEAD_META_TAGS` in `crates/wprs-sdk/src/hooks.rs`. `WprsSeoPlugin::load` registers it at priority 10. The callback returns a string of complete `<meta>` tags. An empty string adds nothing.

```text
public request
  -> block theme head, or classic wp_head
  -> filter wprs_head_meta_tags
  -> wprs-seo
  -> description, Open Graph, and Twitter tags
```

The plugin reads the current request through `PluginHost`. The methods it needs were added with empty defaults on the trait in `crates/wprs-sdk/src/extensions.rs` and implemented for the server context in `crates/wprs-runtime/src/lib.rs`:

- `host_is_singular` — true only for a single post or page
- `host_post_excerpt` — the `post_excerpt` column
- `host_post_content` — the `post_content` column

The home page and other archives are not singular, so they do not use the queried post's excerpt or body.

## Default fields

The tags are filled from core WordPress data.

On a single post or page:

1. Description: `post_excerpt`, then plain `post_content`, then the tagline (`blogdescription`), then the site title (`blogname`).
2. Title: the post title, then `blogname`.
3. Image: the featured image (`_thumbnail_id`).
4. URL: the post permalink, or the site URL when the permalink is empty.

On the home page and other archives:

1. Description: the tagline (`blogdescription`), then the site title (`blogname`).
2. Title: the site title (`blogname`).
3. URL: the site URL.
4. Image: none, unless a raw option value is already stored (see below).

Custom SEO fields are not added. There is no admin screen, no field group, and no meta box.

The source also reads these keys when they already exist:

- post meta `_wprs_seo_description`, `_wprs_seo_title`, `_wprs_seo_image`
- options `wprs_seo_description`, `wprs_seo_title`, `wprs_seo_image`

Nothing in the plugin registers, writes, or shows those keys. They are reserved names, not a custom-field feature.
