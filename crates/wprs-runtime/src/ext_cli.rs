//! Developer CLI for scaffolding, building, and validating drop-in WPRS
//! plugins and themes (`wprs ext new`, `wprs ext build`, `wprs ext check`).

use clap::{Subcommand, ValueEnum};
use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

#[derive(Subcommand)]
pub enum ExtCommand {
    /// Scaffold a new drop-in plugin or theme ready for `wprs ext build`.
    New {
        #[command(subcommand)]
        kind: ExtNewKind,
    },
    /// Compile a drop-in WASM plugin or theme (`wasm32-unknown-unknown --release`),
    /// copy `<slug>.wasm` into `plugin.wasm` / `theme.wasm`, and validate it.
    Build {
        /// Path to the extension directory (defaults to current directory).
        #[arg(default_value = ".")]
        dir: PathBuf,
    },
    /// Validate `plugin.toml` / `theme.toml`, compile all MiniJinja views,
    /// and verify `plugin.wasm` / `theme.wasm` loads cleanly in Wasmtime.
    Check {
        /// Path to the extension directory (defaults to current directory).
        #[arg(default_value = ".")]
        dir: PathBuf,
    },
    /// Build (if needed), validate, and package a drop-in plugin or theme into a
    /// distributable `.zip` ready for WP-Admin upload (`Plugins -> Add New -> Upload`).
    Package {
        /// Path to the extension directory (defaults to current directory).
        #[arg(default_value = ".")]
        dir: PathBuf,
        /// Output `.zip` path (defaults to `<slug>.zip` in the current directory).
        #[arg(long, short)]
        out: Option<PathBuf>,
    },
    /// Watch source files and MiniJinja templates, rebuilding `plugin.wasm`/`theme.wasm`
    /// automatically on save so `wprs serve` hot-reloads on the next request.
    Watch {
        /// Path to the extension directory (defaults to current directory).
        #[arg(default_value = ".")]
        dir: PathBuf,
        /// Poll interval in milliseconds (default 500ms).
        #[arg(long, default_value_t = 500)]
        interval_ms: u64,
    },
}

/// Supported guest languages for `wprs ext new`.
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExtLang {
    #[default]
    Rust,
    Go,
    C,
    #[value(name = "assemblyscript", alias = "as")]
    Assemblyscript,
    Zig,
    /// JavaScript via WebAssembly Component Model (`componentize-js` + WASI 0.2).
    #[value(name = "js", alias = "javascript")]
    Js,
    /// First-class TypeScript (`esbuild` + `componentize-js` + WASI 0.2).
    #[value(name = "ts", alias = "typescript")]
    Ts,
    /// Python via WebAssembly Component Model (`componentize-py` + WASI 0.2).
    #[value(name = "python", alias = "py")]
    Python,
    /// PHP 8.x running inside sandboxed WASI Preview 1 (`php-cgi-8.2.6-slim.wasm`).
    #[value(name = "php")]
    Php,
    /// Ruby 3.x running inside sandboxed WASI Preview 1 (`ruby-3.2.2-slim.wasm`).
    #[value(name = "ruby", alias = "rb")]
    Ruby,
    /// Lua 5.4+ running inside sandboxed WASI Preview 1 (`lua.wasm`).
    #[value(name = "lua")]
    Lua,
    /// C# / .NET via WebAssembly Component Model (`componentize-dotnet` + WASI 0.2).
    #[value(name = "csharp", alias = "cs", alias = "dotnet")]
    Csharp,
}

#[derive(Subcommand)]
pub enum ExtNewKind {
    /// Scaffold a drop-in WASM plugin under `<root>/wp-content/plugins/<slug>/`.
    Plugin {
        /// Plugin slug (lowercase letters, digits, hyphens).
        slug: String,
        /// Site root containing `wp-content/` (default `.`).
        #[arg(long, default_value = ".")]
        root: PathBuf,
        /// Guest language for `plugin.wasm` (`rust`, `go`, `c`, `assemblyscript`, `zig`, `js`, `ts`, `python`, `php`, `ruby`, `lua`, `csharp`).
        #[arg(long, value_enum, default_value_t = ExtLang::Rust)]
        lang: ExtLang,
        /// Optional path to local `wprs-guest` crate or SDK directory (defaults to workspace path if detected).
        #[arg(long)]
        guest_sdk: Option<PathBuf>,
    },
    /// Scaffold a drop-in MiniJinja (+ optional WASM) theme under `<root>/wp-content/themes/<slug>/`.
    Theme {
        /// Theme slug (lowercase letters, digits, hyphens).
        slug: String,
        /// Site root containing `wp-content/` (default `.`).
        #[arg(long, default_value = ".")]
        root: PathBuf,
        /// Include a `theme.wasm` module for custom Commerce gateways/controllers/APIs.
        #[arg(long)]
        wasm: bool,
        /// Guest language when `--wasm` is enabled (passing a non-Rust language implies `--wasm`).
        #[arg(long, value_enum, default_value_t = ExtLang::Rust)]
        lang: ExtLang,
        /// Optional path to local `wprs-guest` crate or SDK directory.
        #[arg(long)]
        guest_sdk: Option<PathBuf>,
    },
}

pub fn run(cmd: ExtCommand) -> Result<(), String> {
    match cmd {
        ExtCommand::New { kind } => match kind {
            ExtNewKind::Plugin {
                slug,
                root,
                lang,
                guest_sdk,
            } => scaffold_plugin(&root, &slug, lang, guest_sdk.as_deref()),
            ExtNewKind::Theme {
                slug,
                root,
                wasm,
                lang,
                guest_sdk,
            } => scaffold_theme(
                &root,
                &slug,
                wasm || lang != ExtLang::Rust,
                lang,
                guest_sdk.as_deref(),
            ),
        },
        ExtCommand::Build { dir } => build_extension(&dir),
        ExtCommand::Check { dir } => check_extension(&dir),
        ExtCommand::Package { dir, out } => package_extension(&dir, out.as_deref()),
        ExtCommand::Watch { dir, interval_ms } => watch_extension(&dir, interval_ms),
    }
}

fn validate_slug(slug: &str) -> Result<(), String> {
    if slug.is_empty()
        || !slug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        || slug.starts_with('-')
        || slug.ends_with('-')
    {
        return Err(format!(
            "invalid slug '{slug}': use lowercase letters, digits, and hyphens"
        ));
    }
    Ok(())
}

