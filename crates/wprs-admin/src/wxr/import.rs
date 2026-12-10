//! Core WordPress WXR importer, ported from the pinned WordPress Importer
//! plugin (`wordpress-importer.0.9.7.zip`, `class-wp-import.php`) per SPEC §6.19.
//!
//! Imports authors (with empty `user_pass`, requiring password reset),
//! categories, tags, custom/core taxonomy terms (`termmeta`), posts, pages,
//! nav menu items, comments (`commentmeta`), post meta (`postmeta`), sticky
//! posts, parent backfills, and `_thumbnail_id` remapping.
//!
//! Meta values that are PHP-serialized in WXR are unserialized safely (objects
//! become `stdClass` data maps, never instantiated) and stored in wprs's JSON
//! format (`wprs_php::encode_stored`).
//!
//! Remote file fetching is never performed (`fetch_attachments: true` refuses
//! explicitly). Local metadata-only attachment import is available via
//! `import_attachment_metadata: true`.

use crate::Ctx;
use crate::wxr::parser::{
    OrderMap, WxrAuthor, WxrCategory, WxrComment, WxrDocument, WxrMeta, WxrPost, WxrPostTerm,
    WxrTag, WxrTerm, parse_wxr,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::path::Path;
use wprs_auth::cookie::AuthContext as _;
use wprs_formatting::comment::{
    addslashes, convert_invalid_entities, pre_comment_author_email, pre_comment_author_name,
    pre_comment_author_url, stripslashes,
};
use wprs_formatting::escaping::specialchars;
use wprs_formatting::slug::{sanitize_title, sanitize_user};
use wprs_formatting::text::sanitize_text_field;
use wprs_formatting::url::sanitize_url;
use wprs_model::registry::{self, PostType, Taxonomy};
use wprs_model::user::{NewUser, insert_new_user};
use wprs_model::{Field, RowContext as _};
use wprs_php::{Key, PhpArray, Value, encode_stored, is_serialized, maybe_unserialize_php};
use wprs_query::{QueryContext as _, Row};

const ZERO_DATE: &[u8] = b"0000-00-00 00:00:00";

/// How imported WXR authors are mapped to local WordPress users.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum AuthorMode {
    /// Do not create or map authors (equivalent to empty `$_POST['imported_authors']`);
    /// all imported posts are attributed to `current_user_id`.
    #[default]
    Skip,
    /// Create a new passwordless user for every WXR author (equivalent to submitting
    /// the importer step-1 form with default empty selects, or `wp import --authors=create`).
    /// Failures fall back to `current_user_id`.
    Create,
    /// Explicit per-author mapping (equivalent to `$_POST['imported_authors']`,
    /// `$_POST['user_map']`, and `$_POST['user_new']`).
    Map { entries: Vec<AuthorMappingInput> },
}

/// One row of the WordPress Importer's author mapping form.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorMappingInput {
    pub old_login: String,
    #[serde(default)]
    pub map_user_id: u64,
    #[serde(default)]
    pub new_user_login: String,
}

/// Configuration for a WXR import run.
#[derive(Debug, Clone)]
pub struct ImportOptions {
    /// Local user ID acting as the importer (fallback author, equivalent to
    /// `get_current_user_id()` in PHP).
    pub current_user_id: u64,
    /// Author mapping / creation strategy.
    pub authors: AuthorMode,
    /// Equivalent to `apply_filters('import_allow_create_users', true)`.
    pub allow_create_users: bool,
    /// Equivalent to `$WP_Import->fetch_attachments`. Always refused when `true`
    /// because wprs does not perform remote HTTP attachment downloads.
    pub fetch_attachments: bool,
    /// Import attachment post records and `_wp_attached_file` /
    /// `_wp_attachment_metadata` locally without remote file downloads.
    /// Defaults to `false`, matching PHP `WP_Import` with `fetch_attachments = false`.
    pub import_attachment_metadata: bool,
    /// Equivalent to `IMPORT_DEBUG`: include detailed error messages in notices.
    pub debug: bool,
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self {
            current_user_id: 1,
            authors: AuthorMode::Skip,
            allow_create_users: true,
            fetch_attachments: false,
            import_attachment_metadata: false,
            debug: false,
        }
    }
}

/// Summary returned by [`import_wxr_file`] / [`import_document`].
#[derive(Debug, Clone, Default, Serialize)]
pub struct ImportReport {
    pub version: String,
    pub authors_created: usize,
    pub authors_mapped: BTreeMap<String, u64>,
    pub processed_authors: BTreeMap<i64, u64>,
    pub processed_terms: BTreeMap<i64, i64>,
    pub processed_posts: BTreeMap<i64, i64>,
    pub processed_menu_items: BTreeMap<i64, i64>,
    pub comments_inserted: usize,
    pub notices: Vec<String>,
    #[serde(skip)]
    pub html_notices: Vec<String>,
}

#[derive(Debug)]
pub enum ImportError {
    Io(std::io::Error),
    Parse(crate::wxr::parser::WxrParseError),
    Unsupported(String),
    Database(String),
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "failed to read WXR file: {e}"),
            Self::Parse(e) => write!(f, "{e}"),
            Self::Unsupported(msg) => write!(f, "unsupported WXR import operation: {msg}"),
            Self::Database(msg) => write!(f, "WXR import database error: {msg}"),
        }
    }
}

impl std::error::Error for ImportError {}

type Result<T> = std::result::Result<T, ImportError>;

/// Parse a WXR file from disk and import it into the site connected to `ctx`.
pub fn import_wxr_file(
    ctx: &mut Ctx,
    path: &Path,
    options: &ImportOptions,
) -> Result<ImportReport> {
    let bytes = std::fs::read(path).map_err(ImportError::Io)?;
    import_wxr_bytes(ctx, &bytes, options)
}

/// Parse WXR XML bytes and import them into the site connected to `ctx`.
pub fn import_wxr_bytes(
    ctx: &mut Ctx,
    bytes: &[u8],
    options: &ImportOptions,
) -> Result<ImportReport> {
    let doc = parse_wxr(bytes).map_err(ImportError::Parse)?;
    import_document(ctx, doc, options)
}

/// Run the full `WP_Import::import()` pipeline on a parsed [`WxrDocument`].
pub fn import_document(
    ctx: &mut Ctx,
    doc: WxrDocument,
    options: &ImportOptions,
) -> Result<ImportReport> {
    if options.fetch_attachments {
        return Err(ImportError::Unsupported(
            "remote attachment fetching is not supported in wprs".into(),
        ));
    }

    let prev_user = ctx.current_user;
    if options.current_user_id > 0 {
        ctx.current_user = options.current_user_id;
    }

    let mut state = ImporterState::new(options, &doc);
    let run_result = state.run(ctx, doc);
    ctx.current_user = prev_user;
    run_result?;
    Ok(state.into_report())
}

struct ImporterState<'a> {
    options: &'a ImportOptions,
    version: String,
    authors: OrderMap<WxrAuthor>,
    author_mapping: BTreeMap<String, u64>,
    processed_authors: BTreeMap<i64, u64>,
    processed_terms: BTreeMap<i64, i64>,
    processed_posts: BTreeMap<i64, i64>,
    processed_menu_items: BTreeMap<i64, i64>,
    post_orphans: Vec<(i64, i64)>,
    missing_menu_items: Vec<WxrPost>,
    menu_item_orphans: Vec<(i64, i64)>,
    featured_images: Vec<(i64, i64)>,
    deferred_terms: BTreeMap<String, BTreeSet<i64>>,
    deferred_comments: BTreeSet<i64>,
    authors_created: usize,
    comments_inserted: usize,
    notices: Vec<String>,
    html_notices: Vec<String>,
    /// Set once a published post or page has cleared `fresh_site`.
    fresh_site_cleared: bool,
}

/// Extract authors from a parsed [`WxrDocument`] the same way
/// `WP_Import::get_authors_from_import()` does (used by both the admin step-1
/// author mapping screen and the import engine). Returns `(authors, html_notices)`.
pub fn extract_authors(
    ctx: &mut Ctx,
    doc: &WxrDocument,
) -> Result<(OrderMap<WxrAuthor>, Vec<String>)> {
    if !doc.authors.is_empty() {
        return Ok((doc.authors.clone(), Vec::new()));
    }
    let mut authors = OrderMap::new();
    let mut html_notices = Vec::new();
    for post in &doc.posts {
        let login_bytes =
            sanitize_user::<_, std::convert::Infallible>(ctx, post.post_author.as_bytes(), true)
                .map_err(|e| ImportError::Database(e.to_string()))?;
        let login = String::from_utf8_lossy(&login_bytes).into_owned();
        if login.is_empty() {
            html_notices.push(format!(
                "Failed to import author {}. Their posts will be attributed to the current user.",
                esc_html_str(&post.post_author)
            ));
            continue;
        }
        if authors.get(&login).is_none() {
            authors.insert(
                login.clone(),
                WxrAuthor {
                    author_id: 0,
                    author_login: login,
                    author_email: String::new(),
                    author_display_name: post.post_author.clone(),
                    author_first_name: String::new(),
                    author_last_name: String::new(),
                },
            );
        }
    }
    Ok((authors, html_notices))
}

fn esc_html_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#039;"),
            _ => out.push(ch),
        }
    }
    out
}

impl<'a> ImporterState<'a> {
    fn new(options: &'a ImportOptions, doc: &WxrDocument) -> Self {
        Self {
            options,
            version: doc.version.clone(),
            authors: OrderMap::new(),
            author_mapping: BTreeMap::new(),
            processed_authors: BTreeMap::new(),
            processed_terms: BTreeMap::new(),
            processed_posts: BTreeMap::new(),
            processed_menu_items: BTreeMap::new(),
            post_orphans: Vec::new(),
            missing_menu_items: Vec::new(),
            menu_item_orphans: Vec::new(),
            featured_images: Vec::new(),
            deferred_terms: BTreeMap::new(),
            deferred_comments: BTreeSet::new(),
            authors_created: 0,
            comments_inserted: 0,
            notices: Vec::new(),
            html_notices: Vec::new(),
            fresh_site_cleared: false,
        }
    }

    fn push_notice(&mut self, plain: String, html: String) {
        self.notices.push(plain);
        self.html_notices.push(html);
    }

    fn into_report(self) -> ImportReport {
        ImportReport {
            version: self.version,
            authors_created: self.authors_created,
            authors_mapped: self.author_mapping,
            processed_authors: self.processed_authors,
            processed_terms: self.processed_terms,
            processed_posts: self.processed_posts,
            processed_menu_items: self.processed_menu_items,
            comments_inserted: self.comments_inserted,
            notices: self.notices,
            html_notices: self.html_notices,
        }
    }

    fn run(&mut self, ctx: &mut Ctx, doc: WxrDocument) -> Result<()> {
        self.get_authors_from_import(ctx, &doc)?;
        self.get_author_mapping(ctx)?;
        self.process_categories(ctx, doc.categories)?;
        self.process_tags(ctx, doc.tags)?;
        self.process_terms(ctx, doc.terms)?;
        self.process_posts(ctx, doc.posts)?;
        self.backfill_parents(ctx)?;
        self.remap_featured_images(ctx)?;
        self.import_end(ctx)?;
        Ok(())
    }

    /// `WP_Import::get_authors_from_import()`.
    fn get_authors_from_import(&mut self, ctx: &mut Ctx, doc: &WxrDocument) -> Result<()> {
        if !doc.authors.is_empty() {
            self.authors = doc.authors.clone();
            return Ok(());
        }
        // WXR 1.0: extract author logins from posts.
        for post in &doc.posts {
            let login_bytes = sanitize_user::<_, std::convert::Infallible>(
                ctx,
                post.post_author.as_bytes(),
                true,
            )
            .map_err(|e| ImportError::Database(e.to_string()))?;
            let login = String::from_utf8_lossy(&login_bytes).into_owned();
            if login.is_empty() {
                self.push_notice(
                    format!(
                        "Failed to import author {}. Their posts will be attributed to the current user.",
                        post.post_author
                    ),
                    format!(
                        "Failed to import author {}. Their posts will be attributed to the current user.",
                        esc_html_str(&post.post_author)
                    ),
                );
                continue;
            }
            if self.authors.get(&login).is_none() {
                self.authors.insert(
                    login.clone(),
                    WxrAuthor {
                        author_id: 0,
                        author_login: login,
                        author_email: String::new(),
                        author_display_name: post.post_author.clone(),
                        author_first_name: String::new(),
                        author_last_name: String::new(),
                    },
                );
            }
        }
        Ok(())
    }

