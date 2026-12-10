//! `wp scaffold` (wp-cli/scaffold-command `Scaffold_Command`, WP-CLI 2.11.0).
//!
//! Ports all offline scaffolding subcommands: `post-type` (`@alias cpt`),
//! `taxonomy` (`@alias tax`), `block`, `child-theme`, `plugin`,
//! `plugin-tests`, and `theme-tests`. `underscores` (`@alias _s`) downloads
//! from underscores.me and stays `run: None` so `wp scaffold` usage is exact.

use super::format::{arg_string, truthy};
use super::{Arg, Assoc, Cli, Command, Halt, Param};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

const WP_VERSION: &str = "7.2";

const BLOCK_CATEGORY: Param = Param {
    name: "category",
    desc: "The category name to help users browse and discover your block.",
    options: &["common", "embed", "formatting", "layout", "widgets"],
    default: Some("widgets"),
};

const PLUGIN_CI: Param = Param {
    name: "ci",
    desc: "Choose a configuration file for a continuous integration provider.",
    options: &["circle", "gitlab", "github"],
    default: Some("circle"),
};

const TESTS_CI: Param = Param {
    name: "ci",
    desc: "Choose a configuration file for a continuous integration provider.",
    options: &["circle", "gitlab", "bitbucket", "github"],
    default: Some("circle"),
};

pub(super) static COMMANDS: &[Command] = &[
    Command {
        path: "scaffold block",
        alias: None,
        synopsis: "<slug> [--title=<title>] [--dashicon=<dashicon>] [--category=<category>] [--theme] [--plugin=<plugin>] [--force]",
        params: &[BLOCK_CATEGORY],
        run: Some(block),
    },
    Command {
        path: "scaffold child-theme",
        alias: None,
        synopsis: "<slug> --parent_theme=<slug> [--theme_name=<title>] [--author=<full-name>] [--author_uri=<uri>] [--theme_uri=<uri>] [--activate] [--enable-network] [--force]",
        params: &[],
        run: Some(child_theme),
    },
    Command {
        path: "scaffold plugin",
        alias: None,
        synopsis: "<slug> [--dir=<dirname>] [--plugin_name=<title>] [--plugin_description=<description>] [--plugin_author=<author>] [--plugin_author_uri=<url>] [--plugin_uri=<url>] [--skip-tests] [--ci=<provider>] [--activate] [--activate-network] [--force]",
        params: &[PLUGIN_CI],
        run: Some(plugin),
    },
    Command {
        path: "scaffold plugin-tests",
        alias: None,
        synopsis: "[<plugin>] [--dir=<dirname>] [--ci=<provider>] [--force]",
        params: &[TESTS_CI],
        run: Some(plugin_tests),
    },
    Command {
        path: "scaffold post-type",
        alias: Some("cpt"),
        synopsis: "<slug> [--label=<label>] [--textdomain=<textdomain>] [--dashicon=<dashicon>] [--theme] [--plugin=<plugin>] [--raw] [--force]",
        params: &[],
        run: Some(post_type),
    },
    Command {
        path: "scaffold taxonomy",
        alias: Some("tax"),
        synopsis: "<slug> [--post_types=<post-types>] [--label=<label>] [--textdomain=<textdomain>] [--theme] [--plugin=<plugin>] [--raw] [--force]",
        params: &[],
        run: Some(taxonomy),
    },
    Command {
        path: "scaffold theme-tests",
        alias: None,
        synopsis: "[<theme>] [--dir=<dirname>] [--ci=<provider>] [--force]",
        params: &[TESTS_CI],
        run: Some(theme_tests),
    },
    Command {
        path: "scaffold underscores",
        alias: Some("_s"),
        synopsis: "<slug> [--activate] [--enable-network] [--theme_name=<title>] [--author=<full-name>] [--author_uri=<uri>] [--sassify] [--woocommerce] [--force]",
        params: &[],
        run: Some(underscores),
    },
];

fn template_bytes(name: &str) -> &'static str {
    match name {
        ".editorconfig" => include_str!("scaffold_templates/dot-editorconfig"),
        ".phpcs.xml.dist" => include_str!("scaffold_templates/dot-phpcs.xml.dist"),
        "block-editor-css.mustache" => include_str!("scaffold_templates/block-editor-css.mustache"),
        "block-index-js.mustache" => include_str!("scaffold_templates/block-index-js.mustache"),
        "block-php.mustache" => include_str!("scaffold_templates/block-php.mustache"),
        "block-style-css.mustache" => include_str!("scaffold_templates/block-style-css.mustache"),
        "child_theme.mustache" => include_str!("scaffold_templates/child_theme.mustache"),
        "child_theme_functions.mustache" => {
            include_str!("scaffold_templates/child_theme_functions.mustache")
        }
        "install-wp-tests.sh" => include_str!("scaffold_templates/install-wp-tests.sh"),
        "phpunit.xml.dist" => include_str!("scaffold_templates/phpunit.xml.dist"),
        "plugin-bitbucket.mustache" => include_str!("scaffold_templates/plugin-bitbucket.mustache"),
        "plugin-bootstrap.mustache" => include_str!("scaffold_templates/plugin-bootstrap.mustache"),
        "plugin-circle.mustache" => include_str!("scaffold_templates/plugin-circle.mustache"),
        "plugin-distignore.mustache" => {
            include_str!("scaffold_templates/plugin-distignore.mustache")
        }
        "plugin-github.mustache" => include_str!("scaffold_templates/plugin-github.mustache"),
        "plugin-gitignore.mustache" => include_str!("scaffold_templates/plugin-gitignore.mustache"),
        "plugin-gitlab.mustache" => include_str!("scaffold_templates/plugin-gitlab.mustache"),
        "plugin-gruntfile.mustache" => include_str!("scaffold_templates/plugin-gruntfile.mustache"),
        "plugin-packages.mustache" => include_str!("scaffold_templates/plugin-packages.mustache"),
        "plugin-readme.mustache" => include_str!("scaffold_templates/plugin-readme.mustache"),
        "plugin-test-sample.mustache" => {
            include_str!("scaffold_templates/plugin-test-sample.mustache")
        }
        "plugin.mustache" => include_str!("scaffold_templates/plugin.mustache"),
        "post_type.mustache" => include_str!("scaffold_templates/post_type.mustache"),
        "post_type_extended.mustache" => {
            include_str!("scaffold_templates/post_type_extended.mustache")
        }
        "taxonomy.mustache" => include_str!("scaffold_templates/taxonomy.mustache"),
        "taxonomy_extended.mustache" => {
            include_str!("scaffold_templates/taxonomy_extended.mustache")
        }
        "theme-bootstrap.mustache" => include_str!("scaffold_templates/theme-bootstrap.mustache"),
        "theme-test-sample.mustache" => {
            include_str!("scaffold_templates/theme-test-sample.mustache")
        }
        _ => "",
    }
}

