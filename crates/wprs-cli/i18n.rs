//! `wp i18n` (wp-cli/i18n-command, WP-CLI 2.11.0).
//!
//! Ported: `make-mo`, `make-php`, `make-json`, `make-pot`, `update-po`, and
//! parent usage for `i18n`. All subcommands run `@when before_wp_load`.

use super::format::{arg_string, truthy};
use super::{Assoc, Cli, Command, Globals, Halt, error, warning};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

const WP_CLI_VERSION: &str = "2.11.0";

pub(super) static COMMANDS: &[Command] = &[
    Command {
        path: "i18n make-json",
        alias: None,
        synopsis: "<source> [<destination>] [--purge] [--update-mo-files] [--pretty-print] [--use-map=<paths_or_maps>]",
        params: &[],
        run: Some(make_json_cli),
    },
    Command {
        path: "i18n make-mo",
        alias: None,
        synopsis: "<source> [<destination>]",
        params: &[],
        run: Some(make_mo_cli),
    },
    Command {
        path: "i18n make-php",
        alias: None,
        synopsis: "<source> [<destination>]",
        params: &[],
        run: Some(make_php_cli),
    },
    Command {
        path: "i18n make-pot",
        alias: None,
        synopsis: "<source> [<destination>] [--slug=<slug>] [--domain=<domain>] [--ignore-domain] [--merge[=<paths>]] [--subtract=<paths>] [--subtract-and-merge] [--include=<paths>] [--exclude=<paths>] [--headers=<headers>] [--location] [--skip-js] [--skip-php] [--skip-blade] [--skip-block-json] [--skip-theme-json] [--skip-audit] [--file-comment=<file-comment>] [--package-name=<name>]",
        params: &[],
        run: Some(make_pot_cli),
    },
    Command {
        path: "i18n update-po",
        alias: None,
        synopsis: "<source> [<destination>]",
        params: &[],
        run: Some(update_po_cli),
    },
];

/// `@when before_wp_load` entry point for `wp i18n`.
pub(super) fn try_run_before_wp_load(
    path: &str,
    globals: &Globals,
    args: &[String],
    assoc: &Assoc,
) -> Option<Result<(), Halt>> {
    match path {
        "i18n make-mo" => Some(make_mo(globals.quiet, args)),
        "i18n make-php" => Some(make_php(globals.quiet, args)),
        "i18n make-json" => Some(make_json(globals.quiet, args, assoc)),
        "i18n make-pot" => Some(make_pot(globals.quiet, args, assoc)),
        "i18n update-po" => Some(update_po(globals.quiet, args)),
        _ => None,
    }
}

fn make_mo_cli(cli: &mut Cli, args: &[String], _assoc: &Assoc) -> Result<(), Halt> {
    make_mo(cli.quiet, args)
}

fn make_php_cli(cli: &mut Cli, args: &[String], _assoc: &Assoc) -> Result<(), Halt> {
    make_php(cli.quiet, args)
}

fn make_json_cli(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    make_json(cli.quiet, args, assoc)
}

fn make_pot_cli(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    make_pot(cli.quiet, args, assoc)
}

fn update_po_cli(cli: &mut Cli, args: &[String], _assoc: &Assoc) -> Result<(), Halt> {
    update_po(cli.quiet, args)
}

fn emit_log(quiet: bool, msg: &str) {
    if !quiet {
        let mut stdout = std::io::stdout().lock();
        let _ = writeln!(stdout, "{msg}");
    }
}

fn emit_success(quiet: bool, msg: &str) {
    if !quiet {
        let mut stdout = std::io::stdout().lock();
        let _ = writeln!(stdout, "Success: {msg}");
    }
}

fn emit_warning(quiet: bool, msg: &str) {
    if !quiet {
        warning(msg);
    }
}

fn flag_with_default(assoc: &Assoc, name: &str, default: bool) -> bool {
    assoc.get(name).map_or(default, |a| truthy(&arg_string(a)))
}

fn pluralize_file(count: usize) -> &'static str {
    if count == 1 { "file" } else { "files" }
}

// ============================================================================
// PO / POT data model, parser, and generators (.po, .mo, .l10n.php, Jed JSON)
// ============================================================================

#[derive(Clone, Debug, Default)]
struct PoEntry {
    context: Option<String>,
    original: String,
    plural: Option<String>,
    translation: String,
    plural_translations: Vec<String>,
    references: Vec<(String, Option<usize>)>,
    comments: Vec<String>,
    extracted_comments: Vec<String>,
    flags: Vec<String>,
    disabled: bool,
}

impl PoEntry {
    fn id(&self) -> String {
        match &self.context {
            Some(ctx) if !ctx.is_empty() => format!("{ctx}\x04{}", self.original),
            _ => self.original.clone(),
        }
    }

    fn has_translation(&self) -> bool {
        !self.translation.is_empty() || self.plural_translations.iter().any(|s| !s.is_empty())
    }
}

#[derive(Clone, Debug, Default)]
struct PoCatalog {
    headers: Vec<(String, String)>,
    entries: Vec<PoEntry>,
    file_comment: Option<String>,
}

impl PoCatalog {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn set_header(&mut self, name: &str, value: String) {
        if let Some(slot) = self
            .headers
            .iter_mut()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
        {
            slot.1 = value;
        } else {
            self.headers.push((name.to_string(), value));
        }
    }

    fn domain(&self) -> Option<&str> {
        self.header("X-Domain").filter(|s| !s.is_empty())
    }

    fn language(&self) -> Option<&str> {
        self.header("Language").filter(|s| !s.is_empty())
    }

    fn nplurals(&self) -> usize {
        if let Some(pf) = self.header("Plural-Forms")
            && let Some(pos) = pf.find("nplurals=")
        {
            let rest = &pf[pos + 9..];
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(n) = digits.parse::<usize>()
                && n >= 1
            {
                return n;
            }
        }
        2
    }
}

fn unescape_po(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn escape_po(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            c => out.push(c),
        }
    }
    out
}

fn parse_quoted_po(s: &str) -> Option<String> {
    let t = s.trim();
    if t.len() >= 2 && t.starts_with('"') && t.ends_with('"') {
        Some(unescape_po(&t[1..t.len() - 1]))
    } else {
        None
    }
}

