//! `wp-admin/includes/upgrade.php` utility and schema helpers.
//!
//! Ported from pinned WordPress 7.1.4:
//! `deslash`, `translate_level_to_role`, `__get_option`,
//! `wp_should_upgrade_global_tables`, `maybe_create_table`, `maybe_add_column`,
//! `drop_index`, `add_clean_index`, `maybe_convert_table_to_utf8mb4`,
//! `maybe_disable_link_manager`, `maybe_disable_automattic_widgets`,
//! `get_alloptions_110`, `wp_check_mysql_version`, `dbDelta`,
//! `make_db_current`, and `make_db_current_silent`.

use wprs_formatting::comment::stripslashes;
use wprs_formatting::strings::{trailingslashit, untrailingslashit};
use wprs_formatting::url::{UrlContext, sanitize_url};
use wprs_hooks::{HookContext, apply_filters, do_action};
use wprs_model::ModelError;
use wprs_options::{OptionsWriteContext, transients::TransientContext};
use wprs_php::{Key, PhpArray, Value};

/// Pinned WordPress 7.1.4 `wp-includes/version.php::$required_mysql_version`.
pub const REQUIRED_MYSQL_VERSION: &str = "5.5.5";

pub type UpgradeRow = Vec<(String, Option<Vec<u8>>)>;

/// Database and constant hooks required by `wp-admin/includes/upgrade.php`.
pub trait UpgradeDbContext:
    OptionsWriteContext + TransientContext + HookContext + UrlContext
{
    fn upgrade_query_rows(&mut self, sql: &str) -> Result<Vec<UpgradeRow>, ModelError>;
    fn upgrade_execute(&mut self, sql: &str) -> Result<u64, ModelError>;
    fn upgrade_table(&self, name: &str) -> Result<String, ModelError>;
    fn upgrade_constant_str(&self, name: &str) -> Option<String>;
    fn upgrade_constant_defined(&self, name: &str) -> bool;
    fn upgrade_prefix(&self) -> &str;
    fn upgrade_charset_collate(&self) -> String;
    fn upgrade_current_user_can(&mut self, cap: &str) -> bool;
    /// Looks up an installed theme by stylesheet slug: `(name, stylesheet, template, exists)`.
    fn upgrade_theme_info(&mut self, _slug: &str) -> Option<(String, String, String, bool)> {
        None
    }
}

/// `wp-admin/includes/upgrade.php::deslash()`.
pub fn deslash(content: &[u8]) -> Vec<u8> {
    let pass1 = replace_backslash_runs_before(content, b'\'');
    let pass2 = replace_backslash_runs_before(&pass1, b'"');
    collapse_backslashes(&pass2)
}

fn replace_backslash_runs_before(input: &[u8], target: u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'\\' {
            let start = i;
            while i < input.len() && input[i] == b'\\' {
                i += 1;
            }
            if i < input.len() && input[i] == target {
                out.push(target);
                i += 1;
            } else {
                out.extend_from_slice(&input[start..i]);
            }
        } else {
            out.push(input[i]);
            i += 1;
        }
    }
    out
}

fn collapse_backslashes(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'\\' {
            out.push(b'\\');
            while i < input.len() && input[i] == b'\\' {
                i += 1;
            }
        } else {
            out.push(input[i]);
            i += 1;
        }
    }
    out
}

/// `wp-admin/includes/upgrade.php::translate_level_to_role()`.
pub fn translate_level_to_role(level: &Value) -> &'static str {
    if level.loose_eq(&Value::Int(10))
        || level.loose_eq(&Value::Int(9))
        || level.loose_eq(&Value::Int(8))
    {
        "administrator"
    } else if level.loose_eq(&Value::Int(7))
        || level.loose_eq(&Value::Int(6))
        || level.loose_eq(&Value::Int(5))
    {
        "editor"
    } else if level.loose_eq(&Value::Int(4))
        || level.loose_eq(&Value::Int(3))
        || level.loose_eq(&Value::Int(2))
    {
        "author"
    } else if level.loose_eq(&Value::Int(1)) {
        "contributor"
    } else {
        "subscriber"
    }
}

fn sql_quote(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() + 2);
    out.push('\'');
    for &b in bytes {
        match b {
            b'\'' => out.push_str("\\'"),
            b'\\' => out.push_str("\\\\"),
            b'\0' => out.push_str("\\0"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            _ => out.push(b as char),
        }
    }
    out.push('\'');
    out
}

fn esc_like(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn first_var(rows: &[UpgradeRow]) -> Option<&[u8]> {
    rows.first()
        .and_then(|r| r.first())
        .and_then(|(_, v)| v.as_deref())
}

fn col_value<'a>(row: &'a UpgradeRow, name: &str) -> Option<&'a [u8]> {
    row.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .and_then(|(_, v)| v.as_deref())
}

/// `wp-admin/includes/upgrade.php::__get_option()`.
pub fn __get_option<C: UpgradeDbContext>(ctx: &mut C, setting: &str) -> Result<Value, ModelError> {
    if setting == "home"
        && let Some(wp_home) = ctx.upgrade_constant_str("WP_HOME")
    {
        return Ok(Value::String(untrailingslashit(wp_home.as_bytes())));
    }
    if setting == "siteurl"
        && let Some(wp_siteurl) = ctx.upgrade_constant_str("WP_SITEURL")
    {
        return Ok(Value::String(untrailingslashit(wp_siteurl.as_bytes())));
    }

    let options_table = ctx.upgrade_table("options")?;
    let sql = format!(
        "SELECT option_value FROM {options_table} WHERE option_name = {}",
        sql_quote(setting.as_bytes())
    );
    let rows = ctx.upgrade_query_rows(&sql)?;
    let mut option = first_var(&rows).map(|b| b.to_vec());

    if setting == "home" && option.as_deref().is_none_or(|b| b.is_empty() || b == b"0") {
        return __get_option(ctx, "siteurl");
    }

    if matches!(setting, "siteurl" | "home" | "category_base" | "tag_base") {
        let raw = option.unwrap_or_default();
        option = Some(untrailingslashit(&raw));
    }

    match option {
        None => Ok(Value::Null),
        Some(bytes) => Ok(wprs_php::storage::decode_stored(&bytes)),
    }
}

/// `wp-admin/includes/upgrade.php::wp_should_upgrade_global_tables()`.
pub fn wp_should_upgrade_global_tables<C: UpgradeDbContext>(ctx: &mut C) -> bool {
    if ctx.upgrade_constant_defined("DO_NOT_UPGRADE_GLOBAL_TABLES") {
        return false;
    }
    // Single-site: is_main_network() and is_main_site() are both true.
    let should_upgrade = Value::Bool(true);
    apply_filters(ctx, "wp_should_upgrade_global_tables", should_upgrade, &[]).to_bool()
}

/// `wp-admin/includes/upgrade.php::maybe_create_table()`.
pub fn maybe_create_table<C: UpgradeDbContext>(
    ctx: &mut C,
    table_name: &str,
    create_ddl: &str,
) -> Result<bool, ModelError> {
    let query = format!(
        "SHOW TABLES LIKE {}",
        sql_quote(esc_like(table_name).as_bytes())
    );
    let rows = ctx.upgrade_query_rows(&query)?;
    if first_var(&rows) == Some(table_name.as_bytes()) {
        return Ok(true);
    }
    let _ = ctx.upgrade_execute(create_ddl);
    let rows = ctx.upgrade_query_rows(&query)?;
    Ok(first_var(&rows) == Some(table_name.as_bytes()))
}

/// `wp-admin/includes/upgrade.php::drop_index()`.
pub fn drop_index<C: UpgradeDbContext>(
    ctx: &mut C,
    table: &str,
    index: &str,
) -> Result<bool, ModelError> {
    let _ = ctx.upgrade_execute(&format!("ALTER TABLE `{table}` DROP INDEX `{index}`"));
    for i in 0..25 {
        let _ = ctx.upgrade_execute(&format!("ALTER TABLE `{table}` DROP INDEX `{index}_{i}`"));
    }
    Ok(true)
}

/// `wp-admin/includes/upgrade.php::add_clean_index()`.
pub fn add_clean_index<C: UpgradeDbContext>(
    ctx: &mut C,
    table: &str,
    index: &str,
) -> Result<bool, ModelError> {
    drop_index(ctx, table, index)?;
    let _ = ctx.upgrade_execute(&format!("ALTER TABLE `{table}` ADD INDEX ( `{index}` )"));
    Ok(true)
}

/// `wp-admin/includes/upgrade.php::maybe_add_column()`.
pub fn maybe_add_column<C: UpgradeDbContext>(
    ctx: &mut C,
    table_name: &str,
    column_name: &str,
    create_ddl: &str,
) -> Result<bool, ModelError> {
    let has_col = |rows: &[UpgradeRow]| {
        rows.iter()
            .any(|row| row.first().and_then(|(_, v)| v.as_deref()) == Some(column_name.as_bytes()))
    };
    let desc_sql = format!("DESC {table_name}");
    if let Ok(rows) = ctx.upgrade_query_rows(&desc_sql)
        && has_col(&rows)
    {
        return Ok(true);
    }
    let _ = ctx.upgrade_execute(create_ddl);
    if let Ok(rows) = ctx.upgrade_query_rows(&desc_sql)
        && has_col(&rows)
    {
        return Ok(true);
    }
    Ok(false)
}