#[derive(Clone)]
enum MVal {
    Str(String),
    Bool(bool),
    List(Vec<String>),
}

impl MVal {
    fn is_truthy(&self) -> bool {
        match self {
            MVal::Str(s) => !s.is_empty(),
            MVal::Bool(b) => *b,
            MVal::List(v) => !v.is_empty(),
        }
    }
}

fn mustache_render(template_name: &str, data: &HashMap<String, MVal>) -> String {
    render_mustache_str(template_bytes(template_name), data, None)
}

/// Faithful subset of `Mustache_Engine::render` (unescaped, with standalone
/// section line handling, matching `WP_CLI\Utils\mustache_render`).
fn render_mustache_str(template: &str, data: &HashMap<String, MVal>, dot: Option<&str>) -> String {
    let mut out = String::with_capacity(template.len());
    let mut pos = 0;
    let bytes = template.as_bytes();
    while pos < bytes.len() {
        let Some(rel) = template[pos..].find("{{") else {
            out.push_str(&template[pos..]);
            break;
        };
        let open = pos + rel;
        let Some(end_rel) = template[open + 2..].find("}}") else {
            out.push_str(&template[pos..]);
            break;
        };
        let close = open + 2 + end_rel + 2;
        let tag_inner = template[open + 2..close - 2].trim();

        if let Some(sec_name) = tag_inner.strip_prefix('#').map(str::trim) {
            let close_pat = format!("{{{{/{sec_name}}}}}");
            let Some(sec_end_rel) = template[close..].find(&close_pat) else {
                out.push_str(&template[pos..close]);
                pos = close;
                continue;
            };
            let sec_close_open = close + sec_end_rel;
            let sec_close_end = sec_close_open + close_pat.len();

            // Standalone opening tag?
            let (before_open, body_start) = strip_standalone(template, pos, open, close);
            out.push_str(&template[pos..before_open]);

            // Standalone closing tag?
            let (body_end, next_pos) =
                strip_standalone(template, body_start, sec_close_open, sec_close_end);
            let body = &template[body_start..body_end];

            if let Some(val) = data.get(sec_name) {
                match val {
                    MVal::List(items) => {
                        for item in items {
                            out.push_str(&render_mustache_str(body, data, Some(item.as_str())));
                        }
                    }
                    _ if val.is_truthy() => {
                        out.push_str(&render_mustache_str(body, data, dot));
                    }
                    _ => {}
                }
            }
            pos = next_pos;
        } else {
            out.push_str(&template[pos..open]);
            if tag_inner == "." {
                if let Some(d) = dot {
                    out.push_str(d);
                }
            } else if let Some(val) = data.get(tag_inner) {
                match val {
                    MVal::Str(s) => out.push_str(s),
                    MVal::Bool(true) => out.push('1'),
                    MVal::Bool(false) | MVal::List(_) => {}
                }
            }
            pos = close;
        }
    }
    out
}

/// If the tag `open..close` is the only non-whitespace content on its line,
/// strip the leading horizontal whitespace on that line and the trailing
/// horizontal whitespace + single newline after the tag.
fn strip_standalone(template: &str, min_pos: usize, open: usize, close: usize) -> (usize, usize) {
    let bytes = template.as_bytes();
    let mut line_start = open;
    while line_start > min_pos && bytes[line_start - 1] != b'\n' {
        line_start -= 1;
    }
    let only_ws_before = bytes[line_start..open]
        .iter()
        .all(|&b| b == b' ' || b == b'\t');
    let at_line_start = line_start == 0 || bytes[line_start - 1] == b'\n';
    if !only_ws_before || !at_line_start {
        return (open, close);
    }
    let mut after = close;
    while after < bytes.len() && (bytes[after] == b' ' || bytes[after] == b'\t') {
        after += 1;
    }
    if after < bytes.len() && bytes[after] == b'\r' {
        after += 1;
    }
    if after < bytes.len() && bytes[after] == b'\n' {
        (line_start, after + 1)
    } else if after == bytes.len() {
        (line_start, after)
    } else {
        (open, close)
    }
}

fn flag(assoc: &Assoc, name: &str) -> bool {
    assoc.get(name).is_some_and(|a| truthy(&arg_string(a)))
}

fn assoc_str<'a>(assoc: &'a Assoc, name: &str) -> Option<&'a str> {
    assoc.str(name)
}

fn ucfirst(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(c) => c.to_ascii_uppercase().to_string() + chars.as_str(),
    }
}

fn ucwords_space(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut new_word = true;
    for ch in s.chars() {
        if matches!(ch, ' ' | '\t' | '\r' | '\n' | '\x0b' | '\x0c') {
            new_word = true;
            out.push(ch);
        } else if new_word {
            out.push(ch.to_ascii_uppercase());
            new_word = false;
        } else {
            out.push(ch);
        }
    }
    out
}

/// WordPress `esc_js()`.
fn esc_js(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '\r' => {}
            '\n' => out.push_str("\\n"),
            _ => out.push(ch),
        }
    }
    out
}

fn extract_dashicon(assoc: &Assoc) -> Option<String> {
    let raw = assoc.get("dashicon").map(arg_string)?;
    if !truthy(&raw) {
        return None;
    }
    Some(raw.replace("dashicons-", "").replace("dashicon-", ""))
}

fn active_template_slug(cli: &mut Cli) -> String {
    wprs_options::get(&mut cli.ctx, "template", Some(wprs_php::Value::Null))
        .ok()
        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "twentytwentyfive".to_string())
}

fn active_stylesheet_slug(cli: &mut Cli) -> String {
    wprs_options::get(&mut cli.ctx, "stylesheet", Some(wprs_php::Value::Null))
        .ok()
        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "twentytwentyfive".to_string())
}