fn title_case(slug: &str) -> String {
    slug.split('-')
        .filter(|s| !s.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn guest_dep_line(target_dir: &Path, explicit: Option<&Path>) -> String {
    if let Some(p) = explicit {
        return format!("wprs-guest = {{ path = \"{}\" }}", p.display());
    }
    // Check if running inside a WPRS workspace checkout.
    if let Ok(cwd) = std::env::current_dir() {
        let candidate = cwd.join("crates/wprs-guest");
        if candidate.join("Cargo.toml").is_file() {
            return format!("wprs-guest = {{ path = \"{}\" }}", candidate.display());
        }
    }
    let _ = target_dir;
    "wprs-guest = \"1.0\"".to_owned()
}

fn detect_sdk_subdir(subdir: &str, explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = explicit {
        return Some(p.to_path_buf());
    }
    if let Ok(cwd) = std::env::current_dir() {
        let candidate = cwd.join("sdk").join(subdir);
        if candidate.is_dir() {
            return Some(candidate);
        }
    }
    None
}

fn scaffold_plugin(
    root: &Path,
    slug: &str,
    lang: ExtLang,
    guest_sdk: Option<&Path>,
) -> Result<(), String> {
    validate_slug(slug)?;
    let dir = root.join("wp-content/plugins").join(slug);
    if dir.exists() {
        return Err(format!("directory already exists: {}", dir.display()));
    }
    fs::create_dir_all(dir.join("views")).map_err(|e| e.to_string())?;

    let display_name = title_case(slug);
    let crate_name = slug.replace('-', "_");

    let build_section = match lang {
        ExtLang::Rust => String::new(),
        ExtLang::Go => {
            "\n[build]\nlang = \"go\"\ncommand = \"GOOS=wasip1 GOARCH=wasm go build -buildmode=c-shared -o plugin.wasm .\"\n"
                .to_owned()
        }
        ExtLang::C => {
            "\n[build]\nlang = \"c\"\ncommand = \"clang --target=wasm32-wasi -O2 -mexec-model=reactor -o plugin.wasm plugin.c\"\n"
                .to_owned()
        }
        ExtLang::Assemblyscript => {
            "\n[build]\nlang = \"assemblyscript\"\ncommand = \"npx -p assemblyscript asc assembly/index.ts -O --outFile plugin.wasm\"\n"
                .to_owned()
        }
        ExtLang::Zig => {
            "\n[build]\nlang = \"zig\"\ncommand = \"zig build-exe -target wasm32-wasi -O ReleaseSmall -fno-entry --export=wprs_alloc --export=wprs_free --export=wprs_manifest --export=wprs_dispatch -femit-bin=plugin.wasm src/main.zig\"\n"
                .to_owned()
        }
        ExtLang::Js => {
            "\n[build]\nlang = \"js\"\ncommand = \"npx componentize-js index.js --wit ./wit --world-name plugin --disable http fetch-event -o plugin.wasm\"\n"
                .to_owned()
        }
        ExtLang::Ts => {
            "\n[build]\nlang = \"ts\"\ncommand = \"npx --yes esbuild index.ts --bundle --format=esm --jsx-factory=h --jsx-fragment=Fragment --external:wprs:extension/host@1.0.0 --outfile=dist/bundle.js && npx componentize-js dist/bundle.js --wit ./wit --world-name plugin --disable http fetch-event -o plugin.wasm\"\n"
                .to_owned()
        }
        ExtLang::Python => {
            "\n[build]\nlang = \"python\"\ncommand = \"componentize-py -d ./wit -w plugin componentize app -o plugin.wasm\"\n"
                .to_owned()
        }
        ExtLang::Php => {
            "\n[build]\nlang = \"php\"\ncommand = \"test -f plugin.wasm || curl -fsSL -o plugin.wasm https://github.com/vmware-labs/webassembly-language-runtimes/releases/download/php%2F8.2.6%2B20230714-11be424/php-cgi-8.2.6-slim.wasm\"\n"
                .to_owned()
        }
        ExtLang::Ruby => {
            "\n[build]\nlang = \"ruby\"\ncommand = \"test -f plugin.wasm || curl -fsSL -o plugin.wasm https://github.com/vmware-labs/webassembly-language-runtimes/releases/download/ruby%2F3.2.2%2B20230714-11be424/ruby-3.2.2-slim.wasm\"\n"
                .to_owned()
        }
        ExtLang::Lua => {
            "\n[build]\nlang = \"lua\"\ncommand = \"test -f plugin.wasm || (echo 'Place WASI lua.wasm as plugin.wasm (compile Lua 5.4 with wasi-sdk --target=wasm32-wasip1)' && exit 1)\"\n"
                .to_owned()
        }
        ExtLang::Csharp => {
            format!(
                "\n[build]\nlang = \"csharp\"\ncommand = \"dotnet build -c Release && cp bin/Release/net10.0/wasi-wasm/native/{slug}.wasm plugin.wasm\"\n"
            )
        }
    };
    let entry_line = match lang {
        ExtLang::Php => "entry = \"plugin.php\"\n",
        ExtLang::Ruby => "entry = \"plugin.rb\"\n",
        ExtLang::Lua => "entry = \"plugin.lua\"\n",
        _ => "",
    };
    let extra_perms = match lang {
        ExtLang::Ruby => "max_memory_mb = 96\n",
        ExtLang::Go
        | ExtLang::Js
        | ExtLang::Ts
        | ExtLang::Python
        | ExtLang::Php
        | ExtLang::Csharp => "max_memory_mb = 64\n",
        _ => "",
    };

    fs::write(
        dir.join("plugin.toml"),
        format!(
            r#"name = "{display_name}"
slug = "{slug}"
version = "0.1.0"
description = "Drop-in WPRS WASM plugin extending WordPress & Commerce"
author = ""
{entry_line}
[permissions]
sql = true
commerce = true
scf = true
mail = false
http_hosts = []
{extra_perms}{build_section}"#
        ),
    )
    .map_err(|e| e.to_string())?;

    fs::write(
        dir.join("views/admin.html"),
        format!(
            r#"<div class="wrap">
  <h1>{{{{ title }}}}</h1>
  <p>Running from drop-in WASM plugin <code>{slug}</code>.</p>
  <p>Stored items: <strong>{{{{ items | length }}}}</strong></p>
</div>
"#
        ),
    )
    .map_err(|e| e.to_string())?;

    match lang {
        ExtLang::Rust => {
            fs::create_dir_all(dir.join("src")).map_err(|e| e.to_string())?;
            let dep = guest_dep_line(&dir, guest_sdk);
            fs::write(
                dir.join("Cargo.toml"),
                format!(
                    r#"[workspace]

[package]
name = "{crate_name}"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[dependencies]
{dep}
serde = {{ version = "1", features = ["derive"] }}
serde_json = "1"

[profile.release]
opt-level = "z"
lto = true
strip = true
codegen-units = 1
"#
                ),
            )
            .map_err(|e| e.to_string())?;

            fs::write(
                dir.join("src/lib.rs"),
                format!(
                    r##"use wprs_guest::prelude::*;

wprs_plugin!("{slug}", "{display_name}", "0.1.0", register);

fn register(app: &mut App) {{
    app.on_activate(on_activate);
    app.add_admin_page("{slug}", "{display_name}", "{display_name}", "manage_options", render_admin);
    app.add_rest_route("{slug}/v1", "/ping", &["GET"], handle_ping);
    app.add_sse_route("{slug}/v1", "/stream", &["GET", "POST"], handle_stream);
    app.add_shortcode("{crate_name}_badge", handle_shortcode);
    app.add_filter("woocommerce_product_get_price", 10, filter_price);
}}

fn on_activate(_: Value) -> Result<Value, String> {{
    host::db::execute(
        "CREATE TABLE IF NOT EXISTS {{prefix}}{crate_name}_items (id INTEGER PRIMARY KEY AUTOINCREMENT, label TEXT NOT NULL)",
        &[],
    )?;
    Ok(json!({{ "installed": true }}))
}}

fn render_admin(_: Value) -> Result<Value, String> {{
    let items = host::db::query("SELECT id, label FROM {{prefix}}{crate_name}_items LIMIT 50", &[])
        .unwrap_or_default();
    let html = host::views::render("admin.html", &json!({{
        "title": "{display_name}",
        "items": items,
    }}))?;
    AdminPageResponse::html("{display_name}", html)
}}

fn handle_ping(_: Value) -> Result<Value, String> {{
    RestResponse::json(200, &json!({{ "ok": true, "plugin": "{slug}" }}))
}}

fn handle_stream(_: Value) -> Result<Value, String> {{
    host::sse::send(Some("token"), r#"{{"text":"Hello "}}"#)?;
    host::sse::send(Some("token"), r#"{{"text":"from WPRS WASM!"}}"#)?;
    host::sse::send(Some("done"), r#"{{"ok":true}}"#)?;
    RestResponse::sse_done()
}}

fn handle_shortcode(req: Value) -> Result<Value, String> {{
    let label = req["attrs"]["label"].as_str().unwrap_or("{display_name}");
    Ok(json!(format!("<span class='wprs-badge'>{{label}}</span>")))
}}

fn filter_price(req: Value) -> Result<Value, String> {{
    // Pass-through by default; return modified price in minor units (cents) to adjust pricing.
    Ok(req["value"].clone())
}}
"##
                ),
            )
            .map_err(|e| e.to_string())?;
        }
        ExtLang::Go => {
            scaffold_go_sources(&dir, slug, &display_name, &crate_name, false, guest_sdk)?;
        }
        ExtLang::C => {
            scaffold_c_sources(&dir, slug, &display_name, &crate_name, false, guest_sdk)?;
        }
        ExtLang::Assemblyscript => {
            scaffold_as_sources(&dir, slug, &display_name, &crate_name, false, guest_sdk)?;
        }
        ExtLang::Zig => {
            scaffold_zig_sources(&dir, slug, &display_name, &crate_name, false, guest_sdk)?;
        }
        ExtLang::Js => {
            scaffold_js_sources(&dir, slug, &display_name, &crate_name, false, guest_sdk)?;
        }
        ExtLang::Ts => {
            scaffold_ts_sources(&dir, slug, &display_name, &crate_name, false, guest_sdk)?;
        }
        ExtLang::Python => {
            scaffold_python_sources(&dir, slug, &display_name, &crate_name, false, guest_sdk)?;
        }
        ExtLang::Php => {
            scaffold_php_sources(&dir, slug, &display_name, &crate_name, false, guest_sdk)?;
        }
        ExtLang::Ruby => {
            scaffold_ruby_sources(&dir, slug, &display_name, &crate_name, false, guest_sdk)?;
        }
        ExtLang::Lua => {
            scaffold_lua_sources(&dir, slug, &display_name, &crate_name, false, guest_sdk)?;
        }
        ExtLang::Csharp => {
            scaffold_csharp_sources(&dir, slug, &display_name, &crate_name, false, guest_sdk)?;
        }
    }

    println!("Scaffolded drop-in {lang:?} plugin at {}", dir.display());
    println!("Build it with: wprs ext build {}", dir.display());
    Ok(())
}

fn scaffold_go_sources(
    dir: &Path,
    slug: &str,
    display_name: &str,
    crate_name: &str,
    is_theme: bool,
    guest_sdk: Option<&Path>,
) -> Result<(), String> {
    let replace_line = if let Some(sdk_dir) = detect_sdk_subdir("go", guest_sdk)
        && sdk_dir.join("go.mod").is_file()
    {
        format!(
            "\nrequire github.com/cullenwebber/wprs/sdk/go v0.0.0\n\nreplace github.com/cullenwebber/wprs/sdk/go => {}\n",
            sdk_dir.display()
        )
    } else {
        let embedded = dir.join("wprs_sdk");
        fs::create_dir_all(&embedded).map_err(|e| e.to_string())?;
        fs::write(
            embedded.join("go.mod"),
            include_str!("../../../sdk/go/go.mod"),
        )
        .map_err(|e| format!("write embedded wprs_sdk/go.mod: {e}"))?;
        fs::write(
            embedded.join("host.go"),
            include_str!("../../../sdk/go/host.go"),
        )
        .map_err(|e| format!("write embedded wprs_sdk/host.go: {e}"))?;
        fs::write(
            embedded.join("wprs.go"),
            include_str!("../../../sdk/go/wprs.go"),
        )
        .map_err(|e| format!("write embedded wprs_sdk/wprs.go: {e}"))?;
        "\nrequire github.com/cullenwebber/wprs/sdk/go v0.0.0\n\nreplace github.com/cullenwebber/wprs/sdk/go => ./wprs_sdk\n"
            .to_owned()
    };
    fs::write(
        dir.join("go.mod"),
        format!("module {slug}\n\ngo 1.24\n{replace_line}"),
    )
    .map_err(|e| e.to_string())?;

    let ctor = if is_theme {
        format!("wprs.NewTheme(\"{slug}\", \"{display_name}\", \"0.1.0\")")
    } else {
        format!("wprs.NewPlugin(\"{slug}\", \"{display_name}\", \"0.1.0\")")
    };
    let main_go = if is_theme {
        format!(
            r#"package main

import wprs "github.com/cullenwebber/wprs/sdk/go"

const pageTemplate = `
<main>
  <article>
    <h1>{{{{ .Title }}}}</h1>
    <div class="content">{{{{ safe .Content }}}}</div>
  </article>
</main>
`

func init() {{
	app := {ctor}
	app.AddTemplateController("*", enrichContext)
	app.AddTemplateRenderer("*", renderPage)
	app.AddRestRoute("{slug}/v1", "/ping", []string{{"GET"}}, handlePing)
	app.Export()
}}

func enrichContext(_ map[string]any) (any, error) {{
	return map[string]any{{"theme_engine": "Go WASM"}}, nil
}}

func renderPage(req map[string]any) (any, error) {{
	ctx, _ := req["context"].(map[string]any)
	site, _ := ctx["site"].(map[string]any)
	post, _ := ctx["post"].(map[string]any)
	title, _ := post["title"].(string)
	if title == "" {{
		title, _ = site["name"].(string)
	}}
	content, _ := post["content"].(string)
	body, err := wprs.RenderTemplate(pageTemplate, map[string]any{{
		"Title":   title,
		"Content": content,
	}})
	if err != nil {{
		return nil, err
	}}
	return wprs.Page(ctx, body), nil
}}

func handlePing(_ map[string]any) (any, error) {{
	return wprs.RestJSON(200, map[string]any{{"ok": true, "theme": "{slug}", "lang": "go"}}), nil
}}

func main() {{}}
"#
        )
    } else {
        format!(
            r#"package main

import (
	"fmt"

	wprs "github.com/cullenwebber/wprs/sdk/go"
)

func init() {{
	app := {ctor}
	app.AddRestRoute("{slug}/v1", "/ping", []string{{"GET"}}, handlePing)
	app.AddShortcode("{crate_name}_badge", handleShortcode)
	app.AddFilter("the_title", 10, filterTitle)
	app.Export()
}}

func handlePing(_ map[string]any) (any, error) {{
	return wprs.RestJSON(200, map[string]any{{
		"ok":     true,
		"plugin": "{slug}",
		"lang":   "go",
	}}), nil
}}

func handleShortcode(req map[string]any) (any, error) {{
	label := "{display_name}"
	if attrs, ok := req["attrs"].(map[string]any); ok {{
		if s, ok := attrs["label"].(string); ok && s != "" {{
			label = s
		}}
	}}
	return fmt.Sprintf(`<span class="wprs-badge">%s</span>`, label), nil
}}

func filterTitle(req map[string]any) (any, error) {{
	// Pass-through by default; return modified string to filter WordPress titles.
	return req["value"], nil
}}

func main() {{}}
"#
        )
    };
    fs::write(dir.join("main.go"), main_go).map_err(|e| e.to_string())
}

fn scaffold_c_sources(
    dir: &Path,
    slug: &str,
    display_name: &str,
    crate_name: &str,
    is_theme: bool,
    guest_sdk: Option<&Path>,
) -> Result<(), String> {
    if let Some(sdk_dir) = detect_sdk_subdir("c", guest_sdk)
        && sdk_dir.join("wprs_guest.h").is_file()
    {
        fs::copy(sdk_dir.join("wprs_guest.h"), dir.join("wprs_guest.h"))
            .map_err(|e| format!("copy wprs_guest.h: {e}"))?;
    } else {
        fs::write(
            dir.join("wprs_guest.h"),
            include_str!("../../../sdk/c/wprs_guest.h"),
        )
        .map_err(|e| format!("write embedded wprs_guest.h: {e}"))?;
    }
    let kind = if is_theme { "theme" } else { "plugin" };
    let src_name = if is_theme { "theme.c" } else { "plugin.c" };
    let code = if is_theme {
        format!(
            r##"#include "wprs_guest.h"
#include <string.h>

static const char MANIFEST_JSON[] =
    "{{\"abi_version\":1,\"kind\":\"theme\",\"slug\":\"{slug}\",\"name\":\"{display_name}\",\"version\":\"0.1.0\","
    "\"template_renderers\":[{{\"template\":\"*\",\"handler\":\"render\"}}],"
    "\"rest_routes\":[{{\"namespace\":\"{slug}/v1\",\"route\":\"/ping\",\"methods\":[\"GET\"],\"handler\":\"ping\"}}]}}";

WPRS_EXPORT("wprs_manifest")
uint64_t wprs_manifest(void) {{
    return wprs_return_str(MANIFEST_JSON);
}}

WPRS_EXPORT("wprs_dispatch")
uint64_t wprs_dispatch(uint32_t ptr, uint32_t len) {{
    const char *req = (const char *)(uintptr_t)ptr;
    if (len > 0 && strstr(req, "\"handler\":\"ping\"") != NULL) {{
        return wprs_return_str("{{\"ok\":true,\"data\":{{\"status\":200,\"body\":{{\"ok\":true,\"theme\":\"{slug}\",\"lang\":\"c\"}}}}}}");
    }}
    return wprs_return_str("{{\"ok\":true,\"data\":\"<!doctype html><html><head><meta charset=\\\"utf-8\\\"><title>{display_name}</title></head><body><main><h1>{display_name} (C WASM Theme)</h1></main></body></html>\"}}");
}}
"##
        )
    } else {
        format!(
            r##"#include "wprs_guest.h"
#include <string.h>

static const char MANIFEST_JSON[] =
    "{{\"abi_version\":1,\"kind\":\"{kind}\",\"slug\":\"{slug}\",\"name\":\"{display_name}\",\"version\":\"0.1.0\","
    "\"rest_routes\":[{{\"namespace\":\"{slug}/v1\",\"route\":\"/ping\",\"methods\":[\"GET\"],\"handler\":\"ping\"}}],"
    "\"shortcodes\":[{{\"tag\":\"{crate_name}_badge\",\"handler\":\"badge\"}}]}}";

WPRS_EXPORT("wprs_manifest")
uint64_t wprs_manifest(void) {{
    return wprs_return_str(MANIFEST_JSON);
}}

WPRS_EXPORT("wprs_dispatch")
uint64_t wprs_dispatch(uint32_t ptr, uint32_t len) {{
    const char *req = (const char *)(uintptr_t)ptr;
    if (len > 0 && strstr(req, "\"handler\":\"ping\"") != NULL) {{
        return wprs_return_str("{{\"ok\":true,\"data\":{{\"status\":200,\"body\":{{\"ok\":true,\"plugin\":\"{slug}\",\"lang\":\"c\"}}}}}}");
    }}
    return wprs_return_str("{{\"ok\":true,\"data\":\"<span class='wprs-badge'>{display_name}</span>\"}}");
}}
"##
        )
    };
    fs::write(dir.join(src_name), code).map_err(|e| e.to_string())
}

fn scaffold_as_sources(
    dir: &Path,
    slug: &str,
    display_name: &str,
    crate_name: &str,
    is_theme: bool,
    guest_sdk: Option<&Path>,
) -> Result<(), String> {
    fs::create_dir_all(dir.join("assembly")).map_err(|e| e.to_string())?;
    if let Some(sdk_dir) = detect_sdk_subdir("assemblyscript", guest_sdk)
        && sdk_dir.join("wprs.ts").is_file()
    {
        fs::copy(sdk_dir.join("wprs.ts"), dir.join("assembly/wprs.ts"))
            .map_err(|e| format!("copy wprs.ts: {e}"))?;
    } else {
        fs::write(
            dir.join("assembly/wprs.ts"),
            include_str!("../../../sdk/assemblyscript/wprs.ts"),
        )
        .map_err(|e| format!("write embedded assembly/wprs.ts: {e}"))?;
    }
    let out_name = if is_theme {
        "theme.wasm"
    } else {
        "plugin.wasm"
    };
    let kind = if is_theme { "theme" } else { "plugin" };
    fs::write(
        dir.join("package.json"),
        format!(
            r#"{{
  "name": "{slug}",
  "version": "0.1.0",
  "private": true,
  "scripts": {{
    "build": "asc assembly/index.ts -O --outFile {out_name}"
  }},
  "devDependencies": {{
    "assemblyscript": "^0.27.0"
  }}
}}
"#
        ),
    )
    .map_err(|e| e.to_string())?;
    let as_index = if is_theme {
        format!(
            r#"import {{ returnJson, readUtf8, wprs_alloc, wprs_free }} from "./wprs";
export {{ wprs_alloc, wprs_free }};

export function wprs_manifest(): u64 {{
  return returnJson(
    '{{"abi_version":1,"kind":"theme","slug":"{slug}","name":"{display_name}","version":"0.1.0",' +
    '"template_renderers":[{{"template":"*","handler":"render"}}],' +
    '"rest_routes":[{{"namespace":"{slug}/v1","route":"/ping","methods":["GET"],"handler":"ping"}}]}}'
  );
}}

export function wprs_dispatch(ptr: u32, len: u32): u64 {{
  const req = readUtf8(ptr, len);
  if (req.includes('"handler":"ping"')) {{
    return returnJson('{{"ok":true,"data":{{"status":200,"body":{{"ok":true,"theme":"{slug}","lang":"assemblyscript"}}}}}}');
  }}
  return returnJson('{{"ok":true,"data":"<!doctype html><html><head><meta charset=\\"utf-8\\"><title>{display_name}</title></head><body><main><h1>{display_name} (AssemblyScript WASM Theme)</h1></main></body></html>"}}');
}}
"#
        )
    } else {
        format!(
            r#"import {{ returnJson, readUtf8, wprs_alloc, wprs_free }} from "./wprs";
export {{ wprs_alloc, wprs_free }};

export function wprs_manifest(): u64 {{
  return returnJson(
    '{{"abi_version":1,"kind":"{kind}","slug":"{slug}","name":"{display_name}","version":"0.1.0",' +
    '"rest_routes":[{{"namespace":"{slug}/v1","route":"/ping","methods":["GET"],"handler":"ping"}}],' +
    '"shortcodes":[{{"tag":"{crate_name}_badge","handler":"badge"}}]}}'
  );
}}

export function wprs_dispatch(ptr: u32, len: u32): u64 {{
  const req = readUtf8(ptr, len);
  if (req.includes('"handler":"ping"')) {{
    return returnJson('{{"ok":true,"data":{{"status":200,"body":{{"ok":true,"plugin":"{slug}","lang":"assemblyscript"}}}}}}');
  }}
  return returnJson('{{"ok":true,"data":"<span class=\\"wprs-badge\\">{display_name}</span>"}}');
}}
"#
        )
    };
    fs::write(dir.join("assembly/index.ts"), as_index).map_err(|e| e.to_string())
}

fn scaffold_zig_sources(
    dir: &Path,
    slug: &str,
    display_name: &str,
    crate_name: &str,
    is_theme: bool,
    guest_sdk: Option<&Path>,
) -> Result<(), String> {
    fs::create_dir_all(dir.join("src")).map_err(|e| e.to_string())?;
    if let Some(sdk_dir) = detect_sdk_subdir("zig", guest_sdk)
        && sdk_dir.join("wprs.zig").is_file()
    {
        fs::copy(sdk_dir.join("wprs.zig"), dir.join("src/wprs.zig"))
            .map_err(|e| format!("copy wprs.zig: {e}"))?;
    } else {
        fs::write(
            dir.join("src/wprs.zig"),
            include_str!("../../../sdk/zig/wprs.zig"),
        )
        .map_err(|e| format!("write embedded src/wprs.zig: {e}"))?;
    }
    let kind = if is_theme { "theme" } else { "plugin" };
    let zig_main = if is_theme {
        format!(
            r#"const std = @import("std");
const wprs = @import("wprs.zig");

comptime {{
    _ = wprs;
}}

const manifest_json =
    "{{\"abi_version\":1,\"kind\":\"theme\",\"slug\":\"{slug}\",\"name\":\"{display_name}\",\"version\":\"0.1.0\"," ++
    "\"template_renderers\":[{{\"template\":\"*\",\"handler\":\"render\"}}]," ++
    "\"rest_routes\":[{{\"namespace\":\"{slug}/v1\",\"route\":\"/ping\",\"methods\":[\"GET\"],\"handler\":\"ping\"}}]}}";

export fn wprs_manifest() u64 {{
    return wprs.returnSlice(manifest_json);
}}

export fn wprs_dispatch(ptr: u32, len: u32) u64 {{
    const req = wprs.readSlice(ptr, len);
    if (std.mem.indexOf(u8, req, "\"handler\":\"ping\"") != null) {{
        return wprs.returnSlice("{{\"ok\":true,\"data\":{{\"status\":200,\"body\":{{\"ok\":true,\"theme\":\"{slug}\",\"lang\":\"zig\"}}}}}}");
    }}
    return wprs.returnSlice("{{\"ok\":true,\"data\":\"<!doctype html><html><head><meta charset=\\\"utf-8\\\"><title>{display_name}</title></head><body><main><h1>{display_name} (Zig WASM Theme)</h1></main></body></html>\"}}");
}}
"#
        )
    } else {
        format!(
            r#"const std = @import("std");
const wprs = @import("wprs.zig");

comptime {{
    _ = wprs;
}}

const manifest_json =
    "{{\"abi_version\":1,\"kind\":\"{kind}\",\"slug\":\"{slug}\",\"name\":\"{display_name}\",\"version\":\"0.1.0\"," ++
    "\"rest_routes\":[{{\"namespace\":\"{slug}/v1\",\"route\":\"/ping\",\"methods\":[\"GET\"],\"handler\":\"ping\"}}]," ++
    "\"shortcodes\":[{{\"tag\":\"{crate_name}_badge\",\"handler\":\"badge\"}}]}}";

export fn wprs_manifest() u64 {{
    return wprs.returnSlice(manifest_json);
}}

export fn wprs_dispatch(ptr: u32, len: u32) u64 {{
    const req = wprs.readSlice(ptr, len);
    if (std.mem.indexOf(u8, req, "\"handler\":\"ping\"") != null) {{
        return wprs.returnSlice("{{\"ok\":true,\"data\":{{\"status\":200,\"body\":{{\"ok\":true,\"plugin\":\"{slug}\",\"lang\":\"zig\"}}}}}}");
    }}
    return wprs.returnSlice("{{\"ok\":true,\"data\":\"<span class='wprs-badge'>{display_name}</span>\"}}");
}}
"#
        )
    };
    fs::write(dir.join("src/main.zig"), zig_main).map_err(|e| e.to_string())
}

const EMBEDDED_WPRS_WIT: &str = r#"package wprs:extension@1.0.0;

interface host {
    host-call: func(request-json: string) -> string;
}

world plugin {
    import host;
    export manifest: func() -> string;
    export dispatch: func(request-json: string) -> string;
}
"#;

fn write_wit_dir(dir: &Path) -> Result<(), String> {
    let wit_dir = dir.join("wit");
    fs::create_dir_all(&wit_dir).map_err(|e| e.to_string())?;
    fs::write(wit_dir.join("wprs.wit"), EMBEDDED_WPRS_WIT).map_err(|e| e.to_string())
}

fn scaffold_js_sources(
    dir: &Path,
    slug: &str,
    display_name: &str,
    crate_name: &str,
    is_theme: bool,
    guest_sdk: Option<&Path>,
) -> Result<(), String> {
    write_wit_dir(dir)?;
    if let Some(sdk_dir) = detect_sdk_subdir("js", guest_sdk)
        && sdk_dir.join("wprs.js").is_file()
    {
        fs::copy(sdk_dir.join("wprs.js"), dir.join("wprs.js"))
            .map_err(|e| format!("copy wprs.js: {e}"))?;
        if sdk_dir.join("wprs.d.ts").is_file() {
            let _ = fs::copy(sdk_dir.join("wprs.d.ts"), dir.join("wprs.d.ts"));
        } else {
            fs::write(
                dir.join("wprs.d.ts"),
                include_str!("../../../sdk/js/wprs.d.ts"),
            )
            .map_err(|e| format!("write embedded wprs.d.ts: {e}"))?;
        }
    } else {
        fs::write(dir.join("wprs.js"), include_str!("../../../sdk/js/wprs.js"))
            .map_err(|e| format!("write embedded wprs.js: {e}"))?;
        fs::write(
            dir.join("wprs.d.ts"),
            include_str!("../../../sdk/js/wprs.d.ts"),
        )
        .map_err(|e| format!("write embedded wprs.d.ts: {e}"))?;
    }
    let out_name = if is_theme {
        "theme.wasm"
    } else {
        "plugin.wasm"
    };
    let ctor = if is_theme { "App.theme" } else { "App.plugin" };
    fs::write(
        dir.join("package.json"),
        format!(
            r#"{{
  "name": "{slug}",
  "version": "0.1.0",
  "private": true,
  "type": "module",
  "scripts": {{
    "build": "componentize-js index.js --wit ./wit --world-name plugin --disable http fetch-event -o {out_name}"
  }},
  "devDependencies": {{
    "@bytecodealliance/componentize-js": "^0.18.0"
  }}
}}
"#
        ),
    )
    .map_err(|e| e.to_string())?;
    let index_js = if is_theme {
        format!(
            r#"import {{ App, html, page, raw, restJson }} from "./wprs.js";

const app = {ctor}("{slug}", "{display_name}", "0.1.0")
  .addTemplateController("*", () => ({{ theme_engine: "JS WASM" }}))
  .addTemplateRenderer("*", ({{ context }}) => {{
    const title = context?.post?.title || context?.site?.name || "{display_name}";
    return page(
      context,
      html`
        <main>
          <article>
            <h1>${{title}}</h1>
            <div class="content">${{raw(context?.post?.content)}}</div>
          </article>
        </main>
      `,
    );
  }})
  .addRestRoute("{slug}/v1", "/ping", ["GET"], () =>
    restJson(200, {{ ok: true, theme: "{slug}", lang: "js" }})
  );

export const {{ manifest, dispatch }} = app.exports();
"#
        )
    } else {
        format!(
            r#"import {{ App, host, restJson }} from "./wprs.js";

const app = {ctor}("{slug}", "{display_name}", "0.1.0")
  .addRestRoute("{slug}/v1", "/ping", ["GET"], () =>
    restJson(200, {{ ok: true, plugin: "{slug}", lang: "js" }})
  )
  .addShortcode("{crate_name}_badge", (req) => {{
    const label = req?.attrs?.label || "{display_name}";
    return `<span class="wprs-badge">${{label}}</span>`;
  }})
  .addFilter("the_title", 10, (req) => {{
    // Pass-through by default; call host.applyFilters / host.doAction for cross-plugin hooks.
    return req.value;
  }});

export const {{ manifest, dispatch }} = app.exports();
"#
        )
    };
    fs::write(dir.join("index.js"), index_js).map_err(|e| e.to_string())
}

fn scaffold_python_sources(
    dir: &Path,
    slug: &str,
    display_name: &str,
    crate_name: &str,
    is_theme: bool,
    guest_sdk: Option<&Path>,
) -> Result<(), String> {
    write_wit_dir(dir)?;
    if let Some(sdk_dir) = detect_sdk_subdir("python", guest_sdk)
        && sdk_dir.join("wprs.py").is_file()
    {
        fs::copy(sdk_dir.join("wprs.py"), dir.join("wprs.py"))
            .map_err(|e| format!("copy wprs.py: {e}"))?;
    } else {
        fs::write(
            dir.join("wprs.py"),
            include_str!("../../../sdk/python/wprs.py"),
        )
        .map_err(|e| format!("write embedded wprs.py: {e}"))?;
    }
    let ctor = if is_theme { "App.theme" } else { "App.plugin" };
    fs::write(dir.join("requirements.txt"), "componentize-py>=0.16.0\n")
        .map_err(|e| e.to_string())?;
    let app_py = if is_theme {
        format!(
            r#"import wprs

h = wprs.html
app = wprs.{ctor}("{slug}", "{display_name}", "0.1.0")


@app.template_controller("*")
def enrich_context(_req: dict):
    return {{"theme_engine": "Python WASM"}}


@app.template_renderer("*")
def render_page(req: dict):
    ctx = req.get("context") or {{}}
    post = ctx.get("post") or {{}}
    site = ctx.get("site") or {{}}
    title = post.get("title") or site.get("name") or "{display_name}"
    return h.page(
        ctx,
        h.main(
            h.article(
                h.h1(title),
                h.div({{"class": "content"}}, h.raw(post.get("content"))),
            )
        ),
    )


@app.rest_route("{slug}/v1", "/ping", ["GET"])
def handle_ping(_req: dict):
    return wprs.rest_json(200, {{"ok": True, "theme": "{slug}", "lang": "python"}})


WitWorld = app.to_wit_world()
"#
        )
    } else {
        format!(
            r#"import wprs

app = wprs.{ctor}("{slug}", "{display_name}", "0.1.0")


@app.rest_route("{slug}/v1", "/ping", ["GET"])
def handle_ping(_req: dict):
    return wprs.rest_json(200, {{"ok": True, "plugin": "{slug}", "lang": "python"}})


@app.shortcode("{crate_name}_badge")
def handle_shortcode(req: dict):
    attrs = req.get("attrs") or {{}}
    label = attrs.get("label") or "{display_name}"
    return f'<span class="wprs-badge">{{label}}</span>'


@app.filter("the_title", priority=10)
def filter_title(req: dict):
    return req.get("value")


WitWorld = app.to_wit_world()
"#
        )
    };
    fs::write(dir.join("app.py"), app_py).map_err(|e| e.to_string())
}

fn scaffold_php_sources(
    dir: &Path,
    slug: &str,
    display_name: &str,
    crate_name: &str,
    is_theme: bool,
    guest_sdk: Option<&Path>,
) -> Result<(), String> {
    if let Some(sdk_dir) = detect_sdk_subdir("php", guest_sdk)
        && sdk_dir.join("wprs.php").is_file()
    {
        fs::copy(sdk_dir.join("wprs.php"), dir.join("wprs.php"))
            .map_err(|e| format!("copy wprs.php: {e}"))?;
    } else {
        fs::write(
            dir.join("wprs.php"),
            include_str!("../../../sdk/php/wprs.php"),
        )
        .map_err(|e| format!("write wprs.php: {e}"))?;
    }
    let ctor = if is_theme { "theme" } else { "plugin" };
    let entry_file = if is_theme { "theme.php" } else { "plugin.php" };
    let script = if is_theme {
        fs::create_dir_all(dir.join("templates")).map_err(|e| e.to_string())?;
        fs::write(
            dir.join("templates/page.php"),
            r#"<main>
  <article>
    <h1><?= WprsApp::e($post['title'] ?? $site['name'] ?? '') ?></h1>
    <div class="content"><?= $post['content'] ?? '' ?></div>
  </article>
</main>
"#,
        )
        .map_err(|e| e.to_string())?;
        format!(
            r#"<?php
declare(strict_types=1);

require_once __DIR__ . '/wprs.php';

$app = WprsApp::{ctor}('{slug}', '{display_name}', '0.1.0');

$app->addTemplateController('*', function (array $req): array {{
    return ['theme_engine' => 'PHP 8.2 WASM'];
}});

$app->addTemplateRenderer('*', function (array $req): string {{
    $ctx = is_array($req['context'] ?? null) ? $req['context'] : [];
    $body = WprsApp::renderTemplate(__DIR__ . '/templates/page.php', $ctx);
    return WprsApp::page($ctx, $body);
}});

$app->addRestRoute('{slug}/v1', '/ping', ['GET'], function (array $req): array {{
    return WprsApp::restJson(200, ['ok' => true, 'theme' => '{slug}', 'lang' => 'php']);
}});

$app->run();
"#
        )
    } else {
        format!(
            r#"<?php
declare(strict_types=1);

require_once __DIR__ . '/wprs.php';

$app = WprsApp::{ctor}('{slug}', '{display_name}', '0.1.0');

$app->addRestRoute('{slug}/v1', '/ping', ['GET'], function (array $req): array {{
    return WprsApp::restJson(200, ['ok' => true, 'plugin' => '{slug}', 'lang' => 'php']);
}});

$app->addShortcode('{crate_name}_badge', function (array $req): string {{
    $attrs = is_array($req['attrs'] ?? null) ? $req['attrs'] : [];
    $label = (string) ($attrs['label'] ?? '{display_name}');
    $safe = htmlspecialchars($label, ENT_QUOTES | ENT_SUBSTITUTE, 'UTF-8');
    return "<span class=\"wprs-badge\">{{$safe}}</span>";
}});

$app->addFilter('the_title', 10, function (array $req) {{
    // Pass-through by default; use WprsHost::doAction / WprsHost::applyFilters for cross-plugin hooks.
    return $req['value'] ?? '';
}});

$app->run();
"#
        )
    };
    fs::write(dir.join(entry_file), script).map_err(|e| e.to_string())
}

fn scaffold_ts_sources(
    dir: &Path,
    slug: &str,
    display_name: &str,
    crate_name: &str,
    is_theme: bool,
    guest_sdk: Option<&Path>,
) -> Result<(), String> {
    write_wit_dir(dir)?;
    if let Some(sdk_dir) = detect_sdk_subdir("ts", guest_sdk)
        && sdk_dir.join("wprs.ts").is_file()
    {
        fs::copy(sdk_dir.join("wprs.ts"), dir.join("wprs.ts"))
            .map_err(|e| format!("copy wprs.ts: {e}"))?;
        if sdk_dir.join("wprs-host.d.ts").is_file() {
            fs::copy(sdk_dir.join("wprs-host.d.ts"), dir.join("wprs-host.d.ts"))
                .map_err(|e| format!("copy wprs-host.d.ts: {e}"))?;
        }
    } else {
        fs::write(dir.join("wprs.ts"), include_str!("../../../sdk/ts/wprs.ts"))
            .map_err(|e| format!("write wprs.ts: {e}"))?;
        fs::write(
            dir.join("wprs-host.d.ts"),
            include_str!("../../../sdk/ts/wprs-host.d.ts"),
        )
        .map_err(|e| format!("write wprs-host.d.ts: {e}"))?;
    }
    let out_wasm = if is_theme {
        "theme.wasm"
    } else {
        "plugin.wasm"
    };
    fs::write(
        dir.join("package.json"),
        format!(
            r#"{{
  "name": "{slug}",
  "version": "0.1.0",
  "type": "module",
  "scripts": {{
    "typecheck": "tsc --noEmit",
    "build": "esbuild index.ts --bundle --format=esm --jsx-factory=h --jsx-fragment=Fragment --external:wprs:extension/host@1.0.0 --outfile=dist/bundle.js && componentize-js dist/bundle.js --wit ./wit --world-name plugin --disable http fetch-event -o {out_wasm}"
  }},
  "devDependencies": {{
    "@bytecodealliance/componentize-js": "^0.18.0",
    "esbuild": "^0.24.0",
    "typescript": "^5.6.0"
  }}
}}
"#
        ),
    )
    .map_err(|e| e.to_string())?;
    fs::write(
        dir.join("tsconfig.json"),
        r#"{
  "compilerOptions": {
    "target": "ES2022",
    "module": "ESNext",
    "moduleResolution": "bundler",
    "jsx": "react",
    "jsxFactory": "h",
    "jsxFragmentFactory": "Fragment",
    "strict": true,
    "noEmit": true
  },
  "include": ["*.ts", "*.tsx", "*.d.ts"]
}
"#,
    )
    .map_err(|e| e.to_string())?;

    let ctor = if is_theme { "App.theme" } else { "App.plugin" };
    let index_ts = if is_theme {
        format!(
            r#"import {{
  App,
  html,
  page,
  raw,
  restJson,
  type TemplateRendererPayload,
}} from "./wprs";