    /// `WP_Import::get_author_mapping()`.
    fn get_author_mapping(&mut self, ctx: &mut Ctx) -> Result<()> {
        let entries: Vec<AuthorMappingInput> = match &self.options.authors {
            AuthorMode::Skip => return Ok(()),
            AuthorMode::Create => self
                .authors
                .iter()
                .map(|(login, _)| AuthorMappingInput {
                    old_login: login.clone(),
                    map_user_id: 0,
                    new_user_login: String::new(),
                })
                .collect(),
            AuthorMode::Map { entries } => entries.clone(),
        };

        let create_users = self.options.allow_create_users;
        let current_user_id = self.options.current_user_id;

        for entry in entries {
            let old_login = entry.old_login;
            let sanitized_bytes =
                sanitize_user::<_, std::convert::Infallible>(ctx, old_login.as_bytes(), true)
                    .map_err(|e| ImportError::Database(e.to_string()))?;
            let sanitized_old_login = String::from_utf8_lossy(&sanitized_bytes).into_owned();
            let author_meta = self.authors.get(&old_login).cloned();
            let old_id = author_meta
                .as_ref()
                .map(|a| a.author_id)
                .filter(|&id| id != 0);

            if entry.map_user_id > 0 {
                if user_exists(ctx, entry.map_user_id)? {
                    if let Some(oid) = old_id {
                        self.processed_authors.insert(oid, entry.map_user_id);
                    }
                    self.author_mapping
                        .insert(sanitized_old_login.clone(), entry.map_user_id);
                }
            } else if create_users {
                let created: Option<std::result::Result<u64, wprs_model::ModelError>> =
                    if !entry.new_user_login.is_empty() {
                        Some(insert_new_user(
                            ctx,
                            &NewUser {
                                login: entry.new_user_login.as_bytes(),
                                password: b"",
                                email: b"",
                                no_password: true,
                                importing: true,
                                ..NewUser::default()
                            },
                        ))
                    } else if self.version != "1.0" {
                        let email = author_meta
                            .as_ref()
                            .map(|a| a.author_email.as_bytes())
                            .unwrap_or(b"");
                        let display_name = author_meta
                            .as_ref()
                            .map(|a| a.author_display_name.as_bytes())
                            .filter(|b| !b.is_empty());
                        let first_name = author_meta
                            .as_ref()
                            .map(|a| a.author_first_name.as_bytes())
                            .filter(|b| !b.is_empty());
                        let last_name = author_meta
                            .as_ref()
                            .map(|a| a.author_last_name.as_bytes())
                            .filter(|b| !b.is_empty());
                        Some(insert_new_user(
                            ctx,
                            &NewUser {
                                login: old_login.as_bytes(),
                                password: b"",
                                email,
                                display_name,
                                first_name,
                                last_name,
                                no_password: true,
                                importing: true,
                                ..NewUser::default()
                            },
                        ))
                    } else {
                        None
                    };

                if let Some(res) = created {
                    match res {
                        Ok(user_id) => {
                            // Matches WP_Internal_Pointers::dismiss_pointers_for_new_users()
                            // registered on `user_register` when wp-admin/includes/admin.php loads.
                            add_meta_row(
                                ctx,
                                "usermeta",
                                "user_id",
                                user_id as i64,
                                b"dismissed_wp_pointers",
                                &Value::String(Vec::new()),
                            )?;
                            self.authors_created += 1;
                            if let Some(oid) = old_id {
                                self.processed_authors.insert(oid, user_id);
                            }
                            self.author_mapping
                                .insert(sanitized_old_login.clone(), user_id);
                        }
                        Err(err) => {
                            let display = author_meta
                                .as_ref()
                                .map(|a| a.author_display_name.as_str())
                                .unwrap_or(&old_login);
                            let mut msg = format!(
                                "Failed to create new user for {display}. Their posts will be attributed to the current user."
                            );
                            let mut html = format!(
                                "Failed to create new user for {}. Their posts will be attributed to the current user.",
                                esc_html_str(display)
                            );
                            if self.options.debug {
                                msg.push(' ');
                                msg.push_str(&err.to_string());
                                html.push(' ');
                                html.push_str(&err.to_string());
                            }
                            self.push_notice(msg, html);
                        }
                    }
                }
            }

            // Failsafe: default to current user if mapping failed.
            if !self.author_mapping.contains_key(&sanitized_old_login) {
                if let Some(oid) = old_id {
                    self.processed_authors.insert(oid, current_user_id);
                }
                self.author_mapping
                    .insert(sanitized_old_login, current_user_id);
            }
        }
        Ok(())
    }

    /// `WP_Import::process_categories()`.
    fn process_categories(&mut self, ctx: &mut Ctx, categories: Vec<WxrCategory>) -> Result<()> {
        for cat in categories {
            let Some((created, term_id)) = self.process_category(ctx, &cat)? else {
                continue;
            };
            self.processed_terms.insert(cat.term_id, term_id);
            if created {
                self.process_termmeta(ctx, &cat.termmeta, term_id)?;
            }
        }
        Ok(())
    }

    fn process_category(
        &mut self,
        ctx: &mut Ctx,
        cat: &WxrCategory,
    ) -> Result<Option<(bool, i64)>> {
        if let Some((term_id, _)) =
            term_exists(ctx, cat.category_nicename.as_bytes(), "category", None)?
        {
            return Ok(Some((false, term_id)));
        }
        let parent = if cat.category_parent.is_empty() {
            0
        } else {
            term_exists(ctx, cat.category_parent.as_bytes(), "category", None)?
                .map(|(id, _)| id)
                .unwrap_or(0)
        };
        if php_trim(cat.cat_name.as_bytes()).is_empty() {
            let mut msg = format!("Failed to import category {}", cat.category_nicename);
            let mut html = format!(
                "Failed to import category {}",
                esc_html_str(&cat.category_nicename)
            );
            if self.options.debug {
                msg.push_str(": You did not enter a category name.");
                html.push_str(": You did not enter a category name.");
            }
            self.push_notice(msg, html);
            return Ok(None);
        }
        match insert_term(
            ctx,
            "category",
            cat.cat_name.as_bytes(),
            cat.category_nicename.as_bytes(),
            cat.category_description.as_bytes(),
            parent,
        )? {
            Ok((term_id, _)) => Ok(Some((true, term_id))),
            Err(err) => {
                let mut msg = format!("Failed to import category {}", cat.category_nicename);
                let mut html = format!(
                    "Failed to import category {}",
                    esc_html_str(&cat.category_nicename)
                );
                if self.options.debug {
                    msg.push_str(": ");
                    msg.push_str(&err);
                    html.push_str(": ");
                    html.push_str(&err);
                }
                self.push_notice(msg, html);
                Ok(None)
            }
        }
    }

    /// `WP_Import::process_tags()`.
    fn process_tags(&mut self, ctx: &mut Ctx, tags: Vec<WxrTag>) -> Result<()> {
        for tag in tags {
            let Some((created, term_id)) = self.process_tag(ctx, &tag)? else {
                continue;
            };
            self.processed_terms.insert(tag.term_id, term_id);
            if created {
                self.process_termmeta(ctx, &tag.termmeta, term_id)?;
            }
        }
        Ok(())
    }

    fn process_tag(&mut self, ctx: &mut Ctx, tag: &WxrTag) -> Result<Option<(bool, i64)>> {
        if let Some((term_id, _)) = term_exists(ctx, tag.tag_slug.as_bytes(), "post_tag", None)? {
            self.processed_terms.insert(tag.term_id, term_id);
            return Ok(Some((false, term_id)));
        }
        match insert_term(
            ctx,
            "post_tag",
            tag.tag_name.as_bytes(),
            tag.tag_slug.as_bytes(),
            tag.tag_description.as_bytes(),
            0,
        )? {
            Ok((term_id, _)) => Ok(Some((true, term_id))),
            Err(err) => {
                let mut msg = format!("Failed to import post tag {}", tag.tag_name);
                let mut html = format!("Failed to import post tag {}", esc_html_str(&tag.tag_name));
                if self.options.debug {
                    msg.push_str(": ");
                    msg.push_str(&err);
                    html.push_str(": ");
                    html.push_str(&err);
                }
                self.push_notice(msg, html);
                Ok(None)
            }
        }
    }

    /// `WP_Import::process_terms()`.
    fn process_terms(&mut self, ctx: &mut Ctx, terms: Vec<WxrTerm>) -> Result<()> {
        for term in terms {
            let Some((created, term_id)) = self.process_term(ctx, &term)? else {
                continue;
            };
            self.processed_terms.insert(term.term_id, term_id);
            if created {
                self.process_termmeta(ctx, &term.termmeta, term_id)?;
            }
        }
        Ok(())
    }

    fn process_term(&mut self, ctx: &mut Ctx, term: &WxrTerm) -> Result<Option<(bool, i64)>> {
        if registry::taxonomy(term.term_taxonomy.as_bytes()).is_none() {
            let mut msg = format!("Failed to import {} {}", term.term_taxonomy, term.term_name);
            let mut html = format!(
                "Failed to import {} {}",
                esc_html_str(&term.term_taxonomy),
                esc_html_str(&term.term_name)
            );
            if self.options.debug {
                msg.push_str(": Invalid taxonomy.");
                html.push_str(": Invalid taxonomy.");
            }
            self.push_notice(msg, html);
            return Ok(None);
        }
        if let Some((term_id, _)) =
            term_exists(ctx, term.slug.as_bytes(), &term.term_taxonomy, None)?
        {
            return Ok(Some((false, term_id)));
        }
        let parent = if term.term_parent.is_empty() {
            0
        } else {
            term_exists(ctx, term.term_parent.as_bytes(), &term.term_taxonomy, None)?
                .map(|(id, _)| id)
                .unwrap_or(0)
        };
        match insert_term(
            ctx,
            &term.term_taxonomy,
            term.term_name.as_bytes(),
            term.slug.as_bytes(),
            term.term_description.as_bytes(),
            parent,
        )? {
            Ok((term_id, _)) => Ok(Some((true, term_id))),
            Err(err) => {
                let mut msg = format!("Failed to import {} {}", term.term_taxonomy, term.term_name);
                let mut html = format!(
                    "Failed to import {} {}",
                    esc_html_str(&term.term_taxonomy),
                    esc_html_str(&term.term_name)
                );
                if self.options.debug {
                    msg.push_str(": ");
                    msg.push_str(&err);
                    html.push_str(": ");
                    html.push_str(&err);
                }
                self.push_notice(msg, html);
                Ok(None)
            }
        }
    }

    /// `WP_Import::process_termmeta()`.
    fn process_termmeta(
        &mut self,
        ctx: &mut Ctx,
        termmeta: &[WxrMeta],
        term_id: i64,
    ) -> Result<()> {
        for meta in termmeta {
            if meta.key.is_empty() {
                continue;
            }
            let value = wxr_maybe_unserialize(meta.value.as_bytes());
            add_meta_row(
                ctx,
                "termmeta",
                "term_id",
                term_id,
                meta.key.as_bytes(),
                &value,
            )?;
        }
        Ok(())
    }

    /// `WP_Import::process_posts()`.
    fn process_posts(&mut self, ctx: &mut Ctx, posts: Vec<WxrPost>) -> Result<()> {
        for post in posts {
            let Some(post_type_obj) = registry::post_type(post.post_type.as_bytes()) else {
                self.push_notice(
                    format!(
                        "Failed to import “{}”: Invalid post type {}",
                        post.post_title, post.post_type
                    ),
                    format!(
                        "Failed to import &#8220;{}&#8221;: Invalid post type {}",
                        esc_html_str(&post.post_title),
                        esc_html_str(&post.post_type)
                    ),
                );
                continue;
            };

            if post.post_id != 0 && self.processed_posts.contains_key(&post.post_id) {
                continue;
            }

            if post.status == "auto-draft" {
                continue;
            }

            if post.post_type == "nav_menu_item" {
                self.process_menu_item(ctx, &post, true)?;
                continue;
            }

            let Some((post_id, comment_post_id, post_exists_id)) =
                self.process_post(ctx, &post, post_type_obj)?
            else {
                continue;
            };

            if !post.terms.is_empty() {
                self.process_post_terms(ctx, &post.terms, post_id)?;
            }

            if !post.comments.is_empty() {
                self.process_post_comments(
                    ctx,
                    &post.comments,
                    post_exists_id != 0,
                    comment_post_id,
                )?;
            }

            if !post.postmeta.is_empty() {
                self.process_post_metas(ctx, &post.postmeta, post_id)?;
            }
        }
        Ok(())
    }