fn get_theme_name(cli: &mut Cli, theme_arg: Option<&Arg>) -> String {
    match theme_arg {
        Some(Arg::Str(s)) => s.to_ascii_lowercase(),
        Some(Arg::Bool(true)) => active_template_slug(cli).to_ascii_lowercase(),
        _ => String::new(),
    }
}

fn get_textdomain(cli: &mut Cli, textdomain: &str, assoc: &Assoc) -> String {
    if !textdomain.is_empty() {
        return textdomain.to_string();
    }
    if assoc.get("theme").is_some_and(|a| truthy(&arg_string(a))) {
        return get_theme_name(cli, assoc.get("theme"));
    }
    if let Some(Arg::Str(plugin)) = assoc.get("plugin")
        && truthy(plugin)
    {
        return plugin.clone();
    }
    "YOUR-TEXTDOMAIN".to_string()
}

fn resolve_existing_theme_dir(root: &Path, slug: &str) -> std::path::PathBuf {
    let direct = root.join("wp-content/themes").join(slug);
    if direct.is_dir() {
        return direct;
    }
    let assets = root.join("assets/wp-content/themes").join(slug);
    if assets.is_dir() {
        return assets;
    }
    direct
}

fn get_output_path(cli: &mut Cli, assoc: &Assoc, subdir: &str) -> Result<Option<String>, Halt> {
    if let Some(theme_arg) = assoc.get("theme")
        && truthy(&arg_string(theme_arg))
    {
        let (path, label) = match theme_arg {
            Arg::Str(t) => (resolve_existing_theme_dir(&cli.root, t), t.clone()),
            Arg::Bool(true) => {
                let sheet = active_stylesheet_slug(cli);
                (
                    resolve_existing_theme_dir(&cli.root, &sheet),
                    "1".to_string(),
                )
            }
            Arg::Bool(false) => return Ok(None),
        };
        if !path.is_dir() {
            return Err(cli.error(&format!("Can't find '{label}' theme.")));
        }
        return Ok(Some(format!("{}{subdir}", path.to_string_lossy())));
    }
    if let Some(plugin_arg) = assoc.get("plugin")
        && truthy(&arg_string(plugin_arg))
    {
        let plugin = arg_string(plugin_arg);
        let path = cli.root.join("wp-content/plugins").join(&plugin);
        if !path.is_dir() {
            return Err(cli.error(&format!("Can't find '{plugin}' plugin.")));
        }
        return Ok(Some(format!("{}{subdir}", path.to_string_lossy())));
    }
    Ok(None)
}

fn canonicalize_path(path: &str) -> String {
    if path.is_empty() || path == "/" {
        return path.to_string();
    }
    let mut owned = path.replace('\\', "/");
    if owned.ends_with('.') {
        owned.push('/');
    }
    let mut out: Vec<&str> = Vec::new();
    for seg in owned.split('/') {
        if seg == ".." {
            out.pop();
        } else if seg != "." {
            out.push(seg);
        }
    }
    out.join("/")
}

fn check_target_directory(cli: &Cli, kind: &str, target_dir: &str) -> Option<String> {
    let canon = canonicalize_path(target_dir);
    let parent_dir = match canon.rfind('/') {
        Some(0) => "/",
        Some(i) => &canon[..i],
        None => ".",
    };
    let expected = if kind == "theme" {
        cli.root
            .join("wp-content/themes")
            .to_string_lossy()
            .replace('\\', "/")
    } else {
        cli.root
            .join("wp-content/plugins")
            .to_string_lossy()
            .replace('\\', "/")
    };
    let assets_expected = if kind == "theme" {
        Some(
            cli.root
                .join("assets/wp-content/themes")
                .to_string_lossy()
                .replace('\\', "/"),
        )
    } else {
        None
    };
    if parent_dir != expected && assets_expected.as_deref() != Some(parent_dir) {
        return Some(format!(
            "The target directory '{target_dir}' is not in '{expected}'."
        ));
    }
    None
}

fn prompt_if_overwrite(cli: &mut Cli, filename: &str, force: bool) -> bool {
    if !Path::new(filename).exists() {
        return true;
    }
    cli.warning("File already exists.");
    cli.log(filename.as_bytes());
    let should_write = if force {
        true
    } else {
        loop {
            super::format::out(b"Skip this file, or replace it with scaffolding? [s/r]: ");
            let mut ans = String::new();
            let n = std::io::stdin().read_line(&mut ans).unwrap_or(0);
            if n == 0 {
                break false;
            }
            match ans.trim() {
                "r" => break true,
                "s" => break false,
                _ => continue,
            }
        }
    };
    let outcome = if should_write {
        "Replacing\n"
    } else {
        "Skipping\n"
    };
    cli.log(outcome.as_bytes());
    should_write
}

fn create_files(cli: &mut Cli, files: &[(&str, String)], force: bool) -> Result<Vec<String>, Halt> {
    let mut wrote = Vec::new();
    for (filename, contents) in files {
        if !prompt_if_overwrite(cli, filename, force) {
            continue;
        }
        let p = Path::new(filename);
        if let Some(parent) = p.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if fs::write(p, contents.as_bytes()).is_err() {
            return Err(cli.error(&format!("Error creating file: {filename}")));
        }
        wrote.push((*filename).to_string());
    }
    Ok(wrote)
}

fn log_written(cli: &mut Cli, wrote: &[String], skip_msg: &str, success_msg: &str) {
    if wrote.is_empty() {
        cli.log(skip_msg.as_bytes());
    } else {
        cli.success(success_msg);
    }
}

/// `Scaffold_Command::post_type` (`@alias cpt`).
fn post_type(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let slug = &args[0];
    if slug.len() > 20 {
        return Err(cli.error("Post type slugs cannot exceed 20 characters in length."));
    }
    let mut defaults = HashMap::new();
    defaults.insert("textdomain", "");
    defaults.insert("dashicon", "admin-post");
    scaffold_entity(
        cli,
        slug,
        assoc,
        defaults,
        "/post-types/",
        ("post_type.mustache", "post_type_extended.mustache"),
    )
}