fn parse_po(content: &str) -> PoCatalog {
    #[derive(Copy, Clone, PartialEq, Eq)]
    enum Field {
        None,
        Context,
        Original,
        Plural,
        Translation,
        PluralTranslation(usize),
    }

    let mut catalog = PoCatalog::default();
    let mut cur = PoEntry::default();
    let mut has_data = false;
    let mut field = Field::None;

    let flush = |catalog: &mut PoCatalog, cur: &mut PoEntry, has_data: &mut bool| {
        if !*has_data {
            return;
        }
        let entry = std::mem::take(cur);
        *has_data = false;
        if entry.original.is_empty() && entry.context.is_none() && !entry.disabled {
            for line in entry.translation.lines() {
                if let Some((k, v)) = line.split_once(':') {
                    catalog.set_header(k.trim(), v.trim().to_string());
                }
            }
        } else {
            catalog.entries.push(entry);
        }
    };

    for raw_line in content.lines() {
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed.is_empty() {
            flush(&mut catalog, &mut cur, &mut has_data);
            field = Field::None;
            continue;
        }
        let obsolete = trimmed.strip_prefix("#~");
        let trimmed = obsolete.map_or(trimmed, str::trim_start);
        if matches!(field, Field::Translation | Field::PluralTranslation(_))
            && !trimmed.starts_with('"')
            && !trimmed.starts_with("msgstr[")
        {
            flush(&mut catalog, &mut cur, &mut has_data);
            field = Field::None;
        }
        if obsolete.is_some() {
            cur.disabled = true;
            has_data = true;
        }
        if let Some(comment) = trimmed.strip_prefix("#.") {
            cur.extracted_comments.push(comment.trim().to_string());
            continue;
        }
        if let Some(refs) = trimmed.strip_prefix("#:") {
            for token in refs.split_whitespace() {
                if let Some((file, line_str)) = token.rsplit_once(':')
                    && let Ok(ln) = line_str.parse::<usize>()
                {
                    cur.references.push((file.to_string(), Some(ln)));
                } else {
                    cur.references.push((token.to_string(), None));
                }
            }
            continue;
        }
        if let Some(flags) = trimmed.strip_prefix("#,") {
            for f in flags.split(',') {
                let f = f.trim();
                if !f.is_empty() {
                    cur.flags.push(f.to_string());
                }
            }
            continue;
        }
        if let Some(comment) = trimmed.strip_prefix('#') {
            cur.comments.push(comment.trim().to_string());
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("msgctxt ") {
            if let Some(q) = parse_quoted_po(rest) {
                cur.context = Some(q);
                has_data = true;
                field = Field::Context;
            }
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("msgid_plural ") {
            if let Some(q) = parse_quoted_po(rest) {
                cur.plural = Some(q);
                has_data = true;
                field = Field::Plural;
            }
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("msgid ") {
            if let Some(q) = parse_quoted_po(rest) {
                cur.original = q;
                has_data = true;
                field = Field::Original;
            }
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("msgstr[") {
            if let Some((idx_str, after)) = rest.split_once("] ")
                && let Ok(idx) = idx_str.parse::<usize>()
                && let Some(q) = parse_quoted_po(after)
            {
                has_data = true;
                if idx == 0 {
                    cur.translation = q;
                    field = Field::Translation;
                } else {
                    while cur.plural_translations.len() < idx {
                        cur.plural_translations.push(String::new());
                    }
                    cur.plural_translations[idx - 1] = q;
                    field = Field::PluralTranslation(idx - 1);
                }
            }
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("msgstr ") {
            if let Some(q) = parse_quoted_po(rest) {
                cur.translation = q;
                has_data = true;
                field = Field::Translation;
            }
            continue;
        }
        if let Some(q) = parse_quoted_po(trimmed) {
            match field {
                Field::Context => {
                    if let Some(ref mut c) = cur.context {
                        c.push_str(&q);
                    }
                }
                Field::Original => cur.original.push_str(&q),
                Field::Plural => {
                    if let Some(ref mut p) = cur.plural {
                        p.push_str(&q);
                    }
                }
                Field::Translation => cur.translation.push_str(&q),
                Field::PluralTranslation(i) => {
                    if let Some(slot) = cur.plural_translations.get_mut(i) {
                        slot.push_str(&q);
                    }
                }
                Field::None => {}
            }
        }
    }
    flush(&mut catalog, &mut cur, &mut has_data);
    catalog
}

fn format_po_string_field(prefix: &str, value: &str) -> String {
    if !value.contains('\n') {
        return format!("{prefix} \"{}\"\n", escape_po(value));
    }
    let mut out = format!("{prefix} \"\"\n");
    let lines: Vec<&str> = value.split('\n').collect();
    for (i, line) in lines.iter().enumerate() {
        let is_last = i + 1 == lines.len();
        if is_last && line.is_empty() {
            break;
        }
        if is_last {
            out.push_str(&format!("\"{}\"\n", escape_po(line)));
        } else {
            out.push_str(&format!("\"{}\\n\"\n", escape_po(line)));
        }
    }
    out
}

fn serialize_po(catalog: &PoCatalog, include_location: bool) -> String {
    let mut out = String::new();
    if let Some(ref comment) = catalog.file_comment {
        for line in comment.lines() {
            out.push_str(&format!("# {line}\n"));
        }
    }
    out.push_str("msgid \"\"\nmsgstr \"\"\n");
    for (k, v) in &catalog.headers {
        out.push_str(&format!("\"{}: {}\\n\"\n", escape_po(k), escape_po(v)));
    }
    for entry in &catalog.entries {
        if entry.disabled {
            continue;
        }
        out.push('\n');
        for c in &entry.comments {
            out.push_str(&format!("# {c}\n"));
        }
        for c in &entry.extracted_comments {
            out.push_str(&format!("#. {c}\n"));
        }
        if include_location {
            for (file, line) in &entry.references {
                match line {
                    Some(ln) => out.push_str(&format!("#: {file}:{ln}\n")),
                    None => out.push_str(&format!("#: {file}\n")),
                }
            }
        }
        if !entry.flags.is_empty() {
            out.push_str(&format!("#, {}\n", entry.flags.join(", ")));
        }
        if let Some(ref ctx) = entry.context
            && !ctx.is_empty()
        {
            out.push_str(&format_po_string_field("msgctxt", ctx));
        }
        out.push_str(&format_po_string_field("msgid", &entry.original));
        if let Some(ref plural) = entry.plural {
            out.push_str(&format_po_string_field("msgid_plural", plural));
            out.push_str(&format_po_string_field("msgstr[0]", &entry.translation));
            let n = catalog
                .nplurals()
                .saturating_sub(1)
                .max(entry.plural_translations.len())
                .max(1);
            for i in 0..n {
                let val = entry
                    .plural_translations
                    .get(i)
                    .map(String::as_str)
                    .unwrap_or("");
                out.push_str(&format_po_string_field(&format!("msgstr[{}]", i + 1), val));
            }
        } else {
            out.push_str(&format_po_string_field("msgstr", &entry.translation));
        }
    }
    out
}

/// GNU gettext `.mo` binary format (little-endian magic `0x950412de`).
fn generate_mo(catalog: &PoCatalog) -> Vec<u8> {
    let mut pairs: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();
    let mut header_val = String::new();
    for (k, v) in &catalog.headers {
        header_val.push_str(&format!("{k}: {v}\n"));
    }
    if !header_val.is_empty() {
        pairs.insert(Vec::new(), header_val.into_bytes());
    }
    for entry in &catalog.entries {
        if entry.disabled || !entry.has_translation() {
            continue;
        }
        let mut orig = Vec::new();
        if let Some(ref ctx) = entry.context
            && !ctx.is_empty()
        {
            orig.extend_from_slice(ctx.as_bytes());
            orig.push(4);
        }
        orig.extend_from_slice(entry.original.as_bytes());
        if let Some(ref plural) = entry.plural {
            orig.push(0);
            orig.extend_from_slice(plural.as_bytes());
        }
        let mut trans = entry.translation.as_bytes().to_vec();
        if !entry.plural_translations.is_empty() {
            for pt in &entry.plural_translations {
                trans.push(0);
                trans.extend_from_slice(pt.as_bytes());
            }
        }
        pairs.insert(orig, trans);
    }

    let count = pairs.len() as u32;
    let orig_table_offset = 28u32;
    let trans_table_offset = orig_table_offset + count * 8;
    let mut data_offset = trans_table_offset + count * 8;

    let mut orig_descs: Vec<(u32, u32)> = Vec::with_capacity(pairs.len());
    let mut trans_descs: Vec<(u32, u32)> = Vec::with_capacity(pairs.len());
    let mut orig_blob = Vec::new();
    let mut trans_blob = Vec::new();

    for k in pairs.keys() {
        orig_descs.push((k.len() as u32, data_offset));
        orig_blob.extend_from_slice(k);
        orig_blob.push(0);
        data_offset += (k.len() + 1) as u32;
    }
    for v in pairs.values() {
        trans_descs.push((v.len() as u32, data_offset));
        trans_blob.extend_from_slice(v);
        trans_blob.push(0);
        data_offset += (v.len() + 1) as u32;
    }

    let mut out = Vec::with_capacity(data_offset as usize);
    out.extend_from_slice(&0x9504_12deu32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&orig_table_offset.to_le_bytes());
    out.extend_from_slice(&trans_table_offset.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    for (len, off) in orig_descs {
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&off.to_le_bytes());
    }
    for (len, off) in trans_descs {
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&off.to_le_bytes());
    }
    out.extend_from_slice(&orig_blob);
    out.extend_from_slice(&trans_blob);
    out
}

fn php_single_quote_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

/// WordPress `.l10n.php` generator (`WP_CLI\I18n\PhpArrayGenerator`).
fn generate_l10n_php(catalog: &PoCatalog) -> String {
    let allowlist = [
        ("X-Generator", "x-generator"),
        ("PO-Revision-Date", "translation-revision-date"),
        ("Project-Id-Version", "project-id-version"),
        ("Language", "language"),
        ("Plural-Forms", "plural-forms"),
    ];
    let mut top_entries: Vec<String> = Vec::new();
    for (name, val) in &catalog.headers {
        if let Some((_, php_key)) = allowlist.iter().find(|(h, _)| *h == name.as_str()) {
            top_entries.push(format!(
                "{}=>{}",
                php_single_quote_escape(php_key),
                php_single_quote_escape(val)
            ));
        }
    }
    let mut msg_entries: Vec<String> = Vec::new();
    for entry in &catalog.entries {
        if entry.disabled || !entry.has_translation() {
            continue;
        }
        let key = entry.id();
        let val = if !entry.plural_translations.is_empty() {
            let mut all = vec![entry.translation.clone()];
            all.extend(entry.plural_translations.iter().cloned());
            all.join("\0")
        } else {
            entry.translation.clone()
        };
        msg_entries.push(format!(
            "{}=>{}",
            php_single_quote_escape(&key),
            php_single_quote_escape(&val)
        ));
    }
    top_entries.push(format!("'messages'=>[{}]", msg_entries.join(",")));
    format!("<?php\nreturn [{}];", top_entries.join(","))
}

/// Jed JSON generator (`WP_CLI\I18n\JedGenerator`).
fn generate_jed_json(
    catalog: &PoCatalog,
    entries: &[&PoEntry],
    source_file: &str,
    pretty: bool,
) -> String {
    let domain = catalog.domain().unwrap_or("messages");
    let lang = catalog.language().unwrap_or("en");
    let plural_forms = catalog
        .header("Plural-Forms")
        .unwrap_or("nplurals=2; plural=(n != 1);");
    let rev_date = catalog.header("PO-Revision-Date").unwrap_or("");
    let nplurals = catalog.nplurals();

    let mut domain_map = serde_json::Map::new();
    let mut cfg = serde_json::Map::new();
    cfg.insert("domain".into(), serde_json::Value::String(domain.into()));
    cfg.insert("lang".into(), serde_json::Value::String(lang.into()));
    cfg.insert(
        "plural-forms".into(),
        serde_json::Value::String(plural_forms.into()),
    );
    domain_map.insert(String::new(), serde_json::Value::Object(cfg));

    for entry in entries {
        if entry.disabled {
            continue;
        }
        let key = entry.id();
        let mut vals = vec![serde_json::Value::String(entry.translation.clone())];
        if !entry.plural_translations.is_empty() {
            let needed = nplurals.saturating_sub(1);
            for i in 0..needed.max(entry.plural_translations.len()) {
                let s = entry
                    .plural_translations
                    .get(i)
                    .cloned()
                    .unwrap_or_default();
                vals.push(serde_json::Value::String(s));
            }
        }
        domain_map.insert(key, serde_json::Value::Array(vals));
    }

    let mut locale_data = serde_json::Map::new();
    locale_data.insert(domain.into(), serde_json::Value::Object(domain_map));

    let mut root = serde_json::Map::new();
    root.insert(
        "translation-revision-date".into(),
        serde_json::Value::String(rev_date.into()),
    );
    root.insert(
        "generator".into(),
        serde_json::Value::String(format!("WP-CLI/{WP_CLI_VERSION}")),
    );
    root.insert(
        "source".into(),
        serde_json::Value::String(source_file.into()),
    );
    root.insert("domain".into(), serde_json::Value::String(domain.into()));
    root.insert("locale_data".into(), serde_json::Value::Object(locale_data));

    let json = if pretty {
        serde_json::to_string_pretty(&serde_json::Value::Object(root)).unwrap_or_default()
    } else {
        serde_json::to_string(&serde_json::Value::Object(root)).unwrap_or_default()
    };
    // Match PHP json_encode()'s default escaping of `/`.
    json.replace('/', "\\/")
}

// ============================================================================
// Subcommand implementations
// ============================================================================

fn collect_po_files(source: &Path) -> Vec<PathBuf> {
    if source.is_file() {
        return vec![source.to_path_buf()];
    }
    let Ok(entries) = fs::read_dir(source) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().and_then(|s| s.to_str()) == Some("po"))
        .collect();
    files.sort();
    files
}

/// `wp i18n make-mo <source> [<destination>]`.
fn make_mo(quiet: bool, args: &[String]) -> Result<(), Halt> {
    let source = Path::new(&args[0]);
    let Ok(source) = fs::canonicalize(source) else {
        return Err(error("Source file or directory does not exist."));
    };
    if !source.is_file() && !source.is_dir() {
        return Err(error("Source file or directory does not exist."));
    }

    let mut destination = if source.is_file() {
        source.parent().unwrap_or(Path::new(".")).to_path_buf()
    } else {
        source.clone()
    };
    let mut custom_file_name: Option<String> = None;

    if let Some(dest_arg) = args.get(1) {
        let dest_path = Path::new(dest_arg);
        let has_stem = dest_path.file_stem().is_some_and(|s| !s.is_empty());
        let has_ext = dest_path.extension().is_some_and(|s| !s.is_empty());
        if has_stem && has_ext {
            if !source.is_file() {
                return Err(error(
                    "Destination file not supported when source is a directory.",
                ));
            }
            destination = dest_path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."))
                .to_path_buf();
            custom_file_name = dest_path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned());
        } else {
            destination = dest_path.to_path_buf();
        }
    }

    if !destination.is_dir() && fs::create_dir_all(&destination).is_err() {
        return Err(error("Could not create destination directory."));
    }

    let files = collect_po_files(&source);
    let mut result_count = 0usize;
    for file in files {
        if file.extension().and_then(|s| s.to_str()) != Some("po") {
            continue;
        }
        let Ok(content) = fs::read_to_string(&file) else {
            let name = file
                .file_name()
                .map(|s| s.to_string_lossy())
                .unwrap_or_default();
            emit_warning(quiet, &format!("Could not read file {name}"));
            continue;
        };
        let base = file
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let file_name = custom_file_name
            .clone()
            .unwrap_or_else(|| format!("{base}.mo"));
        let dest_file = destination.join(&file_name);
        let catalog = parse_po(&content);
        let mo_bytes = generate_mo(&catalog);
        if fs::write(&dest_file, mo_bytes).is_err() {
            emit_warning(
                quiet,
                &format!("Could not create file {}", dest_file.display()),
            );
            continue;
        }
        result_count += 1;
    }

    emit_success(
        quiet,
        &format!("Created {result_count} {}.", pluralize_file(result_count)),
    );
    Ok(())
}

/// `wp i18n make-php <source> [<destination>]`.
fn make_php(quiet: bool, args: &[String]) -> Result<(), Halt> {
    let source = Path::new(&args[0]);
    let Ok(source) = fs::canonicalize(source) else {
        return Err(error("Source file or directory does not exist."));
    };
    if !source.is_file() && !source.is_dir() {
        return Err(error("Source file or directory does not exist."));
    }

    let destination = if let Some(dest_arg) = args.get(1) {
        PathBuf::from(dest_arg)
    } else if source.is_file() {
        source.parent().unwrap_or(Path::new(".")).to_path_buf()
    } else {
        source.clone()
    };

    if !destination.is_dir() && fs::create_dir_all(&destination).is_err() {
        return Err(error("Could not create destination directory."));
    }

    let files = collect_po_files(&source);
    let mut result_count = 0usize;
    for file in files {
        if file.extension().and_then(|s| s.to_str()) != Some("po") {
            continue;
        }
        let Ok(content) = fs::read_to_string(&file) else {
            let name = file
                .file_name()
                .map(|s| s.to_string_lossy())
                .unwrap_or_default();
            emit_warning(quiet, &format!("Could not read file {name}"));
            continue;
        };
        let base = file
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let dest_file = destination.join(format!("{base}.l10n.php"));
        let catalog = parse_po(&content);
        let php = generate_l10n_php(&catalog);
        if fs::write(&dest_file, php).is_err() {
            emit_warning(
                quiet,
                &format!("Could not create file {}", dest_file.display()),
            );
            continue;
        }
        result_count += 1;
    }

    emit_success(
        quiet,
        &format!("Created {result_count} {}.", pluralize_file(result_count)),
    );
    Ok(())
}

fn build_use_map(quiet: bool, raw: &str) -> Option<HashMap<String, Vec<String>>> {
    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    let parsed: serde_json::Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(_) => serde_json::Value::String(raw.to_string()),
    };
    let items: Vec<serde_json::Value> = match parsed {
        serde_json::Value::Array(arr) => arr,
        other => vec![other],
    };
    let mut objects: Vec<serde_json::Map<String, serde_json::Value>> = Vec::new();
    for item in items {
        match item {
            serde_json::Value::Object(obj) => objects.push(obj),
            serde_json::Value::String(path) => {
                let p = Path::new(&path);
                if !p.is_file() {
                    emit_warning(quiet, &format!("Map file {path} does not exist"));
                    continue;
                }
                let Ok(text) = fs::read_to_string(p) else {
                    emit_warning(quiet, &format!("Map file {path} invalid"));
                    continue;
                };
                match serde_json::from_str::<serde_json::Value>(&text) {
                    Ok(serde_json::Value::Object(obj)) => objects.push(obj),
                    _ => emit_warning(quiet, &format!("Map file {path} invalid")),
                }
            }
            _ => {}
        }
    }
    for obj in objects {
        for (k, v) in obj {
            let targets: Vec<String> = match v {
                serde_json::Value::String(s) => vec![s],
                serde_json::Value::Array(arr) => arr
                    .into_iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect(),
                _ => Vec::new(),
            };
            if !targets.is_empty() {
                map.entry(k).or_default().extend(targets);
            }
        }
    }
    Some(map)
}

/// `wp i18n make-json <source> [<destination>]`.
fn make_json(quiet: bool, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let purge = flag_with_default(assoc, "purge", true);
    let update_mo_files = flag_with_default(assoc, "update-mo-files", true);
    let pretty = flag_with_default(assoc, "pretty-print", false);

    let source = Path::new(&args[0]);
    let Ok(source) = fs::canonicalize(source) else {
        return Err(error("Source file or directory does not exist."));
    };
    if !source.is_file() && !source.is_dir() {
        return Err(error("Source file or directory does not exist."));
    }

    let destination = if let Some(dest_arg) = args.get(1) {
        PathBuf::from(dest_arg)
    } else if source.is_file() {
        source.parent().unwrap_or(Path::new(".")).to_path_buf()
    } else {
        source.clone()
    };

    let map = match assoc.str("use-map") {
        Some(raw) if !raw.is_empty() => {
            let m = build_use_map(quiet, raw);
            if m.as_ref().is_some_and(HashMap::is_empty) {
                return Err(error("No valid keys found. No file was created."));
            }
            m
        }
        _ => None,
    };

    if !destination.is_dir() && fs::create_dir_all(&destination).is_err() {
        return Err(error("Could not create destination directory."));
    }

    let files = collect_po_files(&source);
    let mut result_count = 0usize;

    for file in files {
        if file.extension().and_then(|s| s.to_str()) != Some("po") {
            continue;
        }
        let Ok(content) = fs::read_to_string(&file) else {
            continue;
        };
        let mut catalog = parse_po(&content);
        let mut base = file
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        if let Some(domain) = catalog.domain()
            && !base.starts_with(domain)
        {
            base = format!("{domain}-{base}");
        }

        // Group entries by JS source file preserving first-seen order.
        let mut order: Vec<String> = Vec::new();
        let mut grouped: HashMap<String, Vec<usize>> = HashMap::new();
        for (idx, entry) in catalog.entries.iter().enumerate() {
            let mut sources: Vec<String> = Vec::new();
            let mut seen: HashSet<String> = HashSet::new();
            for (ref_file, _) in &entry.references {
                let mapped_files: Vec<&str> = match &map {
                    Some(m) => m
                        .get(ref_file)
                        .map(|v| v.iter().map(String::as_str).collect())
                        .unwrap_or_default(),
                    None => vec![ref_file.as_str()],
                };
                for f in mapped_files {
                    let js = if let Some(prefix) = f.strip_suffix(".min.js") {
                        format!("{prefix}.js")
                    } else if f.ends_with(".js") {
                        f.to_string()
                    } else {
                        continue;
                    };
                    if seen.insert(js.clone()) {
                        sources.push(js);
                    }
                }
            }
            for src in sources {
                if !grouped.contains_key(&src) {
                    order.push(src.clone());
                }
                grouped.entry(src).or_default().push(idx);
            }
        }

        let mut all_json_written = true;
        for src in order {
            let idxs = &grouped[&src];
            let entries: Vec<&PoEntry> = idxs.iter().map(|&i| &catalog.entries[i]).collect();
            let hash = wprs_admin::admin_extras::md5_hex(src.as_bytes());
            let dest_file = destination.join(format!("{base}-{hash}.json"));
            let json = generate_jed_json(&catalog, &entries, &src, pretty);
            if fs::write(&dest_file, json).is_err() {
                all_json_written = false;
                let name = dest_file
                    .file_stem()
                    .map(|s| s.to_string_lossy())
                    .unwrap_or_default();
                emit_warning(quiet, &format!("Could not create file {name}"));
                continue;
            }
            result_count += 1;
        }

        if purge && all_json_written && (map.is_none() || !grouped.is_empty()) {
            catalog.entries.retain(|entry| {
                if entry.references.is_empty() {
                    return true;
                }
                entry.references.iter().any(|(file, _)| {
                    !file.ends_with(".js")
                        || map.as_ref().is_some_and(|mapping| {
                            mapping.get(file).is_none_or(|targets| {
                                targets.iter().all(|target| !target.ends_with(".js"))
                            })
                        })
                })
            });
            let updated_po = serialize_po(&catalog, true);
            if fs::write(&file, updated_po).is_err() {
                let name = source
                    .file_name()
                    .map(|s| s.to_string_lossy())
                    .unwrap_or_default();
                emit_warning(quiet, &format!("Could not update file {name}"));
                continue;
            }
            if update_mo_files {
                let file_stem = file
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let mo_dest = destination.join(format!("{file_stem}.mo"));
                if fs::write(&mo_dest, generate_mo(&catalog)).is_err() {
                    emit_warning(
                        quiet,
                        &format!("Could not create file {}", mo_dest.display()),
                    );
                }
            }
        }
    }

    emit_success(
        quiet,
        &format!("Created {result_count} {}.", pluralize_file(result_count)),
    );
    Ok(())
}

// ============================================================================
// `wp i18n make-pot` — header detection & PHP/JS string extraction
// ============================================================================

#[derive(Default)]
struct MainFileInfo {
    kind: Option<&'static str>, // "plugin" or "theme"
    file_rel: String,
    headers: HashMap<String, String>,
}

fn parse_wp_file_headers(content: &str, keys: &[&str]) -> HashMap<String, String> {
    let head = if content.len() > 8192 {
        let mut end = 8192;
        while !content.is_char_boundary(end) {
            end -= 1;
        }
        &content[..end]
    } else {
        content
    };
    let mut map = HashMap::new();
    for line in head.lines() {
        let cleaned = line
            .trim()
            .trim_start_matches("/**")
            .trim_start_matches("/*")
            .trim_start_matches('*')
            .trim();
        for &k in keys {
            if map.contains_key(k) {
                continue;
            }
            if let Some(rest) = cleaned.strip_prefix(k)
                && let Some(val) = rest.strip_prefix(':')
            {
                let val = val.trim_end_matches("*/").trim();
                if !val.is_empty() {
                    map.insert(k.to_string(), val.to_string());
                }
            }
        }
    }
    map
}

fn detect_main_file(source: &Path, quiet: bool) -> MainFileInfo {
    let theme_keys = [
        "Theme Name",
        "Theme URI",
        "Description",
        "Author",
        "Author URI",
        "Version",
        "Text Domain",
        "Domain Path",
        "License",
    ];
    let style_css = source.join("style.css");
    if style_css.is_file()
        && let Ok(content) = fs::read_to_string(&style_css)
    {
        let headers = parse_wp_file_headers(&content, &theme_keys);
        if headers.contains_key("Theme Name") {
            emit_log(quiet, "Theme stylesheet detected.");
            return MainFileInfo {
                kind: Some("theme"),
                file_rel: "style.css".to_string(),
                headers,
            };
        }
    }

    let plugin_keys = [
        "Plugin Name",
        "Plugin URI",
        "Description",
        "Author",
        "Author URI",
        "Version",
        "Text Domain",
        "Domain Path",
        "License",
    ];
    if let Ok(entries) = fs::read_dir(source) {
        let mut php_files: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().and_then(|s| s.to_str()) == Some("php"))
            .collect();
        php_files.sort();
        for path in php_files {
            if let Ok(content) = fs::read_to_string(&path) {
                let headers = parse_wp_file_headers(&content, &plugin_keys);
                if headers.contains_key("Plugin Name") {
                    emit_log(quiet, "Plugin file detected.");
                    let rel = path
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    return MainFileInfo {
                        kind: Some("plugin"),
                        file_rel: rel,
                        headers,
                    };
                }
            }
        }
    }

    MainFileInfo::default()
}