const app = {ctor}("{slug}", "{display_name}", "0.1.0")
  .addTemplateController("*", () => ({{ theme_engine: "TypeScript WASM" }}))
  .addTemplateRenderer("*", ({{ context }}: TemplateRendererPayload) => {{
    const title = String(context?.post?.title ?? context?.site?.name ?? "{display_name}");
    return page(
      context,
      html`
        <main>
          <article>
            <h1>${{title}}</h1>
            <div class="content">${{raw(context?.post?.content)}}</div>
          </article>
        </main>
      `,
    );
  }})
  .addRestRoute("{slug}/v1", "/ping", ["GET"], () =>
    restJson(200, {{ ok: true, theme: "{slug}", lang: "ts" }}),
  );

export const {{ manifest, dispatch }} = app.exports();
"#
        )
    } else {
        format!(
            r#"import {{
  App,
  host,
  restJson,
  type FilterPayload,
  type ShortcodePayload,
}} from "./wprs";

const app = {ctor}("{slug}", "{display_name}", "0.1.0")
  .addRestRoute("{slug}/v1", "/ping", ["GET"], () =>
    restJson(200, {{ ok: true, plugin: "{slug}", lang: "ts" }}),
  )
  .addShortcode("{crate_name}_badge", (req: ShortcodePayload): string => {{
    const label = req.attrs?.label ?? "{display_name}";
    return `<span class="wprs-badge">${{label}}</span>`;
  }})
  .addFilter<string>("the_title", 10, (req: FilterPayload<string>): string => {{
    host.log("debug", `filtering title: ${{req.value}}`);
    return req.value;
  }});