/// `Scaffold_Command::taxonomy` (`@alias tax`).
fn taxonomy(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let slug = &args[0];
    let quoted_post_types;
    let mut defaults = HashMap::new();
    defaults.insert("textdomain", "");
    if let Some(pt) = assoc.get("post_types").map(arg_string) {
        let parts: Vec<&str> = pt.split(',').collect();
        quoted_post_types = format!("'{}'", parts.join("', '"));
        defaults.insert("post_types", quoted_post_types.as_str());
    } else {
        defaults.insert("post_types", "'post'");
    }
    scaffold_entity(
        cli,
        slug,
        assoc,
        defaults,
        "/taxonomies/",
        ("taxonomy.mustache", "taxonomy_extended.mustache"),
    )
}

fn scaffold_entity(
    cli: &mut Cli,
    slug: &str,
    assoc: &Assoc,
    defaults: HashMap<&str, &str>,
    subdir: &str,
    templates: (&str, &str),
) -> Result<(), Halt> {
    let default_label = slug.to_ascii_lowercase().replace(['_', '-'], " ");
    let label = assoc.get("label").map(arg_string).unwrap_or(default_label);
    let raw_mode = flag(assoc, "raw");

    let mut vars: HashMap<String, MVal> = HashMap::new();
    for (k, default_v) in &defaults {
        let v = if *k == "post_types" {
            (*default_v).to_string()
        } else {
            assoc
                .get(k)
                .map(arg_string)
                .unwrap_or_else(|| (*default_v).to_string())
        };
        vars.insert((*k).to_string(), MVal::Str(v));
    }
    if let Some(dashicon) = extract_dashicon(assoc) {
        vars.insert("dashicon".into(), MVal::Str(dashicon));
    }
    vars.insert("slug".into(), MVal::Str(slug.to_string()));
    let td_in = match vars.get("textdomain") {
        Some(MVal::Str(s)) => s.clone(),
        _ => String::new(),
    };
    vars.insert(
        "textdomain".into(),
        MVal::Str(get_textdomain(cli, &td_in, assoc)),
    );
    let label_ucfirst = ucfirst(&label);
    let label_plural = pluralize(&label);
    let label_plural_ucfirst = ucfirst(&label_plural);
    vars.insert("label".into(), MVal::Str(label));
    vars.insert("label_ucfirst".into(), MVal::Str(label_ucfirst));
    vars.insert("label_plural".into(), MVal::Str(label_plural));
    vars.insert(
        "label_plural_ucfirst".into(),
        MVal::Str(label_plural_ucfirst),
    );

    let machine_name = slug.replace('-', "_");
    let raw_output = mustache_render(templates.0, &vars);
    let final_output = if raw_mode {
        raw_output
    } else {
        vars.insert("machine_name".into(), MVal::Str(machine_name));
        vars.insert("output".into(), MVal::Str(raw_output));
        mustache_render(templates.1, &vars)
    };

    if let Some(path) = get_output_path(cli, assoc, subdir)?
        && !path.is_empty()
    {
        let filename = format!("{path}{slug}.php");
        let force = flag(assoc, "force");
        let wrote = create_files(cli, &[(&filename, final_output)], force)?;
        log_written(
            cli,
            &wrote,
            &format!("Skipped creating '{filename}'."),
            &format!("Created '{filename}'."),
        );
    } else {
        let mut stdout = std::io::stdout().lock();
        let _ = stdout.write_all(final_output.as_bytes());
    }
    Ok(())
}

fn is_valid_block_slug(slug: &str) -> bool {
    let mut bytes = slug.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    first.is_ascii_lowercase()
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// `Scaffold_Command::block`.
fn block(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let slug = &args[0];
    if !is_valid_block_slug(slug) {
        return Err(cli.error(
            "Invalid block slug specified. Block slugs can contain only lowercase alphanumeric characters or dashes, and start with a letter.",
        ));
    }
    let title = assoc
        .get("title")
        .map(arg_string)
        .unwrap_or_else(|| slug.replace('-', " "));
    let category = assoc
        .get("category")
        .map(arg_string)
        .unwrap_or_else(|| "widgets".to_string());
    let title_ucfirst = ucfirst(&title);
    let title_ucfirst_js = esc_js(&title_ucfirst);

    let mut data: HashMap<String, MVal> = HashMap::new();
    data.insert("title".into(), MVal::Str(title));
    data.insert("category".into(), MVal::Str(category));
    data.insert("slug".into(), MVal::Str(slug.to_string()));
    data.insert("title_ucfirst".into(), MVal::Str(title_ucfirst.clone()));
    data.insert("title_ucfirst_js".into(), MVal::Str(title_ucfirst_js));
    if let Some(dashicon) = extract_dashicon(assoc) {
        data.insert("dashicon".into(), MVal::Str(dashicon));
    }

    if let Some(plugin_arg) = assoc.get("plugin") {
        let plugin_str = arg_string(plugin_arg);
        if !plugin_str
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(cli.error(
                "Invalid plugin name specified. The block editor can only register blocks for plugins that have nothing but lowercase alphanumeric characters or dashes in their slug.",
            ));
        }
    }

    let has_plugin = assoc.get("plugin").is_some_and(|a| truthy(&arg_string(a)));
    let namespace = if has_plugin {
        arg_string(assoc.get("plugin").unwrap())
    } else {
        get_theme_name(cli, assoc.get("theme"))
    };
    data.insert("namespace".into(), MVal::Str(namespace));
    data.insert("machine_name".into(), MVal::Str(slug.replace('-', "_")));
    data.insert("plugin".into(), MVal::Bool(has_plugin));
    data.insert("theme".into(), MVal::Bool(!has_plugin));

    let Some(block_dir) = get_output_path(cli, assoc, "/blocks")? else {
        return Err(cli.error("No plugin or theme selected."));
    };

    let f_php = format!("{block_dir}/{slug}.php");
    let f_js = format!("{block_dir}/{slug}/index.js");
    let f_ed = format!("{block_dir}/{slug}/editor.css");
    let f_st = format!("{block_dir}/{slug}/style.css");
    let files = [
        (f_php.as_str(), mustache_render("block-php.mustache", &data)),
        (
            f_js.as_str(),
            mustache_render("block-index-js.mustache", &data),
        ),
        (
            f_ed.as_str(),
            mustache_render("block-editor-css.mustache", &data),
        ),
        (
            f_st.as_str(),
            mustache_render("block-style-css.mustache", &data),
        ),
    ];
    let force = flag(assoc, "force");
    let wrote = create_files(cli, &files, force)?;
    log_written(
        cli,
        &wrote,
        "All block files were skipped.",
        &format!("Created block '{title_ucfirst}'."),
    );
    Ok(())
}