fn read_quoted_literal(bytes: &[u8], start: usize) -> Option<(String, usize)> {
    let quote = *bytes.get(start)?;
    if quote != b'\'' && quote != b'"' {
        return None;
    }
    let mut i = start + 1;
    let mut out = String::new();
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && i + 1 < bytes.len() {
            let next = bytes[i + 1];
            if quote == b'\'' {
                if next == b'\'' || next == b'\\' {
                    out.push(next as char);
                } else {
                    out.push('\\');
                    out.push(next as char);
                }
            } else {
                match next {
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    other => {
                        out.push('\\');
                        out.push(other as char);
                    }
                }
            }
            i += 2;
            continue;
        }
        if b == quote {
            return Some((out, i + 1));
        }
        // Decode UTF-8 char
        let ch = std::str::from_utf8(&bytes[i..])
            .ok()
            .and_then(|s| s.chars().next());
        if let Some(c) = ch {
            out.push(c);
            i += c.len_utf8();
        } else {
            i += 1;
        }
    }
    None
}

fn parse_call_args(bytes: &[u8], open_paren: usize) -> Vec<Option<String>> {
    let mut args = Vec::new();
    let mut i = open_paren + 1;
    let mut depth = 0usize;
    let mut cur_start = i;

    let extract_arg = |slice: &[u8]| -> Option<String> {
        let mut s = 0;
        while s < slice.len() && slice[s].is_ascii_whitespace() {
            s += 1;
        }
        let mut e = slice.len();
        while e > s && slice[e - 1].is_ascii_whitespace() {
            e -= 1;
        }
        if s >= e {
            return None;
        }
        let (lit, end) = read_quoted_literal(slice, s)?;
        if end == e { Some(lit) } else { None }
    };

    while i < bytes.len() {
        let b = bytes[i];
        if (b == b'\'' || b == b'"')
            && let Some((_, next)) = read_quoted_literal(bytes, i)
        {
            i = next;
            continue;
        }
        match b {
            b'(' | b'[' | b'{' => depth += 1,
            b')' => {
                if depth == 0 {
                    args.push(extract_arg(&bytes[cur_start..i]));
                    break;
                }
                depth -= 1;
            }
            b']' | b'}' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                args.push(extract_arg(&bytes[cur_start..i]));
                cur_start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    args
}

#[allow(clippy::too_many_arguments)]
fn add_or_merge_entry(
    entries: &mut Vec<PoEntry>,
    index: &mut HashMap<String, usize>,
    context: Option<String>,
    original: String,
    plural: Option<String>,
    reference: (String, Option<usize>),
    extracted_comment: Option<String>,
) {
    let probe = PoEntry {
        context: context.clone(),
        original: original.clone(),
        ..Default::default()
    };
    let id = probe.id();
    if let Some(&pos) = index.get(&id) {
        let e = &mut entries[pos];
        if !e.references.contains(&reference) {
            e.references.push(reference);
        }
        if e.plural.is_none() && plural.is_some() {
            e.plural = plural;
        }
        if let Some(c) = extracted_comment
            && !e.extracted_comments.contains(&c)
        {
            e.extracted_comments.push(c);
        }
    } else {
        let mut entry = PoEntry {
            context,
            original,
            plural,
            references: vec![reference],
            ..Default::default()
        };
        if let Some(c) = extracted_comment {
            entry.extracted_comments.push(c);
        }
        index.insert(id, entries.len());
        entries.push(entry);
    }
}

fn extract_calls_from_source(
    content: &str,
    rel_path: &str,
    domain: Option<&str>,
    entries: &mut Vec<PoEntry>,
    index: &mut HashMap<String, usize>,
) {
    let bytes = content.as_bytes();
    let mut i = 0usize;
    let mut line = 1usize;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\n' {
            line += 1;
            i += 1;
            continue;
        }
        if (b == b'\'' || b == b'"')
            && let Some((_, next)) = read_quoted_literal(bytes, i)
        {
            line += bytes[i..next].iter().filter(|&&c| c == b'\n').count();
            i = next;
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let ident_start = i;
            let ident_line = line;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let ident = &content[ident_start..i];
            let mut j = i;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'(' {
                // Skip function definitions (`function __(`)
                let before = content[..ident_start].trim_end();
                if before.ends_with("function") {
                    continue;
                }
                let args = parse_call_args(bytes, j);
                let domain_matches = |arg_idx: usize| -> bool {
                    match domain {
                        None => true,
                        Some(d) => args
                            .get(arg_idx)
                            .and_then(|o| o.as_deref())
                            .is_some_and(|got| got == d),
                    }
                };
                match ident {
                    "__" | "_e" | "esc_html__" | "esc_html_e" | "esc_attr__" | "esc_attr_e" => {
                        if domain_matches(1)
                            && let Some(Some(text)) = args.first()
                        {
                            add_or_merge_entry(
                                entries,
                                index,
                                None,
                                text.clone(),
                                None,
                                (rel_path.to_string(), Some(ident_line)),
                                None,
                            );
                        }
                    }
                    "_x" | "_ex" | "esc_html_x" | "esc_attr_x" => {
                        if domain_matches(2)
                            && let (Some(Some(text)), Some(Some(ctx))) = (args.first(), args.get(1))
                        {
                            add_or_merge_entry(
                                entries,
                                index,
                                Some(ctx.clone()),
                                text.clone(),
                                None,
                                (rel_path.to_string(), Some(ident_line)),
                                None,
                            );
                        }
                    }
                    "_n" => {
                        if domain_matches(3)
                            && let (Some(Some(single)), Some(Some(plural))) =
                                (args.first(), args.get(1))
                        {
                            add_or_merge_entry(
                                entries,
                                index,
                                None,
                                single.clone(),
                                Some(plural.clone()),
                                (rel_path.to_string(), Some(ident_line)),
                                None,
                            );
                        }
                    }
                    "_nx" => {
                        if domain_matches(4)
                            && let (Some(Some(single)), Some(Some(plural)), Some(Some(ctx))) =
                                (args.first(), args.get(1), args.get(3))
                        {
                            add_or_merge_entry(
                                entries,
                                index,
                                Some(ctx.clone()),
                                single.clone(),
                                Some(plural.clone()),
                                (rel_path.to_string(), Some(ident_line)),
                                None,
                            );
                        }
                    }
                    "_n_noop" => {
                        if domain_matches(2)
                            && let (Some(Some(single)), Some(Some(plural))) =
                                (args.first(), args.get(1))
                        {
                            add_or_merge_entry(
                                entries,
                                index,
                                None,
                                single.clone(),
                                Some(plural.clone()),
                                (rel_path.to_string(), Some(ident_line)),
                                None,
                            );
                        }
                    }
                    "_nx_noop" => {
                        if domain_matches(3)
                            && let (Some(Some(single)), Some(Some(plural)), Some(Some(ctx))) =
                                (args.first(), args.get(1), args.get(2))
                        {
                            add_or_merge_entry(
                                entries,
                                index,
                                Some(ctx.clone()),
                                single.clone(),
                                Some(plural.clone()),
                                (rel_path.to_string(), Some(ident_line)),
                                None,
                            );
                        }
                    }
                    _ => {}
                }
            }
            continue;
        }
        i += 1;
    }
}