    /// `WP_Import::process_post()`.
    fn process_post(
        &mut self,
        ctx: &mut Ctx,
        post: &WxrPost,
        post_type_obj: &'static PostType,
    ) -> Result<Option<(i64, i64, i64)>> {
        let existing_id = post_exists(
            ctx,
            post.post_title.as_bytes(),
            b"",
            post.post_date.as_bytes(),
            post.post_type.as_bytes(),
        )?;
        if existing_id > 0
            && get_post_type(ctx, existing_id)?.as_deref() == Some(post.post_type.as_bytes())
        {
            let singular = post_type_singular_name(post_type_obj.name);
            self.push_notice(
                format!("{singular} “{}” already exists.", post.post_title),
                format!(
                    "{singular} &#8220;{}&#8221; already exists.",
                    esc_html_str(&post.post_title)
                ),
            );
            self.processed_posts.insert(post.post_id, existing_id);
            return Ok(Some((existing_id, existing_id, existing_id)));
        }

        let mut post_parent = post.post_parent;
        if post_parent != 0 {
            if let Some(&mapped) = self.processed_posts.get(&post_parent) {
                post_parent = mapped;
            } else {
                self.post_orphans.push((post.post_id, post_parent));
                post_parent = 0;
            }
        }

        let sanitized_author =
            sanitize_user::<_, std::convert::Infallible>(ctx, post.post_author.as_bytes(), true)
                .map_err(|e| ImportError::Database(e.to_string()))?;
        let author_key = String::from_utf8_lossy(&sanitized_author).into_owned();
        let author_id = self
            .author_mapping
            .get(&author_key)
            .copied()
            .unwrap_or(self.options.current_user_id);

        let inserted = if post.post_type == "attachment" {
            if !self.options.import_attachment_metadata {
                let singular = post_type_singular_name(post_type_obj.name);
                let mut msg = format!("Failed to import {singular} “{}”", post.post_title);
                let mut html = format!(
                    "Failed to import {singular} &#8220;{}&#8221;",
                    esc_html_str(&post.post_title)
                );
                if self.options.debug {
                    msg.push_str(": Fetching attachments is not enabled");
                    html.push_str(": Fetching attachments is not enabled");
                }
                self.push_notice(msg, html);
                return Ok(None);
            }
            self.insert_local_attachment(ctx, post, author_id, post_parent)?
        } else {
            self.insert_post(ctx, post, post_type_obj, author_id, post_parent, b"")?
        };

        let post_id = match inserted {
            Ok(id) => id,
            Err(err) => {
                let singular = post_type_singular_name(post_type_obj.name);
                let mut msg = format!("Failed to import {singular} “{}”", post.post_title);
                let mut html = format!(
                    "Failed to import {singular} &#8220;{}&#8221;",
                    esc_html_str(&post.post_title)
                );
                if self.options.debug {
                    msg.push_str(": ");
                    msg.push_str(&err);
                    html.push_str(": ");
                    html.push_str(&err);
                }
                self.push_notice(msg, html);
                return Ok(None);
            }
        };

        if post.is_sticky == 1 {
            stick_post(ctx, post_id)?;
        }

        self.processed_posts.insert(post.post_id, post_id);
        Ok(Some((post_id, post_id, 0)))
    }

    /// Insert an attachment post locally using metadata from WXR (no remote file download).
    fn insert_local_attachment(
        &mut self,
        ctx: &mut Ctx,
        post: &WxrPost,
        author_id: u64,
        post_parent: i64,
    ) -> Result<std::result::Result<i64, String>> {
        let attached_file = post
            .postmeta
            .iter()
            .find(|m| m.key == "_wp_attached_file")
            .map(|m| m.value.as_str());
        let remote_url = post
            .attachment_url
            .as_deref()
            .filter(|u| !u.is_empty())
            .unwrap_or(&post.guid);
        let mime = attached_file
            .and_then(|f| {
                wprs_media::mime::check_filetype(f.as_bytes(), wprs_media::mime::MIME_TYPES)
            })
            .or_else(|| {
                let path_part = remote_url.split('?').next().unwrap_or(remote_url);
                wprs_media::mime::check_filetype(path_part.as_bytes(), wprs_media::mime::MIME_TYPES)
            })
            .map(|(_, mime)| mime.as_bytes())
            .unwrap_or(b"");

        let mut att = post.clone();
        if !remote_url.is_empty() {
            att.guid = remote_url.to_string();
        }
        let att_type = registry::post_type(b"attachment").expect("attachment post type");
        self.insert_post(ctx, &att, att_type, author_id, post_parent, mime)
    }

    /// Port of `wp-includes/post.php::wp_insert_post()` for WXR import.
    fn insert_post(
        &mut self,
        ctx: &mut Ctx,
        post: &WxrPost,
        post_type_obj: &'static PostType,
        author_id: u64,
        post_parent: i64,
        post_mime_type: &[u8],
    ) -> Result<std::result::Result<i64, String>> {
        let post_type = post_type_obj.name;
        let force_filtered = wprs_hooks::apply_filters(
            ctx,
            "force_filtered_html_on_import",
            Value::Bool(false),
            &[],
        )
        .to_bool();
        let needs_kses = force_filtered
            || (ctx.current_user != 0
                && !wprs_auth::capabilities::current_user_can(ctx, b"unfiltered_html", &[])
                    .unwrap_or(false));
        let mut post_title =
            php_trim(&convert_invalid_entities(post.post_title.as_bytes())).to_vec();
        let mut post_content = convert_invalid_entities(post.post_content.as_bytes());
        let mut post_excerpt = convert_invalid_entities(post.post_excerpt.as_bytes());
        if needs_kses {
            post_title = wprs_formatting::kses::kses_post(ctx, &post_title)
                .map_err(|e| ImportError::Database(e.to_string()))?;
            post_content = wprs_formatting::kses::kses_post(ctx, &post_content)
                .map_err(|e| ImportError::Database(e.to_string()))?;
            post_excerpt = wprs_formatting::kses::kses_post(ctx, &post_excerpt)
                .map_err(|e| ImportError::Database(e.to_string()))?;
        }

        // wp_insert_post_empty_content check.
        let supports_title_and_editor = matches!(
            post_type,
            "post" | "page" | "wp_block" | "wp_template" | "wp_template_part" | "wp_navigation"
        );
        if post_type != "attachment"
            && supports_title_and_editor
            && php_empty(&post_title)
            && php_empty(&post_content)
            && php_empty(&post_excerpt)
        {
            return Ok(Err("Content, title, and excerpt are empty.".into()));
        }

        let mut post_status = if post.status.is_empty() {
            b"draft".to_vec()
        } else {
            post.status.as_bytes().to_vec()
        };
        if post_type == "attachment"
            && !matches!(
                post_status.as_slice(),
                b"inherit" | b"private" | b"trash" | b"auto-draft"
            )
        {
            post_status = b"inherit".to_vec();
        }

        let mut post_name = if post.post_name.is_empty() {
            if !matches!(
                post_status.as_slice(),
                b"draft" | b"pending" | b"auto-draft"
            ) {
                sanitize_title::<_, std::convert::Infallible>(ctx, &post_title, b"")
                    .map_err(|e| ImportError::Database(e.to_string()))?
            } else {
                Vec::new()
            }
        } else {
            sanitize_title::<_, std::convert::Infallible>(ctx, post.post_name.as_bytes(), b"")
                .map_err(|e| ImportError::Database(e.to_string()))?
        };

        let now = ctx.now();
        let (post_date, post_date_gmt) = match resolve_post_dates(
            ctx,
            post.post_date.as_bytes(),
            post.post_date_gmt.as_bytes(),
            &post_status,
            now,
        )? {
            Ok(pair) => pair,
            Err(msg) => return Ok(Err(msg)),
        };

        let (post_modified, post_modified_gmt) = if post_date == ZERO_DATE {
            (
                site_time(ctx, now)?,
                wprs_php::date::gmdate_mysql(now).into_bytes(),
            )
        } else {
            (post_date.clone(), post_date_gmt.clone())
        };

        if post_type != "attachment"
            && let Some(gmt_ts) = wprs_php::date::parse_mysql_gmt(&post_date_gmt)
        {
            if post_status == b"publish" && gmt_ts - now >= 60 {
                post_status = b"future".to_vec();
            } else if post_status == b"future" && gmt_ts - now < 60 {
                post_status = b"publish".to_vec();
            }
        }

        let comment_status = if !php_empty(post.comment_status.as_bytes()) {
            post.comment_status.as_bytes().to_vec()
        } else {
            default_comment_status(ctx, post_type, false)?
        };
        let ping_status = if !php_empty(post.ping_status.as_bytes()) {
            post.ping_status.as_bytes().to_vec()
        } else {
            default_comment_status(ctx, post_type, true)?
        };

        let post_password = if post_status == b"private" {
            Vec::new()
        } else {
            post.post_password.as_bytes().to_vec()
        };

        if !post_name.is_empty() && post_status != b"trash" {
            add_trashed_suffix_to_trashed_posts(ctx, &post_name, 0)?;
        }
        post_name = unique_post_slug(ctx, post_name, 0, &post_status, post_type_obj, post_parent)?;

        // Check suggested import_id.
        let explicit_id = if post.post_id > 0 && !post_id_exists(ctx, post.post_id)? {
            Some(post.post_id)
        } else {
            None
        };

        let mut fields: Vec<(&str, Field)> = Vec::with_capacity(22);
        if let Some(id) = explicit_id {
            fields.push(("ID", Field::Int(id)));
        }
        fields.extend([
            ("post_author", Field::Int(author_id as i64)),
            ("post_date", Field::Text(post_date)),
            ("post_date_gmt", Field::Text(post_date_gmt)),
            ("post_content", Field::Text(post_content)),
            ("post_content_filtered", Field::Text(Vec::new())),
            ("post_title", Field::Text(post_title.clone())),
            ("post_excerpt", Field::Text(post_excerpt)),
            ("post_status", Field::Text(post_status.clone())),
            ("post_type", Field::text(post_type)),
            ("comment_status", Field::Text(comment_status)),
            ("ping_status", Field::Text(ping_status)),
            ("post_password", Field::Text(post_password)),
            ("post_name", Field::Text(post_name.clone())),
            ("to_ping", Field::Text(Vec::new())),
            ("pinged", Field::Text(Vec::new())),
            ("post_modified", Field::Text(post_modified)),
            ("post_modified_gmt", Field::Text(post_modified_gmt)),
            ("post_parent", Field::Int(post_parent)),
            ("menu_order", Field::Int(post.menu_order)),
            ("post_mime_type", Field::Text(post_mime_type.to_vec())),
            ("guid", Field::Text(post.guid.as_bytes().to_vec())),
        ]);

        let inserted_id = ctx
            .insert_row("posts", &fields)
            .map_err(|e| ImportError::Database(e.to_string()))?;
        let post_id = explicit_id.unwrap_or(inserted_id as i64);

        // Post-insert fallback slug (e.g., empty title on non-draft post -> post_id).
        if post_name.is_empty()
            && !matches!(
                post_status.as_slice(),
                b"draft" | b"pending" | b"auto-draft"
            )
        {
            let fallback = post_id.to_string().into_bytes();
            let raw = sanitize_title::<_, std::convert::Infallible>(ctx, &post_title, &fallback)
                .map_err(|e| ImportError::Database(e.to_string()))?;
            let unique =
                unique_post_slug(ctx, raw, post_id, &post_status, post_type_obj, post_parent)?;
            ctx.update_rows(
                "posts",
                &[("post_name", Field::Text(unique))],
                &[("ID", Field::Int(post_id))],
            )
            .map_err(|e| ImportError::Database(e.to_string()))?;
        }

        // Default category for `post` (replaced by `process_post_terms` if WXR has categories).
        if post_type == "post" && post_status != b"auto-draft" {
            let default_cat = wprs_options::get(ctx, "default_category", None)
                .map_err(|e| ImportError::Database(e.to_string()))?
                .to_int();
            if default_cat > 0 {
                self.set_object_terms(ctx, post_id, &[default_cat], "category", false)?;
            }
        }

        // wp_transition_post_status()'s publish_post / publish_page actions run
        // _delete_option_fresh_site() (default-filters.php). Repeat calls only
        // rewrite the same '0', so do it once per import.
        if !self.fresh_site_cleared
            && post_status == b"publish"
            && matches!(post_type, "post" | "page")
        {
            wprs_options::delete_option_fresh_site(ctx)
                .map_err(|e| ImportError::Database(e.to_string()))?;
            self.fresh_site_cleared = true;
        }

        // Set default GUID if empty.
        if post.guid.is_empty() {
            let guid = default_post_guid(ctx, post_id, post_type)?;
            ctx.update_rows(
                "posts",
                &[("guid", Field::Text(guid))],
                &[("ID", Field::Int(post_id))],
            )
            .map_err(|e| ImportError::Database(e.to_string()))?;
        }

        Ok(Ok(post_id))
    }