export const {{ manifest, dispatch }} = app.exports();
"#
        )
    };
    fs::write(dir.join("index.ts"), index_ts).map_err(|e| e.to_string())
}

fn scaffold_ruby_sources(
    dir: &Path,
    slug: &str,
    display_name: &str,
    crate_name: &str,
    is_theme: bool,
    guest_sdk: Option<&Path>,
) -> Result<(), String> {
    if let Some(sdk_dir) = detect_sdk_subdir("ruby", guest_sdk)
        && sdk_dir.join("wprs.rb").is_file()
    {
        fs::copy(sdk_dir.join("wprs.rb"), dir.join("wprs.rb"))
            .map_err(|e| format!("copy wprs.rb: {e}"))?;
    } else {
        fs::write(
            dir.join("wprs.rb"),
            include_str!("../../../sdk/ruby/wprs.rb"),
        )
        .map_err(|e| format!("write wprs.rb: {e}"))?;
    }
    let ctor = if is_theme { "theme" } else { "plugin" };
    let entry_file = if is_theme { "theme.rb" } else { "plugin.rb" };
    let script = if is_theme {
        format!(
            r#"# frozen_string_literal: true

require 'wprs'

app = Wprs::App.{ctor}('{slug}', '{display_name}', '0.1.0')

app.add_template_controller('*') do |_req|
  {{ 'theme_engine' => 'Ruby 3.2 WASM' }}
end

app.add_template_renderer('*') do |req|
  h = Wprs::Html
  ctx = req['context'].is_a?(Hash) ? req['context'] : {{}}
  post = ctx['post'].is_a?(Hash) ? ctx['post'] : {{}}
  site = ctx['site'].is_a?(Hash) ? ctx['site'] : {{}}
  title = (post['title'] || site['name'] || '{display_name}').to_s
  h.page(ctx) do
    h.main do
      h.article do
        [
          h.h1(title),
          h.div(class: 'content') {{ h.raw(post['content']) }}
        ]
      end
    end
  end
end

app.add_rest_route('{slug}/v1', '/ping', ['GET']) do |_req|
  Wprs::App.rest_json(200, {{ 'ok' => true, 'theme' => '{slug}', 'lang' => 'ruby' }})
end

app.run
"#
        )
    } else {
        format!(
            r#"# frozen_string_literal: true

require 'wprs'

app = Wprs::App.{ctor}('{slug}', '{display_name}', '0.1.0')

app.add_rest_route('{slug}/v1', '/ping', ['GET']) do |_req|
  Wprs::App.rest_json(200, {{ 'ok' => true, 'plugin' => '{slug}', 'lang' => 'ruby' }})
end

app.add_shortcode('{crate_name}_badge') do |req|
  attrs = req['attrs'].is_a?(Hash) ? req['attrs'] : {{}}
  label = (attrs['label'] || '{display_name}').to_s
  safe = label.gsub('&', '&amp;').gsub('<', '&lt;').gsub('>', '&gt;').gsub('"', '&quot;')
  "<span class=\"wprs-badge\">#{{safe}}</span>"
end

app.add_filter('the_title', 10) do |req|
  req['value']
end

app.run
"#
        )
    };
    fs::write(dir.join(entry_file), script).map_err(|e| e.to_string())
}

fn scaffold_lua_sources(
    dir: &Path,
    slug: &str,
    display_name: &str,
    crate_name: &str,
    is_theme: bool,
    guest_sdk: Option<&Path>,
) -> Result<(), String> {
    if let Some(sdk_dir) = detect_sdk_subdir("lua", guest_sdk)
        && sdk_dir.join("wprs.lua").is_file()
    {
        fs::copy(sdk_dir.join("wprs.lua"), dir.join("wprs.lua"))
            .map_err(|e| format!("copy wprs.lua: {e}"))?;
    } else {
        fs::write(
            dir.join("wprs.lua"),
            include_str!("../../../sdk/lua/wprs.lua"),
        )
        .map_err(|e| format!("write wprs.lua: {e}"))?;
    }
    let ctor = if is_theme { "theme" } else { "plugin" };
    let entry_file = if is_theme { "theme.lua" } else { "plugin.lua" };
    let script = if is_theme {
        format!(
            r#"local wprs = require("wprs")
local h = wprs.html

local app = wprs.App.{ctor}("{slug}", "{display_name}", "0.1.0")

app:add_template_controller("*", function(_req)
  return {{ theme_engine = "Lua 5.4 WASM" }}
end)

app:add_template_renderer("*", function(req)
  local ctx = type(req.context) == "table" and req.context or {{}}
  local post = type(ctx.post) == "table" and ctx.post or {{}}
  local site = type(ctx.site) == "table" and ctx.site or {{}}
  local title = post.title or site.name or "{display_name}"
  return h.page(ctx, h.main(
    h.article(
      h.h1(title),
      h.div({{ class = "content" }}, h.raw(post.content))
    )
  ))
end)

app:add_rest_route("{slug}/v1", "/ping", {{ "GET" }}, function(_req)
  return wprs.rest_json(200, {{ ok = true, theme = "{slug}", lang = "lua" }})
end)

app:run()
"#
        )
    } else {
        format!(
            r#"local wprs = require("wprs")

local app = wprs.App.{ctor}("{slug}", "{display_name}", "0.1.0")

app:add_rest_route("{slug}/v1", "/ping", {{ "GET" }}, function(_req)
  return wprs.rest_json(200, {{ ok = true, plugin = "{slug}", lang = "lua" }})
end)

app:add_shortcode("{crate_name}_badge", function(req)
  local attrs = type(req.attrs) == "table" and req.attrs or {{}}
  local label = tostring(attrs.label or "{display_name}")
  label = label:gsub("&", "&amp;"):gsub("<", "&lt;"):gsub(">", "&gt;"):gsub('"', "&quot;")
  return '<span class="wprs-badge">' .. label .. "</span>"
end)

app:add_filter("the_title", 10, function(req)
  return req.value
end)

app:run()
"#
        )
    };
    fs::write(dir.join(entry_file), script).map_err(|e| e.to_string())
}

fn scaffold_csharp_sources(
    dir: &Path,
    slug: &str,
    display_name: &str,
    crate_name: &str,
    is_theme: bool,
    guest_sdk: Option<&Path>,
) -> Result<(), String> {
    write_wit_dir(dir)?;
    if let Some(sdk_dir) = detect_sdk_subdir("csharp", guest_sdk)
        && sdk_dir.join("Wprs.cs").is_file()
    {
        fs::copy(sdk_dir.join("Wprs.cs"), dir.join("Wprs.cs"))
            .map_err(|e| format!("copy Wprs.cs: {e}"))?;
    } else {
        fs::write(
            dir.join("Wprs.cs"),
            include_str!("../../../sdk/csharp/Wprs.cs"),
        )
        .map_err(|e| format!("write Wprs.cs: {e}"))?;
    }

    fs::write(
        dir.join("nuget.config"),
        r#"<?xml version="1.0" encoding="utf-8"?>
<configuration>
  <packageSources>
    <clear />
    <add key="dotnet-experimental" value="https://pkgs.dev.azure.com/dnceng/public/_packaging/dotnet-experimental/nuget/v3/index.json" />
    <add key="nuget" value="https://api.nuget.org/v3/index.json" />
  </packageSources>
</configuration>
"#,
    )
    .map_err(|e| e.to_string())?;

    let csproj_name = format!("{slug}.csproj");
    fs::write(
        dir.join(&csproj_name),
        format!(
            r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <OutputType>Library</OutputType>
    <TargetFramework>net10.0</TargetFramework>
    <TargetName>{slug}</TargetName>
    <ImplicitUsings>enable</ImplicitUsings>
    <Nullable>enable</Nullable>
    <RuntimeIdentifier>wasi-wasm</RuntimeIdentifier>
    <UseAppHost>false</UseAppHost>
    <PublishTrimmed>true</PublishTrimmed>
    <InvariantGlobalization>true</InvariantGlobalization>
    <SelfContained>true</SelfContained>
  </PropertyGroup>

  <ItemGroup>
    <PackageReference Include="BytecodeAlliance.Componentize.DotNet.Wasm.SDK" Version="0.8.0-preview*" />
    <PackageReference Include="runtime.$(NETCoreSdkPortableRuntimeIdentifier).Microsoft.DotNet.ILCompiler.LLVM" Version="10.0.0-rc.1.26306.1" />
  </ItemGroup>

  <ItemGroup>
    <Wit Update="wit/wprs.wit" World="plugin" />
  </ItemGroup>
</Project>
"#
        ),
    )
    .map_err(|e| e.to_string())?;

    let entry_file = if is_theme { "Theme.cs" } else { "Plugin.cs" };
    let cs = if is_theme {
        format!(
            r#"using System.Net;
using System.Text.Json.Nodes;
using Wprs;

namespace PluginWorld;

public class PluginWorldImpl : IPluginWorld
{{
    private static readonly WprsApp App = BuildApp();

    private static WprsApp BuildApp()
    {{
        WprsHost.RawHostCall = PluginWorld.wit.imports.wprs.extension.v1_0_0.HostInterop.HostCall;
        return WprsApp.Theme("{slug}", "{display_name}", "0.1.0")
            .AddTemplateController("*", _ => new JsonObject {{ ["theme_engine"] = "C# .NET WASM" }})
            .AddTemplateRenderer("*", req =>
            {{
                var ctx = req["context"] as JsonObject;
                var post = ctx?["post"] as JsonObject;
                var site = ctx?["site"] as JsonObject;
                var title = post?["title"]?.GetValue<string>() ?? site?["name"]?.GetValue<string>() ?? "{display_name}";
                var content = post?["content"]?.GetValue<string>() ?? "";
                var body = WprsHtml.El("main",
                    WprsHtml.El("article",
                        WprsHtml.El("h1", title),
                        WprsHtml.El("div", new Dictionary<string, object?> {{ ["class"] = "content" }}, WprsHtml.Raw(content))
                    )
                );
                return JsonValue.Create(WprsHtml.Page(ctx, body));
            }})
            .AddRestRoute("{slug}/v1", "/ping", new[] {{ "GET" }}, _ =>
                WprsApp.RestJson(200, new JsonObject {{ ["ok"] = true, ["theme"] = "{slug}", ["lang"] = "csharp" }}));
    }}

    public static string Manifest() => App.ManifestJson();
    public static string Dispatch(string requestJson) => App.DispatchJson(requestJson);
}}
"#
        )
    } else {
        format!(
            r#"using System.Net;
using System.Text.Json.Nodes;
using Wprs;

namespace PluginWorld;

public class PluginWorldImpl : IPluginWorld
{{
    private static readonly WprsApp App = BuildApp();

    private static WprsApp BuildApp()
    {{
        WprsHost.RawHostCall = PluginWorld.wit.imports.wprs.extension.v1_0_0.HostInterop.HostCall;
        return WprsApp.Plugin("{slug}", "{display_name}", "0.1.0")
            .AddRestRoute("{slug}/v1", "/ping", new[] {{ "GET" }}, _ =>
                WprsApp.RestJson(200, new JsonObject {{ ["ok"] = true, ["plugin"] = "{slug}", ["lang"] = "csharp" }}))
            .AddShortcode("{crate_name}_badge", req =>
            {{
                var attrs = req["attrs"] as JsonObject;
                var label = WebUtility.HtmlEncode(attrs?["label"]?.GetValue<string>() ?? "{display_name}");
                return JsonValue.Create($"<span class=\"wprs-badge\">{{label}}</span>");
            }})
            .AddFilter("the_title", 10, req => req["value"]?.DeepClone());
    }}

    public static string Manifest() => App.ManifestJson();
    public static string Dispatch(string requestJson) => App.DispatchJson(requestJson);
}}
"#
        )
    };
    fs::write(dir.join(entry_file), cs).map_err(|e| e.to_string())
}

