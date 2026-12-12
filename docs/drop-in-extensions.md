# How to Create Your Own WPRS Themes and Plugins

WPRS lets you drop custom themes into `wp-content/themes/<slug>/` and custom plugins into `wp-content/plugins/<slug>/` on the official `wprs` binary. No server-side Rust toolchain is needed in production, and one-click WPRS updates never touch your extensions.

> **Want the super-simple Quick Start in any of the 12 supported languages?**
> - **[Writing WPRS Plugins in Any Language](writing-plugins.md)**
> - **[Writing WPRS Themes in Any Language](writing-themes.md)**

## One workflow for both kinds

From the site root, run `wprs create plugin my-plugin --lang ts` or
`wprs create theme my-theme --lang ts`. Omit `--lang` for a Rust WASM plugin
or a template-only theme. An explicit `--lang rust` produces WASM for either.
`wprs new` remains the native Rust workflow. `wprs build` builds the site.

From either generated directory:

1. `wprs dev` builds and watches a **trusted local project**. Keep `wprs serve`
   running separately; refresh the page after edits. This is not browser live reload.
2. `wprs ext build` rebuilds once; `wprs ext check` validates without building.
3. `wprs package` checks the current artifact and writes the upload ZIP. Rebuild
   after changing compiled sources. Build commands can run local shell commands.

Both starters include `views/components/heading.html`. Reuse it with
`{% with title = "Welcome" %}{% include "components/heading.html" %}{% endwith %}`.
Components are local to each extension. Add another HTML file under that folder
without registering it or recompiling a guest.

Use [batched post metadata](batch-api.md) for lists. Administrators with
`manage_options` can open **Tools → WASM Performance** when a WASM extension
is active. Calls, errors and elapsed time include host work and failed calls;
they are local to this server process and reset on module reload or restart.
This is not per-request SQL or memory profiling. For existing PHP sources,
see [WordPress compatibility](php-compat.md).

## Prerequisites (for `.wasm` logic only)

Pure template themes (MiniJinja + `theme.toml` + CSS/JS) need **zero** build tools.

Drop-in `.wasm` plugins and themes can be written in **12 languages** (`rust`, `go`, `js`, `ts`, `python`, `php`, `ruby`, `lua`, `csharp`, `c`, `zig`, `assemblyscript`) via `wprs create plugin|theme <slug> --lang <lang>`.

If your theme or plugin uses Rust, install the WASM target once on your dev machine:

```bash
rustup target add wasm32-unknown-unknown
```

---

## Part 1: Create a Custom Theme

### 1. Scaffold a theme

For a fast template-only theme (no WASM needed):

```bash
wprs create theme my-theme --root /path/to/site
```

For a heavy theme with custom business logic (e.g. custom WooCommerce product types, payment gateways, controllers, or REST APIs):

```bash
wprs create theme my-store --lang rust --root /path/to/site
```

### 2. Folder layout

```text
wp-content/themes/my-store/
  style.css             # Standard WordPress theme header
  theme.toml            # Manifest: CPTs, taxonomies, menus, assets, permissions
  views/
    layouts/base.html   # Base HTML layout ({{ wp_head|safe }}, {{ wp_footer|safe }})
    index.html          # WordPress template hierarchy (front-page, single, page, archive, 404...)
    single-product.html # WooCommerce or CPT templates
  assets/
    theme.css           # Static CSS / JS served directly by WPRS
  acf-json/             # Optional SCF / ACF field groups
  src/lib.rs            # Optional Rust logic (only with --wasm)
  theme.wasm            # Compiled output from `wprs ext build`
```

### 3. Configure `theme.toml`

Declare post types, taxonomies, menus, theme supports, and CSS/JS assets with zero code:

```toml
name = "My Store"
slug = "my-store"
version = "1.0.0"
description = "Fast drop-in WPRS theme"
supports = ["title-tag", "post-thumbnails", "woocommerce"]

[menus]
primary = "Primary Navigation"
footer = "Footer Navigation"

[[post_types]]
slug = "workshop"
label = "Workshops"
public = true
has_archive = true
show_in_rest = true

[[taxonomies]]
slug = "workshop_topic"
label = "Topics"
post_types = ["workshop"]
hierarchical = true

[[styles]]
handle = "my-store-main"
src = "assets/theme.css"
version = "1.0.0"

[[scripts]]
handle = "my-store-app"
src = "assets/app.js"
in_footer = true
defer = true

[permissions]
commerce = true
scf = true
mail = false
http_hosts = []
```

### 4. Write MiniJinja templates (`views/*.html` or `views/*.jinja`)