    /// `WP_Import::process_post_terms()`.
    fn process_post_terms(
        &mut self,
        ctx: &mut Ctx,
        terms: &[WxrPostTerm],
        post_id: i64,
    ) -> Result<()> {
        let mut terms_to_set: OrderMap<Vec<i64>> = OrderMap::new();
        for term in terms {
            if let Some((taxonomy, term_id)) = self.process_post_term(ctx, term)? {
                if let Some(existing) = terms_to_set.get(&taxonomy).cloned() {
                    let mut next = existing;
                    next.push(term_id);
                    terms_to_set.insert(taxonomy, next);
                } else {
                    terms_to_set.insert(taxonomy, vec![term_id]);
                }
            }
        }
        for (tax, ids) in terms_to_set.iter() {
            self.set_object_terms(ctx, post_id, ids, tax, false)?;
        }
        Ok(())
    }

    fn process_post_term(
        &mut self,
        ctx: &mut Ctx,
        term: &WxrPostTerm,
    ) -> Result<Option<(String, i64)>> {
        // WXR 1.0 back-compat: map 'tag' to 'post_tag'.
        let taxonomy = if term.domain == "tag" {
            "post_tag"
        } else {
            term.domain.as_str()
        };
        if registry::taxonomy(taxonomy.as_bytes()).is_none() {
            let mut msg = format!("Failed to import {} {}", taxonomy, term.name);
            let mut html = format!(
                "Failed to import {} {}",
                esc_html_str(taxonomy),
                esc_html_str(&term.name)
            );
            if self.options.debug {
                msg.push_str(": Invalid taxonomy.");
                html.push_str(": Invalid taxonomy.");
            }
            self.push_notice(msg, html);
            return Ok(None);
        }
        let term_id = if let Some((id, _)) = term_exists(ctx, term.slug.as_bytes(), taxonomy, None)?
        {
            id
        } else {
            match insert_term(
                ctx,
                taxonomy,
                term.name.as_bytes(),
                term.slug.as_bytes(),
                b"",
                0,
            )? {
                Ok((id, _)) => id,
                Err(err) => {
                    let mut msg = format!("Failed to import {} {}", taxonomy, term.name);
                    let mut html = format!(
                        "Failed to import {} {}",
                        esc_html_str(taxonomy),
                        esc_html_str(&term.name)
                    );
                    if self.options.debug {
                        msg.push_str(": ");
                        msg.push_str(&err);
                        html.push_str(": ");
                        html.push_str(&err);
                    }
                    self.push_notice(msg, html);
                    return Ok(None);
                }
            }
        };
        Ok(Some((taxonomy.to_string(), term_id)))
    }

    /// `WP_Import::process_post_comments()`.
    fn process_post_comments(
        &mut self,
        ctx: &mut Ctx,
        comments: &[WxrComment],
        post_exists_flag: bool,
        comment_post_id: i64,
    ) -> Result<()> {
        // `ksort($newcomments)` orders by comment_id ascending.
        let mut sorted: BTreeMap<i64, &WxrComment> = BTreeMap::new();
        for c in comments {
            sorted.insert(c.comment_id, c);
        }

        let mut inserted_comments: HashMap<i64, i64> = HashMap::new();
        for (orig_id, comment) in sorted {
            let raw_parent = Value::String(comment.comment_parent.as_bytes().to_vec()).to_int();
            let comment_parent = inserted_comments
                .get(&raw_parent)
                .copied()
                .unwrap_or(raw_parent);

            if post_exists_flag
                && comment_exists(
                    ctx,
                    comment.comment_author.as_bytes(),
                    comment.comment_date.as_bytes(),
                )?
            {
                continue;
            }

            let user_id = self
                .processed_authors
                .get(&comment.comment_user_id)
                .copied()
                .unwrap_or(0) as i64;

            // wp_filter_comment() with unfiltered_html active (no KSES on content).
            let author_slashed = addslashes(comment.comment_author.as_bytes());
            let author = stripslashes(
                &pre_comment_author_name(ctx, &author_slashed)
                    .map_err(|e| ImportError::Database(e.to_string()))?,
            );
            let email_slashed = addslashes(comment.comment_author_email.as_bytes());
            let email = stripslashes(
                &pre_comment_author_email(ctx, &email_slashed)
                    .map_err(|e| ImportError::Database(e.to_string()))?,
            );
            let url_slashed = addslashes(comment.comment_author_url.as_bytes());
            let url = stripslashes(
                &pre_comment_author_url(ctx, &url_slashed)
                    .map_err(|e| ImportError::Database(e.to_string()))?,
            );
            let content_slashed = addslashes(comment.comment_content.as_bytes());
            let force_filtered = wprs_hooks::apply_filters(
                ctx,
                "force_filtered_html_on_import",
                Value::Bool(false),
                &[],
            )
            .to_bool();
            let kses_comments = force_filtered
                || (ctx.current_user != 0
                    && !wprs_auth::capabilities::current_user_can(ctx, b"unfiltered_html", &[])
                        .unwrap_or(false));
            let content = stripslashes(
                &crate::comment_post::pre_comment_content(ctx, &content_slashed, kses_comments)
                    .map_err(|e| ImportError::Database(e.to_string()))?,
            );
            let ip = comment.comment_author_ip.as_bytes().to_vec();

            let now = ctx.now();
            let comment_date = if comment.comment_date.is_empty() {
                site_time(ctx, now)?
            } else {
                comment.comment_date.as_bytes().to_vec()
            };
            let comment_date_gmt = if comment.comment_date_gmt.is_empty() {
                gmt_from_date(ctx, &comment_date)?
            } else {
                comment.comment_date_gmt.as_bytes().to_vec()
            };
            let comment_type = if comment.comment_type.is_empty() {
                b"comment".to_vec()
            } else {
                comment.comment_type.as_bytes().to_vec()
            };

            let comment_id =
                ctx.insert_row(
                    "comments",
                    &[
                        ("comment_post_ID", Field::Int(comment_post_id)),
                        ("comment_author", Field::Text(author)),
                        ("comment_author_email", Field::Text(email)),
                        ("comment_author_url", Field::Text(url)),
                        ("comment_author_IP", Field::Text(ip)),
                        ("comment_date", Field::Text(comment_date)),
                        ("comment_date_gmt", Field::Text(comment_date_gmt)),
                        ("comment_content", Field::Text(content)),
                        ("comment_karma", Field::Int(0)),
                        (
                            "comment_approved",
                            Field::Text(comment.comment_approved.as_bytes().to_vec()),
                        ),
                        ("comment_agent", Field::Text(Vec::new())),
                        ("comment_type", Field::Text(comment_type)),
                        ("comment_parent", Field::Int(comment_parent)),
                        ("user_id", Field::Int(user_id)),
                    ],
                )
                .map_err(|e| ImportError::Database(e.to_string()))? as i64;

            if Value::String(comment.comment_approved.as_bytes().to_vec()).to_int() == 1 {
                self.deferred_comments.insert(comment_post_id);
            }

            for meta in &comment.commentmeta {
                if meta.key.is_empty() {
                    continue;
                }
                let value = wxr_maybe_unserialize(meta.value.as_bytes());
                add_meta_row(
                    ctx,
                    "commentmeta",
                    "comment_id",
                    comment_id,
                    meta.key.as_bytes(),
                    &value,
                )?;
            }

            inserted_comments.insert(orig_id, comment_id);
            self.comments_inserted += 1;
        }
        Ok(())
    }

    /// `WP_Import::process_post_metas()`.
    fn process_post_metas(&mut self, ctx: &mut Ctx, metas: &[WxrMeta], post_id: i64) -> Result<()> {
        for meta in metas {
            if !self.is_valid_meta_key(&meta.key) {
                continue;
            }
            let value = if meta.key == "_edit_last" {
                let old_uid = Value::String(meta.value.as_bytes().to_vec()).to_int();
                if let Some(&mapped_uid) = self.processed_authors.get(&old_uid) {
                    Value::Int(mapped_uid as i64)
                } else {
                    continue;
                }
            } else {
                wxr_maybe_unserialize(meta.value.as_bytes())
            };

            add_meta_row(
                ctx,
                "postmeta",
                "post_id",
                post_id,
                meta.key.as_bytes(),
                &value,
            )?;

            if meta.key == "_thumbnail_id" {
                self.featured_images.push((post_id, value.to_int()));
            }
        }
        Ok(())
    }

    /// `WP_Import::is_valid_meta_key()`.
    fn is_valid_meta_key(&self, key: &str) -> bool {
        if key.is_empty() {
            return false;
        }
        if matches!(
            key,
            "_wp_attachment_edit_root_id"
                | "_wp_font_face_file"
                | "_edit_lock"
                | "_export_file_name"
                | "_export_file_path"
                | "_wp_attachment_backup_sizes"
        ) {
            return false;
        }
        if !self.options.import_attachment_metadata
            && matches!(key, "_wp_attached_file" | "_wp_attachment_metadata")
        {
            return false;
        }
        true
    }