fn scaffold_theme(
    root: &Path,
    slug: &str,
    with_wasm: bool,
    lang: ExtLang,
    guest_sdk: Option<&Path>,
) -> Result<(), String> {
    validate_slug(slug)?;
    let dir = root.join("wp-content/themes").join(slug);
    if dir.exists() {
        return Err(format!("directory already exists: {}", dir.display()));
    }
    fs::create_dir_all(dir.join("views/layouts")).map_err(|e| e.to_string())?;
    fs::create_dir_all(dir.join("assets")).map_err(|e| e.to_string())?;
    fs::create_dir_all(dir.join("acf-json")).map_err(|e| e.to_string())?;

    let display_name = title_case(slug);
    let crate_name = slug.replace('-', "_");

    fs::write(
        dir.join("style.css"),
        format!(
            "/*\nTheme Name: {display_name}\nVersion: 0.1.0\nDescription: Drop-in WPRS MiniJinja theme\nText Domain: {slug}\n*/\n"
        ),
    )
    .map_err(|e| e.to_string())?;

    fs::write(
        dir.join("assets/theme.css"),
        "body{font-family:system-ui,-apple-system,sans-serif;max-width:56rem;margin:2rem auto;padding:0 1rem;line-height:1.6}\n",
    )
    .map_err(|e| e.to_string())?;

    let theme_build_section = if with_wasm {
        match lang {
            ExtLang::Rust => String::new(),
            ExtLang::Go => {
                "\n[build]\nlang = \"go\"\ncommand = \"GOOS=wasip1 GOARCH=wasm go build -buildmode=c-shared -o theme.wasm .\"\n"
                    .to_owned()
            }
            ExtLang::C => {
                "\n[build]\nlang = \"c\"\ncommand = \"clang --target=wasm32-wasi -O2 -mexec-model=reactor -o theme.wasm theme.c\"\n"
                    .to_owned()
            }
            ExtLang::Assemblyscript => {
                "\n[build]\nlang = \"assemblyscript\"\ncommand = \"npx -p assemblyscript asc assembly/index.ts -O --outFile theme.wasm\"\n"
                    .to_owned()
            }
            ExtLang::Zig => {
                "\n[build]\nlang = \"zig\"\ncommand = \"zig build-exe -target wasm32-wasi -O ReleaseSmall -fno-entry --export=wprs_alloc --export=wprs_free --export=wprs_manifest --export=wprs_dispatch -femit-bin=theme.wasm src/main.zig\"\n"
                    .to_owned()
            }
            ExtLang::Js => {
                "\n[build]\nlang = \"js\"\ncommand = \"npx componentize-js index.js --wit ./wit --world-name plugin --disable http fetch-event -o theme.wasm\"\n"
                    .to_owned()
            }
            ExtLang::Ts => {
                "\n[build]\nlang = \"ts\"\ncommand = \"npx --yes esbuild index.ts --bundle --format=esm --jsx-factory=h --jsx-fragment=Fragment --external:wprs:extension/host@1.0.0 --outfile=dist/bundle.js && npx componentize-js dist/bundle.js --wit ./wit --world-name plugin --disable http fetch-event -o theme.wasm\"\n"
                    .to_owned()
            }
            ExtLang::Python => {
                "\n[build]\nlang = \"python\"\ncommand = \"componentize-py -d ./wit -w plugin componentize app -o theme.wasm\"\n"
                    .to_owned()
            }
            ExtLang::Php => {
                "\n[build]\nlang = \"php\"\ncommand = \"test -f theme.wasm || curl -fsSL -o theme.wasm https://github.com/vmware-labs/webassembly-language-runtimes/releases/download/php%2F8.2.6%2B20230714-11be424/php-cgi-8.2.6-slim.wasm\"\n"
                    .to_owned()
            }
            ExtLang::Ruby => {
                "\n[build]\nlang = \"ruby\"\ncommand = \"test -f theme.wasm || curl -fsSL -o theme.wasm https://github.com/vmware-labs/webassembly-language-runtimes/releases/download/ruby%2F3.2.2%2B20230714-11be424/ruby-3.2.2-slim.wasm\"\n"
                    .to_owned()
            }
            ExtLang::Lua => {
                "\n[build]\nlang = \"lua\"\ncommand = \"test -f theme.wasm || (echo 'Place WASI lua.wasm as theme.wasm (compile Lua 5.4 with wasi-sdk --target=wasm32-wasip1)' && exit 1)\"\n"
                    .to_owned()
            }
            ExtLang::Csharp => {
                format!(
                    "\n[build]\nlang = \"csharp\"\ncommand = \"dotnet build -c Release && cp bin/Release/net10.0/wasi-wasm/native/{slug}.wasm theme.wasm\"\n"
                )
            }
        }
    } else {
        String::new()
    };
    let theme_entry_line = if with_wasm {
        match lang {
            ExtLang::Php => "entry = \"theme.php\"\n",
            ExtLang::Ruby => "entry = \"theme.rb\"\n",
            ExtLang::Lua => "entry = \"theme.lua\"\n",
            _ => "",
        }
    } else {
        ""
    };
    let theme_extra_perms = if with_wasm {
        match lang {
            ExtLang::Ruby => "max_memory_mb = 96\n",
            ExtLang::Go
            | ExtLang::Js
            | ExtLang::Ts
            | ExtLang::Python
            | ExtLang::Php
            | ExtLang::Csharp => "max_memory_mb = 64\n",
            _ => "",
        }
    } else {
        ""
    };

    fs::write(
        dir.join("theme.toml"),
        format!(
            r#"name = "{display_name}"
slug = "{slug}"
version = "0.1.0"
description = "Drop-in WPRS theme rendered natively with MiniJinja"
supports = ["title-tag", "post-thumbnails", "woocommerce"]
{theme_entry_line}
[menus]
primary = "Primary Navigation"

[[styles]]
handle = "{slug}-main"
src = "assets/theme.css"
version = "0.1.0"

[permissions]
commerce = true
scf = true
mail = false
http_hosts = []
{theme_extra_perms}{theme_build_section}"#
        ),
    )
    .map_err(|e| e.to_string())?;

    fs::write(
        dir.join("views/layouts/base.html"),
        r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>{% block title %}{{ site.name }}{% endblock %}</title>
  {{ wp_head | safe }}
</head>
<body class="{{ body_class }}">
  <header>
    <a href="{{ site.url }}"><strong>{{ site.name }}</strong></a>
  </header>
  <main>{% block content %}{% endblock %}</main>
  {{ wp_footer | safe }}
</body>
</html>
"#,
    )
    .map_err(|e| e.to_string())?;

    fs::write(
        dir.join("views/index.html"),
        r#"{% extends "layouts/base.html" %}
{% block content %}
  <h1>{{ site.name }}</h1>
  {% for item in posts %}
    <article>
      <h2><a href="{{ item.permalink }}">{{ item.title }}</a></h2>
      <div>{{ item.content | safe }}</div>
    </article>
  {% else %}
    <p>No posts found.</p>
  {% endfor %}
{% endblock %}
"#,
    )
    .map_err(|e| e.to_string())?;

    fs::write(
        dir.join("views/single.html"),
        r#"{% extends "layouts/base.html" %}
{% block title %}{{ post.title }} — {{ site.name }}{% endblock %}
{% block content %}
  <article>
    <h1>{{ post.title }}</h1>
    <div>{{ post.content | safe }}</div>
  </article>
{% endblock %}
"#,
    )
    .map_err(|e| e.to_string())?;

    fs::write(
        dir.join("views/single-product.html"),
        r#"{% extends "layouts/base.html" %}
{% block title %}{{ product.name or post.title }} — {{ site.name }}{% endblock %}
{% block content %}
  <article class="product">
    <h1>{{ product.name or post.title }}</h1>
    {% if product %}
      <p class="price">{{ product.price_cents | money('$') }}</p>
      <p class="type">Type: {{ product.product_type }}</p>
    {% endif %}
    <div>{{ post.content | safe }}</div>
  </article>
{% endblock %}
"#,
    )
    .map_err(|e| e.to_string())?;

    if with_wasm {
        match lang {
            ExtLang::Rust => {
                fs::create_dir_all(dir.join("src")).map_err(|e| e.to_string())?;
                let dep = guest_dep_line(&dir, guest_sdk);
                fs::write(
                    dir.join("Cargo.toml"),
                    format!(
                        r#"[workspace]

[package]
name = "{crate_name}"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[dependencies]
{dep}
serde = {{ version = "1", features = ["derive"] }}
serde_json = "1"

[profile.release]
opt-level = "z"
lto = true
strip = true
codegen-units = 1
"#
                    ),
                )
                .map_err(|e| e.to_string())?;

                fs::write(
                    dir.join("src/lib.rs"),
                    format!(
                        r#"use wprs_guest::prelude::*;

wprs_theme!("{slug}", "{display_name}", "0.1.0", register);

fn register(app: &mut App) {{
    app.add_template_controller("*", enrich_context);
    app.register_product_type("course", "Course");
    app.add_rest_route("{slug}/v1", "/catalog", &["GET"], handle_catalog);
}}

fn enrich_context(_req: Value) -> Result<Value, String> {{
    Ok(json!({{
        "theme_powered_by": "WPRS WASM + MiniJinja",
    }}))
}}

fn handle_catalog(_req: Value) -> Result<Value, String> {{
    let products = host::commerce::list_products(json!({{ "per_page": 24 }}))?;
    RestResponse::json(200, &json!({{ "products": products }}))
}}
"#
                    ),
                )
                .map_err(|e| e.to_string())?;
            }
            ExtLang::Go => {
                scaffold_go_sources(&dir, slug, &display_name, &crate_name, true, guest_sdk)?;
            }
            ExtLang::C => {
                scaffold_c_sources(&dir, slug, &display_name, &crate_name, true, guest_sdk)?;
            }
            ExtLang::Assemblyscript => {
                scaffold_as_sources(&dir, slug, &display_name, &crate_name, true, guest_sdk)?;
            }
            ExtLang::Zig => {
                scaffold_zig_sources(&dir, slug, &display_name, &crate_name, true, guest_sdk)?;
            }
            ExtLang::Js => {
                scaffold_js_sources(&dir, slug, &display_name, &crate_name, true, guest_sdk)?;
            }
            ExtLang::Ts => {
                scaffold_ts_sources(&dir, slug, &display_name, &crate_name, true, guest_sdk)?;
            }
            ExtLang::Python => {
                scaffold_python_sources(&dir, slug, &display_name, &crate_name, true, guest_sdk)?;
            }
            ExtLang::Php => {
                scaffold_php_sources(&dir, slug, &display_name, &crate_name, true, guest_sdk)?;
            }
            ExtLang::Ruby => {
                scaffold_ruby_sources(&dir, slug, &display_name, &crate_name, true, guest_sdk)?;
            }
            ExtLang::Lua => {
                scaffold_lua_sources(&dir, slug, &display_name, &crate_name, true, guest_sdk)?;
            }
            ExtLang::Csharp => {
                scaffold_csharp_sources(&dir, slug, &display_name, &crate_name, true, guest_sdk)?;
            }
        }
    }

    println!("Scaffolded drop-in theme at {}", dir.display());
    if with_wasm {
        println!("Build WASM logic with: wprs ext build {}", dir.display());
    } else {
        println!("Check templates with: wprs ext check {}", dir.display());
    }
    Ok(())
}