/// `Scaffold_Command::child_theme`.
fn child_theme(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let theme_slug = &args[0];
    if theme_slug == "." || theme_slug == ".." {
        return Err(cli.error("Invalid theme slug specified. The slug cannot be '.' or '..'."));
    }
    let parent_theme = assoc_str(assoc, "parent_theme").unwrap_or("").to_string();
    let theme_name = assoc
        .get("theme_name")
        .map(arg_string)
        .unwrap_or_else(|| ucfirst(theme_slug));
    let author = assoc
        .get("author")
        .map(arg_string)
        .unwrap_or_else(|| "Me".to_string());
    let author_uri = assoc.get("author_uri").map(arg_string).unwrap_or_default();
    let theme_uri = assoc.get("theme_uri").map(arg_string).unwrap_or_default();

    let mut data: HashMap<String, MVal> = HashMap::new();
    data.insert("slug".into(), MVal::Str(theme_slug.to_string()));
    data.insert("parent_theme".into(), MVal::Str(parent_theme.clone()));
    data.insert(
        "parent_theme_function_safe".into(),
        MVal::Str(parent_theme.replace([' ', '-'], "_")),
    );
    data.insert(
        "description".into(),
        MVal::Str(format!("{} child theme.", ucfirst(&parent_theme))),
    );
    data.insert("theme_name".into(), MVal::Str(theme_name));
    data.insert("author".into(), MVal::Str(author));
    data.insert("author_uri".into(), MVal::Str(author_uri));
    data.insert("theme_uri".into(), MVal::Str(theme_uri));

    let theme_dir = format!(
        "{}/wp-content/themes/{theme_slug}",
        cli.root.to_string_lossy()
    );
    if let Some(err) = check_target_directory(cli, "theme", &theme_dir) {
        return Err(cli.error(&format!("Invalid theme slug specified. {err}")));
    }

    let _ = fs::create_dir_all(cli.root.join("wp-content/themes"));
    let f_style = format!("{theme_dir}/style.css");
    let f_func = format!("{theme_dir}/functions.php");
    let f_ec = format!("{theme_dir}/.editorconfig");
    let files = [
        (
            f_style.as_str(),
            mustache_render("child_theme.mustache", &data),
        ),
        (
            f_func.as_str(),
            mustache_render("child_theme_functions.mustache", &data),
        ),
        (f_ec.as_str(), template_bytes(".editorconfig").to_string()),
    ];
    let force = flag(assoc, "force");
    let wrote = create_files(cli, &files, force)?;
    log_written(
        cli,
        &wrote,
        "All theme files were skipped.",
        &format!("Created '{theme_dir}'."),
    );

    if flag(assoc, "activate") {
        let _ = wprs_options::update(
            &mut cli.ctx,
            "template",
            wprs_php::Value::String(parent_theme.into_bytes()),
            &wprs_php::Value::Null,
        );
        let _ = wprs_options::update(
            &mut cli.ctx,
            "stylesheet",
            wprs_php::Value::String(theme_slug.as_bytes().to_vec()),
            &wprs_php::Value::Null,
        );
        cli.success(&format!("Switched to '{theme_slug}' theme."));
    } else if flag(assoc, "enable-network") {
        return Err(cli.error("This is not a multisite installation."));
    }
    Ok(())
}

/// `Scaffold_Command::plugin`.
fn plugin(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let plugin_slug = &args[0];
    if plugin_slug == "." || plugin_slug == ".." {
        return Err(cli.error("Invalid plugin slug specified. The slug cannot be '.' or '..'."));
    }
    let plugin_name = ucwords_space(&plugin_slug.replace('-', " "));
    let plugin_package = plugin_name.replace(' ', "_");

    let mut data: HashMap<String, MVal> = HashMap::new();
    data.insert("plugin_slug".into(), MVal::Str(plugin_slug.to_string()));
    data.insert(
        "plugin_name".into(),
        MVal::Str(
            assoc
                .get("plugin_name")
                .map(arg_string)
                .unwrap_or(plugin_name),
        ),
    );
    data.insert("plugin_package".into(), MVal::Str(plugin_package));
    data.insert(
        "plugin_description".into(),
        MVal::Str(
            assoc
                .get("plugin_description")
                .map(arg_string)
                .unwrap_or_else(|| "PLUGIN DESCRIPTION HERE".to_string()),
        ),
    );
    data.insert(
        "plugin_author".into(),
        MVal::Str(
            assoc
                .get("plugin_author")
                .map(arg_string)
                .unwrap_or_else(|| "YOUR NAME HERE".to_string()),
        ),
    );
    data.insert(
        "plugin_author_uri".into(),
        MVal::Str(
            assoc
                .get("plugin_author_uri")
                .map(arg_string)
                .unwrap_or_else(|| "YOUR SITE HERE".to_string()),
        ),
    );
    data.insert(
        "plugin_uri".into(),
        MVal::Str(
            assoc
                .get("plugin_uri")
                .map(arg_string)
                .unwrap_or_else(|| "PLUGIN SITE HERE".to_string()),
        ),
    );
    data.insert(
        "plugin_tested_up_to".into(),
        MVal::Str(WP_VERSION.to_string()),
    );
    data.insert("textdomain".into(), MVal::Str(plugin_slug.to_string()));

    let plugin_dir = if let Some(dir) = assoc.get("dir").map(arg_string).filter(|s| !s.is_empty()) {
        if !Path::new(&dir).is_dir() {
            return Err(cli.error("Cannot create plugin in directory that doesn't exist."));
        }
        format!("{dir}/{plugin_slug}")
    } else {
        let d = format!(
            "{}/wp-content/plugins/{plugin_slug}",
            cli.root.to_string_lossy()
        );
        let _ = fs::create_dir_all(cli.root.join("wp-content/plugins"));
        if let Some(err) = check_target_directory(cli, "plugin", &d) {
            return Err(cli.error(&format!("Invalid plugin slug specified. {err}")));
        }
        d
    };

    let f_main = format!("{plugin_dir}/{plugin_slug}.php");
    let f_readme = format!("{plugin_dir}/readme.txt");
    let f_pkg = format!("{plugin_dir}/package.json");
    let f_grunt = format!("{plugin_dir}/Gruntfile.js");
    let f_gi = format!("{plugin_dir}/.gitignore");
    let f_di = format!("{plugin_dir}/.distignore");
    let f_ec = format!("{plugin_dir}/.editorconfig");
    let files = [
        (f_main.as_str(), mustache_render("plugin.mustache", &data)),
        (
            f_readme.as_str(),
            mustache_render("plugin-readme.mustache", &data),
        ),
        (
            f_pkg.as_str(),
            mustache_render("plugin-packages.mustache", &data),
        ),
        (
            f_grunt.as_str(),
            mustache_render("plugin-gruntfile.mustache", &data),
        ),
        (
            f_gi.as_str(),
            mustache_render("plugin-gitignore.mustache", &data),
        ),
        (
            f_di.as_str(),
            mustache_render("plugin-distignore.mustache", &data),
        ),
        (f_ec.as_str(), template_bytes(".editorconfig").to_string()),
    ];
    let force = flag(assoc, "force");
    let wrote = create_files(cli, &files, force)?;
    log_written(
        cli,
        &wrote,
        "All plugin files were skipped.",
        "Created plugin files.",
    );

    if !flag(assoc, "skip-tests") {
        let mut test_assoc = Assoc::default();
        test_assoc.set("dir", Arg::Str(plugin_dir));
        let ci = assoc
            .get("ci")
            .map(arg_string)
            .unwrap_or_else(|| "circle".to_string());
        test_assoc.set("ci", Arg::Str(ci));
        if force {
            test_assoc.set("force", Arg::Bool(true));
        }
        scaffold_plugin_theme_tests(
            cli,
            std::slice::from_ref(plugin_slug),
            &test_assoc,
            "plugin",
        )?;
    }

    if flag(assoc, "activate") || flag(assoc, "activate-network") {
        if flag(assoc, "activate-network") {
            return Err(cli.error("This is not a multisite installation."));
        }
        return Err(cli.error(&format!("The '{plugin_slug}' plugin could not be found.")));
    }
    Ok(())
}