    /// `WP_Import::process_menu_item()` + `wp_update_nav_menu_item()`.
    fn process_menu_item(
        &mut self,
        ctx: &mut Ctx,
        item: &WxrPost,
        record_missing: bool,
    ) -> Result<()> {
        if item.status == "draft" {
            return Ok(());
        }

        let menu_slug = item
            .terms
            .iter()
            .find(|t| t.domain == "nav_menu")
            .map(|t| t.slug.as_str());
        let Some(menu_slug) = menu_slug else {
            let msg = "Menu item skipped due to missing menu slug".to_string();
            self.push_notice(msg.clone(), msg);
            return Ok(());
        };

        let Some((menu_id, _)) = term_exists(ctx, menu_slug.as_bytes(), "nav_menu", None)? else {
            self.push_notice(
                format!("Menu item skipped due to invalid menu slug: {menu_slug}"),
                format!(
                    "Menu item skipped due to invalid menu slug: {}",
                    esc_html_str(menu_slug)
                ),
            );
            return Ok(());
        };

        let mut meta_map: HashMap<&str, &str> = HashMap::new();
        for m in &item.postmeta {
            meta_map.insert(m.key.as_str(), m.value.as_str());
        }

        let item_type = meta_map.get("_menu_item_type").copied().unwrap_or("");
        let item_object = meta_map.get("_menu_item_object").copied().unwrap_or("");
        let raw_object_id = meta_map
            .get("_menu_item_object_id")
            .map(|s| Value::String(s.as_bytes().to_vec()).to_int())
            .unwrap_or(0);
        let raw_parent = meta_map
            .get("_menu_item_menu_item_parent")
            .map(|s| Value::String(s.as_bytes().to_vec()).to_int())
            .unwrap_or(0);
        let item_target = meta_map.get("_menu_item_target").copied().unwrap_or("");
        let item_xfn = meta_map.get("_menu_item_xfn").copied().unwrap_or("");
        let item_url = meta_map.get("_menu_item_url").copied().unwrap_or("");
        let raw_classes = meta_map.get("_menu_item_classes").copied().unwrap_or("");

        let object_id = if item_type == "taxonomy" {
            if let Some(&mapped) = self.processed_terms.get(&raw_object_id) {
                mapped
            } else {
                if record_missing {
                    self.missing_menu_items.push(item.clone());
                }
                return Ok(());
            }
        } else if item_type == "post_type" {
            if let Some(&mapped) = self.processed_posts.get(&raw_object_id) {
                mapped
            } else {
                if record_missing {
                    self.missing_menu_items.push(item.clone());
                }
                return Ok(());
            }
        } else if item_type == "custom" {
            raw_object_id
        } else {
            if record_missing {
                self.missing_menu_items.push(item.clone());
            }
            return Ok(());
        };

        let menu_parent_id = if let Some(&mapped) = self.processed_menu_items.get(&raw_parent) {
            mapped
        } else if raw_parent != 0 {
            self.menu_item_orphans.push((item.post_id, raw_parent));
            0
        } else {
            0
        };

        // `_menu_item_classes`: maybe_unserialize; if array, implode(' ', ...).
        let classes_str = match wxr_maybe_unserialize(raw_classes.as_bytes()) {
            Value::Array(arr) => arr
                .iter()
                .map(|(_, v)| String::from_utf8_lossy(&value_to_bytes(v)).into_owned())
                .collect::<Vec<_>>()
                .join(" "),
            other => String::from_utf8_lossy(&value_to_bytes(&other)).into_owned(),
        };

        // wp_update_nav_menu_item( $menu_id, 0, $args ).
        let (mut original_parent, original_title, final_url) = if item_type == "custom" {
            (0i64, String::new(), php_trim(item_url.as_bytes()).to_vec())
        } else {
            let (parent, title) = if item_type == "taxonomy" {
                get_term_parent_and_name(ctx, object_id, item_object)?
            } else if item_type == "post_type" {
                get_post_parent_and_title(ctx, object_id)?
            } else {
                (0, String::new())
            };
            (parent, title, Vec::new())
        };

        let mut post_title = item.post_title.clone();
        let mut post_content = item.post_content.clone();
        if item_type != "custom" {
            if post_title == original_title {
                post_title.clear();
            }
            if post_title.is_empty() && post_content.is_empty() {
                post_content = " ".to_string();
            }
        }

        let position = if item.menu_order == 0 {
            next_nav_menu_position(ctx, menu_id)?
        } else {
            item.menu_order
        };

        let status = if item.status == "publish" {
            "publish"
        } else {
            "draft"
        };

        let synthetic = WxrPost {
            post_title,
            guid: String::new(),
            post_author: String::new(),
            post_content,
            post_excerpt: item.post_excerpt.clone(),
            post_id: 0, // wp_update_nav_menu_item sets ID = 0 (auto-increment).
            post_date: String::new(),
            post_date_gmt: String::new(),
            comment_status: String::new(),
            ping_status: "0".to_string(),
            post_name: String::new(),
            status: status.to_string(),
            post_parent: original_parent,
            menu_order: position,
            post_type: "nav_menu_item".to_string(),
            post_password: String::new(),
            is_sticky: 0,
            attachment_url: None,
            terms: Vec::new(),
            postmeta: Vec::new(),
            comments: Vec::new(),
        };
        let nav_type = registry::post_type(b"nav_menu_item").expect("nav_menu_item post type");
        let Ok(menu_item_db_id) = self.insert_post(
            ctx,
            &synthetic,
            nav_type,
            self.options.current_user_id,
            original_parent,
            b"",
        )?
        else {
            return Ok(());
        };
        let _ = &mut original_parent;

        self.set_object_terms(ctx, menu_item_db_id, &[menu_id], "nav_menu", false)?;

        let (final_object_id, final_object) = if item_type == "custom" {
            (menu_item_db_id, "custom")
        } else {
            (object_id, item_object)
        };
        let final_parent_id = if menu_parent_id == menu_item_db_id {
            0
        } else {
            menu_parent_id
        };

        let classes_array = {
            let mut arr = PhpArray::new();
            for (i, part) in classes_str.split(' ').enumerate() {
                arr.insert(
                    Key::Int(i as i64),
                    Value::String(sanitize_html_class(part.as_bytes())),
                );
            }
            Value::Array(arr)
        };
        let xfn_str = item_xfn
            .split(' ')
            .map(|p| String::from_utf8_lossy(&sanitize_html_class(p.as_bytes())).into_owned())
            .collect::<Vec<_>>()
            .join(" ");
        let sanitized_url = sanitize_url(ctx, Value::String(final_url), Value::Null)
            .map_err(|e| ImportError::Database(e.to_string()))?;
        let sanitized_url = value_to_bytes(&sanitized_url);

        update_post_meta_val(
            ctx,
            menu_item_db_id,
            b"_menu_item_type",
            &Value::String(sanitize_key(item_type.as_bytes())),
        )?;
        update_post_meta_val(
            ctx,
            menu_item_db_id,
            b"_menu_item_menu_item_parent",
            &Value::String(final_parent_id.to_string().into_bytes()),
        )?;
        update_post_meta_val(
            ctx,
            menu_item_db_id,
            b"_menu_item_object_id",
            &Value::String(final_object_id.to_string().into_bytes()),
        )?;
        update_post_meta_val(
            ctx,
            menu_item_db_id,
            b"_menu_item_object",
            &Value::String(sanitize_key(final_object.as_bytes())),
        )?;
        update_post_meta_val(
            ctx,
            menu_item_db_id,
            b"_menu_item_target",
            &Value::String(sanitize_key(item_target.as_bytes())),
        )?;
        update_post_meta_val(ctx, menu_item_db_id, b"_menu_item_classes", &classes_array)?;
        update_post_meta_val(
            ctx,
            menu_item_db_id,
            b"_menu_item_xfn",
            &Value::String(xfn_str.into_bytes()),
        )?;
        update_post_meta_val(
            ctx,
            menu_item_db_id,
            b"_menu_item_url",
            &Value::String(sanitized_url),
        )?;

        self.processed_menu_items
            .insert(item.post_id, menu_item_db_id);
        Ok(())
    }

    /// `WP_Import::backfill_parents()`.
    fn backfill_parents(&mut self, ctx: &mut Ctx) -> Result<()> {
        for (child_id, parent_id) in std::mem::take(&mut self.post_orphans) {
            if let (Some(&local_child), Some(&local_parent)) = (
                self.processed_posts.get(&child_id),
                self.processed_posts.get(&parent_id),
            ) {
                ctx.update_rows(
                    "posts",
                    &[("post_parent", Field::Int(local_parent))],
                    &[("ID", Field::Int(local_child))],
                )
                .map_err(|e| ImportError::Database(e.to_string()))?;
            }
        }

        let missing = std::mem::take(&mut self.missing_menu_items);
        for item in &missing {
            self.process_menu_item(ctx, item, false)?;
        }

        for (child_id, parent_id) in std::mem::take(&mut self.menu_item_orphans) {
            if let (Some(&local_child), Some(&local_parent)) = (
                self.processed_menu_items.get(&child_id),
                self.processed_menu_items.get(&parent_id),
            ) {
                update_post_meta_val(
                    ctx,
                    local_child,
                    b"_menu_item_menu_item_parent",
                    &Value::Int(local_parent),
                )?;
            }
        }
        Ok(())
    }

    /// `WP_Import::remap_featured_images()`.
    fn remap_featured_images(&mut self, ctx: &mut Ctx) -> Result<()> {
        for (post_id, old_thumb_id) in std::mem::take(&mut self.featured_images) {
            if let Some(&new_id) = self.processed_posts.get(&old_thumb_id)
                && new_id != old_thumb_id
            {
                update_post_meta_val(ctx, post_id, b"_thumbnail_id", &Value::Int(new_id))?;
            }
        }
        Ok(())
    }

    /// `WP_Import::import_end()`: flush cache, rebuild `{tax}_children`
    /// hierarchies, and update deferred term and comment counts.
    fn import_end(&mut self, ctx: &mut Ctx) -> Result<()> {
        ctx.cache.flush();

        // Rebuild term hierarchies for every registered taxonomy.
        for tax in registry::TAXONOMIES {
            let opt_name = format!("{}_children", tax.name);
            let _ = wprs_options::delete(ctx, &opt_name);
            if tax.hierarchical {
                rebuild_term_hierarchy(ctx, tax.name)?;
            }
        }

        // Deferred term counts (`wp_defer_term_counting( false )`).
        let deferred_terms = std::mem::take(&mut self.deferred_terms);
        for (tax_name, tt_ids) in deferred_terms {
            if let Some(tax) = registry::taxonomy(tax_name.as_bytes()) {
                for tt_id in tt_ids {
                    update_term_count_now(ctx, tax, tt_id)?;
                }
            }
        }

        // Deferred comment counts (`wp_defer_comment_counting( false )`).
        let deferred_comments = std::mem::take(&mut self.deferred_comments);
        for post_id in deferred_comments {
            update_comment_count_now(ctx, post_id)?;
        }

        ctx.cache.flush();
        Ok(())
    }

    /// `wp_set_object_terms()` with deferred term counting.
    fn set_object_terms(
        &mut self,
        ctx: &mut Ctx,
        object_id: i64,
        term_ids: &[i64],
        taxonomy: &str,
        append: bool,
    ) -> Result<()> {
        let prefix = ctx.table_prefix();
        let mut new_tt_ids: Vec<i64> = Vec::new();
        for &term_id in term_ids {
            if term_id <= 0 {
                continue;
            }
            let rows = ctx
                .query_column(&format!(
                    "SELECT term_taxonomy_id FROM {prefix}term_taxonomy WHERE term_id = {term_id} AND taxonomy = {} LIMIT 1",
                    sql_quote(taxonomy.as_bytes())
                ))
                .map_err(|e| ImportError::Database(e.to_string()))?;
            if let Some(first) = rows.first() {
                let tt_id = parse_int(first);
                if tt_id > 0 && !new_tt_ids.contains(&tt_id) {
                    new_tt_ids.push(tt_id);
                }
            }
        }

        let old_tt_ids: Vec<i64> = ctx
            .query_column(&format!(
                "SELECT tr.term_taxonomy_id FROM {prefix}term_relationships AS tr INNER JOIN {prefix}term_taxonomy AS tt ON tr.term_taxonomy_id = tt.term_taxonomy_id WHERE tr.object_id = {object_id} AND tt.taxonomy = {}",
                sql_quote(taxonomy.as_bytes())
            ))
            .map_err(|e| ImportError::Database(e.to_string()))?
            .into_iter()
            .map(|b| parse_int(&b))
            .collect();

        let entry = self.deferred_terms.entry(taxonomy.to_string()).or_default();

        for &tt_id in &new_tt_ids {
            if !old_tt_ids.contains(&tt_id) {
                ctx.insert_row(
                    "term_relationships",
                    &[
                        ("object_id", Field::Int(object_id)),
                        ("term_taxonomy_id", Field::Int(tt_id)),
                        ("term_order", Field::Int(0)),
                    ],
                )
                .map_err(|e| ImportError::Database(e.to_string()))?;
                entry.insert(tt_id);
            }
        }

        if !append {
            for &old_tt in &old_tt_ids {
                if !new_tt_ids.contains(&old_tt) {
                    ctx.delete_rows(
                        "term_relationships",
                        &[
                            ("object_id", Field::Int(object_id)),
                            ("term_taxonomy_id", Field::Int(old_tt)),
                        ],
                    )
                    .map_err(|e| ImportError::Database(e.to_string()))?;
                    entry.insert(old_tt);
                }
            }
        }
        Ok(())
    }
}

/// `WP_Import::maybe_unserialize()`: if PHP-serialized, unserialize safely and
/// normalize all object class names to `stdClass`, matching PHP's
/// `preg_replace('/O:\d+:"[^"]+":/', 'O:8:"stdClass":', $data)`.
pub fn wxr_maybe_unserialize(bytes: &[u8]) -> Value {
    if is_serialized(bytes, true) {
        normalize_objects_to_stdclass(maybe_unserialize_php(bytes))
    } else {
        Value::String(bytes.to_vec())
    }
}

fn normalize_objects_to_stdclass(value: Value) -> Value {
    match value {
        Value::Array(arr) => {
            let mut out = PhpArray::new();
            for (k, v) in arr.iter() {
                out.insert(k.clone(), normalize_objects_to_stdclass(v.clone()));
            }
            Value::Array(out)
        }
        Value::Object { properties, .. } => {
            let mut out = PhpArray::new();
            for (k, v) in properties.iter() {
                out.insert(k.clone(), normalize_objects_to_stdclass(v.clone()));
            }
            Value::Object {
                class: "stdClass".to_string(),
                properties: out,
            }
        }
        scalar => scalar,
    }
}

fn value_to_bytes(value: &Value) -> Vec<u8> {
    match value {
        Value::Null | Value::Bool(false) => Vec::new(),
        Value::Bool(true) => b"1".to_vec(),
        Value::Int(n) => n.to_string().into_bytes(),
        Value::Float(f) => wprs_php::storage::php_float_string(*f).into_bytes(),
        Value::String(bytes) => bytes.clone(),
        Value::Array(_) => b"Array".to_vec(),
        Value::Object { .. } => Vec::new(),
    }
}

fn add_meta_row(
    ctx: &mut Ctx,
    table: &str,
    id_col: &str,
    object_id: i64,
    key: &[u8],
    value: &Value,
) -> Result<()> {
    let encoded = encode_stored(value).map_err(|e| ImportError::Database(e.to_string()))?;
    ctx.insert_row(
        table,
        &[
            (id_col, Field::Int(object_id)),
            ("meta_key", Field::Text(key.to_vec())),
            ("meta_value", Field::Text(encoded)),
        ],
    )
    .map_err(|e| ImportError::Database(e.to_string()))?;
    Ok(())
}