fn walk_source_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut children: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    children.sort();
    for path in children {
        let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if matches!(name, "node_modules" | ".git" | "vendor" | "tests") {
            continue;
        }
        if path.is_dir() {
            walk_source_files(&path, out);
        } else if path.is_file() {
            out.push(path);
        }
    }
}

fn format_iso8601_utc() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|dt| dt.format("%Y-%m-%dT%H:%M:%S+00:00").to_string())
        .unwrap_or_else(|| "1970-01-01T00:00:00+00:00".to_string())
}

fn current_year() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|dt| dt.format("%Y").to_string())
        .unwrap_or_else(|| "2026".to_string())
}

/// `wp i18n make-pot <source> [<destination>]`.
fn make_pot(quiet: bool, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let source = Path::new(&args[0]);
    let Ok(source) = fs::canonicalize(source) else {
        return Err(error("Not a valid source directory."));
    };
    if !source.is_dir() {
        return Err(error("Not a valid source directory."));
    }

    let default_slug = source
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let slug = assoc
        .str("slug")
        .filter(|s| !s.is_empty())
        .unwrap_or(&default_slug)
        .to_string();
    let skip_js = flag_with_default(assoc, "skip-js", false);
    let skip_php = flag_with_default(assoc, "skip-php", false);
    let ignore_domain = flag_with_default(assoc, "ignore-domain", false);
    let location = flag_with_default(assoc, "location", true);
    let file_comment = assoc.str("file-comment").map(str::to_string);
    let package_name_opt = assoc.str("package-name").map(str::to_string);

    let main_info = detect_main_file(&source, quiet);

    let domain: Option<String> = if ignore_domain {
        None
    } else {
        let mut d = main_info
            .headers
            .get("Text Domain")
            .cloned()
            .unwrap_or_else(|| slug.clone());
        if let Some(explicit) = assoc.str("domain")
            && !explicit.is_empty()
        {
            d = explicit.to_string();
        }
        Some(d)
    };

    let mut destination = if let Some(dp) = main_info.headers.get("Domain Path") {
        let dp = dp.trim_matches('/');
        if dp.is_empty() {
            source.join(format!("{slug}.pot"))
        } else {
            source.join(dp).join(format!("{slug}.pot"))
        }
    } else {
        source.join(format!("{slug}.pot"))
    };
    if let Some(dest_arg) = args.get(1) {
        destination = PathBuf::from(dest_arg);
    }

    if let Some(parent) = destination.parent()
        && !parent.as_os_str().is_empty()
        && !parent.is_dir()
        && fs::create_dir_all(parent).is_err()
    {
        return Err(error("Could not create destination directory."));
    }

    let mut merge_files: Vec<PathBuf> = Vec::new();
    if let Some(merge_arg) = assoc.get("merge") {
        let list: Vec<String> = match merge_arg {
            super::Arg::Bool(true) => vec![destination.to_string_lossy().into_owned()],
            super::Arg::Str(s) if !s.is_empty() => {
                s.split(',').map(|p| p.trim().to_string()).collect()
            }
            _ => Vec::new(),
        };
        for f in list {
            let p = PathBuf::from(&f);
            if p.exists() {
                merge_files.push(p);
            } else {
                emit_warning(quiet, &format!("Invalid file provided to --merge: {f}"));
            }
        }
    }

    let mut subtract_files: Vec<PathBuf> = Vec::new();
    if let Some(sub_str) = assoc.str("subtract")
        && !sub_str.is_empty()
    {
        for f in sub_str.split(',') {
            let f = f.trim();
            let p = PathBuf::from(f);
            if p.exists() {
                subtract_files.push(p);
            } else {
                emit_warning(quiet, &format!("Invalid file provided to --subtract: {f}"));
            }
        }
    }

    let mut catalog = PoCatalog::default();
    let project_name = package_name_opt
        .or_else(|| main_info.headers.get("Plugin Name").cloned())
        .or_else(|| main_info.headers.get("Theme Name").cloned())
        .unwrap_or_else(|| slug.clone());
    let project_ver = match main_info.headers.get("Version") {
        Some(v) if !v.is_empty() => format!("{project_name} {v}"),
        _ => project_name.clone(),
    };
    let bugs_to = match main_info.kind {
        Some("theme") => format!("https://wordpress.org/support/theme/{slug}"),
        _ => format!("https://wordpress.org/support/plugin/{slug}"),
    };
    let author = main_info.headers.get("Author").cloned().unwrap_or_default();
    let kind_label = main_info.kind.unwrap_or("plugin");
    let default_comment = format!(
        "Copyright (C) {} {}\nThis file is distributed under the same license as the {} {kind_label}.",
        current_year(),
        author,
        project_name
    );
    catalog.file_comment = Some(file_comment.unwrap_or(default_comment));

    catalog.set_header("Project-Id-Version", project_ver);
    catalog.set_header("Report-Msgid-Bugs-To", bugs_to);
    catalog.set_header("Last-Translator", "FULL NAME <EMAIL@ADDRESS>".to_string());
    catalog.set_header("Language-Team", "LANGUAGE <LL@li.org>".to_string());
    catalog.set_header("MIME-Version", "1.0".to_string());
    catalog.set_header("Content-Type", "text/plain; charset=UTF-8".to_string());
    catalog.set_header("Content-Transfer-Encoding", "8bit".to_string());
    catalog.set_header("POT-Creation-Date", format_iso8601_utc());
    catalog.set_header("PO-Revision-Date", "YEAR-MO-DA HO:MI+ZONE".to_string());
    catalog.set_header("X-Generator", format!("WP-CLI {WP_CLI_VERSION}"));
    if let Some(ref d) = domain {
        catalog.set_header("X-Domain", d.clone());
    }
    if let Some(raw_headers) = assoc.str("headers")
        && let Ok(serde_json::Value::Object(obj)) = serde_json::from_str(raw_headers)
    {
        for (k, v) in obj {
            if let Some(s) = v.as_str() {
                catalog.set_header(&k, s.to_string());
            }
        }
    }

    let mut entries = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();

    // Add main plugin/theme header strings matching WP-CLI's MakePotCommand.
    if let Some(kind) = main_info.kind {
        let header_defs: &[(&str, &str)] = if kind == "plugin" {
            &[
                ("Plugin Name", "Plugin Name of the plugin"),
                ("Plugin URI", "Plugin URI of the plugin"),
                ("Description", "Description of the plugin"),
                ("Author", "Author of the plugin"),
                ("Author URI", "Author URI of the plugin"),
            ]
        } else {
            &[
                ("Theme Name", "Theme Name of the theme"),
                ("Theme URI", "Theme URI of the theme"),
                ("Description", "Description of the theme"),
                ("Author", "Author of the theme"),
                ("Author URI", "Author URI of the theme"),
            ]
        };
        for &(hdr, comment) in header_defs {
            if let Some(val) = main_info.headers.get(hdr) {
                add_or_merge_entry(
                    &mut entries,
                    &mut index,
                    None,
                    val.clone(),
                    None,
                    (main_info.file_rel.clone(), None),
                    Some(comment.to_string()),
                );
            }
        }
    }

    let mut all_files = Vec::new();
    walk_source_files(&source, &mut all_files);
    for file in all_files {
        let ext = file.extension().and_then(|s| s.to_str()).unwrap_or("");
        let scan = (ext == "php" && !skip_php) || (ext == "js" && !skip_js);
        if !scan {
            continue;
        }
        let Ok(content) = fs::read_to_string(&file) else {
            continue;
        };
        let rel = file
            .strip_prefix(&source)
            .unwrap_or(&file)
            .to_string_lossy()
            .replace('\\', "/");
        extract_calls_from_source(&content, &rel, domain.as_deref(), &mut entries, &mut index);
    }

    // Apply --merge files.
    for mf in merge_files {
        if let Ok(content) = fs::read_to_string(&mf) {
            let other = parse_po(&content);
            for e in other.entries {
                if let std::collections::hash_map::Entry::Vacant(slot) = index.entry(e.id()) {
                    slot.insert(entries.len());
                    entries.push(e);
                }
            }
        }
    }

    // Apply --subtract files.
    if !subtract_files.is_empty() {
        let mut to_remove: HashSet<String> = HashSet::new();
        for sf in subtract_files {
            if let Ok(content) = fs::read_to_string(&sf) {
                let other = parse_po(&content);
                for e in other.entries {
                    to_remove.insert(e.id());
                }
            }
        }
        entries.retain(|e| !to_remove.contains(&e.id()));
    }

    catalog.entries = entries;
    if catalog.entries.is_empty() {
        emit_warning(quiet, "No strings found");
    }

    let pot_text = serialize_po(&catalog, location);
    if fs::write(&destination, pot_text).is_err() {
        return Err(error("Could not generate a POT file."));
    }
    emit_success(quiet, "POT file successfully generated.");
    Ok(())
}

