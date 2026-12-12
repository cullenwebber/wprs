# Writing WPRS Themes in Any Language

*(Looking to build a **plugin** instead? See [Writing WPRS Plugins](writing-plugins.md).)*

[Shared components, development and profiling](drop-in-extensions.md#one-workflow-for-both-kinds) · [Import a classic theme](php-compat.md) · [Batch metadata](batch-api.md)

You can write WPRS themes in **12 languages** — **without ever concatenating raw HTML strings**.

Every language SDK gives you clean, auto-escaping ways to render pages:
- **Real `.html` template files** (`views/single.html`) called from **any** language via `renderView("single.html", data)`
- **Real JSX / TSX components** (`<article><h1>{post.title}</h1></article>`) or auto-escaping ``html`...` `` in TypeScript & JavaScript
- **Real PHP templates** (`templates/single.php` with `<?= ... ?>`) in PHP
- **Go's native `html/template`** in Go
- **Clean declarative HTML builders** (`h.main(h.article(h.h1(title), ...))`) in Lua, Ruby, Python, and C#
- **Automatic `page(ctx, body)` shell** in every SDK — wraps `<head>`, `<title>`, `wp_head`, `body_class`, and `wp_footer` for you automatically!

---

## Pick the Style You Like Best

| Style | How it looks | Best when… |
|---|---|---|
| **1. HTML Files + Your Language** *(recommended)* | Keep real `.html` files in `views/` and call `renderView("single.html", data)` from TS/Python/PHP/Ruby/Lua/Go/Rust/C#. | You want syntax-highlighted HTML files + full logic in your language. |
| **2. Components / Native Templates** | JSX/TSX in TypeScript, `templates/single.php` in PHP, `html/template` in Go, or `h.article(...)` DSL in Lua/Ruby/Python. | You want everything in your language with zero template engine. |
| **3. Plain HTML Only** | Just `views/index.html`, `views/single.html`, and `assets/theme.css`. | You want zero build tools — just edit HTML & save. |

---

## 30-Second Quick Start

```bash
# Create a starter theme in ANY language (ts, js, python, php, ruby, lua, go, rust, csharp, c, zig, assemblyscript)
wprs create theme my-theme --lang ts

# Or a plain HTML-only theme (no build tools needed):
wprs create theme plain-theme

# Build & auto-rebuild on save:
wprs ext build wp-content/themes/my-theme
wprs dev wp-content/themes/my-theme

# Package as a WP-Admin uploadable .zip:
wprs package wp-content/themes/my-theme
```

---

## Style 1: Real HTML Files (`views/*.html`) + Any Language

Put clean HTML templates in `views/` (with layout inheritance and auto-escaping):

```html
<!-- views/layouts/base.html -->
<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <title>{% block title %}{{ site.name }}{% endblock %}</title>
  {{ wp_head | safe }}
</head>
<body class="{{ body_class }}">
  <main>{% block content %}{% endblock %}</main>
  {{ wp_footer | safe }}
</body>
</html>
```

```html
<!-- views/single.html -->
{% extends "layouts/base.html" %}
{% block title %}{{ post.title }} — {{ site.name }}{% endblock %}
{% block content %}
  <article>
    <h1>{{ post.title }}</h1>
    <p class="meta">{{ reading_time }} min read</p>
    <div class="content">{{ post.content | safe }}</div>
  </article>
{% endblock %}
```

Then from **any language**, compute whatever data you want and call `renderView`:

```ts
// TypeScript
app.addTemplateRenderer("single", ({ context }) =>
  host.renderView("single.html", {
    ...context,
    reading_time: Math.max(1, Math.round((context?.post?.content?.length ?? 0) / 1000)),
  }),
);
```

```lua
-- Lua
app:add_template_renderer("single", function(req)
  local data = req.context or {}
  data.reading_time = 3
  return wprs.host.render_view("single.html", data)
end)
```

*(Or use `addTemplateController("single", ...)` to just return `{ reading_time: 3 }` and let WPRS automatically render `views/single.html`!)*

---

## Style 2: Clean Code Themes (Zero String Concatenation!)

Every SDK includes `page(context, body)` (which handles `<!doctype html>`, `<title>`, `wp_head`, `body_class`, and `wp_footer`) plus idiomatic templating or component builders:

### TypeScript — JSX / TSX Components (`index.tsx`)
```tsx
import { App, h, page } from "./wprs";

function PostPage({ title, content }: { title: string; content: string }) {
  return (
    <main>
      <article class="post">
        <h1>{title}</h1>
        <div class="content" innerHTML={content} />
      </article>
    </main>
  );
}

const app = App.theme("my-theme", "My Theme", "1.0.0")
  .addTemplateRenderer("single", ({ context }) =>
    page(
      context,
      <PostPage
        title={context?.post?.title ?? ""}
        content={context?.post?.content ?? ""}
      />,
    ),
  );

export const { manifest, dispatch } = app.exports();
```

### TypeScript / JavaScript — Auto-Escaping ``html`...` `` Tagged Templates
```ts
import { App, html, page, raw } from "./wprs";

const app = App.theme("my-theme", "My Theme", "1.0.0")
  .addTemplateRenderer("single", ({ context }) =>
    page(
      context,
      html`
        <main>
          <article class="post">
            <h1>${context?.post?.title}</h1>
            <div class="content">${raw(context?.post?.content)}</div>
          </article>
        </main>
      `,
    ),
  );

export const { manifest, dispatch } = app.exports();
```
*(`${context?.post?.title}` is automatically HTML-escaped; `raw(...)` inserts trusted WordPress HTML.)*

### PHP — Real `.php` Template Files!
Write normal PHP templates in `templates/single.php`:

```php
<!-- templates/single.php -->
<main>
  <article class="post">
    <h1><?= WprsApp::e($post['title'] ?? '') ?></h1>
    <div class="content"><?= $post['content'] ?? '' ?></div>
  </article>
</main>
```

And render them from `theme.php`:

```php
<?php
declare(strict_types=1);
require_once __DIR__ . '/wprs.php';

$app = WprsApp::theme('my-theme', 'My Theme', '1.0.0');

$app->addTemplateRenderer('single', function (array $req): string {
    $ctx = $req['context'] ?? [];
    $body = WprsApp::renderTemplate(__DIR__ . '/templates/single.php', $ctx);
    return WprsApp::page($ctx, $body);
});

$app->run();
```

### Lua — Declarative HTML DSL (`wprs.html`)
```lua
local wprs = require("wprs")
local h = wprs.html

local app = wprs.App.theme("my-theme", "My Theme", "1.0.0")

app:add_template_renderer("single", function(req)
  local ctx = req.context or {}
  local post = ctx.post or {}
  return h.page(ctx,
    h.main(
      h.article({ class = "post" },
        h.h1(post.title),
        h.div({ class = "content" }, h.raw(post.content))
      )
    )
  )
end)

app:run()
```

### Ruby — Declarative Block DSL (`Wprs::Html`)
```ruby
# frozen_string_literal: true
require 'wprs'

h = Wprs::Html
app = Wprs::App.theme('my-theme', 'My Theme', '1.0.0')

app.add_template_renderer('single') do |req|
  ctx = req['context'] || {}
  post = ctx['post'] || {}
  h.page(ctx) do
    h.main do
      h.article(class: 'post') do
        [
          h.h1(post['title']),
          h.div(class: 'content') { h.raw(post['content']) }
        ]
      end
    end
  end
end

app.run
```

### Python — Declarative HTML Builder (`wprs.html`)
```python
import wprs

h = wprs.html
app = wprs.App.theme("my-theme", "My Theme", "1.0.0")

@app.template_renderer("single")
def render_single(req: dict):
    ctx = req.get("context") or {}
    post = ctx.get("post") or {}
    return h.page(
        ctx,
        h.main(
            h.article(
                {"class": "post"},
                h.h1(post.get("title")),
                h.div({"class": "content"}, h.raw(post.get("content"))),
            )
        ),
    )

WitWorld = app.to_wit_world()
```

### Go — Built-In `html/template` (`wprs.RenderTemplate`)
```go
package main

import wprs "github.com/cullenwebber/wprs/sdk/go"

const singleTmpl = `
<main>
  <article class="post">
    <h1>{{ .post.title }}</h1>
    <div class="content">{{ safe .post.content }}</div>
  </article>
</main>
`

func init() {
	app := wprs.NewTheme("my-theme", "My Theme", "1.0.0")
	app.AddTemplateRenderer("single", func(req map[string]any) (any, error) {
		ctx, _ := req["context"].(map[string]any)
		body, err := wprs.RenderTemplate(singleTmpl, ctx)
		if err != nil {
			return nil, err
		}
		return wprs.Page(ctx, body), nil
	})
	app.Export()
}

func main() {}
```

### Rust & C#
- **Rust:** Call `host::views::render("single.html", &req["context"])` (zero HTML strings in Rust), or use `maud` / `askama` crates.
- **C#:** Use `WprsHtml.Page(ctx, WprsHtml.El("main", WprsHtml.El("article", ...)))` or `WprsHost.RenderView("single.html", ctx)`.

---

## How WordPress Picks Your Template

Just like classic WordPress themes, WPRS checks from most specific to most general and runs the first match:

```text
single-product  ->  single-post  ->  single  ->  singular  ->  index  ->  *
```

Every renderer receives `req.context`:

| Field | What it gives you |
|---|---|
| `context.site` | Site info: `name`, `url`, `description` |
| `context.post` | Current post/page: `id`, `title`, `content`, `excerpt`, `permalink` |
| `context.posts` | Array of posts on home / archive / search pages |
| `context.wp_head` / `context.wp_footer` | Automatically injected by `page(context, body)` |
| `context.body_class` | Automatically applied to `<body>` by `page(context, body)` |
| `context.product` | WooCommerce product data on product pages |

*(And inside the exact same theme file, you can also register `addFilter`, `addAction`, `addRestRoute`, and `addShortcode` — just like `functions.php`!)*

---

## Folder Layout & `theme.toml`

```text
wp-content/themes/my-theme/
├── style.css            # Standard WordPress theme header (Theme Name, Version)
├── theme.toml           # Supports, menus, CSS/JS assets, permissions
├── index.ts             # (or theme.php + templates/*.php, app.py, theme.lua, theme.rb, main.go…)
├── theme.wasm           # Built by `wprs ext build` (not needed for HTML-only themes)
├── views/               # Real HTML templates (layouts/base.html, index.html, single.html)
├── assets/              # CSS/JS/images served at /wp-content/themes/my-theme/assets/
└── acf-json/            # Optional SCF / ACF field groups
```

Minimal `theme.toml`:

```toml
name = "My Theme"
slug = "my-theme"
version = "1.0.0"
supports = ["title-tag", "post-thumbnails", "woocommerce"]

[menus]
primary = "Primary Navigation"

[[styles]]
handle = "my-theme-main"
src = "assets/theme.css"
version = "1.0.0"

[permissions]
scf = true
commerce = true
```

---

## Need More Detail?
- **Writing Plugins:** [docs/writing-plugins.md](writing-plugins.md)
- **Full `views/*.html` & `theme.toml` Reference** (filters, menus, WooCommerce templates, SCF `acf-json`): [docs/drop-in-extensions.md](drop-in-extensions.md)