fn update_post_meta_val(ctx: &mut Ctx, post_id: i64, key: &[u8], value: &Value) -> Result<()> {
    let prefix = ctx.table_prefix();
    let encoded = encode_stored(value).map_err(|e| ImportError::Database(e.to_string()))?;
    let existing = ctx
        .query_column(&format!(
            "SELECT meta_id FROM {prefix}postmeta WHERE post_id = {post_id} AND meta_key = {} ORDER BY meta_id ASC",
            sql_quote(key)
        ))
        .map_err(|e| ImportError::Database(e.to_string()))?;
    if existing.is_empty() {
        ctx.insert_row(
            "postmeta",
            &[
                ("post_id", Field::Int(post_id)),
                ("meta_key", Field::Text(key.to_vec())),
                ("meta_value", Field::Text(encoded)),
            ],
        )
        .map_err(|e| ImportError::Database(e.to_string()))?;
    } else {
        ctx.update_rows(
            "postmeta",
            &[("meta_value", Field::Text(encoded))],
            &[
                ("post_id", Field::Int(post_id)),
                ("meta_key", Field::Text(key.to_vec())),
            ],
        )
        .map_err(|e| ImportError::Database(e.to_string()))?;
    }
    Ok(())
}

fn user_exists(ctx: &mut Ctx, user_id: u64) -> Result<bool> {
    let prefix = ctx.table_prefix();
    let rows = ctx
        .query_column(&format!(
            "SELECT ID FROM {prefix}users WHERE ID = {user_id} LIMIT 1"
        ))
        .map_err(|e| ImportError::Database(e.to_string()))?;
    Ok(!rows.is_empty())
}

fn post_id_exists(ctx: &mut Ctx, id: i64) -> Result<bool> {
    let prefix = ctx.table_prefix();
    let rows = ctx
        .query_column(&format!(
            "SELECT ID FROM {prefix}posts WHERE ID = {id} LIMIT 1"
        ))
        .map_err(|e| ImportError::Database(e.to_string()))?;
    Ok(!rows.is_empty())
}

fn get_post_type(ctx: &mut Ctx, id: i64) -> Result<Option<Vec<u8>>> {
    let prefix = ctx.table_prefix();
    let rows = ctx
        .query_column(&format!(
            "SELECT post_type FROM {prefix}posts WHERE ID = {id} LIMIT 1"
        ))
        .map_err(|e| ImportError::Database(e.to_string()))?;
    Ok(rows.into_iter().next())
}

/// `wp-admin/includes/post.php::post_exists()`.
fn post_exists(
    ctx: &mut Ctx,
    title: &[u8],
    content: &[u8],
    date: &[u8],
    post_type: &[u8],
) -> Result<i64> {
    let prefix = ctx.table_prefix();
    let mut clauses = Vec::new();
    if !php_empty(date) {
        clauses.push(format!("post_date = {}", sql_quote(date)));
    }
    if !php_empty(title) {
        let sanitized_title = php_trim(&convert_invalid_entities(title)).to_vec();
        clauses.push(format!("post_title = {}", sql_quote(&sanitized_title)));
    }
    if !php_empty(content) {
        let sanitized_content = convert_invalid_entities(content);
        clauses.push(format!("post_content = {}", sql_quote(&sanitized_content)));
    }
    if !php_empty(post_type) {
        clauses.push(format!("post_type = {}", sql_quote(post_type)));
    }
    if clauses.is_empty() {
        return Ok(0);
    }
    let sql = format!(
        "SELECT ID FROM {prefix}posts WHERE {} LIMIT 1",
        clauses.join(" AND ")
    );
    let rows = ctx
        .query_column(&sql)
        .map_err(|e| ImportError::Database(e.to_string()))?;
    Ok(rows.first().map_or(0, |b| parse_int(b)))
}

/// `wp-admin/includes/comment.php::comment_exists()`.
fn comment_exists(ctx: &mut Ctx, author: &[u8], date: &[u8]) -> Result<bool> {
    let prefix = ctx.table_prefix();
    let rows = ctx
        .query_column(&format!(
            "SELECT comment_post_ID FROM {prefix}comments WHERE comment_author = {} AND comment_date = {} LIMIT 1",
            sql_quote(author),
            sql_quote(date)
        ))
        .map_err(|e| ImportError::Database(e.to_string()))?;
    Ok(!rows.is_empty())
}

/// `wp-includes/taxonomy.php::term_exists()` for string slug/name in a taxonomy.
fn term_exists(
    ctx: &mut Ctx,
    term: &[u8],
    taxonomy: &str,
    parent: Option<i64>,
) -> Result<Option<(i64, i64)>> {
    let trimmed = php_trim(term);
    if trimmed.is_empty() {
        return Ok(None);
    }
    let prefix = ctx.table_prefix();
    let tax_sql = sql_quote(taxonomy.as_bytes());
    let parent_sql = match parent {
        Some(p) => format!(" AND tt.parent = {p}"),
        None => String::new(),
    };
    let slug = sanitize_title::<_, std::convert::Infallible>(ctx, trimmed, b"")
        .map_err(|e| ImportError::Database(e.to_string()))?;

    let by_slug = ctx
        .query_rows(&format!(
            "SELECT t.term_id, tt.term_taxonomy_id FROM {prefix}terms AS t INNER JOIN {prefix}term_taxonomy AS tt ON t.term_id = tt.term_id WHERE tt.taxonomy = {tax_sql} AND t.slug = {}{parent_sql} ORDER BY t.term_id ASC LIMIT 1",
            sql_quote(&slug)
        ))
        .map_err(|e| ImportError::Database(e.to_string()))?;
    if let Some(row) = by_slug.first() {
        return Ok(Some((
            parse_int(&row_field(row, "term_id")),
            parse_int(&row_field(row, "term_taxonomy_id")),
        )));
    }

    let by_name = ctx
        .query_rows(&format!(
            "SELECT t.term_id, tt.term_taxonomy_id FROM {prefix}terms AS t INNER JOIN {prefix}term_taxonomy AS tt ON t.term_id = tt.term_id WHERE tt.taxonomy = {tax_sql} AND t.name = {}{parent_sql} ORDER BY t.term_id ASC LIMIT 1",
            sql_quote(trimmed)
        ))
        .map_err(|e| ImportError::Database(e.to_string()))?;
    if let Some(row) = by_name.first() {
        return Ok(Some((
            parse_int(&row_field(row, "term_id")),
            parse_int(&row_field(row, "term_taxonomy_id")),
        )));
    }
    Ok(None)
}

/// `wp-includes/taxonomy.php::wp_insert_term()` supporting all registered taxonomies.
fn insert_term(
    ctx: &mut Ctx,
    taxonomy: &str,
    raw_name: &[u8],
    raw_slug: &[u8],
    raw_description: &[u8],
    parent: i64,
) -> Result<std::result::Result<(i64, i64), String>> {
    let Some(tax) = registry::taxonomy(taxonomy.as_bytes()) else {
        return Ok(Err("Invalid taxonomy.".into()));
    };
    if php_trim(raw_name).is_empty() {
        return Ok(Err("A name is required for this term.".into()));
    }
    let parent = parent.max(0);
    if parent > 0 && !term_id_exists(ctx, parent)? {
        return Ok(Err("Parent term does not exist.".into()));
    }

    // sanitize_term_field( 'name', ..., 'db' ) with unfiltered_html active:
    // sanitize_text_field -> _wp_specialchars.
    let name = match sanitize_text_field(ctx, Value::String(raw_name.to_vec()))
        .map_err(|e| ImportError::Database(e.to_string()))?
    {
        Value::String(s) => specialchars(ctx, &s, &Value::Int(0), &Value::Bool(false), false)
            .map_err(|e| ImportError::Database(e.to_string()))?,
        _ => Vec::new(),
    };
    if name.is_empty() {
        return Ok(Err("Invalid term name.".into()));
    }
    let description = raw_description.to_vec();

    let slug_arg = sanitize_title::<_, std::convert::Infallible>(ctx, raw_slug, b"")
        .map_err(|e| ImportError::Database(e.to_string()))?;
    let slug_provided = !slug_arg.is_empty() && slug_arg != b"0";
    let base_slug = if slug_provided {
        slug_arg
    } else {
        sanitize_title::<_, std::convert::Infallible>(ctx, &name, b"")
            .map_err(|e| ImportError::Database(e.to_string()))?
    };

    let prefix = ctx.table_prefix();
    let tax_sql = sql_quote(taxonomy.as_bytes());
    let name_matches = ctx
        .query_rows(&format!(
            "SELECT t.term_id, t.name, t.slug FROM {prefix}terms AS t INNER JOIN {prefix}term_taxonomy AS tt ON t.term_id = tt.term_id WHERE tt.taxonomy = {tax_sql} AND t.name = {} AND tt.parent = {parent} ORDER BY t.name ASC",
            sql_quote(&name)
        ))
        .map_err(|e| ImportError::Database(e.to_string()))?;
    if let Some(m) = name_matches
        .iter()
        .find(|row| row_field(row, "name").eq_ignore_ascii_case(&name))
    {
        let slug_match = term_by_slug(ctx, taxonomy, &base_slug)?;
        if !slug_provided || row_field(m, "slug") == base_slug || slug_match.is_some() {
            if !tax.hierarchical {
                return Ok(Err(
                    "A term with the name provided already exists in this taxonomy.".into(),
                ));
            }
            if (!slug_provided || row_field(m, "slug") == base_slug) && row_field(m, "name") == name
            {
                return Ok(Err(
                    "A term with the name provided already exists with this parent.".into(),
                ));
            }
        }
    }

    let slug = unique_term_slug(ctx, tax, base_slug, parent)?;
    let term_id = ctx
        .insert_row(
            "terms",
            &[
                ("name", Field::Text(name)),
                ("slug", Field::Text(slug.clone())),
                ("term_group", Field::Int(0)),
            ],
        )
        .map_err(|e| ImportError::Database(e.to_string()))? as i64;
    if slug.is_empty() {
        ctx.update_rows(
            "terms",
            &[("slug", Field::Text(term_id.to_string().into_bytes()))],
            &[("term_id", Field::Int(term_id))],
        )
        .map_err(|e| ImportError::Database(e.to_string()))?;
    }
    let tt_id = ctx
        .insert_row(
            "term_taxonomy",
            &[
                ("term_id", Field::Int(term_id)),
                ("taxonomy", Field::text(taxonomy)),
                ("description", Field::Text(description)),
                ("parent", Field::Int(parent)),
                ("count", Field::Int(0)),
            ],
        )
        .map_err(|e| ImportError::Database(e.to_string()))? as i64;
    Ok(Ok((term_id, tt_id)))
}

fn term_id_exists(ctx: &mut Ctx, term_id: i64) -> Result<bool> {
    let prefix = ctx.table_prefix();
    let rows = ctx
        .query_column(&format!(
            "SELECT term_id FROM {prefix}terms WHERE term_id = {term_id} LIMIT 1"
        ))
        .map_err(|e| ImportError::Database(e.to_string()))?;
    Ok(!rows.is_empty())
}

fn term_by_slug(ctx: &mut Ctx, taxonomy: &str, slug: &[u8]) -> Result<Option<i64>> {
    if slug.is_empty() {
        return Ok(None);
    }
    let prefix = ctx.table_prefix();
    let rows = ctx
        .query_column(&format!(
            "SELECT t.term_id FROM {prefix}terms AS t INNER JOIN {prefix}term_taxonomy AS tt ON t.term_id = tt.term_id WHERE tt.taxonomy = {} AND t.slug = {} LIMIT 1",
            sql_quote(taxonomy.as_bytes()),
            sql_quote(slug)
        ))
        .map_err(|e| ImportError::Database(e.to_string()))?;
    Ok(rows.first().map(|b| parse_int(b)))
}