Templates use native MiniJinja (Jinja2) syntax and render directly in Rust (microsecond latency, hot-reloaded on save). Set `views_dir` in `theme.toml` if your templates live in a folder other than `views/`.

Legacy PHP ACF Pro Flexible Content, Repeater, and Group post meta rows are automatically rehydrated into structured JSON arrays/objects for `host::scf::get_field` / `get_field()`.

```jinja2
{% extends "layouts/base.html" %}

{% block content %}
  <article class="{{ body_class }}">
    <h1>{{ post.title }}</h1>
    <div class="entry-content">
      {{ post.content|wpautop|safe }}
    </div>
    {% if product %}
      <p class="price">{{ product.price_cents|money("AUD") }}</p>
    {% endif %}
  </article>
{% endblock %}
```

Built-in filters & helpers include:
- **Filters:** `money`, `wpautop`, `strip_tags`, `date_format`, `slugify`, `truncate_words`, `truncate`, `json_encode`, `spaceless`, `shortcodes`, plus standard MiniJinja filters (`escape`, `safe`, `lower`, `upper`, `default`, `length`, `join`)
- **Functions:** `get_image(...)`, `get_field(...)`, `current_date(...)`, `__(text, domain)`, `_e(text, domain)`

Available template variables:
- `document_title`, `site` (`name`, `description`, `url`), `theme` (`slug`, `name`, `version`, `uri`)
- `post`, `posts`, `product`, `current_user`, `query` (`is_home`, `is_singular`, `is_archive`, `is_404`, `found_posts`)
- `body_class`, `wp_head`, `wp_footer` (filtered through `body_class`, `document_title_parts`, `the_title`, `the_content`, and `wp_head` / `wp_footer` actions)

### 5. Add a template controller (`src/lib.rs`, optional `--wasm`)

Enrich any template's context before rendering:

```rust
use wprs_guest::prelude::*;

wprs_theme!("my-store", "My Store", "1.0.0", register);

fn register(app: &mut App) {
    app.add_template_controller("single-product.html", |req| {
        let post_id = req["context"]["post"]["id"].as_i64().unwrap_or(0);
        let subtitle = host::scf::get_field(post_id, "subtitle").unwrap_or(Value::Null);
        Ok(json!({ "subtitle": subtitle }))
    });
}
```

### 6. Build, package, and activate

```bash
wprs ext build wp-content/themes/my-store   # only needed if you have src/lib.rs
wprs ext check wp-content/themes/my-store   # validates TOML, views, and WASM
wprs dev wp-content/themes/my-store          # auto-rebuilds on file changes
wprs package wp-content/themes/my-store     # creates distributable my-store-wprs.zip
```

Install a packaged `.zip` via **WP-Admin -> Appearance -> Themes -> Add New -> Upload Theme**, or activate directly in **WP-Admin -> Appearance -> Themes** or via CLI:

```bash
wprs wp theme activate my-store
```

---

## Part 2: Create a Custom Plugin

### 1. Scaffold a plugin

```bash
wprs create plugin my-plugin --root /path/to/site
```

### 2. Folder layout

```text
wp-content/plugins/my-plugin/
  plugin.toml       # Metadata, permissions, declarative CPTs/assets
  src/lib.rs        # Rust plugin code using `wprs-guest`
  Cargo.toml        # Depends on `wprs-guest` + `serde_json`
  views/            # Optional MiniJinja templates for admin pages & shortcodes
  assets/           # Optional static JS/CSS (React/Vue admin SPAs, widgets)
  plugin.wasm       # Built artifact (drop this folder onto any WPRS server)
```

### 3. Declare permissions in `plugin.toml`

Every plugin runs inside a sandboxed Wasmtime instance with least-privilege permissions:

```toml
name = "My Plugin"
slug = "my-plugin"
version = "1.0.0"
description = "Custom WordPress + Commerce plugin"

[permissions]
sql = true                              # Parameterized SQL queries & custom tables
commerce = true                         # Commerce products, orders, cart, coupons
scf = true                              # SCF / ACF field reads & writes
media = false                           # In-place image optimization / resizing
mail = false                            # wp_mail sending
http_hosts = ["api.openai.com"]         # Explicit outbound HTTPS allowlist (SSRF-safe)
max_memory_mb = 32                      # Per-call linear memory cap
max_fuel = 50000000                     # Per-call CPU instruction cap
```

### 4. Register hooks, blocks, REST routes, admin pages, and Commerce extensions