/// `wp i18n update-po <source> [<destination>]`.
fn update_po(quiet: bool, args: &[String]) -> Result<(), Halt> {
    let source = Path::new(&args[0]);
    let Ok(source) = fs::canonicalize(source) else {
        return Err(error("Source file does not exist."));
    };
    if !source.is_file() {
        return Err(error("Source file does not exist."));
    }

    let destination = if let Some(dest_arg) = args.get(1) {
        PathBuf::from(dest_arg)
    } else {
        source.parent().unwrap_or(Path::new(".")).to_path_buf()
    };

    if !destination.exists() {
        return Err(error("Destination file/folder does not exist."));
    }

    let Ok(pot_content) = fs::read_to_string(&source) else {
        return Err(error("Source file does not exist."));
    };
    let pot = parse_po(&pot_content);

    let files = collect_po_files(&destination);
    let mut result_count = 0usize;

    for file in files {
        if file.extension().and_then(|s| s.to_str()) != Some("po") {
            continue;
        }
        let Ok(po_content) = fs::read_to_string(&file) else {
            let name = file
                .file_name()
                .map(|s| s.to_string_lossy())
                .unwrap_or_default();
            emit_warning(quiet, &format!("Could not read file {name}"));
            continue;
        };
        let mut po = parse_po(&po_content);

        // Merge::ADD | Merge::REMOVE | COMMENTS_THEIRS | EXTRACTED_COMMENTS_THEIRS | REFERENCES_THEIRS
        let pot_map: HashMap<String, &PoEntry> = pot.entries.iter().map(|e| (e.id(), e)).collect();
        let mut merged_entries: Vec<PoEntry> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();

        for mut existing in po.entries {
            let id = existing.id();
            if let Some(pot_entry) = pot_map.get(&id) {
                existing.references = pot_entry.references.clone();
                existing.comments = pot_entry.comments.clone();
                existing.extracted_comments = pot_entry.extracted_comments.clone();
                if existing.plural.is_none() {
                    existing.plural = pot_entry.plural.clone();
                }
                seen.insert(id);
                merged_entries.push(existing);
            }
        }
        for pot_entry in &pot.entries {
            let id = pot_entry.id();
            if !seen.contains(&id) {
                merged_entries.push(pot_entry.clone());
            }
        }
        po.entries = merged_entries;

        let updated = serialize_po(&po, true);
        if fs::write(&file, updated).is_err() {
            emit_warning(quiet, &format!("Could not update file {}", file.display()));
            continue;
        }
        result_count += 1;
    }

    emit_success(
        quiet,
        &format!("Updated {result_count} {}.", pluralize_file(result_count)),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_adjacent_po_entries() {
        let entries = [
            "msgid \"\"\nmsgstr \"\"\n\"Language: fr\\n\"",
            "msgid \"Save\"\nmsgstr \"Enregistrer\"",
            "msgctxt \"menu\"\nmsgid \"Open\"\nmsgstr \"Ouvrir\"",
            "#: cart.js:8\nmsgid \"Item\"\nmsgid_plural \"Items\"\nmsgstr[0] \"Article\"\nmsgstr[1] \"Arti\"\n\"cles\"",
            "#~ msgid \"Old\"\n#~ msgstr \"Ancien\"",
            "msgid \"New\"\nmsgstr \"Nouveau\"",
        ];
        let compact = parse_po(&entries.join("\n"));
        let spaced = parse_po(&entries.join("\n\n"));

        assert_eq!(compact.language(), Some("fr"));
        assert_eq!(compact.entries.len(), 5);
        assert_eq!(serialize_po(&compact, true), serialize_po(&spaced, true));
        assert_eq!(generate_mo(&compact), generate_mo(&spaced));
    }

    #[test]
    fn po_roundtrip_and_mo_php_jed_generation() {
        let po_src = r#"msgid ""
msgstr ""
"Project-Id-Version: Demo 1.0\n"
"Language: fr_FR\n"
"PO-Revision-Date: 2026-01-01 00:00+0000\n"
"Plural-Forms: nplurals=2; plural=(n > 1);\n"

#: plugin.php:5
msgid "Hello"
msgstr "Bonjour"

#: build/app.js:12
msgid "Save"
msgstr "Enregistrer"

#: plugin.php:10
msgctxt "verb"
msgid "Post"
msgstr "Publier"

#: plugin.php:15
msgid "One item"
msgid_plural "%d items"
msgstr[0] "Un element"
msgstr[1] "%d elements"
"#;
        let cat = parse_po(po_src);
        assert_eq!(cat.language(), Some("fr_FR"));
        assert_eq!(cat.entries.len(), 4);

        let mo = generate_mo(&cat);
        assert_eq!(&mo[0..4], &0x9504_12deu32.to_le_bytes());
        assert!(mo.len() > 28);

        let php = generate_l10n_php(&cat);
        assert!(php.starts_with("<?php\nreturn ["));
        assert!(php.contains("'Hello'=>'Bonjour'"));
        assert!(php.contains("'verb\x04Post'=>'Publier'"));
        assert!(php.contains("'One item'=>'Un element\0%d elements'"));

        let js_entries: Vec<&PoEntry> = cat
            .entries
            .iter()
            .filter(|e| e.references.iter().any(|(f, _)| f.ends_with(".js")))
            .collect();
        let jed = generate_jed_json(&cat, &js_entries, "build/app.js", false);
        assert!(jed.contains("\"Save\":[\"Enregistrer\"]"));
        assert!(jed.contains("\"source\":\"build\\/app.js\""));
    }

    #[test]
    fn make_json_only_purges_fully_mapped_js_entries() {
        let dir = std::env::temp_dir().join(format!("wprs-use-map-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let po = dir.join("fr.po");
        fs::write(
            &po,
            r#"#: a.js:1
msgid "Open"
msgstr "Ouvrir"

#: b.js:2
msgid "Close"
msgstr "Fermer"

#: a.js:3 b.js:4
msgid "Save"
msgstr "Enregistrer"

#: c.js:5
msgid "Edit"
msgstr "Modifier"
"#,
        )
        .unwrap();
        let mut assoc = Assoc::default();
        assoc.set(
            "use-map",
            crate::Arg::Str(r#"{"a.js":"bundle.js","c.js":"style.css"}"#.into()),
        );
        make_json(true, &[po.to_str().unwrap().to_owned()], &assoc).unwrap();
        let hash = wprs_admin::admin_extras::md5_hex(b"bundle.js");
        let json = fs::read_to_string(dir.join(format!("fr-{hash}.json"))).unwrap();
        let kept = parse_po(&fs::read_to_string(po).unwrap());
        let mo = fs::read(dir.join("fr.mo")).unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert!(json.contains("Ouvrir") && json.contains("Enregistrer"));
        assert_eq!(
            kept.entries.iter().map(PoEntry::id).collect::<Vec<_>>(),
            ["Close", "Save", "Edit"]
        );
        assert_eq!(mo, generate_mo(&kept));
    }

    #[test]
    fn make_json_preserves_catalog_on_partial_write_failure() {
        let dir = std::env::temp_dir().join(format!("wprs-make-json-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let po = dir.join("fr.po");
        let mo = dir.join("fr.mo");
        let json_path = |source: &str| {
            let hash = wprs_admin::admin_extras::md5_hex(source.as_bytes());
            dir.join(format!("fr-{hash}.json"))
        };
        let blocked = json_path("b.js");
        let original = r#"#: a.js:1
msgid "Save"
msgstr "Enregistrer"

#: b.js:2
msgid "Open"
msgstr "Ouvrir"
"#;
        let original_mo = generate_mo(&parse_po(original));
        fs::write(&po, original).unwrap();
        fs::write(&mo, &original_mo).unwrap();
        fs::create_dir(&blocked).unwrap();
        let args = [po.to_str().unwrap().to_owned()];

        make_json(true, &args, &Assoc::default()).unwrap();
        assert!(
            fs::read_to_string(json_path("a.js"))
                .unwrap()
                .contains("Enregistrer")
        );
        assert_eq!(fs::read_to_string(&po).unwrap(), original);
        assert_eq!(fs::read(&mo).unwrap(), original_mo);

        fs::remove_dir(&blocked).unwrap();
        make_json(true, &args, &Assoc::default()).unwrap();
        assert!(fs::read_to_string(&blocked).unwrap().contains("Ouvrir"));
        let purged = parse_po(&fs::read_to_string(&po).unwrap());
        assert!(purged.entries.is_empty());
        assert_eq!(fs::read(&mo).unwrap(), generate_mo(&purged));
        fs::remove_dir_all(dir).unwrap();
    }
}