/// `wp-admin/includes/upgrade.php::maybe_convert_table_to_utf8mb4()`.
pub fn maybe_convert_table_to_utf8mb4<C: UpgradeDbContext>(
    ctx: &mut C,
    table: &str,
) -> Result<bool, ModelError> {
    let Ok(rows) = ctx.upgrade_query_rows(&format!("SHOW FULL COLUMNS FROM `{table}`")) else {
        return Ok(false);
    };
    if rows.is_empty() {
        return Ok(false);
    }
    for row in &rows {
        if let Some(collation) = col_value(row, "Collation")
            && !collation.is_empty()
        {
            let coll_str = String::from_utf8_lossy(collation);
            let charset = coll_str
                .split('_')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            if charset != "utf8" && charset != "utf8mb4" {
                return Ok(false);
            }
        }
    }
    let Ok(status_rows) = ctx.upgrade_query_rows(&format!("SHOW TABLE STATUS LIKE '{table}'"))
    else {
        return Ok(false);
    };
    let Some(table_details) = status_rows.first() else {
        return Ok(false);
    };
    let table_collation = col_value(table_details, "Collation")
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .unwrap_or_default();
    let table_charset = table_collation
        .split('_')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if table_charset == "utf8mb4" {
        return Ok(true);
    }
    Ok(ctx
        .upgrade_execute(&format!(
            "ALTER TABLE {table} CONVERT TO CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci"
        ))
        .is_ok())
}

/// `wp-admin/includes/upgrade.php::get_alloptions_110()`.
pub fn get_alloptions_110<C: UpgradeDbContext>(ctx: &mut C) -> Result<PhpArray, ModelError> {
    let options_table = ctx.upgrade_table("options")?;
    let rows = ctx.upgrade_query_rows(&format!(
        "SELECT option_name, option_value FROM {options_table}"
    ))?;
    let mut all = PhpArray::new();
    for row in rows {
        let Some(name_bytes) = col_value(&row, "option_name") else {
            continue;
        };
        let mut val = col_value(&row, "option_value").unwrap_or(&[]).to_vec();
        if matches!(name_bytes, b"siteurl" | b"home" | b"category_base") {
            val = untrailingslashit(&val);
        }
        val = stripslashes(&val);
        all.insert(Key::from_bytes(name_bytes.to_vec()), Value::String(val));
    }
    Ok(all)
}

/// `wp-admin/includes/upgrade.php::maybe_disable_link_manager()`.
pub fn maybe_disable_link_manager<C: UpgradeDbContext>(
    ctx: &mut C,
    current_db_version: i64,
) -> Result<(), ModelError> {
    if current_db_version < 22006 {
        return Ok(());
    }
    let enabled = wprs_options::get(ctx, "link_manager_enabled", None)?;
    if !enabled.to_bool() {
        return Ok(());
    }
    let links_table = ctx.upgrade_table("links")?;
    let rows = ctx.upgrade_query_rows(&format!("SELECT link_id FROM {links_table} LIMIT 1"))?;
    if first_var(&rows).is_none() {
        wprs_options::update(ctx, "link_manager_enabled", Value::Int(0), &Value::Null)?;
    }
    Ok(())
}

/// `wp-admin/includes/upgrade.php::maybe_disable_automattic_widgets()`.
pub fn maybe_disable_automattic_widgets<C: UpgradeDbContext>(
    ctx: &mut C,
) -> Result<(), ModelError> {
    let plugins = __get_option(ctx, "active_plugins")?;
    let Value::Array(arr) = plugins else {
        return Ok(());
    };
    let mut found_idx: Option<usize> = None;
    for (idx, (_, val)) in arr.iter().enumerate() {
        let bytes = val.to_string_bytes();
        let trimmed = bytes.as_slice().trim_ascii_end();
        let base = trimmed
            .rsplit(|&b| b == b'/' || b == b'\\')
            .next()
            .unwrap_or(trimmed);
        if base == b"widgets.php" {
            found_idx = Some(idx);
            break;
        }
    }
    let Some(remove_idx) = found_idx else {
        return Ok(());
    };
    // array_splice( $plugins, array_search( $plugin, $plugins, true ), 1 ):
    // re-indexes numeric keys sequentially while preserving string keys.
    let mut updated = PhpArray::new();
    let mut next_int = 0i64;
    for (idx, (k, v)) in arr.iter().enumerate() {
        if idx == remove_idx {
            continue;
        }
        match k {
            Key::Int(_) => {
                updated.insert(Key::Int(next_int), v.clone());
                next_int += 1;
            }
            Key::String(_) => {
                updated.insert(k.clone(), v.clone());
            }
        }
    }
    wprs_options::update(ctx, "active_plugins", Value::Array(updated), &Value::Null)?;
    Ok(())
}

/// `wp-admin/includes/upgrade.php::wp_check_mysql_version()`.
/// Returns `Ok(())` when the connected database meets `REQUIRED_MYSQL_VERSION`.
pub fn wp_check_mysql_version<C: UpgradeDbContext>(ctx: &mut C) -> Result<(), ModelError> {
    let rows = ctx.upgrade_query_rows("SELECT VERSION()")?;
    let raw = first_var(&rows)
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .unwrap_or_default();
    let version: String = raw
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    if version_lt(&version, REQUIRED_MYSQL_VERSION) {
        return Err(ModelError::Unsupported(
            "database version below WPRS required_mysql_version",
        ));
    }
    Ok(())
}

fn version_lt(a: &str, b: &str) -> bool {
    let parse = |s: &str| -> Vec<u64> {
        s.split('.')
            .map(|p| p.parse::<u64>().unwrap_or(0))
            .collect()
    };
    let va = parse(a);
    let vb = parse(b);
    let len = va.len().max(vb.len());
    for i in 0..len {
        let pa = va.get(i).copied().unwrap_or(0);
        let pb = vb.get(i).copied().unwrap_or(0);
        if pa != pb {
            return pa < pb;
        }
    }
    false
}

/// `wp-admin/includes/schema.php::wp_get_db_schema()` for single-site scopes.
pub fn wp_get_db_schema(prefix: &str, charset_collate: &str, scope: &str) -> String {
    db_schema(prefix, charset_collate, scope, false)
}

/// `wp_get_db_schema( 'global' )` with `WP_INSTALLING_NETWORK` set.
pub(super) fn network_install_schema(prefix: &str, charset_collate: &str) -> String {
    db_schema(prefix, charset_collate, "global", true)
}