```rust
use wprs_guest::prelude::*;

wprs_plugin!("my-plugin", "My Plugin", "1.0.0", register);

fn register(app: &mut App) {
    // Lifecycle: runs once when activated in wp-admin/plugins.php
    app.on_activate(|_| {
        host::db::execute(
            "CREATE TABLE IF NOT EXISTS {prefix}my_items (id INTEGER PRIMARY KEY, title TEXT NOT NULL)",
            &[],
        )?;
        Ok(json!(true))
    });

    // Actions & filters (zero overhead for hooks you do not subscribe to)
    app.add_action("wp_head", 10, |_| {
        host::head::add_head_html(r#"<meta name="generator-ext" content="my-plugin" />"#);
        Ok(Value::Null)
    });
    app.add_filter("the_content", 10, |req| {
        let html = req["value"].as_str().unwrap_or("");
        Ok(json!(format!("{html}\n<!-- enhanced by my-plugin -->")))
    });

    // Shortcodes & dynamic Gutenberg blocks
    app.add_shortcode("badge", |req| {
        let text = req["attrs"]["text"].as_str().unwrap_or("New");
        Ok(json!(format!("<span class='badge'>{text}</span>")))
    });
    app.add_dynamic_block("my-plugin/callout", "Callout", |req| {
        let title = req["attrs"]["title"].as_str().unwrap_or("Heads up");
        Ok(json!(format!("<div class='callout'><strong>{title}</strong></div>")))
    });
    app.add_block_binding("my-plugin/field", "My Field", |req| {
        let post_id = req["context"]["postId"].as_i64().unwrap_or(0);
        let key = req["args"]["key"].as_str().unwrap_or("");
        Ok(json!(host::posts::get_meta(post_id, key)))
    });

    // REST API, SSE streaming, AJAX, and custom REST post fields
    app.add_rest_route("my-plugin/v1", "/ping", &["GET"], |_| {
        RestResponse::json(200, &json!({ "ok": true }))
    });
    app.add_sse_route("my-plugin/v1", "/chat", &["POST"], |_| {
        host::sse::send(Some("token"), r#"{"text":"Hello!"}"#)?;
        RestResponse::sse_done()
    });
    app.add_ajax_action("my_ajax_save", false, |req| {
        RestResponse::json(200, &json!({ "saved": req["params"] }))
    });
    app.add_rest_post_field(
        "reading_time",
        &["post"],
        |req| {
            let id = req["post_id"].as_i64().unwrap_or(0);
            let words = host::posts::get(id)?
                .and_then(|p| p["content"].as_str().map(|s| s.split_whitespace().count()))
                .unwrap_or(0);
            Ok(json!((words / 200).max(1)))
        },
        None,
    );

    // Frontend routes (custom pages, XML sitemaps, 301/302 redirects)
    app.add_frontend_route("/go/", |req| {
        let path = req["path"].as_str().unwrap_or("");
        if path == "/go/docs" {
            return FrontendResponse::redirect(301, "/documentation/");
        }
        Ok(Value::Null) // return Null to pass through to WordPress
    });

    // WP-Admin pages, rich SPA pages, CSV downloads, notices, and meta boxes
    app.add_admin_page("my-plugin", "My Plugin", "My Plugin", "manage_options", |req| {
        if req["query"]["export"].as_str() == Some("csv") {
            return AdminPageResponse::download("text/csv", "items.csv", "id,title\n1,Hello\n");
        }
        AdminPageResponse::html("My Plugin", "<div class='wrap'><h1>My Plugin</h1></div>")
    });
    app.add_meta_box(
        "my_seo_box",
        "SEO Settings",
        &["post", "page"],
        |req| {
            let id = req["id"].as_i64().unwrap_or(0);
            let desc = host::posts::get_meta(id, "_my_desc").unwrap_or_default();
            Ok(json!(format!("<input name='my_desc' value='{desc}' class='widefat' />")))
        },
        Some(|req| {
            let id = req["post_id"].as_i64().unwrap_or(0);
            if let Some(val) = req["fields"]["my_desc"].as_str() {
                host::posts::update_meta(id, "_my_desc", val)?;
            }
            Ok(Value::Null)
        }),
    );

    // Cron tasks and custom `wprs wp <name>` CLI subcommands
    app.add_cron_task("my_plugin_sync", 3600, |_| Ok(json!(true)));
    app.add_cli_command("my-plugin", "Run My Plugin maintenance", |_| {
        Ok(json!("Maintenance complete\n"))
    });

    // WooCommerce / WPRS Commerce extensions
    app.register_product_type("course", "Course");
    app.add_filter("woocommerce_product_get_price", 10, |req| {
        let cents = req["value"].as_i64().unwrap_or(0);
        Ok(json!(cents)) // return modified cents for member/dynamic pricing
    });
    app.add_action("woocommerce_cart_calculate_fees", 10, |_| {
        host::commerce::add_cart_fee("Handling Fee", 250, true)?;
        Ok(Value::Null)
    });
    app.register_shipping_provider("express", "Express Courier", |_| {
        Ok(json!([ShippingRate::new("express:next_day", "Next Day Express", 1495, "1-day delivery")]))
    });
    app.register_tax_provider("au-gst", "AU GST (10%)", |req| {
        let subtotal = req["subtotal_cents"].as_i64().unwrap_or(0);
        Ok(json!({ "tax_cents": (subtotal * 10 + 50) / 100, "label": "GST (10%)" }))
    });
    app.register_payment_gateway(
        "custom_pay",
        "Custom Pay",
        "Pay securely with Custom Pay",
        &["products", "refunds"],
        |req| PaymentResult::paid(format!("tx_{}", req["id"]), "Captured via Custom Pay"),
        Some(|req| RefundResult::ok(format!("rf_{}", req["order"]["id"]), "Refunded")),
    );

    // Storefront HTML injection hooks (filter returning appended HTML)
    // Available: woocommerce_before_add_to_cart_button_html,
    //            woocommerce_after_order_notes_html,
    //            woocommerce_thankyou_html,
    //            woocommerce_view_order_html
    app.add_filter("woocommerce_before_add_to_cart_button_html", 10, |req| {
        let html = req["value"].as_str().unwrap_or("");
        Ok(json!(format!("{html}<p class='notice'>Ships same day</p>")))
    });
}
```