/// `wp-includes/taxonomy.php::wp_unique_term_slug()`.
fn unique_term_slug(
    ctx: &mut Ctx,
    tax: &'static Taxonomy,
    slug: Vec<u8>,
    parent: i64,
) -> Result<Vec<u8>> {
    if slug.is_empty() {
        return Ok(slug);
    }
    let slug_exists_any = |ctx: &mut Ctx, candidate: &[u8]| -> Result<bool> {
        let prefix = ctx.table_prefix();
        let rows = ctx
            .query_column(&format!(
                "SELECT term_id FROM {prefix}terms WHERE slug = {} LIMIT 1",
                sql_quote(candidate)
            ))
            .map_err(|e| ImportError::Database(e.to_string()))?;
        Ok(!rows.is_empty())
    };
    let slug_exists_in_tax = |ctx: &mut Ctx, candidate: &[u8]| -> Result<bool> {
        Ok(term_by_slug(ctx, tax.name, candidate)?.is_some())
    };

    let needs_suffix = if tax.hierarchical {
        // Hierarchical taxonomies allow duplicate slugs across taxonomies,
        // or try appending parent slugs when colliding in the same taxonomy.
        slug_exists_in_tax(ctx, &slug)?
    } else {
        slug_exists_in_tax(ctx, &slug)?
    };
    if !needs_suffix && !slug_exists_any(ctx, &slug)? {
        return Ok(slug);
    }
    // If slug is unique in this taxonomy and doesn't collide globally, it's already ok.
    if !needs_suffix {
        // WordPress checks `get_term_by('slug', $slug, $taxonomy)` first, then
        // `SELECT slug FROM wp_terms WHERE slug = %s` only when `needs_suffix` is true.
        return Ok(slug);
    }

    // For hierarchical taxonomies with a parent, WordPress first tries `slug-parentslug`.
    let mut candidate = slug.clone();
    if tax.hierarchical && parent > 0 {
        let mut cur_parent = parent;
        let prefix = ctx.table_prefix();
        while cur_parent > 0 {
            let rows = ctx
                .query_rows(&format!(
                    "SELECT t.slug, tt.parent FROM {prefix}terms AS t INNER JOIN {prefix}term_taxonomy AS tt ON t.term_id = tt.term_id WHERE t.term_id = {cur_parent} AND tt.taxonomy = {} LIMIT 1",
                    sql_quote(tax.name.as_bytes())
                ))
                .map_err(|e| ImportError::Database(e.to_string()))?;
            let Some(row) = rows.first() else {
                break;
            };
            let parent_slug = row_field(row, "slug");
            if !parent_slug.is_empty() {
                candidate.push(b'-');
                candidate.extend_from_slice(&parent_slug);
                if !slug_exists_in_tax(ctx, &candidate)? {
                    return Ok(candidate);
                }
            }
            cur_parent = parse_int(&row_field(row, "parent"));
        }
    }

    let mut suffix = 2u64;
    loop {
        let mut alt = slug.clone();
        alt.push(b'-');
        alt.extend_from_slice(suffix.to_string().as_bytes());
        if !slug_exists_in_tax(ctx, &alt)? {
            return Ok(alt);
        }
        suffix += 1;
    }
}

/// `wp-includes/post.php::wp_unique_post_slug()`.
fn unique_post_slug(
    ctx: &mut Ctx,
    slug: Vec<u8>,
    post_id: i64,
    status: &[u8],
    ty: &'static PostType,
    parent: i64,
) -> Result<Vec<u8>> {
    if slug.is_empty() || matches!(status, b"draft" | b"pending" | b"auto-draft") {
        return Ok(slug);
    }
    let prefix = ctx.table_prefix();
    let feeds: [&[u8]; 5] = [b"feed", b"rdf", b"rss", b"rss2", b"atom"];

    let check = |ctx: &mut Ctx, candidate: &[u8]| -> Result<bool> {
        let sql = if ty.name == "attachment" {
            format!(
                "SELECT post_name FROM {prefix}posts WHERE post_name = {} AND ID != {post_id} LIMIT 1",
                sql_quote(candidate)
            )
        } else if ty.hierarchical {
            format!(
                "SELECT post_name FROM {prefix}posts WHERE post_name = {} AND post_type IN ({}, 'attachment') AND ID != {post_id} AND post_parent = {parent} LIMIT 1",
                sql_quote(candidate),
                sql_quote(ty.name.as_bytes())
            )
        } else {
            format!(
                "SELECT post_name FROM {prefix}posts WHERE post_name = {} AND post_type = {} AND ID != {post_id} LIMIT 1",
                sql_quote(candidate),
                sql_quote(ty.name.as_bytes())
            )
        };
        Ok(ctx
            .query_column(&sql)
            .map_err(|e| ImportError::Database(e.to_string()))?
            .first()
            .is_some_and(|found| !found.is_empty() && found != b"0"))
    };

    let taken = check(ctx, &slug)?;
    let bad = if ty.hierarchical {
        let rest = slug.strip_prefix(b"page").unwrap_or(&slug);
        !rest.is_empty() && rest.iter().all(u8::is_ascii_digit)
    } else {
        false
    };
    if !(taken || feeds.contains(&slug.as_slice()) || slug == b"embed" || bad) {
        return Ok(slug);
    }

    let mut suffix = 2u64;
    loop {
        let suffix_text = suffix.to_string();
        let limit = 200usize.saturating_sub(suffix_text.len() + 1);
        let mut base = truncate_slug_utf8(&slug, limit);
        if slug.len() > limit {
            while base.last() == Some(&b'-') {
                base.pop();
            }
        }
        base.push(b'-');
        base.extend_from_slice(suffix_text.as_bytes());
        if !check(ctx, &base)? {
            return Ok(base);
        }
        suffix += 1;
    }
}

fn truncate_slug_utf8(slug: &[u8], max_bytes: usize) -> Vec<u8> {
    if slug.len() <= max_bytes {
        return slug.to_vec();
    }
    let mut end = max_bytes;
    while end > 0 && (slug[end] & 0xC0) == 0x80 {
        end -= 1;
    }
    slug[..end].to_vec()
}

fn add_trashed_suffix_to_trashed_posts(ctx: &mut Ctx, slug: &[u8], post_id: i64) -> Result<()> {
    let prefix = ctx.table_prefix();
    let rows = ctx
        .query_column(&format!(
            "SELECT ID FROM {prefix}posts WHERE post_name = {} AND post_status = 'trash' AND ID != {post_id}",
            sql_quote(slug)
        ))
        .map_err(|e| ImportError::Database(e.to_string()))?;
    for id_bytes in rows {
        let tid = parse_int(&id_bytes);
        if tid <= 0 {
            continue;
        }
        let mut new_name = slug.to_vec();
        if !new_name.ends_with(b"__trashed") {
            new_name.extend_from_slice(b"__trashed");
        }
        ctx.update_rows(
            "posts",
            &[("post_name", Field::Text(new_name))],
            &[("ID", Field::Int(tid))],
        )
        .map_err(|e| ImportError::Database(e.to_string()))?;
    }
    Ok(())
}

/// `wp-includes/post.php::stick_post()`.
fn stick_post(ctx: &mut Ctx, post_id: i64) -> Result<()> {
    let current = wprs_options::get(ctx, "sticky_posts", None)
        .map_err(|e| ImportError::Database(e.to_string()))?;
    let mut stickies: Vec<i64> = match current {
        Value::Array(arr) => {
            let mut seen = Vec::new();
            for (_, v) in arr.iter() {
                let id = v.to_int();
                if !seen.contains(&id) {
                    seen.push(id);
                }
            }
            seen
        }
        _ => Vec::new(),
    };
    if !stickies.contains(&post_id) {
        stickies.push(post_id);
        let mut arr = PhpArray::new();
        for (i, id) in stickies.into_iter().enumerate() {
            arr.insert(Key::Int(i as i64), Value::Int(id));
        }
        wprs_options::update(ctx, "sticky_posts", Value::Array(arr), &Value::Null)
            .map_err(|e| ImportError::Database(e.to_string()))?;
    }
    Ok(())
}

/// `wp-includes/taxonomy.php::_get_term_hierarchy()`.
fn rebuild_term_hierarchy(ctx: &mut Ctx, taxonomy: &str) -> Result<()> {
    let prefix = ctx.table_prefix();
    let rows = ctx
        .query_rows(&format!(
            "SELECT t.term_id, tt.parent FROM {prefix}terms AS t INNER JOIN {prefix}term_taxonomy AS tt ON t.term_id = tt.term_id WHERE tt.taxonomy = {} ORDER BY t.term_id ASC",
            sql_quote(taxonomy.as_bytes())
        ))
        .map_err(|e| ImportError::Database(e.to_string()))?;
    let mut map: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
    for row in rows {
        let term_id = parse_int(&row_field(&row, "term_id"));
        let parent = parse_int(&row_field(&row, "parent"));
        if parent > 0 {
            map.entry(parent).or_default().push(term_id);
        }
    }
    let mut arr = PhpArray::new();
    for (parent, children) in map {
        let mut child_arr = PhpArray::new();
        for (i, cid) in children.into_iter().enumerate() {
            child_arr.insert(Key::Int(i as i64), Value::Int(cid));
        }
        arr.insert(Key::Int(parent), Value::Array(child_arr));
    }
    let opt_name = format!("{taxonomy}_children");
    wprs_options::update(ctx, &opt_name, Value::Array(arr), &Value::Null)
        .map_err(|e| ImportError::Database(e.to_string()))?;
    Ok(())
}

/// `_update_post_term_count()` / `_update_generic_term_count()`.
fn update_term_count_now(ctx: &mut Ctx, tax: &'static Taxonomy, tt_id: i64) -> Result<()> {
    let prefix = ctx.table_prefix();
    let count = if tax.name == "link_category" || tax.object_type.is_empty() {
        ctx.query_column(&format!(
            "SELECT COUNT(*) FROM {prefix}term_relationships WHERE term_taxonomy_id = {tt_id}"
        ))
        .map_err(|e| ImportError::Database(e.to_string()))?
        .first()
        .map_or(0, |b| parse_int(b))
    } else {
        let types_sql = tax
            .object_type
            .iter()
            .map(|t| sql_quote(t.as_bytes()))
            .collect::<Vec<_>>()
            .join(", ");
        ctx.query_column(&format!(
            "SELECT COUNT(*) FROM {prefix}term_relationships AS tr INNER JOIN {prefix}posts AS p ON p.ID = tr.object_id WHERE p.post_status = 'publish' AND p.post_type IN ({types_sql}) AND tr.term_taxonomy_id = {tt_id}"
        ))
        .map_err(|e| ImportError::Database(e.to_string()))?
        .first()
        .map_or(0, |b| parse_int(b))
    };
    ctx.update_rows(
        "term_taxonomy",
        &[("count", Field::Int(count))],
        &[("term_taxonomy_id", Field::Int(tt_id))],
    )
    .map_err(|e| ImportError::Database(e.to_string()))?;
    Ok(())
}

/// `wp-includes/comment.php::wp_update_comment_count_now()`.
fn update_comment_count_now(ctx: &mut Ctx, post_id: i64) -> Result<()> {
    let prefix = ctx.table_prefix();
    let count = ctx
        .query_column(&format!(
            "SELECT COUNT(*) FROM {prefix}comments WHERE comment_post_ID = {post_id} AND comment_approved = '1' AND comment_type NOT IN ('note', 'reaction')"
        ))
        .map_err(|e| ImportError::Database(e.to_string()))?
        .first()
        .map_or(0, |b| parse_int(b));
    ctx.update_rows(
        "posts",
        &[("comment_count", Field::Int(count))],
        &[("ID", Field::Int(post_id))],
    )
    .map_err(|e| ImportError::Database(e.to_string()))?;
    Ok(())
}

type DatePairResult = std::result::Result<(Vec<u8>, Vec<u8>), String>;

fn resolve_post_dates(
    ctx: &mut Ctx,
    date_arg: &[u8],
    gmt_arg: &[u8],
    status: &[u8],
    now: i64,
) -> Result<DatePairResult> {
    let date_empty = date_arg.is_empty() || date_arg == ZERO_DATE;
    let gmt_empty = gmt_arg.is_empty() || gmt_arg == ZERO_DATE;
    let post_date = if date_empty {
        if gmt_empty {
            site_time(ctx, now)?
        } else {
            match wprs_php::date::parse_mysql_gmt(gmt_arg) {
                Some(ts) => site_time(ctx, ts)?,
                None => return Ok(Err("Invalid date.".into())),
            }
        }
    } else {
        if !is_valid_mysql_datetime(date_arg) {
            return Ok(Err("Invalid date.".into()));
        }
        date_arg.to_vec()
    };

    let post_date_gmt = if gmt_empty {
        if matches!(status, b"draft" | b"pending" | b"auto-draft") {
            ZERO_DATE.to_vec()
        } else {
            gmt_from_date(ctx, &post_date)?
        }
    } else {
        gmt_arg.to_vec()
    };
    Ok(Ok((post_date, post_date_gmt)))
}