fn db_schema(prefix: &str, charset_collate: &str, scope: &str, multisite: bool) -> String {
    let max_index_length = 191;
    let blog_tables = format!(
        "CREATE TABLE {prefix}termmeta (\n\
\tmeta_id bigint(20) unsigned NOT NULL auto_increment,\n\
\tterm_id bigint(20) unsigned NOT NULL default '0',\n\
\tmeta_key varchar(255) default NULL,\n\
\tmeta_value longtext,\n\
\tPRIMARY KEY  (meta_id),\n\
\tKEY term_id (term_id),\n\
\tKEY meta_key (meta_key({max_index_length}))\n\
) {charset_collate};\n\
CREATE TABLE {prefix}terms (\n\
 term_id bigint(20) unsigned NOT NULL auto_increment,\n\
 name varchar(200) NOT NULL default '',\n\
 slug varchar(200) NOT NULL default '',\n\
 term_group bigint(10) NOT NULL default 0,\n\
 PRIMARY KEY  (term_id),\n\
 KEY slug (slug({max_index_length})),\n\
 KEY name (name({max_index_length}))\n\
) {charset_collate};\n\
CREATE TABLE {prefix}term_taxonomy (\n\
 term_taxonomy_id bigint(20) unsigned NOT NULL auto_increment,\n\
 term_id bigint(20) unsigned NOT NULL default 0,\n\
 taxonomy varchar(32) NOT NULL default '',\n\
 description longtext NOT NULL,\n\
 parent bigint(20) unsigned NOT NULL default 0,\n\
 count bigint(20) NOT NULL default 0,\n\
 PRIMARY KEY  (term_taxonomy_id),\n\
 UNIQUE KEY term_id_taxonomy (term_id,taxonomy),\n\
 KEY taxonomy (taxonomy)\n\
) {charset_collate};\n\
CREATE TABLE {prefix}term_relationships (\n\
 object_id bigint(20) unsigned NOT NULL default 0,\n\
 term_taxonomy_id bigint(20) unsigned NOT NULL default 0,\n\
 term_order int(11) NOT NULL default 0,\n\
 PRIMARY KEY  (object_id,term_taxonomy_id),\n\
 KEY term_taxonomy_id (term_taxonomy_id)\n\
) {charset_collate};\n\
CREATE TABLE {prefix}commentmeta (\n\
\tmeta_id bigint(20) unsigned NOT NULL auto_increment,\n\
\tcomment_id bigint(20) unsigned NOT NULL default '0',\n\
\tmeta_key varchar(255) default NULL,\n\
\tmeta_value longtext,\n\
\tPRIMARY KEY  (meta_id),\n\
\tKEY comment_id (comment_id),\n\
\tKEY meta_key (meta_key({max_index_length}))\n\
) {charset_collate};\n\
CREATE TABLE {prefix}comments (\n\
\tcomment_ID bigint(20) unsigned NOT NULL auto_increment,\n\
\tcomment_post_ID bigint(20) unsigned NOT NULL default '0',\n\
\tcomment_author tinytext NOT NULL,\n\
\tcomment_author_email varchar(100) NOT NULL default '',\n\
\tcomment_author_url varchar(200) NOT NULL default '',\n\
\tcomment_author_IP varchar(100) NOT NULL default '',\n\
\tcomment_date datetime NOT NULL default '0000-00-00 00:00:00',\n\
\tcomment_date_gmt datetime NOT NULL default '0000-00-00 00:00:00',\n\
\tcomment_content text NOT NULL,\n\
\tcomment_karma int(11) NOT NULL default '0',\n\
\tcomment_approved varchar(20) NOT NULL default '1',\n\
\tcomment_agent varchar(255) NOT NULL default '',\n\
\tcomment_type varchar(20) NOT NULL default 'comment',\n\
\tcomment_parent bigint(20) unsigned NOT NULL default '0',\n\
\tuser_id bigint(20) unsigned NOT NULL default '0',\n\
\tPRIMARY KEY  (comment_ID),\n\
\tKEY comment_post_ID (comment_post_ID),\n\
\tKEY comment_approved_date_gmt (comment_approved,comment_date_gmt),\n\
\tKEY comment_date_gmt (comment_date_gmt),\n\
\tKEY comment_parent (comment_parent),\n\
\tKEY comment_author_email (comment_author_email(10))\n\
) {charset_collate};\n\
CREATE TABLE {prefix}links (\n\
\tlink_id bigint(20) unsigned NOT NULL auto_increment,\n\
\tlink_url varchar(255) NOT NULL default '',\n\
\tlink_name varchar(255) NOT NULL default '',\n\
\tlink_image varchar(255) NOT NULL default '',\n\
\tlink_target varchar(25) NOT NULL default '',\n\
\tlink_description varchar(255) NOT NULL default '',\n\
\tlink_visible varchar(20) NOT NULL default 'Y',\n\
\tlink_owner bigint(20) unsigned NOT NULL default '1',\n\
\tlink_rating int(11) NOT NULL default '0',\n\
\tlink_updated datetime NOT NULL default '0000-00-00 00:00:00',\n\
\tlink_rel varchar(255) NOT NULL default '',\n\
\tlink_notes mediumtext NOT NULL,\n\
\tlink_rss varchar(255) NOT NULL default '',\n\
\tPRIMARY KEY  (link_id),\n\
\tKEY link_visible (link_visible)\n\
) {charset_collate};\n\
CREATE TABLE {prefix}options (\n\
\toption_id bigint(20) unsigned NOT NULL auto_increment,\n\
\toption_name varchar(191) NOT NULL default '',\n\
\toption_value longtext NOT NULL,\n\
\tautoload varchar(20) NOT NULL default 'yes',\n\
\tPRIMARY KEY  (option_id),\n\
\tUNIQUE KEY option_name (option_name),\n\
\tKEY autoload (autoload)\n\
) {charset_collate};\n\
CREATE TABLE {prefix}postmeta (\n\
\tmeta_id bigint(20) unsigned NOT NULL auto_increment,\n\
\tpost_id bigint(20) unsigned NOT NULL default '0',\n\
\tmeta_key varchar(255) default NULL,\n\
\tmeta_value longtext,\n\
\tPRIMARY KEY  (meta_id),\n\
\tKEY post_id (post_id),\n\
\tKEY meta_key (meta_key({max_index_length}))\n\
) {charset_collate};\n\
CREATE TABLE {prefix}posts (\n\
\tID bigint(20) unsigned NOT NULL auto_increment,\n\
\tpost_author bigint(20) unsigned NOT NULL default '0',\n\
\tpost_date datetime NOT NULL default '0000-00-00 00:00:00',\n\
\tpost_date_gmt datetime NOT NULL default '0000-00-00 00:00:00',\n\
\tpost_content longtext NOT NULL,\n\
\tpost_title text NOT NULL,\n\
\tpost_excerpt text NOT NULL,\n\
\tpost_status varchar(20) NOT NULL default 'publish',\n\
\tcomment_status varchar(20) NOT NULL default 'open',\n\
\tping_status varchar(20) NOT NULL default 'open',\n\
\tpost_password varchar(255) NOT NULL default '',\n\
\tpost_name varchar(200) NOT NULL default '',\n\
\tto_ping text NOT NULL,\n\
\tpinged text NOT NULL,\n\
\tpost_modified datetime NOT NULL default '0000-00-00 00:00:00',\n\
\tpost_modified_gmt datetime NOT NULL default '0000-00-00 00:00:00',\n\
\tpost_content_filtered longtext NOT NULL,\n\
\tpost_parent bigint(20) unsigned NOT NULL default '0',\n\
\tguid varchar(255) NOT NULL default '',\n\
\tmenu_order int(11) NOT NULL default '0',\n\
\tpost_type varchar(20) NOT NULL default 'post',\n\
\tpost_mime_type varchar(100) NOT NULL default '',\n\
\tcomment_count bigint(20) NOT NULL default '0',\n\
\tPRIMARY KEY  (ID),\n\
\tKEY post_name (post_name({max_index_length})),\n\
\tKEY type_status_date (post_type,post_status,post_date,ID),\n\
\tKEY post_parent (post_parent),\n\
\tKEY post_author (post_author),\n\
\tKEY type_status_author (post_type,post_status,post_author)\n\
) {charset_collate};\n"
    );

    let multisite_user_columns = if multisite {
        "\tspam tinyint(2) NOT NULL default '0',\n\tdeleted tinyint(2) NOT NULL default '0',\n"
    } else {
        ""
    };
    let global_tables = format!(
        "CREATE TABLE {prefix}users (\n\
\tID bigint(20) unsigned NOT NULL auto_increment,\n\
\tuser_login varchar(60) NOT NULL default '',\n\
\tuser_pass varchar(255) NOT NULL default '',\n\
\tuser_nicename varchar(50) NOT NULL default '',\n\
\tuser_email varchar(100) NOT NULL default '',\n\
\tuser_url varchar(100) NOT NULL default '',\n\
\tuser_registered datetime NOT NULL default '0000-00-00 00:00:00',\n\
\tuser_activation_key varchar(255) NOT NULL default '',\n\
\tuser_status int(11) NOT NULL default '0',\n\
\tdisplay_name varchar(250) NOT NULL default '',\n\
{multisite_user_columns}\
\tPRIMARY KEY  (ID),\n\
\tKEY user_login_key (user_login),\n\
\tKEY user_nicename (user_nicename),\n\
\tKEY user_email (user_email)\n\
) {charset_collate};\n\
CREATE TABLE {prefix}usermeta (\n\
\tumeta_id bigint(20) unsigned NOT NULL auto_increment,\n\
\tuser_id bigint(20) unsigned NOT NULL default '0',\n\
\tmeta_key varchar(255) default NULL,\n\
\tmeta_value longtext,\n\
\tPRIMARY KEY  (umeta_id),\n\
\tKEY user_id (user_id),\n\
\tKEY meta_key (meta_key({max_index_length}))\n\
) {charset_collate};\n"
    );

    let ms_global_tables = format!(
        "CREATE TABLE {prefix}blogs (\n\
\tblog_id bigint(20) unsigned NOT NULL auto_increment,\n\
\tsite_id bigint(20) unsigned NOT NULL default '0',\n\
\tdomain varchar(200) NOT NULL default '',\n\
\tpath varchar(100) NOT NULL default '',\n\
\tregistered datetime NOT NULL default '0000-00-00 00:00:00',\n\
\tlast_updated datetime NOT NULL default '0000-00-00 00:00:00',\n\
\tpublic tinyint(2) NOT NULL default '1',\n\
\tarchived tinyint(2) NOT NULL default '0',\n\
\tmature tinyint(2) NOT NULL default '0',\n\
\tspam tinyint(2) NOT NULL default '0',\n\
\tdeleted tinyint(2) NOT NULL default '0',\n\
\tlang_id int(11) NOT NULL default '0',\n\
\tPRIMARY KEY  (blog_id),\n\
\tKEY domain (domain(50),path(5)),\n\
\tKEY lang_id (lang_id)\n\
) {charset_collate};\n\
CREATE TABLE {prefix}blogmeta (\n\
\tmeta_id bigint(20) unsigned NOT NULL auto_increment,\n\
\tblog_id bigint(20) unsigned NOT NULL default '0',\n\
\tmeta_key varchar(255) default NULL,\n\
\tmeta_value longtext,\n\
\tPRIMARY KEY  (meta_id),\n\
\tKEY meta_key (meta_key({max_index_length})),\n\
\tKEY blog_id (blog_id)\n\
) {charset_collate};\n\
CREATE TABLE {prefix}registration_log (\n\
\tID bigint(20) unsigned NOT NULL auto_increment,\n\
\temail varchar(255) NOT NULL default '',\n\
\tIP varchar(30) NOT NULL default '',\n\
\tblog_id bigint(20) unsigned NOT NULL default '0',\n\
\tdate_registered datetime NOT NULL default '0000-00-00 00:00:00',\n\
\tPRIMARY KEY  (ID),\n\
\tKEY IP (IP)\n\
) {charset_collate};\n\
CREATE TABLE {prefix}site (\n\
\tid bigint(20) unsigned NOT NULL auto_increment,\n\
\tdomain varchar(200) NOT NULL default '',\n\
\tpath varchar(100) NOT NULL default '',\n\
\tPRIMARY KEY  (id),\n\
\tKEY domain (domain(140),path(51))\n\
) {charset_collate};\n\
CREATE TABLE {prefix}sitemeta (\n\
\tmeta_id bigint(20) unsigned NOT NULL auto_increment,\n\
\tsite_id bigint(20) unsigned NOT NULL default '0',\n\
\tmeta_key varchar(255) default NULL,\n\
\tmeta_value longtext,\n\
\tPRIMARY KEY  (meta_id),\n\
\tKEY meta_key (meta_key({max_index_length})),\n\
\tKEY site_id (site_id)\n\
) {charset_collate};\n\
CREATE TABLE {prefix}signups (\n\
\tsignup_id bigint(20) unsigned NOT NULL auto_increment,\n\
\tdomain varchar(200) NOT NULL default '',\n\
\tpath varchar(100) NOT NULL default '',\n\
\ttitle longtext NOT NULL,\n\
\tuser_login varchar(60) NOT NULL default '',\n\
\tuser_email varchar(100) NOT NULL default '',\n\
\tregistered datetime NOT NULL default '0000-00-00 00:00:00',\n\
\tactivated datetime NOT NULL default '0000-00-00 00:00:00',\n\
\tactive tinyint(1) NOT NULL default '0',\n\
\tactivation_key varchar(50) NOT NULL default '',\n\
\tmeta longtext,\n\
\tPRIMARY KEY  (signup_id),\n\
\tKEY activation_key (activation_key),\n\
\tKEY user_email (user_email),\n\
\tKEY user_login_email (user_login,user_email),\n\
\tKEY domain_path (domain(140),path(51))\n\
) {charset_collate};"
    );

    match scope {
        "blog" => blog_tables,
        "global" if multisite => format!("{global_tables}{ms_global_tables}"),
        "global" => global_tables,
        "ms_global" => ms_global_tables,
        _ => format!("{global_tables}{blog_tables}"),
    }
}

