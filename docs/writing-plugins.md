# Writing WPRS Plugins in Any Language

*(Looking to build a **theme** instead? See [Writing WPRS Themes](writing-themes.md).)*

[Shared components, development and profiling](drop-in-extensions.md#one-workflow-for-both-kinds) · [Import a PHP plugin](php-compat.md) · [Batch metadata](batch-api.md)

You can write WPRS plugins in **12 languages**:

> **TypeScript**, **JavaScript**, **Python**, **PHP**, **Ruby**, **Lua**, **Go**, **Rust**, **C#**, **C**, **Zig**, and **AssemblyScript**

Every language uses the **exact same 3 commands** and plugs into the **exact same WordPress hooks, filters, REST API, shortcodes, blocks, SCF, and Commerce bus** — a Python plugin, a PHP plugin, and a TypeScript plugin all work together seamlessly on the same request.

---

## 30-Second Quick Start

Pick your language (`ts`, `js`, `python`, `php`, `ruby`, `lua`, `go`, `rust`, `csharp`, `c`, `zig`, `assemblyscript`):

```bash
# 1. Create a starter plugin (includes the SDK + working example)
wprs create plugin my-plugin --lang ts

# 2. Edit the 1 code file it created (index.ts, plugin.php, app.py, main.go, ...)

# 3. Build it — or use `watch` to auto-rebuild every time you save
wprs ext build wp-content/plugins/my-plugin
wprs dev wp-content/plugins/my-plugin
```

### Upload to Any WPRS Site (`.zip`)
```bash
wprs package wp-content/plugins/my-plugin
# -> produces my-plugin.zip ready for WP-Admin -> Plugins -> Add New -> Upload
```

---

## How a Plugin Works (3 Lines)

1. **Create an app:** `App.plugin("my-plugin", "My Plugin", "1.0.0")`.
2. **Register callbacks** for whatever WordPress events you want (`addFilter`, `addAction`, `addRestRoute`, `addShortcode`, `addAdminPage`, etc.).
3. **Call WordPress back** from inside any callback (`doAction`, `applyFilters`, `getOption`, `updateOption`, `getPost`, `dbQuery`, etc.).

Hooks you don't register cost **zero** overhead.

---

## Examples in Your Language

Here is the **exact same simple plugin** (a `the_title` filter that fires a WordPress action, a `GET /wp-json/my-plugin/v1/hello` REST endpoint, and a `[my_badge]` shortcode):

### TypeScript (`index.ts`)
```ts
import { App, host, restJson } from "./wprs";

const app = App.plugin("my-plugin", "My Plugin", "1.0.0")
  .addFilter<string>("the_title", 10, (req) => {
    host.doAction("my_plugin_saw_title", req.value);
    return `${req.value} ★`;
  })
  .addRestRoute("my-plugin/v1", "/hello", ["GET"], () => {
    const count = Number(host.getOption("my_plugin_hits") ?? "0") + 1;
    host.updateOption("my_plugin_hits", String(count));
    return restJson(200, { hello: "world", hits: count });
  })
  .addShortcode("my_badge", (req) => `<span>${req.attrs?.label ?? "Hi"}</span>`);

export const { manifest, dispatch } = app.exports();
```

### JavaScript (`index.js`)
```js
import { App, host, restJson } from "./wprs.js";

const app = App.plugin("my-plugin", "My Plugin", "1.0.0")
  .addFilter("the_title", 10, (req) => {
    host.doAction("my_plugin_saw_title", req.value);
    return `${req.value} ★`;
  })
  .addRestRoute("my-plugin/v1", "/hello", ["GET"], () =>
    restJson(200, { hello: "world" })
  )
  .addShortcode("my_badge", (req) => `<span>${req.attrs?.label || "Hi"}</span>`);

export const { manifest, dispatch } = app.exports();
```

### Python (`app.py`)
```python
import wprs

app = wprs.App.plugin("my-plugin", "My Plugin", "1.0.0")

@app.filter("the_title", priority=10)
def filter_title(req: dict):
    wprs.do_action("my_plugin_saw_title", req.get("value"))
    return f"{req.get('value', '')} ★"

@app.rest_route("my-plugin/v1", "/hello", ["GET"])
def hello(_req: dict):
    return wprs.rest_json(200, {"hello": "world"})

@app.shortcode("my_badge")
def badge(req: dict):
    label = (req.get("attrs") or {}).get("label", "Hi")
    return f"<span>{label}</span>"

WitWorld = app.to_wit_world()
```

### PHP (`plugin.php`)
```php
<?php
declare(strict_types=1);
require_once __DIR__ . '/wprs.php';

$app = WprsApp::plugin('my-plugin', 'My Plugin', '1.0.0');

$app->addFilter('the_title', 10, function (array $req): string {
    $title = (string) ($req['value'] ?? '');
    WprsHost::doAction('my_plugin_saw_title', $title);
    return $title . ' ★';
});

$app->addRestRoute('my-plugin/v1', '/hello', ['GET'], function (array $req): array {
    return WprsApp::restJson(200, ['hello' => 'world']);
});

$app->addShortcode('my_badge', function (array $req): string {
    $label = htmlspecialchars((string) ($req['attrs']['label'] ?? 'Hi'), ENT_QUOTES, 'UTF-8');
    return "<span>{$label}</span>";
});

$app->run();
```

### Ruby (`plugin.rb`)
```ruby
# frozen_string_literal: true
require 'wprs'

app = Wprs::App.plugin('my-plugin', 'My Plugin', '1.0.0')

app.add_filter('the_title', 10) do |req|
  Wprs::Host.do_action('my_plugin_saw_title', req['value'])
  "#{req['value']} ★"
end

app.add_rest_route('my-plugin/v1', '/hello', ['GET']) do |_req|
  Wprs::App.rest_json(200, { 'hello' => 'world' })
end

app.add_shortcode('my_badge') do |req|
  label = (req['attrs'] || {})['label'] || 'Hi'
  "<span>#{label}</span>"
end

app.run
```

### Lua (`plugin.lua`)
```lua
local wprs = require("wprs")

local app = wprs.App.plugin("my-plugin", "My Plugin", "1.0.0")

app:add_filter("the_title", 10, function(req)
  wprs.host.do_action("my_plugin_saw_title", req.value)
  return tostring(req.value or "") .. " ★"
end)

app:add_rest_route("my-plugin/v1", "/hello", { "GET" }, function(_req)
  return wprs.rest_json(200, { hello = "world" })
end)

app:add_shortcode("my_badge", function(req)
  local label = (req.attrs and req.attrs.label) or "Hi"
  return "<span>" .. tostring(label) .. "</span>"
end)

app:run()
```

### Go (`main.go`)
```go
package main

import wprs "github.com/cullenwebber/wprs/sdk/go"

func init() {
	app := wprs.NewPlugin("my-plugin", "My Plugin", "1.0.0")

	app.AddFilter("the_title", 10, func(req map[string]any) (any, error) {
		title, _ := req["value"].(string)
		_ = wprs.DoAction("my_plugin_saw_title", title)
		return title + " ★", nil
	})

	app.AddRestRoute("my-plugin/v1", "/hello", []string{"GET"}, func(_ map[string]any) (any, error) {
		return wprs.RestJSON(200, map[string]any{"hello": "world"}), nil
	})

	app.Export()
}

func main() {}
```

### Rust (`src/lib.rs`)
```rust
use wprs_guest::prelude::*;

wprs_plugin!("my-plugin", "My Plugin", "1.0.0", register);

fn register(app: &mut App) {
    app.add_filter("the_title", 10, |req| {
        let title = req["value"].as_str().unwrap_or("");
        let _ = host::hooks::do_action("my_plugin_saw_title", &[json!(title)]);
        Ok(json!(format!("{title} ★")))
    });
    app.add_rest_route("my-plugin/v1", "/hello", &["GET"], |_| {
        RestResponse::json(200, &json!({ "hello": "world" }))
    });
}
```

<details>
<summary><strong>More languages: C# (.NET), C, Zig, AssemblyScript</strong></summary>

#### C# / .NET (`Plugin.cs`)
```csharp
using System.Text.Json.Nodes;
using Wprs;

namespace PluginWorld;

public class PluginWorldImpl : IPluginWorld
{
    private static readonly WprsApp App = BuildApp();

    private static WprsApp BuildApp()
    {
        WprsHost.RawHostCall = PluginWorld.wit.imports.wprs.extension.v1_0_0.HostInterop.HostCall;
        return WprsApp.Plugin("my-plugin", "My Plugin", "1.0.0")
            .AddFilter("the_title", 10, req =>
            {
                var title = req["value"]?.GetValue<string>() ?? "";
                WprsHost.DoAction("my_plugin_saw_title", title);
                return JsonValue.Create($"{title} ★");
            })
            .AddRestRoute("my-plugin/v1", "/hello", new[] { "GET" }, _ =>
                WprsApp.RestJson(200, new JsonObject { ["hello"] = "world" }));
    }

    public static string Manifest() => App.ManifestJson();
    public static string Dispatch(string requestJson) => App.DispatchJson(requestJson);
}
```

#### C, Zig, AssemblyScript
Run `wprs create plugin my-plugin --lang c` (or `--lang zig` / `--lang assemblyscript`) to generate a complete working starter with `sdk/c/wprs_guest.h`, `sdk/zig/wprs.zig`, or `sdk/assemblyscript/wprs.ts`.

</details>

---

## Plugin Cheat Sheet

### What WordPress Can Call in Your Plugin

| I want to… | Register with | What you return |
|---|---|---|
| Modify a value (title, content, price…) | `addFilter("the_title", 10, fn)` | The modified value |
| Run code when an event fires | `addAction("save_post", 10, fn)` | Nothing / `null` |
| Add a REST API endpoint | `addRestRoute("my/v1", "/ping", ["GET"], fn)` | `restJson(200, { ... })` |
| Add a `[shortcode]` | `addShortcode("my_tag", fn)` | HTML string |
| Add a WP-Admin page | `addAdminPage("slug", "Title", "Menu", "manage_options", fn)` | `adminHtml("Title", "<p>...</p>")` |
| Run code on activate / deactivate | `onActivate(fn)` / `onDeactivate(fn)` | Nothing / `null` |

### What Your Plugin Can Call in WordPress

| I want to… | Host call | Permission in `plugin.toml` |
|---|---|---|
| Fire a hook for other plugins | `doAction("my_event", arg1, ...)` | Always allowed |
| Run a filter chain across all plugins | `applyFilters("my_filter", val, ...)` | Always allowed |
| Read/save your own settings (`<slug>_*`) | `getOption` / `updateOption` | Always allowed (other options need `options = true`) |
| Read or query posts | `getPost(id)` / `queryPosts({...})` | Always allowed |
| Write a log message | `log("info", "hello")` | Always allowed |
| Query or update SQL tables | `dbQuery(sql, params)` / `dbExecute(...)` | `sql = true` |
| Read/write SCF / ACF custom fields | `scfGetField(postId, name)` | `scf = true` |
| Read/list WooCommerce products | `commerceGetProduct(id)` | `commerce = true` |
| Render a MiniJinja view file (`views/*.html`) | `renderView("admin.html", {...})` | Always allowed |
| Call an external HTTPS API | `httpRequest("GET", "https://...", ...)` | `http_hosts = ["api.example.com"]` |
| Stream Server-Sent Events (SSE / AI chat) | `sseEmit("token", "...")` | Always allowed |

---

## Folder Layout & `plugin.toml`

`wprs create plugin` creates this for you — you only need to touch your code file and `plugin.toml`:

```text
wp-content/plugins/my-plugin/
├── plugin.toml          # Name, version, permissions, optional CSS/JS & custom post types
├── index.ts             # (or plugin.php, app.py, main.go, plugin.rb, plugin.lua, src/lib.rs…)
├── plugin.wasm          # Built automatically by `wprs ext build`
├── views/               # Optional MiniJinja HTML partials for admin pages / shortcodes
└── assets/              # Optional CSS/JS/images served at /wp-content/plugins/my-plugin/assets/
```

Minimal `plugin.toml`:

```toml
name = "My Plugin"
slug = "my-plugin"
version = "1.0.0"

[permissions]
sql = false
options = false
commerce = false
scf = false
mail = false
http_hosts = []          # e.g. ["api.stripe.com"]
```

---

<details>
<summary><strong>Under the Hood: All 12 Languages, Live Benchmarks, Build Commands & Sandbox</strong></summary>

### Verified 11-Language Live Benchmark (+ C# .NET SDK)

All 11 WASM binaries below were built (or run via stock WASI interpreters) and chained on the same `the_title` filter (`Hello -> [Rust] -> [Zig] -> [AssemblyScript] -> [C] -> [Go] -> [JS] -> [TypeScript] -> [Python] -> [PHP 8.2] -> [Ruby 3.2] -> [Lua 5.4]`):

| Language | `--lang` | Runtime Model | `.wasm` Size | Cold | Warm |
|---|---|---|---:|---:|---:|
| **Zig** | `zig` | Core `wasm32` | 3 KB | 0.02 ms | **< 0.01 ms** |
| **AssemblyScript** | `assemblyscript` | Core `wasm32` | 8 KB | 0.02 ms | **< 0.01 ms** |
| **Rust** | `rust` | Core `wasm32` | 80 KB | 0.05 ms | **0.01 ms** |
| **C / C++** | `c` | WASI 0.1 reactor | 914 KB | 0.04 ms | **< 0.01 ms** |
| **Go** (1.24+) | `go` | WASI 0.1 reactor | 4.3 MB | 0.77 ms | **0.04 ms** |
| **JavaScript** | `js` | Component (WASI 0.2) | 11 MB | 1.34 ms | **0.05 ms** |
| **TypeScript** | `ts` | Component (WASI 0.2) | 11 MB | 1.30 ms | **0.05 ms** |
| **Python** | `python` | Component (WASI 0.2) | 18 MB | 1.49 ms | **0.03 ms** |
| **Lua 5.4** | `lua` | WASI 0.1 script | **302 KB** | 0.69 ms | **0.64 ms** |
| **PHP 8.2** | `php` | WASI 0.1 script | 6.1 MB | 2.31 ms | **2.16 ms** |
| **Ruby 3.2** | `ruby` | WASI 0.1 script | 8.0 MB | 14.60 ms | **13.91 ms** |
| **C# / .NET** | `csharp` | Component (WASI 0.2) | NativeAOT | *(SDK verified; NativeAOT-LLVM WASI targets .NET 10 Linux/Win x64)* |

### Exact Build Commands (Auto-Configured in `[build]` by `wprs create`)

| Language | SDK | Build Command |
|---|---|---|
| **Rust** | `crates/wprs-guest` | `cargo build --target wasm32-unknown-unknown --release` |
| **Go** | `sdk/go/wprs.go` | `GOOS=wasip1 GOARCH=wasm go build -buildmode=c-shared -o plugin.wasm .` |
| **JavaScript** | `sdk/js/wprs.js` | `npx componentize-js index.js --wit ./wit --world-name plugin --disable http fetch-event -o plugin.wasm` |
| **TypeScript** | `sdk/ts/wprs.ts` | `npx --yes esbuild index.ts --bundle --format=esm --external:wprs:extension/host@1.0.0 --outfile=dist/bundle.js && npx componentize-js dist/bundle.js --wit ./wit --world-name plugin --disable http fetch-event -o plugin.wasm` |
| **Python** | `sdk/python/wprs.py` | `componentize-py -d ./wit -w plugin componentize app -o plugin.wasm` |
| **C# / .NET** | `sdk/csharp/Wprs.cs` | `dotnet build -c Release && cp bin/Release/net10.0/wasi-wasm/native/<slug>.wasm plugin.wasm` |
| **Lua 5.4** | `sdk/lua/wprs.lua` | Set `entry = "plugin.lua"` + bundle WASI `lua.wasm` (`wasi-sdk` with `-mexception-handling -mllvm -wasm-enable-sjlj -mllvm -wasm-use-legacy-eh=false`) |
| **PHP 8.2** | `sdk/php/wprs.php` | Set `entry = "plugin.php"` + bundle `php-cgi-8.2.6-slim.wasm` as `plugin.wasm` |
| **Ruby 3.2** | `sdk/ruby/wprs.rb` | Set `entry = "plugin.rb"` + `max_memory_mb = 96` + bundle `ruby-3.2.2-slim.wasm` as `plugin.wasm` |
| **C / C++** | `sdk/c/wprs_guest.h` | `zig cc -target wasm32-wasi -O2 -mexec-model=reactor -o plugin.wasm plugin.c` |
| **Zig** | `sdk/zig/wprs.zig` | `zig build-exe -target wasm32-wasi -O ReleaseSmall -fno-entry --export=wprs_alloc --export=wprs_free --export=wprs_manifest --export=wprs_dispatch -femit-bin=plugin.wasm src/main.zig` |
| **AssemblyScript** | `sdk/assemblyscript/wprs.ts` | `npx -p assemblyscript asc assembly/index.ts -O --outFile plugin.wasm` |

### Sandbox Guarantees
- **Host filesystem:** Blocked (`EBADF` on reactors; read-only in-memory `/wprs` only on script interpreters).
- **Host env vars & raw sockets:** Blocked (`ENOSYS`; outbound HTTPS requires `permissions.http_hosts`).
- **Panics, `exit`, infinite loops:** Isolated per call via Wasmtime fuel & memory limits; poisoned warm instances are immediately evicted.
- **Full technical reference** (blocks, block bindings, cron, CLI commands, Commerce gateways, raw WIT/ABI): see [docs/drop-in-extensions.md](drop-in-extensions.md) and [wit/wprs.wit](../wit/wprs.wit).

</details>