fn is_valid_mysql_datetime(bytes: &[u8]) -> bool {
    if bytes.len() < 10 {
        return false;
    }
    let Ok(s) = std::str::from_utf8(&bytes[..10]) else {
        return false;
    };
    let parts: Vec<&str> = s.split('-').collect();
    if parts.len() != 3 {
        return false;
    }
    let (Ok(y), Ok(m), Ok(d)) = (
        parts[0].parse::<i32>(),
        parts[1].parse::<u32>(),
        parts[2].parse::<u32>(),
    ) else {
        return false;
    };
    if !(1..=12).contains(&m) || d == 0 {
        return false;
    }
    let max_d = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => return false,
    };
    d <= max_d
}

fn site_time(ctx: &mut Ctx, utc_timestamp: i64) -> Result<Vec<u8>> {
    let tz_str = option_string(ctx, "timezone_string")?;
    let offset_secs = if !tz_str.is_empty() {
        let tz: chrono_tz::Tz = tz_str
            .parse()
            .map_err(|_| ImportError::Unsupported(format!("unknown timezone_string {tz_str}")))?;
        let dt = chrono::DateTime::from_timestamp(utc_timestamp, 0)
            .ok_or_else(|| ImportError::Database("timestamp out of range".into()))?;
        let local = dt.with_timezone(&tz);
        return Ok(local.format("%Y-%m-%d %H:%M:%S").to_string().into_bytes());
    } else {
        let gmt_offset_val = wprs_options::get(ctx, "gmt_offset", None)
            .map_err(|e| ImportError::Database(e.to_string()))?;
        let gmt_offset: f64 = String::from_utf8_lossy(&value_to_bytes(&gmt_offset_val))
            .trim()
            .parse()
            .unwrap_or(0.0);
        (gmt_offset * 3600.0).round() as i64
    };
    Ok(wprs_php::date::gmdate_mysql(utc_timestamp + offset_secs).into_bytes())
}

fn gmt_from_date(ctx: &mut Ctx, local: &[u8]) -> Result<Vec<u8>> {
    let Ok(s) = std::str::from_utf8(local) else {
        return Ok(ZERO_DATE.to_vec());
    };
    let Ok(naive) = chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S") else {
        return Ok(ZERO_DATE.to_vec());
    };
    let tz_str = option_string(ctx, "timezone_string")?;
    if !tz_str.is_empty() {
        let tz: chrono_tz::Tz = tz_str
            .parse()
            .map_err(|_| ImportError::Unsupported(format!("unknown timezone_string {tz_str}")))?;
        use chrono::TimeZone as _;
        let local_dt = match tz.from_local_datetime(&naive) {
            chrono::LocalResult::Single(dt) => dt,
            chrono::LocalResult::Ambiguous(dt, _) => dt,
            chrono::LocalResult::None => {
                // Spring-forward gap: advance 1 hour like PHP DateTime.
                tz.from_local_datetime(&(naive + chrono::Duration::hours(1)))
                    .earliest()
                    .ok_or_else(|| ImportError::Database("unresolvable local datetime".into()))?
            }
        };
        let utc = local_dt.with_timezone(&chrono::Utc);
        return Ok(utc.format("%Y-%m-%d %H:%M:%S").to_string().into_bytes());
    }
    let gmt_offset_val = wprs_options::get(ctx, "gmt_offset", None)
        .map_err(|e| ImportError::Database(e.to_string()))?;
    let gmt_offset: f64 = String::from_utf8_lossy(&value_to_bytes(&gmt_offset_val))
        .trim()
        .parse()
        .unwrap_or(0.0);
    let offset_secs = (gmt_offset * 3600.0).round() as i64;
    let utc_ts = naive.and_utc().timestamp() - offset_secs;
    Ok(wprs_php::date::gmdate_mysql(utc_ts).into_bytes())
}

fn default_comment_status(ctx: &mut Ctx, post_type: &str, pingback: bool) -> Result<Vec<u8>> {
    let supported = if pingback {
        post_type == "post"
    } else {
        matches!(post_type, "post" | "attachment")
    };
    if !supported {
        return Ok(b"closed".to_vec());
    }
    let opt = if pingback {
        "default_ping_status"
    } else {
        "default_comment_status"
    };
    let val = option_string(ctx, opt)?;
    if val.is_empty() {
        Ok(b"closed".to_vec())
    } else {
        Ok(val.into_bytes())
    }
}

fn default_post_guid(ctx: &mut Ctx, post_id: i64, post_type: &str) -> Result<Vec<u8>> {
    let home = option_string(ctx, "home")?;
    let base = home.trim_end_matches('/');
    let url = match post_type {
        "post" | "nav_menu_item" => format!("{base}/?p={post_id}"),
        "page" => format!("{base}/?page_id={post_id}"),
        "attachment" => format!("{base}/?attachment_id={post_id}"),
        other => format!("{base}/?post_type={other}&p={post_id}"),
    };
    Ok(url.into_bytes())
}

fn get_term_parent_and_name(ctx: &mut Ctx, term_id: i64, taxonomy: &str) -> Result<(i64, String)> {
    let prefix = ctx.table_prefix();
    let rows = ctx
        .query_rows(&format!(
            "SELECT t.name, tt.parent FROM {prefix}terms AS t INNER JOIN {prefix}term_taxonomy AS tt ON t.term_id = tt.term_id WHERE t.term_id = {term_id} AND tt.taxonomy = {} LIMIT 1",
            sql_quote(taxonomy.as_bytes())
        ))
        .map_err(|e| ImportError::Database(e.to_string()))?;
    if let Some(row) = rows.first() {
        Ok((
            parse_int(&row_field(row, "parent")),
            String::from_utf8_lossy(&row_field(row, "name")).into_owned(),
        ))
    } else {
        Ok((0, String::new()))
    }
}

fn get_post_parent_and_title(ctx: &mut Ctx, post_id: i64) -> Result<(i64, String)> {
    let prefix = ctx.table_prefix();
    let rows = ctx
        .query_rows(&format!(
            "SELECT post_parent, post_title FROM {prefix}posts WHERE ID = {post_id} LIMIT 1"
        ))
        .map_err(|e| ImportError::Database(e.to_string()))?;
    if let Some(row) = rows.first() {
        Ok((
            parse_int(&row_field(row, "post_parent")),
            String::from_utf8_lossy(&row_field(row, "post_title")).into_owned(),
        ))
    } else {
        Ok((0, String::new()))
    }
}

fn next_nav_menu_position(ctx: &mut Ctx, menu_id: i64) -> Result<i64> {
    let prefix = ctx.table_prefix();
    let rows = ctx
        .query_column(&format!(
            "SELECT p.menu_order FROM {prefix}posts AS p INNER JOIN {prefix}term_relationships AS tr ON p.ID = tr.object_id INNER JOIN {prefix}term_taxonomy AS tt ON tr.term_taxonomy_id = tt.term_taxonomy_id WHERE tt.term_id = {menu_id} AND tt.taxonomy = 'nav_menu' AND p.post_type = 'nav_menu_item' AND p.post_status IN ('publish', 'draft') ORDER BY p.menu_order ASC"
        ))
        .map_err(|e| ImportError::Database(e.to_string()))?;
    if let Some(last) = rows.last() {
        Ok(parse_int(last) + 1)
    } else {
        Ok(1)
    }
}

fn option_string(ctx: &mut Ctx, name: &str) -> Result<String> {
    match wprs_options::get(ctx, name, None).map_err(|e| ImportError::Database(e.to_string()))? {
        Value::String(s) => Ok(String::from_utf8_lossy(&s).into_owned()),
        _ => Ok(String::new()),
    }
}

fn post_type_singular_name(name: &str) -> &'static str {
    match name {
        "post" => "Post",
        "page" => "Page",
        "attachment" => "Media",
        "revision" => "Revision",
        "nav_menu_item" => "Navigation Menu Item",
        "custom_css" => "Custom CSS",
        "customize_changeset" => "Changeset",
        "oembed_cache" => "oEmbed Cache",
        "user_request" => "User Request",
        "wp_block" => "Pattern",
        "wp_template" => "Template",
        "wp_template_part" => "Template Part",
        "wp_global_styles" => "Global Styles",
        "wp_navigation" => "Navigation Menu",
        "wp_font_family" => "Font Family",
        "wp_font_face" => "Font Face",
        _ => "Post",
    }
}

fn sanitize_key(bytes: &[u8]) -> Vec<u8> {
    bytes
        .iter()
        .map(u8::to_ascii_lowercase)
        .filter(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_' || *b == b'-')
        .collect()
}

fn sanitize_html_class(bytes: &[u8]) -> Vec<u8> {
    // Strip `%XX` octets, then keep only `[A-Za-z0-9_-]`.
    let mut stripped = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && bytes[i + 1].is_ascii_hexdigit()
            && bytes[i + 2].is_ascii_hexdigit()
        {
            i += 3;
        } else {
            stripped.push(bytes[i]);
            i += 1;
        }
    }
    stripped
        .into_iter()
        .filter(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
        .collect()
}

fn php_trim(bytes: &[u8]) -> &[u8] {
    let ws = |b: &u8| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0 | 0x0B);
    let start = bytes.iter().position(|b| !ws(b)).unwrap_or(bytes.len());
    let end = bytes.iter().rposition(|b| !ws(b)).map_or(start, |i| i + 1);
    &bytes[start..end]
}

fn php_empty(bytes: &[u8]) -> bool {
    bytes.is_empty() || bytes == b"0"
}

fn parse_int(bytes: &[u8]) -> i64 {
    Value::String(bytes.to_vec()).to_int()
}

fn row_field(row: &Row, col: &str) -> Vec<u8> {
    row.iter()
        .find(|(c, _)| c == col)
        .and_then(|(_, v)| v.clone())
        .unwrap_or_default()
}

fn sql_quote(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() + 2);
    out.push('\'');
    for &b in bytes {
        match b {
            b'\'' => out.push_str("\\'"),
            b'\\' => out.push_str("\\\\"),
            0 => out.push_str("\\0"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            0x1A => out.push_str("\\Z"),
            _ => out.push(b as char),
        }
    }
    out.push('\'');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wxr_maybe_unserialize_converts_objects_to_stdclass() {
        let input = br#"O:6:"Custom":1:{s:3:"foo";s:3:"bar";}"#;
        let val = wxr_maybe_unserialize(input);
        match val {
            Value::Object { class, properties } => {
                assert_eq!(class, "stdClass");
                assert_eq!(
                    properties.get(&Key::String(b"foo".to_vec())),
                    Some(&Value::String(b"bar".to_vec()))
                );
            }
            other => panic!("expected stdClass object, got {other:?}"),
        }
    }

    #[test]
    fn wxr_maybe_unserialize_leaves_plain_strings_untouched() {
        let val = wxr_maybe_unserialize(b"hello world");
        assert_eq!(val, Value::String(b"hello world".to_vec()));
    }

    #[test]
    fn sanitize_html_class_matches_wp() {
        assert_eq!(
            sanitize_html_class(b"menu-item%20foo!bar_1"),
            b"menu-itemfoobar_1"
        );
    }

    #[test]
    fn is_valid_meta_key_blocks_export_and_attachment_backup_meta() {
        let doc = WxrDocument {
            authors: OrderMap::new(),
            posts: Vec::new(),
            categories: Vec::new(),
            tags: Vec::new(),
            terms: Vec::new(),
            base_url: String::new(),
            base_blog_url: String::new(),
            version: "1.2".to_owned(),
        };
        let default_opts = ImportOptions::default();
        let default_imp = ImporterState::new(&default_opts, &doc);
        assert!(!default_imp.is_valid_meta_key("_export_file_name"));
        assert!(!default_imp.is_valid_meta_key("_export_file_path"));
        assert!(!default_imp.is_valid_meta_key("_wp_attachment_backup_sizes"));
        assert!(!default_imp.is_valid_meta_key("_wp_attached_file"));
        assert!(!default_imp.is_valid_meta_key("_wp_attachment_metadata"));
        assert!(default_imp.is_valid_meta_key("custom_safe_key"));

        let with_attach_opts = ImportOptions {
            import_attachment_metadata: true,
            ..ImportOptions::default()
        };
        let with_attach = ImporterState::new(&with_attach_opts, &doc);
        assert!(!with_attach.is_valid_meta_key("_export_file_name"));
        assert!(!with_attach.is_valid_meta_key("_wp_attachment_backup_sizes"));
    }
}