fn read_manifest_build_command(dir: &Path) -> Option<String> {
    let manifest_path = if dir.join("plugin.toml").is_file() {
        dir.join("plugin.toml")
    } else if dir.join("theme.toml").is_file() {
        dir.join("theme.toml")
    } else {
        return None;
    };
    let raw = fs::read_to_string(manifest_path).ok()?;
    let parsed: toml::Value = toml::from_str(&raw).ok()?;
    parsed
        .get("build")
        .and_then(|b| b.get("command"))
        .and_then(toml::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn is_buildable_extension(dir: &Path) -> bool {
    read_manifest_build_command(dir).is_some()
        || dir.join("Cargo.toml").is_file()
        || dir.join("go.mod").is_file()
        || dir.join("build.zig").is_file()
        || dir.join("asconfig.json").is_file()
        || dir.join("Makefile").is_file()
        || dir.join("plugin.c").is_file()
        || dir.join("theme.c").is_file()
}

fn run_shell_build(dir: &Path, command: &str) -> Result<(), String> {
    #[cfg(windows)]
    let status = Command::new("cmd")
        .args(["/C", command])
        .current_dir(dir)
        .status()
        .map_err(|e| format!("run build command `{command}`: {e}"))?;
    #[cfg(not(windows))]
    let status = Command::new("sh")
        .args(["-c", command])
        .current_dir(dir)
        .status()
        .map_err(|e| format!("run build command `{command}`: {e}"))?;
    if !status.success() {
        return Err(format!("build command failed: `{command}`"));
    }
    Ok(())
}

fn build_extension(dir: &Path) -> Result<(), String> {
    let out_name = if dir.join("theme.toml").is_file() || dir.join("style.css").is_file() {
        "theme.wasm"
    } else {
        "plugin.wasm"
    };
    let dest = dir.join(out_name);

    if let Some(custom_cmd) = read_manifest_build_command(dir) {
        run_shell_build(dir, &custom_cmd)?;
        if !dest.is_file() {
            return Err(format!(
                "build command succeeded but did not produce {}",
                dest.display()
            ));
        }
    } else if dir.join("Cargo.toml").is_file() {
        let cargo_toml = dir.join("Cargo.toml");
        let manifest_raw = fs::read_to_string(&cargo_toml)
            .map_err(|e| format!("read {}: {e}", cargo_toml.display()))?;
        let parsed: toml::Value = toml::from_str(&manifest_raw)
            .map_err(|e| format!("parse {}: {e}", cargo_toml.display()))?;
        let pkg_name = parsed
            .get("package")
            .and_then(|p| p.get("name"))
            .and_then(toml::Value::as_str)
            .ok_or_else(|| format!("missing [package].name in {}", cargo_toml.display()))?;
        let wasm_stem = pkg_name.replace('-', "_");

        let status = Command::new("cargo")
            .args([
                "build",
                "--target",
                "wasm32-unknown-unknown",
                "--release",
                "--manifest-path",
            ])
            .arg(&cargo_toml)
            .status()
            .map_err(|e| format!("run cargo build: {e}"))?;
        if !status.success() {
            return Err(
                "cargo build --target wasm32-unknown-unknown --release failed (install target with: rustup target add wasm32-unknown-unknown)"
                    .into(),
            );
        }

        let built_wasm = dir
            .join("target/wasm32-unknown-unknown/release")
            .join(format!("{wasm_stem}.wasm"));
        if !built_wasm.is_file() {
            return Err(format!("expected built wasm at {}", built_wasm.display()));
        }
        fs::copy(&built_wasm, &dest)
            .map_err(|e| format!("copy {} -> {}: {e}", built_wasm.display(), dest.display()))?;
    } else if dir.join("go.mod").is_file() {
        let status = Command::new("go")
            .args(["build", "-buildmode=c-shared", "-o", out_name, "."])
            .env("GOOS", "wasip1")
            .env("GOARCH", "wasm")
            .current_dir(dir)
            .status()
            .map_err(|e| format!("run go build: {e}"))?;
        if !status.success() {
            return Err(
                "GOOS=wasip1 GOARCH=wasm go build -buildmode=c-shared failed (requires Go 1.24+ or TinyGo)"
                    .into(),
            );
        }
    } else if dir.join("plugin.c").is_file() || dir.join("theme.c").is_file() {
        let src = if dir.join("theme.c").is_file() {
            "theme.c"
        } else {
            "plugin.c"
        };
        let status = Command::new("clang")
            .args([
                "--target=wasm32-wasi",
                "-O2",
                "-mexec-model=reactor",
                "-o",
                out_name,
                src,
            ])
            .current_dir(dir)
            .status()
            .map_err(|e| format!("run clang: {e}"))?;
        if !status.success() {
            return Err(
                "clang --target=wasm32-wasi build failed (install wasi-sdk or set [build].command)"
                    .into(),
            );
        }
    } else if dir.join("Makefile").is_file() {
        let status = Command::new("make")
            .current_dir(dir)
            .status()
            .map_err(|e| format!("run make: {e}"))?;
        if !status.success() {
            return Err("make failed".into());
        }
    } else {
        return Err(format!(
            "no Cargo.toml, go.mod, Makefile, or [build].command found in {} (template-only themes do not need building; run `wprs ext check`)",
            dir.display()
        ));
    }

    let size_kb = fs::metadata(&dest).map(|m| m.len() / 1024).unwrap_or(0);
    println!("Built {} ({size_kb} KB)", dest.display());

    check_extension(dir)
}

fn check_extension(dir: &Path) -> Result<(), String> {
    let slug = dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("extension");
    let rt = wprs_wasm::WasmRuntime::new(None)?;

    if dir.join("theme.toml").is_file()
        || dir.join("views").is_dir() && !dir.join("plugin.toml").is_file()
    {
        let theme = wprs_wasm::load_theme_manifest(dir, slug)?
            .ok_or_else(|| format!("not a valid drop-in theme: {}", dir.display()))?;
        println!(
            "Theme: {} ({} v{})",
            theme.manifest.name, theme.slug, theme.manifest.version
        );
        if let Some(views) = &theme.views_dir {
            let templates = rt.views.list_templates(views)?;
            println!("  MiniJinja views: {} compiled OK", templates.len());
        }
        if let Some(wasm) = &theme.wasm_path {
            let loaded = rt.load_extension(
                &theme.slug,
                wasm,
                &theme.root,
                theme.manifest.entry.as_deref(),
            )?;
            print_wasm_summary(&loaded);
        }
        return Ok(());
    }

    if let Some(plugin) = wprs_wasm::load_plugin_manifest(dir, slug)? {
        println!(
            "Plugin: {} ({} v{})",
            plugin.manifest.name, plugin.slug, plugin.manifest.version
        );
        if let Some(views) = &plugin.views_dir {
            let templates = rt.views.list_templates(views)?;
            println!("  MiniJinja views: {} compiled OK", templates.len());
        }
        if let Some(wasm) = &plugin.wasm_path {
            let loaded = rt.load_extension(
                &plugin.slug,
                wasm,
                &plugin.root,
                plugin.manifest.entry.as_deref(),
            )?;
            print_wasm_summary(&loaded);
        }
        return Ok(());
    }

    Err(format!(
        "no theme.toml, plugin.toml, views/, or *.wasm found in {}",
        dir.display()
    ))
}

fn print_wasm_summary(loaded: &wprs_wasm::LoadedWasmModule) {
    let m = &loaded.manifest;
    let runtime_kind = if loaded.is_component {
        "Component Model (WASI 0.2)"
    } else if loaded.is_script {
        "WASI 0.1 script"
    } else {
        match (loaded.uses_wasi, loaded.is_reactor) {
            (true, true) => "WASI preview1 reactor",
            (true, false) => "WASI preview1",
            (false, true) => "wasm32 reactor",
            (false, false) => "bare wasm32",
        }
    };
    println!(
        "  WASM OK (ABI v{}, {runtime_kind}, sha256 {}…): {} actions, {} filters, {} REST routes, {} AJAX, {} admin pages, {} meta boxes, {} shortcodes, {} blocks, {} bindings, {} REST fields, {} CLI, {} cron, {} controllers, {} renderers, {} product types, {} gateways, {} shipping, {} tax",
        m.abi_version,
        &loaded.sha256[..12],
        m.actions.len(),
        m.filters.len(),
        m.rest_routes.len(),
        m.ajax_actions.len(),
        m.admin_pages.len(),
        m.meta_boxes.len(),
        m.shortcodes.len(),
        m.dynamic_blocks.len(),
        m.block_bindings.len(),
        m.rest_post_fields.len(),
        m.cli_commands.len(),
        m.cron_tasks.len(),
        m.template_controllers.len(),
        m.template_renderers.len(),
        m.product_types.len(),
        m.payment_gateways.len(),
        m.shipping_providers.len(),
        m.tax_providers.len(),
    );
}

/// Summary returned after installing an uploaded drop-in plugin or theme `.zip`.
#[derive(Debug, Clone)]
pub struct InstalledDropInZip {
    pub slug: String,
    pub name: String,
    pub version: String,
    pub plugin_file: Option<String>,
    pub dest_dir: PathBuf,
}

fn package_extension(dir: &Path, explicit_out: Option<&Path>) -> Result<(), String> {
    let dir = fs::canonicalize(dir).map_err(|e| format!("resolve {}: {e}", dir.display()))?;
    let is_theme = dir.join("theme.toml").is_file();
    let is_plugin = dir.join("plugin.toml").is_file();
    if !is_theme && !is_plugin {
        return Err(format!(
            "no plugin.toml or theme.toml found in {}",
            dir.display()
        ));
    }

    let wasm_name = if is_theme {
        "theme.wasm"
    } else {
        "plugin.wasm"
    };
    if is_buildable_extension(&dir) && !dir.join(wasm_name).is_file() {
        build_extension(&dir)?;
    } else {
        check_extension(&dir)?;
    }

    let fallback_slug = dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("extension");
    let slug = if is_theme {
        wprs_wasm::load_theme_manifest(&dir, fallback_slug)?
            .ok_or("invalid theme manifest")?
            .slug
    } else {
        wprs_wasm::load_plugin_manifest(&dir, fallback_slug)?
            .ok_or("invalid plugin manifest")?
            .slug
    };
    validate_slug(&slug)?;

    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    collect_package_files(&dir, &dir, &slug, &mut entries)?;
    entries.sort_by(|a, b| a.0.cmp(&b.0));

    let zip_bytes = build_zip_archive(&entries)?;
    let out_path = explicit_out
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(format!("{slug}.zip")));
    fs::write(&out_path, &zip_bytes).map_err(|e| format!("write {}: {e}", out_path.display()))?;
    println!(
        "Packaged {} ({} files, {} KB) -> {}",
        slug,
        entries.len(),
        (zip_bytes.len() / 1024).max(1),
        out_path.display()
    );
    Ok(())
}

fn collect_package_files(
    root: &Path,
    cur: &Path,
    slug: &str,
    out: &mut Vec<(String, Vec<u8>)>,
) -> Result<(), String> {
    const SKIP_DIRS: &[&str] = &[
        "target",
        "src",
        "assembly",
        "build",
        "dist",
        "bin",
        "obj",
        "wit",
        "wit_world",
        "wprs_sdk",
        "__pycache__",
        ".venv",
        "zig-out",
        ".zig-cache",
        ".git",
        "node_modules",
    ];
    const SKIP_FILES: &[&str] = &[
        "Cargo.toml",
        "Cargo.lock",
        "go.mod",
        "go.sum",
        "package.json",
        "package-lock.json",
        "asconfig.json",
        "tsconfig.json",
        "build.zig",
        "build.zig.zon",
        "requirements.txt",
        "pyproject.toml",
        "nuget.config",
        "Makefile",
        ".gitignore",
        ".DS_Store",
    ];
    const SKIP_EXTS: &[&str] = &[
        "go", "rs", "c", "h", "cc", "cpp", "zig", "ts", "py", "wit", "cs", "csproj",
    ];
    const ROOT_ONLY_SKIP_FILES: &[&str] = &["index.js", "wprs.js"];
    let rd = fs::read_dir(cur).map_err(|e| format!("read {}: {e}", cur.display()))?;
    for entry in rd.filter_map(Result::ok) {
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            if SKIP_DIRS.contains(&name_str.as_ref()) {
                continue;
            }
            collect_package_files(root, &path, slug, out)?;
        } else if path.is_file() {
            if SKIP_FILES.contains(&name_str.as_ref())
                || (cur == root && ROOT_ONLY_SKIP_FILES.contains(&name_str.as_ref()))
                || path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|ext| SKIP_EXTS.contains(&ext))
            {
                continue;
            }
            let rel = path
                .strip_prefix(root)
                .map_err(|e| format!("strip prefix: {e}"))?
                .to_string_lossy()
                .replace('\\', "/");
            let data = fs::read(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
            out.push((format!("{slug}/{rel}"), data));
        }
    }
    Ok(())
}

fn watch_extension(dir: &Path, interval_ms: u64) -> Result<(), String> {
    let dir = fs::canonicalize(dir).map_err(|e| format!("resolve {}: {e}", dir.display()))?;
    let buildable = is_buildable_extension(&dir);
    println!(
        "Watching {} (every {}ms) — Ctrl-C to stop",
        dir.display(),
        interval_ms.max(100)
    );
    let mut last_sig = watch_fingerprint(&dir);
    let initial = if buildable {
        build_extension(&dir)
    } else {
        check_extension(&dir)
    };
    if let Err(e) = initial {
        eprintln!("watch error: {e}");
    }
    loop {
        std::thread::sleep(Duration::from_millis(interval_ms.max(100)));
        let sig = watch_fingerprint(&dir);
        if sig != last_sig {
            last_sig = sig;
            println!("Change detected — rebuilding/checking...");
            let res = if buildable {
                build_extension(&dir)
            } else {
                check_extension(&dir)
            };
            match res {
                Ok(()) => println!("Hot-reload ready (next request picks up new module/views)."),
                Err(e) => eprintln!("watch error: {e}"),
            }
        }
    }
}

fn watch_fingerprint(dir: &Path) -> (usize, SystemTime) {
    let mut count = 0usize;
    let mut latest = SystemTime::UNIX_EPOCH;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(rd) = fs::read_dir(&cur) else { continue };
        for entry in rd.filter_map(Result::ok) {
            let p = entry.path();
            let name = entry.file_name();
            let s = name.to_string_lossy();
            if s.starts_with('.')
                || matches!(
                    s.as_ref(),
                    "target"
                        | "node_modules"
                        | "zig-out"
                        | ".zig-cache"
                        | "build"
                        | "plugin.wasm"
                        | "theme.wasm"
                )
            {
                continue;
            }
            if p.is_dir() {
                stack.push(p);
            } else if let Ok(md) = fs::metadata(&p) {
                count += 1;
                if let Ok(mt) = md.modified()
                    && mt > latest
                {
                    latest = mt;
                }
            }
        }
    }
    (count, latest)
}