fn plugin_tests(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    scaffold_plugin_theme_tests(cli, args, assoc, "plugin")
}

fn theme_tests(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    scaffold_plugin_theme_tests(cli, args, assoc, "theme")
}

fn scaffold_plugin_theme_tests(
    cli: &mut Cli,
    args: &[String],
    assoc: &Assoc,
    kind: &str,
) -> Result<(), Halt> {
    let mut slug: Option<String> = None;
    let mut target_dir: Option<String> = None;
    let has_dir = assoc.get("dir").is_some_and(|a| !arg_string(a).is_empty());

    if let Some(arg0) = args.first().filter(|s| !s.is_empty()) {
        if arg0 == "." || arg0 == ".." {
            return Err(cli.error(&format!(
                "Invalid {kind} slug specified. The slug cannot be '.' or '..'."
            )));
        }
        let tdir = if kind == "theme" {
            let candidate = resolve_existing_theme_dir(&cli.root, arg0);
            if candidate.join("style.css").is_file() {
                candidate.to_string_lossy().into_owned()
            } else {
                return Err(cli.error(&format!(
                    "Invalid {kind} slug specified. The theme '{arg0}' does not exist."
                )));
            }
        } else {
            format!("{}/wp-content/plugins/{arg0}", cli.root.to_string_lossy())
        };
        if !has_dir && !Path::new(&tdir).is_dir() {
            return Err(cli.error(&format!(
                "Invalid {kind} slug specified. No such target directory '{tdir}'."
            )));
        }
        if !has_dir && let Some(err) = check_target_directory(cli, kind, &tdir) {
            return Err(cli.error(&format!("Invalid {kind} slug specified. {err}")));
        }
        slug = Some(arg0.clone());
        target_dir = Some(tdir);
    }

    if let Some(dir) = assoc.get("dir").map(arg_string).filter(|s| !s.is_empty()) {
        if !Path::new(&dir).is_dir() {
            return Err(cli.error(&format!(
                "Invalid {kind} directory specified. No such directory '{dir}'."
            )));
        }
        if slug.is_none() {
            let trimmed = dir.trim_end_matches('/');
            let base = PathBuf::from(trimmed)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if !base.is_empty() {
                slug = Some(base);
            }
        }
        target_dir = Some(dir);
    }

    let (Some(slug), Some(target_dir)) = (slug, target_dir) else {
        return Err(cli.error(&format!("Invalid {kind} specified.")));
    };

    let name = ucwords_space(&slug.replace('-', " "));
    let package = name.replace(' ', "_");
    let tests_dir = format!("{target_dir}/tests");
    let bin_dir = format!("{target_dir}/bin");
    let _ = fs::create_dir_all(&tests_dir);
    let _ = fs::create_dir_all(&bin_dir);

    let mut wp_versions_to_test: Vec<String> = Vec::new();
    let readme_path = format!("{target_dir}/readme.txt");
    if let Ok(readme) = fs::read_to_string(&readme_path) {
        for line in readme.split('\n') {
            if let Some(idx) = line.find("Requires at least:") {
                let v = line[idx + "Requires at least:".len()..].trim();
                if !v.is_empty() {
                    wp_versions_to_test.push(v.to_string());
                }
                break;
            }
        }
    }
    wp_versions_to_test.push("latest".to_string());
    wp_versions_to_test.push("trunk".to_string());

    let main_file = format!("{slug}.php");
    let mut tpl_data: HashMap<String, MVal> = HashMap::new();
    tpl_data.insert(format!("{kind}_slug"), MVal::Str(slug));
    tpl_data.insert(format!("{kind}_package"), MVal::Str(package));
    tpl_data.insert(format!("{kind}_main_file"), MVal::Str(main_file));

    let force = flag(assoc, "force");
    let f_boot = format!("{tests_dir}/bootstrap.php");
    let f_sample = format!("{tests_dir}/test-sample.php");
    let mut owned_files: Vec<(String, String)> = vec![
        (
            f_boot,
            mustache_render(&format!("{kind}-bootstrap.mustache"), &tpl_data),
        ),
        (
            f_sample,
            mustache_render(&format!("{kind}-test-sample.mustache"), &tpl_data),
        ),
    ];

    let ci = assoc
        .get("ci")
        .map(arg_string)
        .unwrap_or_else(|| "circle".to_string());
    let empty_data: HashMap<String, MVal> = HashMap::new();
    match ci.as_str() {
        "circle" => {
            let mut circle_data = HashMap::new();
            circle_data.insert(
                "wp_versions_to_test".into(),
                MVal::List(wp_versions_to_test),
            );
            owned_files.push((
                format!("{target_dir}/.circleci/config.yml"),
                mustache_render("plugin-circle.mustache", &circle_data),
            ));
        }
        "gitlab" => {
            owned_files.push((
                format!("{target_dir}/.gitlab-ci.yml"),
                mustache_render("plugin-gitlab.mustache", &empty_data),
            ));
        }
        "bitbucket" => {
            owned_files.push((
                format!("{target_dir}/bitbucket-pipelines.yml"),
                mustache_render("plugin-bitbucket.mustache", &empty_data),
            ));
        }
        "github" => {
            owned_files.push((
                format!("{target_dir}/.github/workflows/testing.yml"),
                mustache_render("plugin-github.mustache", &empty_data),
            ));
        }
        _ => {}
    }

    let file_refs: Vec<(&str, String)> = owned_files
        .iter()
        .map(|(k, v)| (k.as_str(), v.clone()))
        .collect();
    let mut wrote = create_files(cli, &file_refs, force)?;

    let to_copy = [
        ("install-wp-tests.sh", bin_dir.as_str()),
        ("phpunit.xml.dist", target_dir.as_str()),
        (".phpcs.xml.dist", target_dir.as_str()),
    ];
    for (file, dir) in to_copy {
        let dest = format!("{dir}/{file}");
        if !prompt_if_overwrite(cli, &dest, force) {
            continue;
        }
        let p = Path::new(&dest);
        if let Some(parent) = p.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(p, template_bytes(file).as_bytes());
        #[cfg(unix)]
        if file == "install-wp-tests.sh" {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o755));
        }
        wrote.push(dest);
    }

    log_written(
        cli,
        &wrote,
        "All test files were skipped.",
        "Created test files.",
    );
    Ok(())
}

