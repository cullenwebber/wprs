# Themes and Plugins

All themes and plugins live in a single directory: `wp-content/`.

```text
wp-content/
├── themes/
│   ├── twentytwentyfive/     # Block theme (theme.json + HTML templates, no Rust)
│   ├── twentytwentyfour/     # Block theme
│   ├── twentytwentythree/    # Block theme
│   └── twentytwentyone/      # Classic theme (Rust crate + style.css + assets/)
└── plugins/
    └── wprs-cf/              # Rust plugin crate + wprs-cf.php + assets
```

Static web assets inside any `wp-content/themes/<slug>/` or `wp-content/plugins/<slug>/` directory (`style.css`, `screenshot.png`, `assets/`, CSS, JS, images, fonts) are served automatically by `wprs`. Rust sources (`src/`, `Cargo.toml`, `Cargo.lock`, `target/`), PHP files, and config JSON (`theme.json`, `wprs-cf-json/`, `acf-json/`) are always kept private and stripped from release bundles.

## Block Themes (Zero Rust)

Block themes use `theme.json`, HTML `templates/`, `parts/`, `patterns/`, and `style.css`. `wprs` compiles the bundled block themes (`twentytwentyfive`, `twentytwentyfour`, `twentytwentythree`) into the binary; activate one in **Appearance → Themes** or via `wprs wp theme activate <slug>`.

Other block themes and child themes are not loaded yet: a theme directory copied into `wp-content/themes/` does not appear in the themes list, `wprs wp theme activate <slug>` reports that it could not be found, and if it is made active through the `stylesheet` and `template` options, front-end requests return 501 "Feature Not Yet Supported". Loading block themes from disk is tracked in [#8](https://github.com/cullenwebber/wprs/issues/8).

## Classic Themes

Because `wprs` executes no PHP, a classic theme is a Rust crate implementing `wprs_theme::classic::Theme<C>` alongside its `style.css` and `assets/` in the same `wp-content/themes/<slug>/` folder.

1. Scaffold a working starter theme:

```bash
wprs new theme my-theme
```

This creates `wp-content/themes/my-theme/` with `Cargo.toml`, `style.css`, `assets/css/theme.css`, and a ready-to-edit `src/lib.rs` implementing `header`, `footer`, `index`, `single`, `page`, and `404` templates.

2. Wire it into the workspace:
   - Add `"wp-content/themes/my-theme"` to `[workspace].members` in `Cargo.toml`.
   - Add `wprs-theme-my-theme = { path = "../../wp-content/themes/my-theme" }` to `crates/wprs/Cargo.toml`.
   - Add `&wprs_theme_my_theme::THEME` to `CLASSIC_THEMES` in `crates/wprs/src/main.rs`.

3. Rebuild and enable it in `wprs.toml`:

```bash
cargo build --release
```

```toml
[themes]
installed = ["my-theme"]
```

4. Activate it in **Appearance → Themes** or via:

```bash
wprs wp --config=wprs.toml theme activate my-theme
```

See `wp-content/themes/twentytwentyone/` for a complete production classic theme with customizer mods, nav menus, widgets, dark mode, and template parts.

## Plugins

1. Scaffold a plugin:

```bash
wprs new plugin my-plugin
```

This creates `wp-content/plugins/my-plugin/` with `Cargo.toml`, `my-plugin.php` (header descriptor for WP Admin), and `src/lib.rs` implementing `wprs_sdk::Plugin<C>`.

2. Wire it into the workspace:
   - Add `"wp-content/plugins/my-plugin"` to `[workspace].members` in `Cargo.toml`.
   - Add `wprs-plugin-my-plugin = { path = "../../wp-content/plugins/my-plugin" }` to `crates/wprs/Cargo.toml`.
   - Register the plugin in `crates/wprs/src/main.rs` alongside `wprs_plugin_cf`.

3. Rebuild and activate in **Plugins → Installed Plugins** or via:

```bash
wprs wp --config=wprs.toml plugin activate my-plugin
```