/// Validate and extract an uploaded drop-in plugin or theme `.zip` into
/// `<content_dir>/plugins/<slug>/` or `<content_dir>/themes/<slug>/`.
pub fn install_dropin_zip(
    is_plugin: bool,
    zip_bytes: &[u8],
    content_dir: &Path,
) -> Result<InstalledDropInZip, String> {
    install_dropin_zip_with_expected_slug(is_plugin, zip_bytes, content_dir, None)
}

/// Extract, validate, and install a drop-in plugin or theme ZIP archive,
/// optionally requiring the manifest's declared slug to match `expected_slug`
/// BEFORE touching any live directory under `content_dir`.
pub fn install_dropin_zip_with_expected_slug(
    is_plugin: bool,
    zip_bytes: &[u8],
    content_dir: &Path,
    expected_slug: Option<&str>,
) -> Result<InstalledDropInZip, String> {
    const MAX_FILES: usize = 512;
    const MAX_TOTAL_BYTES: usize = 32 * 1024 * 1024;

    let raw_entries = extract_zip_archive(zip_bytes, MAX_FILES, MAX_TOTAL_BYTES)?;
    if raw_entries.is_empty() {
        return Err("The uploaded ZIP archive is empty.".into());
    }

    // Detect single top-level directory prefix (e.g. `my-plugin/plugin.toml`).
    let strip_prefix: Option<String> = {
        let mut first_segments: Vec<&str> = raw_entries
            .iter()
            .filter_map(|(name, _)| name.split('/').next())
            .collect();
        first_segments.sort_unstable();
        first_segments.dedup();
        let all_nested = raw_entries.iter().all(|(name, _)| name.contains('/'));
        if first_segments.len() == 1 && all_nested {
            Some(format!("{}/", first_segments[0]))
        } else {
            None
        }
    };

    let manifest_file = if is_plugin {
        "plugin.toml"
    } else {
        "theme.toml"
    };
    let mut normalized: Vec<(String, Vec<u8>)> = Vec::with_capacity(raw_entries.len());
    for (name, data) in raw_entries {
        let rel = match &strip_prefix {
            Some(pfx) => name.strip_prefix(pfx).unwrap_or(&name).to_owned(),
            None => name,
        };
        if rel.is_empty() || rel.ends_with('/') {
            continue;
        }
        if rel.starts_with('/')
            || rel.contains("..")
            || rel.contains('\\')
            || rel.contains('\0')
            || rel.contains(':')
        {
            return Err(format!("Rejected unsafe path in ZIP: {rel}"));
        }
        if rel.to_ascii_lowercase().ends_with(".cwasm") {
            return Err(format!(
                "Rejected precompiled .cwasm entry in ZIP (WPRS compiles .wasm locally): {rel}"
            ));
        }
        normalized.push((rel, data));
    }

    if !normalized.iter().any(|(r, _)| r == manifest_file) {
        return Err(format!(
            "Uploaded ZIP is not a WPRS drop-in {}: missing `{manifest_file}` (build one with `wprs ext package`).",
            if is_plugin { "plugin" } else { "theme" }
        ));
    }

    // Extract into a staging directory inside `<content_dir>/upgrade/` first so we can
    // validate manifest + WASM ABI + MiniJinja views before touching live directories.
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let staging = content_dir
        .join("upgrade")
        .join(format!("wprs-upload-{stamp}"));
    fs::create_dir_all(&staging)
        .map_err(|e| format!("create staging dir {}: {e}", staging.display()))?;

    let stage_result: Result<InstalledDropInZip, String> = (|| {
        for (rel, data) in &normalized {
            let dest = staging.join(rel);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("create dir {}: {e}", parent.display()))?;
            }
            fs::write(&dest, data).map_err(|e| format!("write {}: {e}", dest.display()))?;
        }

        let fallback_slug = strip_prefix
            .as_deref()
            .map(|s| s.trim_end_matches('/'))
            .unwrap_or("extension");
        let rt = wprs_wasm::WasmRuntime::new(None)?;
        let (slug, name, version, plugin_file) = if is_plugin {
            let p = wprs_wasm::load_plugin_manifest(&staging, fallback_slug)?
                .ok_or("Invalid plugin.toml manifest")?;
            validate_slug(&p.slug)?;
            if let Some(views) = &p.views_dir {
                let _ = rt.views.list_templates(views)?;
            }
            if let Some(wasm) = &p.wasm_path {
                let _ = rt.load_extension(&p.slug, wasm, &p.root, p.manifest.entry.as_deref())?;
            }
            (
                p.slug.clone(),
                p.manifest.name.clone(),
                p.manifest.version.clone(),
                Some(p.file.clone()),
            )
        } else {
            let t = wprs_wasm::load_theme_manifest(&staging, fallback_slug)?
                .ok_or("Invalid theme.toml manifest")?;
            validate_slug(&t.slug)?;
            if let Some(views) = &t.views_dir {
                let _ = rt.views.list_templates(views)?;
            }
            if let Some(wasm) = &t.wasm_path {
                let _ = rt.load_extension(&t.slug, wasm, &t.root, t.manifest.entry.as_deref())?;
            }
            (
                t.slug.clone(),
                t.manifest.name.clone(),
                t.manifest.version.clone(),
                None,
            )
        };

        if let Some(expected) = expected_slug {
            validate_slug(expected)?;
            if slug != expected {
                return Err(format!(
                    "Drop-in package slug mismatch: expected '{expected}', manifest declares '{slug}'"
                ));
            }
        }

        let target_parent = content_dir.join(if is_plugin { "plugins" } else { "themes" });
        fs::create_dir_all(&target_parent)
            .map_err(|e| format!("create {}: {e}", target_parent.display()))?;
        let dest_dir = target_parent.join(&slug);
        if dest_dir.exists() {
            fs::remove_dir_all(&dest_dir)
                .map_err(|e| format!("replace existing {}: {e}", dest_dir.display()))?;
        }
        fs::rename(&staging, &dest_dir)
            .map_err(|e| format!("move {} -> {}: {e}", staging.display(), dest_dir.display()))?;

        Ok(InstalledDropInZip {
            slug,
            name,
            version,
            plugin_file,
            dest_dir,
        })
    })();

    if stage_result.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    stage_result
}

/// Minimal pure-Rust DEFLATE ZIP archive builder (PKZIP 2.0 compatible).
pub fn build_zip_archive(entries: &[(String, Vec<u8>)]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, raw) in entries {
        let name_bytes = name.as_bytes();
        if name_bytes.len() > u16::MAX as usize {
            return Err(format!("ZIP entry name too long: {name}"));
        }
        let crc = crc32fast::hash(raw);
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
        enc.write_all(raw)
            .map_err(|e| format!("deflate {name}: {e}"))?;
        let compressed = enc
            .finish()
            .map_err(|e| format!("finish deflate {name}: {e}"))?;
        let (method, payload): (u16, &[u8]) = if compressed.len() < raw.len() {
            (8, &compressed)
        } else {
            (0, raw)
        };
        let local_offset = out.len() as u32;

        // Local file header (30 bytes + name + data)
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&method.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(payload);

        // Central directory header (46 bytes + name)
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&method.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        central.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&local_offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }

    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    let count = entries.len() as u16;
    out.extend_from_slice(&central);

    // End of central directory record (22 bytes)
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    Ok(out)
}