### 5. Build, check, package, and deploy

```bash
wprs ext build wp-content/plugins/my-plugin
wprs ext check wp-content/plugins/my-plugin
wprs dev wp-content/plugins/my-plugin
wprs package wp-content/plugins/my-plugin   # outputs my-plugin-wprs.zip
```

Deploy either by:
1. Uploading `my-plugin.zip` in **WP-Admin -> Plugins -> Add New -> Upload Plugin** (validates manifest, WASM ABI, and views in staging before installing, persists the package in the database so it survives ephemeral container restarts on Cloudflare Containers / Vercel / Docker, and offers one-click activation).
2. Copying the folder (`plugin.toml`, `plugin.wasm`, `views/`, `assets/`) into `wp-content/plugins/my-plugin/` and activating in **WP-Admin -> Plugins** (or `wprs wp plugin activate my-plugin`).

WPRS AOT-compiles `.wasm` modules once to disk (`.cwasm`) on first load for near-native speed. Cross-plugin hooks (`host::hooks::do_action` / `apply_filters`) are guarded against infinite recursion (`MAX_DISPATCH_DEPTH = 16`).

---

## Host API Quick Reference (`wprs_guest::host`)

| Module | Functions |
| :--- | :--- |
| `host::auth` | `site_url`, `admin_url`, `current_user`, `current_user_can`, `client_ip`, `create_nonce`, `verify_nonce` |
| `host::options` | `get`, `update`, `delete`, `get_transient`, `set_transient`, `delete_transient` |
| `host::db` | `query(sql, params)`, `execute(sql, params)` (`{prefix}` auto-substituted; returns `affected_rows` + `last_insert_id`) |
| `host::posts` | `get`, `query`, `insert`, `update`, `delete`, `get_meta`, `get_meta_batch`, `update_meta`, `delete_meta`, `get_terms` |
| `host::users` | `get`, `query`, `create`, `update`, `get_meta`, `update_meta`, `ensure_role` |
| `host::media` | `get`, `list`, `get_info`, `optimize_image` (requires `permissions.media = true`) |
| `host::comments` | `query`, `insert`, `update_status` |
| `host::cache` | `get`, `set`, `delete`, `flush_page_cache` |
| `host::scf` | `get_field`, `get_fields`, `update_field`, `get_user_field`, `get_term_field`, `get_option_field` (auto-rehydrates legacy PHP ACF Flexible Content / Repeater / Group meta) |
| `host::commerce` | `get_product`, `list_products`, `create_product`, `update_product`, `get_order`, `list_orders`, `list_coupons`, `update_order_status`, `add_order_note`, `get_cart`, `add_cart_fee` |
| `host::http` | `request`, `get`, `post_json` (allowlisted hosts only) |
| `host::mail` | `send` |
| `host::views` | `render(template, context)` (native MiniJinja) |
| `host::assets` | `enqueue_script`, `enqueue_style` |
| `host::head` | `add_head_html`, `add_footer_html` (injects into all themes) |
| `host::admin` | `add_notice`, `add_head` |
| `host::hooks` | `do_action`, `apply_filters` (supports WASM-to-WASM hooks with depth limit 16) |
| `host::sse` | `send(event, data)` |
| `host::log` | `info`, `warn`, `error` |