fn is_word_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn ends_with_ci(word: &str, suffix: &str) -> bool {
    word.len() >= suffix.len() && word[word.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

/// Port of `WP_CLI\Inflector::pluralize()` (Doctrine Inflector).
pub(crate) fn pluralize(word: &str) -> String {
    const IRREGULAR: &[(&str, &str)] = &[
        ("atlas", "atlases"),
        ("axe", "axes"),
        ("beef", "beefs"),
        ("brother", "brothers"),
        ("cafe", "cafes"),
        ("chateau", "chateaux"),
        ("child", "children"),
        ("cookie", "cookies"),
        ("corpus", "corpuses"),
        ("cow", "cows"),
        ("criterion", "criteria"),
        ("curriculum", "curricula"),
        ("demo", "demos"),
        ("domino", "dominoes"),
        ("echo", "echoes"),
        ("foot", "feet"),
        ("fungus", "fungi"),
        ("ganglion", "ganglions"),
        ("genie", "genies"),
        ("genus", "genera"),
        ("graffito", "graffiti"),
        ("hippopotamus", "hippopotami"),
        ("hoof", "hoofs"),
        ("human", "humans"),
        ("iris", "irises"),
        ("leaf", "leaves"),
        ("loaf", "loaves"),
        ("man", "men"),
        ("medium", "media"),
        ("memorandum", "memoranda"),
        ("money", "monies"),
        ("mongoose", "mongooses"),
        ("motto", "mottoes"),
        ("move", "moves"),
        ("mythos", "mythoi"),
        ("niche", "niches"),
        ("nucleus", "nuclei"),
        ("numen", "numina"),
        ("occiput", "occiputs"),
        ("octopus", "octopuses"),
        ("opus", "opuses"),
        ("ox", "oxen"),
        ("penis", "penises"),
        ("person", "people"),
        ("plateau", "plateaux"),
        ("runner-up", "runners-up"),
        ("sex", "sexes"),
        ("soliloquy", "soliloquies"),
        ("son-in-law", "sons-in-law"),
        ("syllabus", "syllabi"),
        ("testis", "testes"),
        ("thief", "thieves"),
        ("tooth", "teeth"),
        ("tornado", "tornadoes"),
        ("trilby", "trilbys"),
        ("turf", "turfs"),
        ("volcano", "volcanoes"),
    ];

    for &(k, repl) in IRREGULAR {
        if ends_with_ci(word, k) {
            let split = word.len() - k.len();
            let boundary_ok = split == 0 || !is_word_char(word.as_bytes()[split - 1]);
            if boundary_ok {
                let prefix = &word[..split];
                let first_ch = word
                    .chars()
                    .next()
                    .map(|c| c.to_string())
                    .unwrap_or_default();
                return format!("{prefix}{first_ch}{}", &repl[1..]);
            }
        }
    }

    const UNINFLECTED_EXACT: &[&str] = &[
        "people",
        "cookie",
        "amoyese",
        "bison",
        "borghese",
        "bream",
        "breeches",
        "britches",
        "buffalo",
        "cantus",
        "carp",
        "chassis",
        "clippers",
        "cod",
        "coitus",
        "congoese",
        "contretemps",
        "corps",
        "debris",
        "diabetes",
        "djinn",
        "eland",
        "elk",
        "equipment",
        "faroese",
        "flounder",
        "foochowese",
        "gallows",
        "genevese",
        "genoese",
        "gilbertese",
        "graffiti",
        "headquarters",
        "herpes",
        "hijinks",
        "hottentotese",
        "information",
        "innings",
        "jackanapes",
        "kiplingese",
        "kongoese",
        "lucchese",
        "mackerel",
        "maltese",
        "mews",
        "moose",
        "mumps",
        "nankingese",
        "news",
        "nexus",
        "niasese",
        "pekingese",
        "piedmontese",
        "pincers",
        "pistoiese",
        "pliers",
        "portuguese",
        "proceedings",
        "rabies",
        "rice",
        "rhinoceros",
        "salmon",
        "sarawakese",
        "scissors",
        "sea-bass",
        "sea bass",
        "series",
        "shavese",
        "shears",
        "siemens",
        "species",
        "staff",
        "swine",
        "testes",
        "trousers",
        "trout",
        "tuna",
        "vermontese",
        "wenchowese",
        "whiting",
        "wildebeest",
        "yengeese",
    ];
    let lower = word.to_ascii_lowercase();
    if UNINFLECTED_EXACT.contains(&lower.as_str())
        || ["deer", "fish", "measles", "ois", "pox", "sheep", "media"]
            .iter()
            .any(|s| lower.ends_with(s))
        || (lower.ends_with("ese")
            && lower.len() >= 4
            && matches!(lower.as_bytes()[lower.len() - 4], b'n' | b'r' | b'l' | b'm'))
    {
        return word.to_string();
    }

    if word.is_empty() {
        return String::new();
    }
    let len = word.len();
    if ends_with_ci(word, "status") {
        return format!("{}tatuses", &word[..len - 5]);
    }
    if ends_with_ci(word, "quiz") {
        return format!("{word}zes");
    }
    if word.eq_ignore_ascii_case("ox") {
        return format!("{word}en");
    }
    if ends_with_ci(word, "mouse") || ends_with_ci(word, "louse") {
        return format!("{}ice", &word[..len - 4]);
    }
    for stem in ["matr", "vert", "ind"] {
        for suf in ["ix", "ex"] {
            let full = format!("{stem}{suf}");
            if ends_with_ci(word, &full) {
                return format!("{}ices", &word[..len - 2]);
            }
        }
    }
    if ends_with_ci(word, "x")
        || ends_with_ci(word, "ch")
        || ends_with_ci(word, "ss")
        || ends_with_ci(word, "sh")
    {
        return format!("{word}es");
    }
    if ends_with_ci(word, "y") && len >= 2 {
        let prev = lower.as_bytes()[len - 2];
        if !matches!(prev, b'a' | b'e' | b'i' | b'o' | b'u' | b'y') || ends_with_ci(word, "quy") {
            return format!("{}ies", &word[..len - 1]);
        }
    }
    if ends_with_ci(word, "hive") {
        return format!("{word}s");
    }
    if ends_with_ci(word, "fe") && len >= 3 && lower.as_bytes()[len - 3] != b'f' {
        return format!("{}ves", &word[..len - 2]);
    }
    if ends_with_ci(word, "lf") || ends_with_ci(word, "rf") {
        return format!("{}ves", &word[..len - 1]);
    }
    if ends_with_ci(word, "sis") {
        return format!("{}ses", &word[..len - 3]);
    }
    if ends_with_ci(word, "tum") || ends_with_ci(word, "ium") {
        return format!("{}a", &word[..len - 2]);
    }
    if ends_with_ci(word, "person") {
        return format!("{}eople", &word[..len - 5]);
    }
    if ends_with_ci(word, "man") {
        return format!("{}en", &word[..len - 2]);
    }
    if ends_with_ci(word, "child") {
        return format!("{}hildren", &word[..len - 4]);
    }
    if ends_with_ci(word, "foot") {
        return format!("{}eet", &word[..len - 3]);
    }
    for stem in ["buffalo", "hero", "potato", "tomato", "volcano"] {
        if ends_with_ci(word, stem) {
            return format!("{word}es");
        }
    }
    for stem in [
        "alumnus", "bacillus", "cactus", "focus", "fungus", "nucleus", "radius", "stimulus",
        "syllabus", "terminus", "virus",
    ] {
        if ends_with_ci(word, stem) {
            return format!("{}i", &word[..len - 2]);
        }
    }
    if ends_with_ci(word, "us") {
        return format!("{}uses", &word[..len - 2]);
    }
    if ends_with_ci(word, "alias") {
        return format!("{word}es");
    }
    for stem in ["analysis", "axis", "crisis", "testis", "thesis"] {
        if ends_with_ci(word, stem) {
            return format!("{}es", &word[..len - 2]);
        }
    }
    if word.ends_with('s') {
        return word.to_string();
    }
    format!("{word}s")
}

/// Scaffold_Command::underscores (`@alias _s`).
fn underscores(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let slug = &args[0];
    let norm = slug.replace('-', "_");
    let valid_slug = norm.len() >= 2
        && norm
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && norm.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if !valid_slug {
        return Err(cli.error(
            "Invalid theme slug specified. Theme slugs can only contain letters, numbers, underscores and hyphens, and can only start with a letter or underscore.",
        ));
    }
    let theme_name = assoc.get("theme_name").map(arg_string).unwrap_or_else(|| {
        let mut chars = slug.chars();
        match chars.next() {
            Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
            None => String::new(),
        }
    });
    let theme_root = cli
        .root
        .join("wp-content/themes")
        .to_string_lossy()
        .replace('\\', "/");
    let target_dir = format!("{theme_root}/{theme_name}");
    if let Some(err) = check_target_directory(cli, "theme", &target_dir) {
        return Err(cli.error(&format!("Invalid theme slug specified. {err}")));
    }
    let force = flag(assoc, "force");
    if !prompt_if_overwrite(cli, &target_dir, force) {
        cli.log(b"No files created");
        return Ok(());
    }
    if cli.ctx.block_external_http {
        return Err(
            cli.error("User has blocked requests through HTTP to the URL: https://underscores.me.")
        );
    }
    Err(super::unsupported(
        "downloading starter themes from underscores.me",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pluralize_matches_doctrine_inflector() {
        assert_eq!(pluralize("movie"), "movies");
        assert_eq!(pluralize("category"), "categories");
        assert_eq!(pluralize("person"), "people");
        assert_eq!(pluralize("box"), "boxes");
        assert_eq!(pluralize("sheep"), "sheep");
        assert_eq!(pluralize("status"), "statuses");
        assert_eq!(pluralize("book"), "books");
    }

    #[test]
    fn mustache_renders_sections_and_lists() {
        let mut data = HashMap::new();
        data.insert("name".into(), MVal::Str("demo".into()));
        data.insert("show".into(), MVal::Bool(true));
        data.insert("hide".into(), MVal::Bool(false));
        data.insert("items".into(), MVal::List(vec!["a".into(), "b".into()]));
        let tpl = "hi {{name}}\n{{#show}}\nyes\n{{/show}}\n{{#hide}}\nno\n{{/hide}}\n{{#items}}\n- {{.}}\n{{/items}}\n";
        let got = render_mustache_str(tpl, &data, None);
        assert_eq!(got, "hi demo\nyes\n- a\n- b\n");
    }
}