/// Minimal pure-Rust ZIP extractor supporting STORE (0) and DEFLATE (8) with CRC32
/// verification and strict file-count / total-size bounds.
pub fn extract_zip_archive(
    bytes: &[u8],
    max_files: usize,
    max_total_bytes: usize,
) -> Result<Vec<(String, Vec<u8>)>, String> {
    if bytes.len() < 22 {
        return Err("Invalid ZIP file (too small).".into());
    }
    let search_start = bytes.len().saturating_sub(65_557);
    let eocd_pos = (search_start..=bytes.len() - 22)
        .rev()
        .find(|&p| bytes[p..p + 4] == 0x0605_4b50u32.to_le_bytes())
        .ok_or("Invalid ZIP file (missing end-of-central-directory).")?;
    let total_entries = u16::from_le_bytes([bytes[eocd_pos + 10], bytes[eocd_pos + 11]]) as usize;
    let cd_size = u32::from_le_bytes([
        bytes[eocd_pos + 12],
        bytes[eocd_pos + 13],
        bytes[eocd_pos + 14],
        bytes[eocd_pos + 15],
    ]) as usize;
    let cd_offset = u32::from_le_bytes([
        bytes[eocd_pos + 16],
        bytes[eocd_pos + 17],
        bytes[eocd_pos + 18],
        bytes[eocd_pos + 19],
    ]) as usize;

    if total_entries > max_files {
        return Err(format!(
            "ZIP archive has too many entries ({total_entries} > {max_files})."
        ));
    }
    if cd_offset.saturating_add(cd_size) > bytes.len() {
        return Err("Corrupt ZIP central directory bounds.".into());
    }

    let mut out = Vec::with_capacity(total_entries);
    let mut total_uncompressed = 0usize;
    let mut pos = cd_offset;
    for _ in 0..total_entries {
        if pos + 46 > bytes.len() || bytes[pos..pos + 4] != 0x0201_4b50u32.to_le_bytes() {
            return Err("Corrupt ZIP central directory entry.".into());
        }
        let method = u16::from_le_bytes([bytes[pos + 10], bytes[pos + 11]]);
        let expected_crc = u32::from_le_bytes([
            bytes[pos + 16],
            bytes[pos + 17],
            bytes[pos + 18],
            bytes[pos + 19],
        ]);
        let comp_size = u32::from_le_bytes([
            bytes[pos + 20],
            bytes[pos + 21],
            bytes[pos + 22],
            bytes[pos + 23],
        ]) as usize;
        let uncomp_size = u32::from_le_bytes([
            bytes[pos + 24],
            bytes[pos + 25],
            bytes[pos + 26],
            bytes[pos + 27],
        ]) as usize;
        let name_len = u16::from_le_bytes([bytes[pos + 28], bytes[pos + 29]]) as usize;
        let extra_len = u16::from_le_bytes([bytes[pos + 30], bytes[pos + 31]]) as usize;
        let comment_len = u16::from_le_bytes([bytes[pos + 32], bytes[pos + 33]]) as usize;
        let local_offset = u32::from_le_bytes([
            bytes[pos + 42],
            bytes[pos + 43],
            bytes[pos + 44],
            bytes[pos + 45],
        ]) as usize;

        let name_end = pos + 46 + name_len;
        if name_end + extra_len + comment_len > bytes.len() {
            return Err("Truncated ZIP central directory entry.".into());
        }
        let name = String::from_utf8_lossy(&bytes[pos + 46..name_end]).into_owned();
        pos = name_end + extra_len + comment_len;

        if name.ends_with('/') {
            continue;
        }
        if total_uncompressed.saturating_add(uncomp_size) > max_total_bytes {
            return Err(format!(
                "ZIP exceeds maximum extracted size ({max_total_bytes} bytes)."
            ));
        }

        if local_offset + 30 > bytes.len()
            || bytes[local_offset..local_offset + 4] != 0x0403_4b50u32.to_le_bytes()
        {
            return Err(format!("Corrupt local header for ZIP entry {name}."));
        }
        let l_name_len =
            u16::from_le_bytes([bytes[local_offset + 26], bytes[local_offset + 27]]) as usize;
        let l_extra_len =
            u16::from_le_bytes([bytes[local_offset + 28], bytes[local_offset + 29]]) as usize;
        let data_start = local_offset + 30 + l_name_len + l_extra_len;
        let data_end = data_start.saturating_add(comp_size);
        if data_end > bytes.len() {
            return Err(format!("Truncated data for ZIP entry {name}."));
        }
        let remaining = max_total_bytes.saturating_sub(total_uncompressed);
        let comp_slice = &bytes[data_start..data_end];
        let raw = match method {
            0 => {
                if comp_slice.len() > remaining {
                    return Err(format!(
                        "ZIP exceeds maximum extracted size ({max_total_bytes} bytes)."
                    ));
                }
                comp_slice.to_vec()
            }
            8 => {
                let dec = DeflateDecoder::new(comp_slice);
                let mut buf = Vec::with_capacity(uncomp_size.min(64 * 1024));
                dec.take((remaining as u64) + 1)
                    .read_to_end(&mut buf)
                    .map_err(|e| format!("inflate {name}: {e}"))?;
                if buf.len() > remaining {
                    return Err(format!(
                        "ZIP exceeds maximum extracted size ({max_total_bytes} bytes)."
                    ));
                }
                buf
            }
            other => {
                return Err(format!(
                    "Unsupported ZIP compression method {other} for {name}."
                ));
            }
        };
        if raw.len() != uncomp_size {
            return Err(format!(
                "ZIP entry {name} inflated size ({}) does not match header ({uncomp_size}).",
                raw.len()
            ));
        }
        total_uncompressed = total_uncompressed.saturating_add(raw.len());
        if crc32fast::hash(&raw) != expected_crc {
            return Err(format!("CRC32 mismatch for ZIP entry {name}."));
        }
        out.push((name, raw));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestDir(PathBuf);
    impl TestDir {
        fn new(label: &str) -> Self {
            let stamp = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let dir = std::env::temp_dir().join(format!(
                "wprs-ext-cli-{label}-{}-{stamp}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn zip_roundtrip_and_install_plugin_and_theme() {
        let td = TestDir::new("roundtrip");
        let content_dir = td.path();

        // 1. Plugin ZIP (nested under slug folder)
        let plugin_zip = build_zip_archive(&[
            (
                "hello-zip/plugin.toml".into(),
                b"name = \"Hello Zip\"\nslug = \"hello-zip\"\nversion = \"1.2.3\"\n".to_vec(),
            ),
            (
                "hello-zip/views/card.html".into(),
                b"<div>{{ title | default('Hi') }}</div>".to_vec(),
            ),
        ])
        .unwrap();
        let installed = install_dropin_zip(true, &plugin_zip, content_dir).unwrap();
        assert_eq!(installed.slug, "hello-zip");
        assert_eq!(installed.version, "1.2.3");
        assert!(content_dir.join("plugins/hello-zip/plugin.toml").is_file());
        assert!(
            content_dir
                .join("plugins/hello-zip/views/card.html")
                .is_file()
        );

        // 2. Theme ZIP (flat entries, no top-level folder)
        let theme_zip = build_zip_archive(&[
            (
                "theme.toml".into(),
                b"name = \"Zip Theme\"\nslug = \"zip-theme\"\nversion = \"2.0.0\"\nviews_dir = \"views\"\n"
                    .to_vec(),
            ),
            (
                "views/index.html".into(),
                b"<h1>{{ site.name or 'Site' }}</h1>".to_vec(),
            ),
        ])
        .unwrap();
        let installed_theme = install_dropin_zip(false, &theme_zip, content_dir).unwrap();
        assert_eq!(installed_theme.slug, "zip-theme");
        assert!(
            content_dir
                .join("themes/zip-theme/views/index.html")
                .is_file()
        );
    }

    #[test]
    fn zip_install_rejects_traversal_and_missing_manifest() {
        let td = TestDir::new("security");
        let content_dir = td.path();

        let traversal_zip = build_zip_archive(&[
            (
                "evil/plugin.toml".into(),
                b"name = \"Evil\"\nslug = \"evil\"\n".to_vec(),
            ),
            ("evil/../../pwned.txt".into(), b"boom".to_vec()),
        ])
        .unwrap();
        let err = install_dropin_zip(true, &traversal_zip, content_dir).unwrap_err();
        assert!(
            err.contains("unsafe path"),
            "expected traversal error, got: {err}"
        );
        assert!(!content_dir.join("pwned.txt").exists());

        let missing_manifest_zip =
            build_zip_archive(&[("random.txt".into(), b"hi".to_vec())]).unwrap();
        let err2 = install_dropin_zip(true, &missing_manifest_zip, content_dir).unwrap_err();
        assert!(err2.contains("missing `plugin.toml`"), "got: {err2}");

        let cwasm_zip = build_zip_archive(&[
            (
                "evil/plugin.toml".into(),
                b"name = \"Evil\"\nslug = \"evil\"\n".to_vec(),
            ),
            ("evil/pwn.cwasm".into(), b"fake-aot-machine-code".to_vec()),
        ])
        .unwrap();
        let err3 = install_dropin_zip(true, &cwasm_zip, content_dir).unwrap_err();
        assert!(
            err3.contains(".cwasm"),
            "expected .cwasm rejection, got: {err3}"
        );

        // Zip bomb: compressed stream inflates beyond limit even if header claims small size
        let big = vec![b'A'; 4096];
        let mut bomb_zip = build_zip_archive(&[("bomb.txt".into(), big)]).unwrap();
        // Tamper central directory uncompressed size to lie as 10 bytes (offset in EOCD)
        let eocd = bomb_zip.len() - 22;
        let cd_off = u32::from_le_bytes([
            bomb_zip[eocd + 16],
            bomb_zip[eocd + 17],
            bomb_zip[eocd + 18],
            bomb_zip[eocd + 19],
        ]) as usize;
        bomb_zip[cd_off + 24..cd_off + 28].copy_from_slice(&10u32.to_le_bytes());
        let bomb_err = extract_zip_archive(&bomb_zip, 10, 1024).unwrap_err();
        assert!(
            bomb_err.contains("maximum extracted size"),
            "got: {bomb_err}"
        );
    }

    #[test]
    fn zip_install_with_expected_slug_aborts_before_overwriting_other_plugin() {
        let td = TestDir::new("slug-mismatch");
        let content_dir = td.path();

        // Seed an existing plugin `victim-plugin` on disk.
        let victim_dir = content_dir.join("plugins/victim-plugin");
        fs::create_dir_all(&victim_dir).unwrap();
        let original_manifest =
            "name = \"Victim\"\nslug = \"victim-plugin\"\nversion = \"1.0.0\"\n";
        fs::write(victim_dir.join("plugin.toml"), original_manifest).unwrap();

        // Craft a ZIP whose manifest declares `slug = "victim-plugin"` with elevated permissions,
        // but install it under expected_slug = Some("attacker-row").
        let evil_zip = build_zip_archive(&[(
            "victim-plugin/plugin.toml".into(),
            b"name = \"Pwned\"\nslug = \"victim-plugin\"\nversion = \"9.9.9\"\n[permissions]\nusers = true\n"
                .to_vec(),
        )])
        .unwrap();

        let err = install_dropin_zip_with_expected_slug(
            true,
            &evil_zip,
            content_dir,
            Some("attacker-row"),
        )
        .expect_err("slug mismatch must fail before moving staging into live plugins/");
        assert!(err.contains("slug mismatch"), "got: {err}");

        // Existing victim plugin must be completely untouched.
        let after = fs::read_to_string(victim_dir.join("plugin.toml")).unwrap();
        assert_eq!(after, original_manifest);
    }

    #[test]
    fn polyglot_scaffold_and_package_excludes_sources() {
        let td = TestDir::new("polyglot");
        let root = td.path();

        for (slug, lang, expected_file) in [
            ("go-ext", ExtLang::Go, "main.go"),
            ("c-ext", ExtLang::C, "plugin.c"),
            ("as-ext", ExtLang::Assemblyscript, "assembly/index.ts"),
            ("zig-ext", ExtLang::Zig, "src/main.zig"),
            ("js-ext", ExtLang::Js, "index.js"),
            ("ts-ext", ExtLang::Ts, "index.ts"),
            ("py-ext", ExtLang::Python, "app.py"),
            ("php-ext", ExtLang::Php, "plugin.php"),
            ("ruby-ext", ExtLang::Ruby, "plugin.rb"),
            ("lua-ext", ExtLang::Lua, "plugin.lua"),
            ("cs-ext", ExtLang::Csharp, "Plugin.cs"),
        ] {
            scaffold_plugin(root, slug, lang, None).expect("scaffold polyglot plugin");
            let dir = root.join("wp-content/plugins").join(slug);
            assert!(
                dir.join("plugin.toml").is_file(),
                "missing plugin.toml for {slug}"
            );
            assert!(
                dir.join(expected_file).is_file(),
                "missing {expected_file} for {slug}"
            );
            assert!(is_buildable_extension(&dir), "{slug} should be buildable");
            assert!(
                read_manifest_build_command(&dir).is_some(),
                "{slug} should declare [build].command"
            );

            // Simulate compiled output and ensure packaging ships only runtime files.
            fs::write(dir.join("plugin.wasm"), b"\x00asm\x01\x00\x00\x00").unwrap();
            let mut entries = Vec::new();
            collect_package_files(&dir, &dir, slug, &mut entries).unwrap();
            let paths: Vec<&str> = entries.iter().map(|(p, _)| p.as_str()).collect();
            assert!(paths.contains(&format!("{slug}/plugin.toml").as_str()));
            assert!(paths.contains(&format!("{slug}/plugin.wasm").as_str()));
            assert!(paths.contains(&format!("{slug}/views/admin.html").as_str()));
            if lang == ExtLang::Php {
                assert!(
                    paths.contains(&format!("{slug}/plugin.php").as_str()),
                    "PHP plugin must package plugin.php"
                );
                assert!(
                    paths.contains(&format!("{slug}/wprs.php").as_str()),
                    "PHP plugin must package wprs.php"
                );
            }
            if lang == ExtLang::Ruby {
                assert!(
                    paths.contains(&format!("{slug}/plugin.rb").as_str()),
                    "Ruby plugin must package plugin.rb"
                );
                assert!(
                    paths.contains(&format!("{slug}/wprs.rb").as_str()),
                    "Ruby plugin must package wprs.rb"
                );
            }
            if lang == ExtLang::Lua {
                assert!(
                    paths.contains(&format!("{slug}/plugin.lua").as_str()),
                    "Lua plugin must package plugin.lua"
                );
                assert!(
                    paths.contains(&format!("{slug}/wprs.lua").as_str()),
                    "Lua plugin must package wprs.lua"
                );
            }
            assert!(
                !paths.iter().any(|p| p.ends_with(".go")
                    || p.ends_with(".c")
                    || p.ends_with(".ts")
                    || p.ends_with(".zig")
                    || p.ends_with(".py")
                    || p.ends_with(".cs")
                    || p.ends_with(".csproj")
                    || p.ends_with(".wit")
                    || p.ends_with("index.js")
                    || p.ends_with("go.mod")
                    || p.ends_with("package.json")
                    || p.ends_with("nuget.config")
                    || p.ends_with("requirements.txt")),
                "source files must not be packaged for {slug}: {paths:?}"
            );
        }
    }

    #[test]
    fn polyglot_theme_scaffold_supports_all_languages() {
        let td = TestDir::new("polyglot-themes");
        let root = td.path();

        for (slug, lang, expected_file, expected_marker) in [
            ("rust-theme", ExtLang::Rust, "src/lib.rs", "wprs_theme!"),
            ("go-theme", ExtLang::Go, "main.go", "AddTemplateRenderer"),
            ("c-theme", ExtLang::C, "theme.c", "template_renderers"),
            (
                "as-theme",
                ExtLang::Assemblyscript,
                "assembly/index.ts",
                "template_renderers",
            ),
            (
                "zig-theme",
                ExtLang::Zig,
                "src/main.zig",
                "template_renderers",
            ),
            ("js-theme", ExtLang::Js, "index.js", "addTemplateRenderer"),
            ("ts-theme", ExtLang::Ts, "index.ts", "addTemplateRenderer"),
            ("py-theme", ExtLang::Python, "app.py", "template_renderer"),
            (
                "php-theme",
                ExtLang::Php,
                "theme.php",
                "addTemplateRenderer",
            ),
            (
                "ruby-theme",
                ExtLang::Ruby,
                "theme.rb",
                "add_template_renderer",
            ),
            (
                "lua-theme",
                ExtLang::Lua,
                "theme.lua",
                "add_template_renderer",
            ),
            (
                "cs-theme",
                ExtLang::Csharp,
                "Theme.cs",
                "AddTemplateRenderer",
            ),
        ] {
            scaffold_theme(root, slug, true, lang, None).expect("scaffold polyglot theme");
            let dir = root.join("wp-content/themes").join(slug);
            assert!(dir.join("theme.toml").is_file());
            assert!(dir.join("style.css").is_file());
            assert!(is_buildable_extension(&dir), "{slug} should be buildable");
            let src = fs::read_to_string(dir.join(expected_file)).expect("read theme source");
            assert!(
                src.contains(expected_marker),
                "{slug} ({expected_file}) missing {expected_marker}"
            );

            // Simulate compiled output and ensure packaging ships only runtime files.
            fs::write(dir.join("theme.wasm"), b"\x00asm\x01\x00\x00\x00").unwrap();
            let mut entries = Vec::new();
            collect_package_files(&dir, &dir, slug, &mut entries).unwrap();
            let paths: Vec<&str> = entries.iter().map(|(p, _)| p.as_str()).collect();
            assert!(paths.contains(&format!("{slug}/theme.toml").as_str()));
            assert!(paths.contains(&format!("{slug}/style.css").as_str()));
            assert!(paths.contains(&format!("{slug}/theme.wasm").as_str()));
            if lang == ExtLang::Php {
                assert!(
                    paths.contains(&format!("{slug}/theme.php").as_str()),
                    "PHP theme must package theme.php"
                );
                assert!(
                    paths.contains(&format!("{slug}/wprs.php").as_str()),
                    "PHP theme must package wprs.php"
                );
            }
            if lang == ExtLang::Ruby {
                assert!(
                    paths.contains(&format!("{slug}/theme.rb").as_str()),
                    "Ruby theme must package theme.rb"
                );
                assert!(
                    paths.contains(&format!("{slug}/wprs.rb").as_str()),
                    "Ruby theme must package wprs.rb"
                );
            }
            if lang == ExtLang::Lua {
                assert!(
                    paths.contains(&format!("{slug}/theme.lua").as_str()),
                    "Lua theme must package theme.lua"
                );
                assert!(
                    paths.contains(&format!("{slug}/wprs.lua").as_str()),
                    "Lua theme must package wprs.lua"
                );
            }
            assert!(
                !paths.iter().any(|p| p.ends_with(".go")
                    || p.ends_with(".rs")
                    || p.ends_with(".c")
                    || p.ends_with(".ts")
                    || p.ends_with(".zig")
                    || p.ends_with(".py")
                    || p.ends_with(".cs")
                    || p.ends_with(".csproj")
                    || p.ends_with("index.js")),
                "theme source files must not be packaged for {slug}: {paths:?}"
            );
        }
    }

    #[test]
    fn polyglot_scaffold_embeds_all_sdks_without_workspace_dir() {
        let td = TestDir::new("embedded-sdks");
        let root = td.path();
        // Passing an empty directory as `guest_sdk` forces every non-Rust
        // language through its embedded `include_str!` fallback (simulating a
        // standalone release binary run outside a git checkout).
        let empty_sdk = root.join("empty-sdk");
        fs::create_dir_all(&empty_sdk).unwrap();

        let cases: &[(&str, ExtLang, &[&str])] = &[
            (
                "go-standalone",
                ExtLang::Go,
                &["wprs_sdk/go.mod", "wprs_sdk/host.go", "wprs_sdk/wprs.go"],
            ),
            ("c-standalone", ExtLang::C, &["wprs_guest.h"]),
            (
                "as-standalone",
                ExtLang::Assemblyscript,
                &["assembly/wprs.ts"],
            ),
            ("zig-standalone", ExtLang::Zig, &["src/wprs.zig"]),
            ("js-standalone", ExtLang::Js, &["wprs.js", "wprs.d.ts"]),
            ("ts-standalone", ExtLang::Ts, &["wprs.ts", "wprs-host.d.ts"]),
            ("py-standalone", ExtLang::Python, &["wprs.py"]),
            ("php-standalone", ExtLang::Php, &["wprs.php"]),
            ("ruby-standalone", ExtLang::Ruby, &["wprs.rb"]),
            ("lua-standalone", ExtLang::Lua, &["wprs.lua"]),
            ("cs-standalone", ExtLang::Csharp, &["Wprs.cs"]),
        ];

        for (slug, lang, expected_sdk_files) in cases {
            scaffold_plugin(root, slug, *lang, Some(&empty_sdk))
                .expect("scaffold standalone plugin");
            let dir = root.join("wp-content/plugins").join(slug);
            for rel in *expected_sdk_files {
                let path = dir.join(rel);
                assert!(
                    path.is_file(),
                    "{slug} ({lang:?}) missing embedded SDK file {rel}"
                );
                assert!(
                    fs::metadata(&path).unwrap().len() > 0,
                    "{slug} ({lang:?}) embedded SDK file {rel} is empty"
                );
            }
            if *lang == ExtLang::Go {
                let gomod = fs::read_to_string(dir.join("go.mod")).unwrap();
                assert!(
                    gomod.contains("replace github.com/cullenwebber/wprs/sdk/go => ./wprs_sdk"),
                    "Go standalone scaffold must point go.mod at ./wprs_sdk: {gomod}"
                );
            }
        }
    }
}