fn php_array_push(arr: &mut PhpArray, val: Value) {
    let next = arr
        .iter()
        .filter_map(|(k, _)| match k {
            Key::Int(i) if *i >= 0 => Some(*i + 1),
            _ => None,
        })
        .max()
        .unwrap_or(0);
    arr.insert(Key::Int(next), val);
}

fn php_array_unshift(arr: &mut PhpArray, val: Value) {
    let mut out = PhpArray::new();
    out.insert(Key::Int(0), val);
    let mut next = 1i64;
    for (k, v) in arr.iter() {
        match k {
            Key::Int(_) => {
                out.insert(Key::Int(next), v.clone());
                next += 1;
            }
            Key::String(_) => {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    *arr = out;
}

fn php_array_merge(a: &PhpArray, b: &PhpArray) -> PhpArray {
    let mut out = PhpArray::new();
    let mut next = 0i64;
    for (k, v) in a.iter().chain(b.iter()) {
        match k {
            Key::Int(_) => {
                out.insert(Key::Int(next), v.clone());
                next += 1;
            }
            Key::String(_) => {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    out
}

fn trim_php_ws(s: &str) -> &str {
    s.trim_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\0' | '\x0B'))
}

fn trim_php_field(s: &str) -> &str {
    s.trim_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\0' | '\x0B' | ','))
}

fn match_after_token<'a>(haystack: &'a str, needle: &str) -> Option<&'a str> {
    let idx = haystack.find(needle)?;
    let rest = &haystack[idx + needle.len()..];
    let token = rest.split(' ').next().unwrap_or("");
    Some(token)
}

fn remove_int_display_width(s: &str) -> String {
    // Matches PHP preg_replace('/(.+)\(\d*\)(.*)/', '$1$2', $s)
    // Greedy `.+` finds the rightmost `(\d*)` with at least 1 char before `(`.
    let bytes = s.as_bytes();
    for i in (1..bytes.len()).rev() {
        if bytes[i] == b'(' {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b')' {
                let mut out = String::with_capacity(s.len() - (j + 1 - i));
                out.push_str(&s[..i]);
                out.push_str(&s[j + 1..]);
                return out;
            }
        }
    }
    s.to_owned()
}

fn extract_field_type<'a>(cfield: &'a str, field_name: &str) -> Option<&'a str> {
    // Matches PHP preg_match('|`?' . $tablefield->Field . '`? ([^ ]*( unsigned)?)|i', $cfield, $m)
    let lower = cfield.to_ascii_lowercase();
    let target = field_name.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let tbytes = target.as_bytes();
    for start in 0..bytes.len() {
        let mut pos = start;
        if bytes[pos] == b'`' {
            pos += 1;
        }
        if pos + tbytes.len() > bytes.len() || &bytes[pos..pos + tbytes.len()] != tbytes {
            continue;
        }
        pos += tbytes.len();
        if pos < bytes.len() && bytes[pos] == b'`' {
            pos += 1;
        }
        if pos < bytes.len() && bytes[pos] == b' ' {
            let type_start = pos + 1;
            let mut type_end = type_start;
            while type_end < bytes.len() && bytes[type_end] != b' ' {
                type_end += 1;
            }
            if lower[type_end..].starts_with(" unsigned") {
                type_end += " unsigned".len();
            }
            return Some(&cfield[type_start..type_end]);
        }
    }
    None
}

fn extract_default_value(cfield: &str) -> Option<&str> {
    // Matches PHP preg_match("| DEFAULT '(.*?)'|i", $cfield, $matches)
    let lower = cfield.to_ascii_lowercase();
    let idx = lower.find(" default '")?;
    let val_start = idx + " default '".len();
    let end_rel = cfield[val_start..].find('\'')?;
    Some(&cfield[val_start..val_start + end_rel])
}

fn normalize_index_line(fld: &str) -> Option<(String, String)> {
    // Matches PHP's index regex in dbDelta (lines 3076-3152).
    let trimmed = fld.trim();
    let upper = trimmed.to_ascii_uppercase();
    let (index_type, rest_offset) = if upper.starts_with("PRIMARY") {
        let after = trimmed["PRIMARY".len()..].trim_start();
        let after_up = after.to_ascii_uppercase();
        if !after_up.starts_with("KEY") {
            return None;
        }
        let consumed = trimmed.len() - after.len() + "KEY".len();
        ("PRIMARY KEY", consumed)
    } else if upper.starts_with("UNIQUE")
        || upper.starts_with("FULLTEXT")
        || upper.starts_with("SPATIAL")
    {
        let kind = if upper.starts_with("UNIQUE") {
            "UNIQUE"
        } else if upper.starts_with("FULLTEXT") {
            "FULLTEXT"
        } else {
            "SPATIAL"
        };
        let after = trimmed[kind.len()..].trim_start();
        let after_up = after.to_ascii_uppercase();
        let kw_len = if after_up.starts_with("KEY") {
            3
        } else if after_up.starts_with("INDEX") {
            5
        } else {
            return None;
        };
        let consumed = trimmed.len() - after.len() + kw_len;
        let normalized = match kind {
            "UNIQUE" => "UNIQUE KEY",
            "FULLTEXT" => "FULLTEXT KEY",
            _ => "SPATIAL KEY",
        };
        (normalized, consumed)
    } else if upper.starts_with("KEY") {
        ("KEY", 3)
    } else if upper.starts_with("INDEX") {
        ("KEY", 5)
    } else {
        return None;
    };

    let after_type = &trimmed[rest_offset..];
    if !after_type.starts_with(char::is_whitespace) {
        return None;
    }
    let after_type = after_type.trim_start();
    let open_paren = after_type.find('(')?;
    if !after_type.ends_with(')') || open_paren >= after_type.len() - 1 {
        return None;
    }

    let raw_name_part = after_type[..open_paren].trim();
    // If multiple space-separated tokens preceded `(`, PHP's `(?:name \s+)*` captures the last one.
    let last_name_token = raw_name_part.split_whitespace().last().unwrap_or("");
    let clean_name = last_name_token.trim_matches('`');
    let index_name = if index_type == "PRIMARY KEY" {
        String::new()
    } else {
        format!("`{}`", clean_name.to_ascii_lowercase())
    };

    let cols_raw = &after_type[open_paren + 1..after_type.len() - 1];
    let mut cols_with = Vec::new();
    let mut cols_without = Vec::new();
    for part in cols_raw.split(',') {
        let p = part.trim();
        let (col_name, sub_part) = parse_index_column(p);
        let escaped = format!("`{col_name}`");
        cols_without.push(escaped.clone());
        if let Some(sp) = sub_part {
            cols_with.push(format!("{escaped}({sp})"));
        } else {
            cols_with.push(escaped);
        }
    }

    let with_sp = format!("{index_type} {index_name} ({})", cols_with.join(","));
    let without_sp = format!("{index_type} {index_name} ({})", cols_without.join(","));
    Some((with_sp, without_sp))
}

fn parse_index_column(part: &str) -> (String, Option<String>) {
    let bytes = part.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'`' {
        i += 1;
    }
    let name_start = i;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_alphanumeric() || matches!(b, b'$' | b'_' | b'-') {
            i += 1;
        } else if (0xC2..=0xDF).contains(&b)
            && i + 1 < bytes.len()
            && (0x80..=0xBF).contains(&bytes[i + 1])
        {
            i += 2;
        } else {
            break;
        }
    }
    let col_name = String::from_utf8_lossy(&bytes[name_start..i]).into_owned();
    if i < bytes.len() && bytes[i] == b'`' {
        i += 1;
    }
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    let mut sub_part = None;
    if i < bytes.len() && bytes[i] == b'(' {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let d_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        let d_end = i;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if d_end > d_start && i < bytes.len() && bytes[i] == b')' {
            sub_part = Some(String::from_utf8_lossy(&bytes[d_start..d_end]).into_owned());
        }
    }
    (col_name, sub_part)
}

/// `wp-admin/includes/upgrade.php::dbDelta()`.
pub fn db_delta<C: UpgradeDbContext>(
    ctx: &mut C,
    queries: &Value,
    execute: bool,
) -> Result<PhpArray, ModelError> {
    let mut queries_arr = match queries {
        Value::Array(arr) => arr.clone(),
        other => {
            let mut s = String::from_utf8_lossy(&other.to_string_bytes()).into_owned();
            if matches!(s.as_str(), "" | "all" | "blog" | "global" | "ms_global") {
                let prefix = ctx.upgrade_prefix().to_owned();
                let charset_collate = ctx.upgrade_charset_collate();
                s = wp_get_db_schema(&prefix, &charset_collate, &s);
            }
            let mut arr = PhpArray::new();
            for (idx, part) in s.split(';').enumerate() {
                if !part.is_empty() && part != "0" {
                    arr.insert(
                        Key::Int(idx as i64),
                        Value::String(part.as_bytes().to_vec()),
                    );
                }
            }
            arr
        }
    };

    if let Value::Array(filtered) = apply_filters(
        ctx,
        "dbdelta_queries",
        Value::Array(queries_arr.clone()),
        &[],
    ) {
        queries_arr = filtered;
    }

    let mut cqueries = PhpArray::new();
    let mut iqueries = PhpArray::new();
    let mut for_update = PhpArray::new();

    for (_, val) in queries_arr.iter() {
        let qry = String::from_utf8_lossy(&val.to_string_bytes()).into_owned();
        if let Some(raw_table) = match_after_token(&qry, "CREATE TABLE ") {
            let table_name = raw_table.trim_matches('`');
            cqueries.insert(
                Key::from_bytes(table_name.as_bytes().to_vec()),
                Value::String(qry.as_bytes().to_vec()),
            );
            for_update.insert(
                Key::from_bytes(table_name.as_bytes().to_vec()),
                Value::String(format!("Created table {raw_table}").into_bytes()),
            );
            continue;
        }
        if match_after_token(&qry, "CREATE DATABASE ").is_some() {
            php_array_unshift(&mut cqueries, Value::String(qry.as_bytes().to_vec()));
            continue;
        }
        if match_after_token(&qry, "INSERT INTO ").is_some()
            || match_after_token(&qry, "UPDATE ").is_some()
        {
            php_array_push(&mut iqueries, Value::String(qry.as_bytes().to_vec()));
            continue;
        }
    }

    if let Value::Array(filtered) = apply_filters(
        ctx,
        "dbdelta_create_queries",
        Value::Array(cqueries.clone()),
        &[],
    ) {
        cqueries = filtered;
    }

    if let Value::Array(filtered) = apply_filters(
        ctx,
        "dbdelta_insert_queries",
        Value::Array(iqueries.clone()),
        &[],
    ) {
        iqueries = filtered;
    }

    const TEXT_FIELDS: &[&str] = &["tinytext", "text", "mediumtext", "longtext"];
    const BLOB_FIELDS: &[&str] = &["tinyblob", "blob", "mediumblob", "longblob"];
    const INT_FIELDS: &[&str] = &[
        "tinyint",
        "smallint",
        "mediumint",
        "int",
        "integer",
        "bigint",
    ];

    let prefix = ctx.upgrade_prefix().to_owned();
    let global_tables = [format!("{prefix}users"), format!("{prefix}usermeta")];

    let version_rows = ctx.upgrade_query_rows("SELECT VERSION()")?;
    let db_server_info = first_var(&version_rows)
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .unwrap_or_default();
    let db_version: String = db_server_info
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();

    let snapshot: Vec<(Key, String)> = cqueries
        .iter()
        .map(|(k, v)| {
            (
                k.clone(),
                String::from_utf8_lossy(&v.to_string_bytes()).into_owned(),
            )
        })
        .collect();

    for (table_key, qry) in snapshot {
        let table = match &table_key {
            Key::String(b) => String::from_utf8_lossy(b).into_owned(),
            Key::Int(i) => i.to_string(),
        };

        if global_tables.iter().any(|g| g == &table) && !wp_should_upgrade_global_tables(ctx) {
            cqueries.remove(&table_key);
            for_update.remove(&table_key);
            continue;
        }

        let Ok(tablefields) = ctx.upgrade_query_rows(&format!("DESCRIBE {table};")) else {
            continue;
        };
        if tablefields.is_empty() {
            continue;
        }

        let mut cfields: Vec<(String, String)> = Vec::new();
        let mut indices: Vec<Option<String>> = Vec::new();
        let mut indices_without_subparts: Vec<Option<String>> = Vec::new();

        if let (Some(open), Some(close)) = (qry.find('('), qry.rfind(')'))
            && open < close
        {
            let qryline = trim_php_ws(&qry[open + 1..close]);
            for raw_fld in qryline.split('\n') {
                let fld = trim_php_field(raw_fld);
                let first_tok = fld.split(' ').next().unwrap_or("");
                let fieldname = first_tok.trim_matches('`');
                let fieldname_lc = fieldname.to_ascii_lowercase();

                let mut validfield = true;
                match fieldname_lc.as_str() {
                    "" | "primary" | "index" | "fulltext" | "unique" | "key" | "spatial" => {
                        validfield = false;
                        if let Some((with_sp, without_sp)) = normalize_index_line(fld) {
                            indices.push(Some(with_sp));
                            indices_without_subparts.push(Some(without_sp));
                        }
                    }
                    _ => {}
                }

                if validfield {
                    if let Some((_, existing)) =
                        cfields.iter_mut().find(|(k, _)| k == &fieldname_lc)
                    {
                        *existing = fld.to_owned();
                    } else {
                        cfields.push((fieldname_lc, fld.to_owned()));
                    }
                }
            }
        }

        for tablefield in &tablefields {
            let tf_field = col_value(tablefield, "Field")
                .map(|b| String::from_utf8_lossy(b).into_owned())
                .unwrap_or_default();
            let tf_type = col_value(tablefield, "Type")
                .map(|b| String::from_utf8_lossy(b).into_owned())
                .unwrap_or_default();
            let tf_default =
                col_value(tablefield, "Default").map(|b| String::from_utf8_lossy(b).into_owned());

            let tf_field_lc = tf_field.to_ascii_lowercase();
            let tf_type_lc = tf_type.to_ascii_lowercase();
            let tf_type_no_parens = remove_int_display_width(&tf_type_lc);
            let tf_type_base = tf_type_no_parens
                .split(' ')
                .find(|p| !p.is_empty())
                .unwrap_or("");

            if let Some(pos) = cfields.iter().position(|(k, _)| k == &tf_field_lc) {
                let cfield_def = cfields[pos].1.clone();
                if let Some(fieldtype) = extract_field_type(&cfield_def, &tf_field) {
                    let ft_lc = fieldtype.to_ascii_lowercase();
                    let ft_no_parens = remove_int_display_width(&ft_lc);
                    let ft_base = ft_no_parens
                        .split(' ')
                        .find(|p| !p.is_empty())
                        .unwrap_or("");

                    if tf_type != ft_lc {
                        let mut do_change = true;
                        if let (Some(want_i), Some(have_i)) = (
                            TEXT_FIELDS.iter().position(|&t| t == ft_lc),
                            TEXT_FIELDS.iter().position(|&t| t == tf_type_lc),
                        ) && want_i < have_i
                        {
                            do_change = false;
                        }
                        if let (Some(want_i), Some(have_i)) = (
                            BLOB_FIELDS.iter().position(|&t| t == ft_lc),
                            BLOB_FIELDS.iter().position(|&t| t == tf_type_lc),
                        ) && want_i < have_i
                        {
                            do_change = false;
                        }
                        if INT_FIELDS.contains(&ft_base)
                            && INT_FIELDS.contains(&tf_type_base)
                            && ft_no_parens == tf_type_no_parens
                            && !version_lt(&db_version, "8.0.17")
                            && !db_server_info.contains("MariaDB")
                        {
                            do_change = false;
                        }

                        if do_change {
                            php_array_push(
                                &mut cqueries,
                                Value::String(
                                    format!(
                                        "ALTER TABLE {table} CHANGE COLUMN `{tf_field}` {cfield_def}"
                                    )
                                    .into_bytes(),
                                ),
                            );
                            for_update.insert(
                                Key::from_bytes(format!("{table}.{tf_field}").into_bytes()),
                                Value::String(
                                    format!(
                                        "Changed type of {table}.{tf_field} from {tf_type} to {fieldtype}"
                                    )
                                    .into_bytes(),
                                ),
                            );
                        }
                    }
                }

                if let Some(default_value) = extract_default_value(&cfield_def)
                    && tf_default.as_deref() != Some(default_value)
                {
                    php_array_push(
                        &mut cqueries,
                        Value::String(
                            format!(
                                "ALTER TABLE {table} ALTER COLUMN `{tf_field}` SET DEFAULT '{default_value}'"
                            )
                            .into_bytes(),
                        ),
                    );
                    let old_def = tf_default.as_deref().unwrap_or("");
                    for_update.insert(
                        Key::from_bytes(format!("{table}.{tf_field}").into_bytes()),
                        Value::String(
                            format!(
                                "Changed default value of {table}.{tf_field} from {old_def} to {default_value}"
                            )
                            .into_bytes(),
                        ),
                    );
                }

                cfields.remove(pos);
            }
        }

        for (fieldname, fielddef) in cfields {
            php_array_push(
                &mut cqueries,
                Value::String(format!("ALTER TABLE {table} ADD COLUMN {fielddef}").into_bytes()),
            );
            for_update.insert(
                Key::from_bytes(format!("{table}.{fieldname}").into_bytes()),
                Value::String(format!("Added column {table}.{fieldname}").into_bytes()),
            );
        }

        if let Ok(tableindices) = ctx.upgrade_query_rows(&format!("SHOW INDEX FROM {table};"))
            && !tableindices.is_empty()
        {
            struct IndexInfo {
                columns: Vec<String>,
                unique: bool,
                index_type: String,
            }
            let mut index_ary: Vec<(String, IndexInfo)> = Vec::new();
            for row in &tableindices {
                let keyname = col_value(row, "Key_name")
                    .map(|b| String::from_utf8_lossy(b).to_ascii_lowercase())
                    .unwrap_or_default();
                let col_name = col_value(row, "Column_name")
                    .map(|b| String::from_utf8_lossy(b).into_owned())
                    .unwrap_or_default();
                let non_unique = col_value(row, "Non_unique")
                    .map(|b| String::from_utf8_lossy(b).into_owned())
                    .unwrap_or_default();
                let idx_type = col_value(row, "Index_type")
                    .map(|b| String::from_utf8_lossy(b).into_owned())
                    .unwrap_or_default();
                let unique = non_unique == "0";
                if let Some((_, info)) = index_ary.iter_mut().find(|(k, _)| k == &keyname) {
                    info.columns.push(col_name);
                    info.unique = unique;
                    info.index_type = idx_type;
                } else {
                    index_ary.push((
                        keyname,
                        IndexInfo {
                            columns: vec![col_name],
                            unique,
                            index_type: idx_type,
                        },
                    ));
                }
            }

            for (index_name, info) in index_ary {
                let mut index_string = String::new();
                if index_name == "primary" {
                    index_string.push_str("PRIMARY ");
                } else if info.unique {
                    index_string.push_str("UNIQUE ");
                }
                if info.index_type.eq_ignore_ascii_case("FULLTEXT") {
                    index_string.push_str("FULLTEXT ");
                }
                if info.index_type.eq_ignore_ascii_case("SPATIAL") {
                    index_string.push_str("SPATIAL ");
                }
                index_string.push_str("KEY ");
                if index_name != "primary" {
                    index_string.push('`');
                    index_string.push_str(&index_name);
                    index_string.push('`');
                }
                let cols = info
                    .columns
                    .iter()
                    .map(|c| format!("`{c}`"))
                    .collect::<Vec<_>>()
                    .join(",");
                index_string.push_str(&format!(" ({cols})"));

                if let Some(pos) = indices_without_subparts
                    .iter()
                    .position(|entry| entry.as_deref() == Some(index_string.as_str()))
                {
                    indices_without_subparts[pos] = None;
                    indices[pos] = None;
                }
            }
        }

        for index in indices.into_iter().flatten() {
            php_array_push(
                &mut cqueries,
                Value::String(format!("ALTER TABLE {table} ADD {index}").into_bytes()),
            );
            php_array_push(
                &mut for_update,
                Value::String(format!("Added index {table} {index}").into_bytes()),
            );
        }

        cqueries.remove(&table_key);
        for_update.remove(&table_key);
    }

    let allqueries = php_array_merge(&cqueries, &iqueries);
    if execute {
        for (_, q) in allqueries.iter() {
            let sql = String::from_utf8_lossy(&q.to_string_bytes()).into_owned();
            let _ = ctx.upgrade_execute(&sql);
        }
    }

    Ok(for_update)
}

/// `wp-admin/includes/upgrade.php::make_db_current()`.
pub fn make_db_current<C: UpgradeDbContext>(
    ctx: &mut C,
    tables: &str,
) -> Result<String, ModelError> {
    let alterations = db_delta(ctx, &Value::String(tables.as_bytes().to_vec()), true)?;
    let mut out = String::from("<ol>\n");
    for (_, val) in alterations.iter() {
        out.push_str("<li>");
        out.push_str(&String::from_utf8_lossy(&val.to_string_bytes()));
        out.push_str("</li>\n");
    }
    out.push_str("</ol>\n");
    Ok(out)
}

/// `wp-admin/includes/upgrade.php::make_db_current_silent()`.
pub fn make_db_current_silent<C: UpgradeDbContext>(
    ctx: &mut C,
    tables: &str,
) -> Result<(), ModelError> {
    let _ = db_delta(ctx, &Value::String(tables.as_bytes().to_vec()), true)?;
    Ok(())
}

/// `wp-admin/includes/upgrade.php::pre_schema_upgrade()`.
pub fn pre_schema_upgrade<C: UpgradeDbContext>(
    ctx: &mut C,
    current_db_version: i64,
) -> Result<(), ModelError> {
    if current_db_version < 11557 {
        let options = ctx.upgrade_table("options")?;
        let _ = ctx.upgrade_execute(&format!(
            "DELETE o1 FROM {options} AS o1 JOIN {options} AS o2 USING (`option_name`) WHERE o2.option_id > o1.option_id"
        ));
        let _ = ctx.upgrade_execute(&format!(
            "ALTER TABLE {options} DROP PRIMARY KEY, ADD PRIMARY KEY(option_id)"
        ));
        let _ = ctx.upgrade_execute(&format!("ALTER TABLE {options} DROP INDEX option_name"));
    }

    // Multisite pre-schema branch (< 60497) is skipped in single-site scope.

    if current_db_version < 31351 {
        if wp_should_upgrade_global_tables(ctx) {
            let usermeta = ctx.upgrade_table("usermeta")?;
            let _ = ctx.upgrade_execute(&format!(
                "ALTER TABLE {usermeta} DROP INDEX meta_key, ADD INDEX meta_key(meta_key(191))"
            ));
        }
        let terms = ctx.upgrade_table("terms")?;
        let commentmeta = ctx.upgrade_table("commentmeta")?;
        let postmeta = ctx.upgrade_table("postmeta")?;
        let posts = ctx.upgrade_table("posts")?;
        let _ = ctx.upgrade_execute(&format!(
            "ALTER TABLE {terms} DROP INDEX slug, ADD INDEX slug(slug(191))"
        ));
        let _ = ctx.upgrade_execute(&format!(
            "ALTER TABLE {terms} DROP INDEX name, ADD INDEX name(name(191))"
        ));
        let _ = ctx.upgrade_execute(&format!(
            "ALTER TABLE {commentmeta} DROP INDEX meta_key, ADD INDEX meta_key(meta_key(191))"
        ));
        let _ = ctx.upgrade_execute(&format!(
            "ALTER TABLE {postmeta} DROP INDEX meta_key, ADD INDEX meta_key(meta_key(191))"
        ));
        let _ = ctx.upgrade_execute(&format!(
            "ALTER TABLE {posts} DROP INDEX post_name, ADD INDEX post_name(post_name(191))"
        ));
    }

    if current_db_version < 34978 {
        let termmeta_raw = format!("{}termmeta", ctx.upgrade_prefix());
        let has_tbl = ctx
            .upgrade_query_rows(&format!("SHOW TABLES LIKE '{termmeta_raw}'"))
            .ok()
            .and_then(|r| first_var(&r).map(|b| !b.is_empty()))
            .unwrap_or(false);
        let has_idx = if has_tbl {
            ctx.upgrade_query_rows(&format!(
                "SHOW INDEX FROM {termmeta_raw} WHERE Column_name = 'meta_key'"
            ))
            .is_ok_and(|r| !r.is_empty())
        } else {
            false
        };
        if has_tbl && has_idx {
            let _ = ctx.upgrade_execute(&format!(
                "ALTER TABLE {termmeta_raw} DROP INDEX meta_key, ADD INDEX meta_key(meta_key(191))"
            ));
            let _ = maybe_convert_table_to_utf8mb4(ctx, &termmeta_raw);
        }
    }

    Ok(())
}

/// `wp-admin/includes/upgrade.php::upgrade_420()`.
pub fn upgrade_420() {}

/// `wp-admin/includes/upgrade.php::upgrade_431()`.
pub fn upgrade_431<C: UpgradeDbContext>(ctx: &mut C) -> Result<(), ModelError> {
    if let Value::Array(mut cron) = wprs_options::get(ctx, "cron", None)? {
        let k = Key::from_bytes(b"wp_batch_split_terms".to_vec());
        if cron.get(&k).is_some() {
            cron.remove(&k);
            wprs_options::update(ctx, "cron", Value::Array(cron), &Value::Bool(true))?;
        }
    }
    Ok(())
}

/// `wp-admin/includes/upgrade.php::upgrade_500()`.
pub fn upgrade_500() {}

/// `wp-admin/includes/upgrade.php::upgrade_510()`.
pub fn upgrade_510<C: UpgradeDbContext>(ctx: &mut C) -> Result<(), ModelError> {
    let _ = wprs_options::delete(ctx, "upgrade_500_was_gutenberg_active")?;
    Ok(())
}

/// `wp-admin/includes/upgrade.php::upgrade_530()`.
pub fn upgrade_530<C: UpgradeDbContext>(ctx: &mut C) -> Result<(), ModelError> {
    if !ctx.upgrade_current_user_can("manage_options") {
        wprs_options::update(ctx, "admin_email_lifespan", Value::Int(0), &Value::Null)?;
    }
    Ok(())
}

fn read_legacy_option<C: UpgradeDbContext>(
    ctx: &mut C,
    name: &str,
    default: Value,
) -> Result<Value, ModelError> {
    let effective = if ctx.option_flags().installing {
        name
    } else {
        match name {
            "blacklist_keys" => "disallowed_keys",
            "comment_whitelist" => "comment_previously_approved",
            other => other,
        }
    };
    Ok(wprs_options::get(ctx, effective, Some(default))?)
}

fn delete_legacy_option<C: UpgradeDbContext>(ctx: &mut C, name: &str) -> Result<(), ModelError> {
    if wprs_options::delete(ctx, name).is_err() {
        let options = ctx.upgrade_table("options")?;
        let _ = ctx.upgrade_execute(&format!(
            "DELETE FROM {options} WHERE option_name = {}",
            sql_quote(name.as_bytes())
        ));
        ctx.cache().flush();
    }
    Ok(())
}

/// `wp-admin/includes/upgrade.php::upgrade_550()`.
pub fn upgrade_550<C: UpgradeDbContext>(
    ctx: &mut C,
    current_db_version: i64,
) -> Result<(), ModelError> {
    if current_db_version < 48121 {
        let prev = read_legacy_option(ctx, "comment_whitelist", Value::String(Vec::new()))?;
        wprs_options::update(ctx, "comment_previously_approved", prev, &Value::Null)?;
        delete_legacy_option(ctx, "comment_whitelist")?;
    }

    if current_db_version < 48575 {
        let mut disallowed = read_legacy_option(ctx, "blacklist_keys", Value::Bool(false))?;
        if disallowed == Value::Bool(false) {
            disallowed = wprs_options::get(ctx, "blocklist_keys", None)?;
        }
        wprs_options::update(ctx, "disallowed_keys", disallowed, &Value::Null)?;
        delete_legacy_option(ctx, "blacklist_keys")?;
        let _ = wprs_options::delete(ctx, "blocklist_keys")?;
    }

    if current_db_version < 48748 {
        wprs_options::update(
            ctx,
            "finished_updating_comment_type",
            Value::Int(0),
            &Value::Null,
        )?;
        let ts = ctx.unix_time().unwrap_or(0) + 60;
        let mut crons = match wprs_options::get(ctx, "cron", None)? {
            Value::Array(arr) => arr,
            _ => {
                let mut arr = PhpArray::new();
                arr.insert(Key::from_bytes(b"version".to_vec()), Value::Int(2));
                arr
            }
        };
        let mut event = PhpArray::new();
        event.insert(Key::from_bytes(b"schedule".to_vec()), Value::Bool(false));
        event.insert(
            Key::from_bytes(b"args".to_vec()),
            Value::Array(PhpArray::new()),
        );
        let mut sig_map = PhpArray::new();
        // md5(serialize([])) == md5("a:0:{}")
        sig_map.insert(
            Key::from_bytes(b"40cd750bba9870f18aada2478b24840a".to_vec()),
            Value::Array(event),
        );
        let mut ts_entry = match crons.get(&Key::Int(ts)) {
            Some(Value::Array(a)) => a.clone(),
            _ => PhpArray::new(),
        };
        ts_entry.insert(
            Key::from_bytes(b"wp_update_comment_type_batch".to_vec()),
            Value::Array(sig_map),
        );
        crons.insert(Key::Int(ts), Value::Array(ts_entry));
        wprs_options::update(ctx, "cron", Value::Array(crons), &Value::Bool(true))?;
    }

    Ok(())
}

/// `wp-admin/includes/upgrade.php::upgrade_560()`.
pub fn upgrade_560<C: UpgradeDbContext>(
    ctx: &mut C,
    current_db_version: i64,
) -> Result<(), ModelError> {
    if current_db_version < 49572 {
        let posts = ctx.upgrade_table("posts")?;
        let rows =
            ctx.upgrade_query_rows(&format!("SHOW COLUMNS FROM {posts} LIKE 'post_category'"))?;
        if first_var(&rows).is_some() {
            let _ =
                ctx.upgrade_execute(&format!("ALTER TABLE {posts} DROP COLUMN `post_category`"));
        }
        wprs_options::update(
            ctx,
            "auto_update_core_major",
            Value::String(b"unset".to_vec()),
            &Value::Null,
        )?;
    }

    if current_db_version < 49735 {
        let _ = wprs_options::transients::delete(ctx, "dirsize_cache")?;
    }

    if current_db_version < 49752 {
        let usermeta = ctx.upgrade_table("usermeta")?;
        let rows = ctx.upgrade_query_rows(&format!(
            "SELECT 1 FROM {usermeta} WHERE meta_key = '_application_passwords' LIMIT 1"
        ))?;
        if !rows.is_empty() {
            wprs_options::update(
                ctx,
                "using_application_passwords",
                Value::Int(1),
                &Value::Null,
            )?;
        }
    }

    Ok(())
}

/// `wp-admin/includes/upgrade.php::upgrade_590()`.
pub fn upgrade_590<C: UpgradeDbContext>(
    ctx: &mut C,
    current_db_version: i64,
) -> Result<(), ModelError> {
    if current_db_version < 51917
        && let Value::Array(crons) = wprs_options::get(ctx, "cron", None)?
        && !crons.is_empty()
    {
        let mut filtered = PhpArray::new();
        for (k, v) in crons.iter() {
            if v.to_bool() {
                filtered.insert(k.clone(), v.clone());
            }
        }
        wprs_options::update(ctx, "cron", Value::Array(filtered), &Value::Bool(true))?;
    }
    Ok(())
}

/// `wp-admin/includes/upgrade.php::upgrade_600()`.
pub fn upgrade_600<C: UpgradeDbContext>(
    ctx: &mut C,
    current_db_version: i64,
) -> Result<(), ModelError> {
    if current_db_version < 53011 {
        let users = ctx.upgrade_table("users")?;
        let rows = ctx.upgrade_query_rows(&format!("SELECT COUNT(ID) as c FROM {users}"))?;
        let count = first_var(&rows).unwrap_or(b"0").to_vec();
        wprs_options::update(ctx, "user_count", Value::String(count), &Value::Null)?;
    }
    Ok(())
}

/// `wp-admin/includes/upgrade.php::upgrade_630()`.
pub fn upgrade_630<C: UpgradeDbContext>(
    ctx: &mut C,
    current_db_version: i64,
) -> Result<(), ModelError> {
    if current_db_version < 55853 {
        let val = wprs_options::get(ctx, "can_compress_scripts", Some(Value::Bool(false)))?;
        if val != Value::Bool(false) {
            let _ = wprs_options::delete(ctx, "can_compress_scripts")?;
            let _ = wprs_options::add(ctx, "can_compress_scripts", val, &Value::Bool(true))?;
        }
    }
    Ok(())
}

/// `wp-admin/includes/upgrade.php::upgrade_640()`.
pub fn upgrade_640<C: UpgradeDbContext>(
    ctx: &mut C,
    current_db_version: i64,
) -> Result<(), ModelError> {
    if current_db_version < 56657 {
        wprs_options::update(
            ctx,
            "wp_attachment_pages_enabled",
            Value::Int(1),
            &Value::Null,
        )?;
        if let Value::Array(crons) = wprs_options::get(ctx, "cron", None)? {
            let hk = Key::from_bytes(b"wp_https_detection".to_vec());
            let empty_sig = Key::from_bytes(b"40cd750bba9870f18aada2478b24840a".to_vec());
            let mut changed = false;
            let mut updated = PhpArray::new();
            for (ts_k, ts_v) in crons.iter() {
                if let Value::Array(hooks) = ts_v
                    && let Some(Value::Array(sigs)) = hooks.get(&hk)
                    && sigs.get(&empty_sig).is_some()
                {
                    changed = true;
                    let mut new_sigs = sigs.clone();
                    new_sigs.remove(&empty_sig);
                    let mut new_hooks = hooks.clone();
                    if new_sigs.is_empty() {
                        new_hooks.remove(&hk);
                    } else {
                        new_hooks.insert(hk.clone(), Value::Array(new_sigs));
                    }
                    if !new_hooks.is_empty() {
                        updated.insert(ts_k.clone(), Value::Array(new_hooks));
                    }
                    continue;
                }
                updated.insert(ts_k.clone(), ts_v.clone());
            }
            if changed {
                wprs_options::update(ctx, "cron", Value::Array(updated), &Value::Bool(true))?;
            }
        }
    }
    Ok(())
}

/// `wp-admin/includes/upgrade.php::upgrade_650()`.
pub fn upgrade_650<C: UpgradeDbContext>(
    ctx: &mut C,
    current_db_version: i64,
) -> Result<(), ModelError> {
    if current_db_version < 57155 {
        let stylesheet = wprs_options::get(ctx, "stylesheet", None)?;
        let stylesheet = String::from_utf8_lossy(&stylesheet.to_string_bytes()).into_owned();
        let active_key = format!("theme_mods_{stylesheet}");
        let options_table = ctx.upgrade_table("options")?;
        let sql = format!(
            "SELECT option_name FROM {options_table} WHERE autoload = 'yes' AND option_name != {} AND option_name LIKE {}",
            sql_quote(active_key.as_bytes()),
            sql_quote(format!("{}%", esc_like("theme_mods_")).as_bytes()),
        );
        let rows = ctx.upgrade_query_rows(&sql)?;
        let mut autoload = PhpArray::new();
        for row in rows {
            if let Some(name) = row.first().and_then(|(_, v)| v.as_ref()) {
                autoload.insert(Key::from_bytes(name.clone()), Value::Bool(false));
            }
        }
        let _ = wprs_options::set_autoload_values(ctx, &autoload)?;
    }
    Ok(())
}

/// `wp-admin/includes/upgrade.php::upgrade_670()`.
pub fn upgrade_670<C: UpgradeDbContext>(
    ctx: &mut C,
    current_db_version: i64,
) -> Result<(), ModelError> {
    if current_db_version < 58975 {
        const OPTIONS: &[&str] = &[
            "recently_activated",
            "_wp_suggested_policy_text_has_changed",
            "dashboard_widget_options",
            "ftp_credentials",
            "adminhash",
            "nav_menu_options",
            "wp_force_deactivated_plugins",
            "delete_blog_hash",
            "allowedthemes",
            "recovery_keys",
            "https_detection_errors",
            "fresh_site",
        ];
        let _ = wprs_options::set_options_autoload(ctx, OPTIONS, &Value::Bool(false))?;
    }
    Ok(())
}

fn force_https_scheme(url: &[u8]) -> Vec<u8> {
    let trimmed = url.trim_ascii();
    if let Some(rest) = trimmed.strip_prefix(b"//") {
        let mut out = b"https:".to_vec();
        out.extend_from_slice(rest);
        return out;
    }
    let word = trimmed
        .iter()
        .take_while(|c| c.is_ascii_alphanumeric() || **c == b'_')
        .count();
    if word > 0 && trimmed[word..].starts_with(b"://") {
        let mut out = b"https".to_vec();
        out.extend_from_slice(&trimmed[word..]);
        return out;
    }
    trimmed.to_vec()
}

/// `wp-admin/includes/upgrade.php::upgrade_682()`.
pub fn upgrade_682<C: UpgradeDbContext>(
    ctx: &mut C,
    current_db_version: i64,
) -> Result<(), ModelError> {
    if current_db_version < 60421 {
        let raw = wprs_options::get(ctx, "ping_sites", None)?;
        let text = String::from_utf8_lossy(&raw.to_string_bytes()).into_owned();
        let mut out_lines = Vec::new();
        for line in text.split('\n') {
            let trimmed = trim_php_ws(line);
            let mut sanitized =
                sanitize_url(ctx, Value::String(trimmed.as_bytes().to_vec()), Value::Null)
                    .map_err(|_| ModelError::Unsupported("sanitize_url failed in upgrade_682"))?
                    .to_string_bytes();
            let with_slash = trailingslashit(&sanitized);
            if with_slash.ends_with(b"://rpc.pingomatic.com/")
                || with_slash.ends_with(b"://rpc.twingly.com/")
            {
                sanitized = force_https_scheme(&sanitized);
            }
            if !sanitized.is_empty() && sanitized != b"0" {
                out_lines.push(String::from_utf8_lossy(&sanitized).into_owned());
            }
        }
        let joined = out_lines.join("\n");
        wprs_options::update(
            ctx,
            "ping_sites",
            Value::String(joined.into_bytes()),
            &Value::Null,
        )?;
    }
    Ok(())
}

/// `wp-admin/includes/upgrade.php::upgrade_700()`.
pub fn upgrade_700<C: UpgradeDbContext>(
    ctx: &mut C,
    current_db_version: i64,
) -> Result<(), ModelError> {
    if current_db_version < 61644 {
        let usermeta = ctx.upgrade_table("usermeta")?;
        let _ = ctx.upgrade_execute(&format!(
            "UPDATE {usermeta} SET meta_value = 'modern' WHERE meta_key = 'admin_color' AND meta_value = 'fresh'"
        ))?;
    }
    Ok(())
}

/// `wp-admin/includes/upgrade.php::upgrade_all()`.
pub fn upgrade_all<C: UpgradeDbContext>(ctx: &mut C, wp_db_version: i64) -> Result<(), ModelError> {
    let mut current_db_version = __get_option(ctx, "db_version")?.to_int();
    if wp_db_version == current_db_version {
        return Ok(());
    }
    if current_db_version == 0 {
        let template = __get_option(ctx, "template")?;
        if template.to_bool() {
            current_db_version = 2541;
        }
    }

    if current_db_version < 44719 {
        upgrade_510(ctx)?;
    }
    if current_db_version < 45744 {
        upgrade_530(ctx)?;
    }
    if current_db_version < 48575 {
        upgrade_550(ctx, current_db_version)?;
    }
    if current_db_version < 49752 {
        upgrade_560(ctx, current_db_version)?;
    }
    if current_db_version < 51917 {
        upgrade_590(ctx, current_db_version)?;
    }
    if current_db_version < 53011 {
        upgrade_600(ctx, current_db_version)?;
    }
    if current_db_version < 55853 {
        upgrade_630(ctx, current_db_version)?;
    }
    if current_db_version < 56657 {
        upgrade_640(ctx, current_db_version)?;
    }
    if current_db_version < 57155 {
        upgrade_650(ctx, current_db_version)?;
    }
    if current_db_version < 58975 {
        upgrade_670(ctx, current_db_version)?;
    }
    if current_db_version < 60421 {
        upgrade_682(ctx, current_db_version)?;
    }
    if current_db_version < 61644 {
        upgrade_700(ctx, current_db_version)?;
    }

    maybe_disable_link_manager(ctx, current_db_version)?;
    maybe_disable_automattic_widgets(ctx)?;

    wprs_options::update(ctx, "db_version", Value::Int(wp_db_version), &Value::Null)?;
    wprs_options::update(ctx, "db_upgraded", Value::Bool(true), &Value::Null)?;
    Ok(())
}

/// `wp-admin/includes/upgrade.php::wp_upgrade()`.
pub fn wp_upgrade<C: UpgradeDbContext>(ctx: &mut C) -> Result<(), ModelError> {
    let wp_db_version: i64 = wprs_db::DB_VERSION.parse().unwrap_or(64486);
    let current_db_version = __get_option(ctx, "db_version")?.to_int();
    if wp_db_version == current_db_version {
        return Ok(());
    }
    // is_blog_installed(): single-site check that siteurl option exists.
    let options_table = ctx.upgrade_table("options")?;
    let installed = ctx
        .upgrade_query_rows(&format!(
            "SELECT option_value FROM {options_table} WHERE option_name = 'siteurl' LIMIT 1"
        ))
        .is_ok_and(|rows| !rows.is_empty());
    if !installed {
        return Ok(());
    }

    wp_check_mysql_version(ctx)?;
    ctx.cache().flush();
    pre_schema_upgrade(ctx, current_db_version)?;
    make_db_current_silent(ctx, "all")?;
    upgrade_all(ctx, wp_db_version)?;
    ctx.cache().flush();

    let _ = wprs_options::transients::delete(ctx, "wp_core_block_css_files")?;
    do_action(
        ctx,
        "wp_upgrade",
        &[Value::Int(wp_db_version), Value::Int(current_db_version)],
    );
    Ok(())
}
