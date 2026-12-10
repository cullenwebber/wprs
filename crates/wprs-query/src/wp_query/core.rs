//! wp-includes/class-wp-query.php: parse_query, parse_tax_query, parse_search
//! and get_posts for anonymous requests with `fields => all`.
//!
//! Not ported (explicit errors): non-string post_mime_type, `perm` beyond the
//! core types, query caching and `posts_*` filters other than
//! `posts_request`/`the_posts`, which run with their source arguments.
use crate::date_query::{DateQuery, wp_checkdate};
use crate::meta_query::MetaQuery;
use crate::tax_query::{Clause, TaxQuery, parse_id_list};
use crate::{
    QueryContext, QueryError, Row, absint, empty, get, int, is_scalar, isset, key, ne_empty_string,
    php_string, quote, sql_text, text, var_empty,
};
use wprs_hooks::{apply_filters, do_action};
use wprs_model::registry;
use wprs_php::{Key, PhpArray, Value};

macro_rules! flags {
    ($($name:ident),* $(,)?) => {
        #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
        pub struct Flags { $(pub $name: bool),* }
        impl Flags {
            pub fn named(&self) -> Vec<(&'static str, bool)> {
                vec![$((stringify!($name), self.$name)),*]
            }
        }
    };
}
flags!(
    is_single,
    is_preview,
    is_page,
    is_archive,
    is_date,
    is_year,
    is_month,
    is_day,
    is_time,
    is_author,
    is_category,
    is_tag,
    is_tax,
    is_search,
    is_feed,
    is_comment_feed,
    is_trackback,
    is_home,
    is_privacy_policy,
    is_404,
    is_embed,
    is_paged,
    is_admin,
    is_attachment,
    is_singular,
    is_robots,
    is_favicon,
    is_sitemap,
    is_random,
    is_posts_page,
    is_post_type_archive,
);

#[derive(Debug, Clone, Default)]
pub struct WpQuery {
    pub query: PhpArray,
    pub vars: PhpArray,
    pub flags: Flags,
    pub tax_query: TaxQuery,
    /// get_posts' WP_Meta_Query.
    pub meta_query: MetaQuery,
    /// The `date_query` argument's WP_Date_Query, once get_posts built it.
    pub date_query: Option<DateQuery>,
    pub request: Option<String>,
    pub posts: Vec<Row>,
    pub post_count: i64,
    pub found_posts: i64,
    pub max_num_pages: i64,
    pub comments: Vec<i64>,
    pub queried_object_id: Option<i64>,
    /// The queried object parse_query set from `pagename` (get_page_by_path).
    pub queried_post: Option<Row>,
    /// is_main_query() and whether `$_GET['s']` is non-empty (parse_search).
    pub main: bool,
    pub get_s_nonempty: bool,
    /// is_admin(): the query runs inside a wp-admin screen.
    pub admin: bool,
    /// The caller's add_filter( 'wp_allow_query_attachment_by_filename',
    /// '__return_true' ) before this query; get_posts() consumes it, as
    /// remove_all_filters() does.
    pub allow_query_attachment_by_filename: bool,
    query_vars_changed: bool,
    /// Snapshot of `$this->query_vars` as parse_query() and get_posts() last saw it;
    /// `md5( serialize( $this->query_vars ) )` is derived lazily on `query_vars_hash` reads.
    query_vars_snapshot: Option<PhpArray>,
}

fn parse_i64_fast(bytes: &[u8]) -> i64 {
    if !bytes.is_empty()
        && bytes.iter().all(u8::is_ascii_digit)
        && let Ok(s) = std::str::from_utf8(bytes)
        && let Ok(n) = s.parse::<i64>()
    {
        return n;
    }
    Value::String(bytes.to_vec()).to_int()
}

pub fn post_field<'a>(post: &'a Row, name: &str) -> Option<&'a [u8]> {
    post.iter()
        .find(|(n, _)| n == name)
        .and_then(|(_, v)| v.as_deref())
}
pub fn post_id(post: &Row) -> i64 {
    post_field(post, "ID").map_or(0, parse_i64_fast)
}

fn int_field(post: &Row, name: &str) -> i64 {
    post_field(post, name).map_or(0, parse_i64_fast)
}

/// post.php::get_post_status: attachments with the inherit status take
/// their parent's status (or publish); other attachments publish unless
/// private, trashed or auto-drafts.
pub fn get_post_status<C: QueryContext>(ctx: &mut C, post: &Row) -> Result<Vec<u8>, QueryError> {
    if ctx.hooks().has("get_post_status", None, None).to_bool() {
        return Err(QueryError::Unsupported("get_post_status callbacks"));
    }
    post_status_depth(ctx, post, 0)
}

fn post_status_depth<C: QueryContext>(
    ctx: &mut C,
    post: &Row,
    depth: usize,
) -> Result<Vec<u8>, QueryError> {
    if depth > 64 {
        return Err(QueryError::Unsupported(
            "cyclic attachment parents in get_post_status",
        ));
    }
    let status = post_field(post, "post_status").unwrap_or_default().to_vec();
    if post_field(post, "post_type") != Some(b"attachment") {
        return Ok(status);
    }
    if status != b"inherit" {
        return Ok(
            if matches!(status.as_slice(), b"private" | b"trash" | b"auto-draft") {
                status
            } else {
                b"publish".to_vec()
            },
        );
    }
    let parent = int_field(post, "post_parent");
    let parent_row = if parent == 0 || post_id(post) == parent {
        None
    } else {
        crate::cache::get_post(ctx, parent)?
    };
    // Unattached attachments with inherit status are assumed to be published.
    let Some(parent_row) = parent_row else {
        return Ok(b"publish".to_vec());
    };
    let parent_status = post_status_depth(ctx, &parent_row, depth + 1)?;
    if parent_status != b"trash" {
        return Ok(parent_status);
    }
    // Get parent status prior to trashing.
    let stored = crate::cache::get_meta_single(
        ctx,
        crate::cache::MetaGroup::Post,
        parent,
        b"_wp_trash_meta_status",
    )?;
    match stored.map(|v| wprs_php::storage::decode_stored(&v)) {
        None => Ok(b"publish".to_vec()),
        Some(v) if !v.to_bool() => Ok(b"publish".to_vec()),
        Some(Value::String(st)) => Ok(st),
        Some(_) => Err(QueryError::Unsupported("non-string trash status meta")),
    }
}

fn set(vars: &mut PhpArray, name: &str, value: Value) {
    vars.insert(key(name), value);
}
fn s(vars: &PhpArray, name: &str) -> Result<Vec<u8>, QueryError> {
    php_string(get(vars, name))
}
/// PHP loose `$option == $value` for option values against integers.
fn option_eq_int(option: &Value, value: i64) -> bool {
    match option {
        Value::String(text) => match Value::String(text.clone()).numeric_value() {
            Some(n) => n.to_int() == value,
            None => text == value.to_string().as_bytes(),
        },
        Value::Bool(b) => *b == (value != 0),
        Value::Null => value == 0,
        other => other.to_int() == value,
    }
}
fn digits_only(bytes: &[u8], extra: &[u8]) -> Vec<u8> {
    bytes
        .iter()
        .copied()
        .filter(|c| c.is_ascii_digit() || extra.contains(c))
        .collect()
}
fn ptrim(bytes: &[u8]) -> Vec<u8> {
    let strip = |c: &u8| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0 | 0x0b);
    let start = bytes.iter().position(|c| !strip(c)).unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|c| !strip(c))
        .map_or(start, |i| i + 1);
    bytes[start..end].to_vec()
}
fn opt<C: QueryContext>(ctx: &mut C, name: &str) -> Result<Value, QueryError> {
    Ok(wprs_options::get(ctx, name, None)?)
}

impl WpQuery {
    /// The `WP_Query` object hooks receive as `&$this`: a snapshot of its
    /// `query` and `query_vars` (callbacks read `$query->get( ... )`).
    pub fn php_object(&self) -> Value {
        let mut properties = PhpArray::new();
        properties.insert(
            wprs_php::Key::from_bytes(b"query".to_vec()),
            Value::Array(self.query.clone()),
        );
        properties.insert(
            wprs_php::Key::from_bytes(b"query_vars".to_vec()),
            Value::Array(self.vars.clone()),
        );
        Value::Object {
            class: "WP_Query".to_owned(),
            properties,
        }
    }

    fn hash_vars(vars: &PhpArray) -> Option<String> {
        let bytes = wprs_php::storage::php_serialize(&Value::Array(vars.clone())).ok()?;
        Some(wprs_php::functions::md5_hex(&bytes))
    }

    /// `WP_Query::__get( $name )`: only the compat fields are readable.
    pub fn compat_get(&self, name: &[u8]) -> Value {
        match name {
            b"query_vars_hash" => self
                .query_vars_snapshot
                .as_ref()
                .and_then(Self::hash_vars)
                .map_or(Value::Bool(false), |h| Value::String(h.into_bytes())),
            // A query that never parsed still has the property default, true.
            b"query_vars_changed" => {
                Value::Bool(self.query_vars_snapshot.is_none() || self.query_vars_changed)
            }
            _ => Value::Null,
        }
    }

    /// `WP_Query::__isset( $name )`.
    pub fn compat_isset(&self, name: &[u8]) -> bool {
        matches!(name, b"query_vars_hash" | b"query_vars_changed")
    }

    /// `WP_Query::__call( $name, $arguments )`: runs the compat methods
    /// (`init_query_flags`, `parse_tax_query`), `false` for anything else.
    pub fn compat_call<C: QueryContext>(
        &mut self,
        _ctx: &mut C,
        name: &[u8],
    ) -> Result<Value, QueryError> {
        match name {
            b"init_query_flags" => {
                // is_embed is the one flag init_query_flags() leaves alone.
                let is_embed = self.flags.is_embed;
                self.flags = Flags {
                    is_embed,
                    ..Flags::default()
                };
                Ok(Value::Null)
            }
            b"parse_tax_query" => Err(QueryError::Unsupported(
                "WP_Query::__call( 'parse_tax_query' ) takes its argument by reference",
            )),
            _ => Ok(Value::Bool(false)),
        }
    }

    /// `WP_Query::parse_query_vars()`: `$this->parse_query()`.
    pub fn parse_query_vars<C: QueryContext>(&mut self, ctx: &mut C) -> Result<(), QueryError> {
        self.parse_query(ctx)
    }

    /// `WP_Query::is_comments_popup()`: deprecated since 4.5.0.
    pub fn is_comments_popup<C: QueryContext>(&self, ctx: &mut C) -> bool {
        wprs_hooks::deprecated_function(ctx, b"is_comments_popup", b"4.5.0", b"", false);
        false
    }

    /// `WP_Query::lazyload_term_meta( $check, $term_id )`: deprecated since 4.5.0.
    pub fn lazyload_term_meta<C: QueryContext>(&self, ctx: &mut C, check: Value) -> Value {
        wprs_hooks::deprecated_function(ctx, b"WP_Query::lazyload_term_meta", b"4.5.0", b"", false);
        check
    }

    /// `WP_Query::lazyload_comment_meta( $check, $comment_id )`: deprecated since 4.5.0.
    pub fn lazyload_comment_meta<C: QueryContext>(&self, ctx: &mut C, check: Value) -> Value {
        wprs_hooks::deprecated_function(
            ctx,
            b"WP_Query::lazyload_comment_meta",
            b"4.5.0",
            b"",
            false,
        );
        check
    }

    pub fn new_main(get_s_nonempty: bool) -> Self {
        Self {
            main: true,
            get_s_nonempty,
            ..Self::default()
        }
    }

    /// WP_Query::query (init, wp_parse_args, get_posts).
    pub fn query<C: QueryContext>(
        &mut self,
        ctx: &mut C,
        vars: PhpArray,
    ) -> Result<(), QueryError> {
        let (main, get_s, admin) = (self.main, self.get_s_nonempty, self.admin);
        let by_filename = self.allow_query_attachment_by_filename;
        *self = Self {
            main,
            get_s_nonempty: get_s,
            admin,
            allow_query_attachment_by_filename: by_filename,
            query: vars.clone(),
            vars,
            ..Self::default()
        };
        self.get_posts(ctx)
    }

    /// WP_Query::fill_query_vars.
    fn fill_query_vars(vars: &mut PhpArray) {
        for name in [
            "error",
            "m",
            "p",
            "post_parent",
            "subpost",
            "subpost_id",
            "attachment",
            "attachment_id",
            "name",
            "pagename",
            "page_id",
            "second",
            "minute",
            "hour",
            "day",
            "monthnum",
            "year",
            "w",
            "category_name",
            "tag",
            "cat",
            "tag_id",
            "author",
            "author_name",
            "feed",
            "tb",
            "paged",
            "meta_key",
            "meta_value",
            "preview",
            "s",
            "sentence",
            "title",
            "fields",
            "menu_order",
            "embed",
        ] {
            if !isset(vars, name) {
                set(vars, name, text(b""));
            }
        }
        for name in [
            "category__in",
            "category__not_in",
            "category__and",
            "post__in",
            "post__not_in",
            "post_name__in",
            "tag__in",
            "tag__not_in",
            "tag__and",
            "tag_slug__in",
            "tag_slug__and",
            "post_parent__in",
            "post_parent__not_in",
            "author__in",
            "author__not_in",
            "search_columns",
        ] {
            if !isset(vars, name) {
                set(vars, name, Value::Array(PhpArray::new()));
            }
        }
    }

    /// WP_Query::set_404.
    pub fn set_404<C: QueryContext>(&mut self, ctx: &mut C) {
        let is_feed = self.flags.is_feed;
        let is_embed = self.flags.is_embed;
        self.flags = Flags {
            is_404: true,
            is_feed,
            is_embed,
            ..Flags::default()
        };
        do_action(ctx, "set_404", &[]);
    }

    /// WP_Query::parse_query on the current query vars.
    pub(crate) fn parse_query<C: QueryContext>(&mut self, ctx: &mut C) -> Result<(), QueryError> {
        Self::fill_query_vars(&mut self.vars);
        self.query_vars_changed = true;
        let q = &mut self.vars;
        let f = &mut self.flags;
        if !var_empty(q, "robots") {
            f.is_robots = true;
        } else if !var_empty(q, "favicon") {
            f.is_favicon = true;
        } else if !var_empty(q, "sitemap") {
            f.is_sitemap = true;
        }
        if !is_scalar(get(q, "p")) || int(get(q, "p")) < 0 {
            set(q, "p", Value::Int(0));
            set(q, "error", text(b"404"));
        } else {
            let p = int(get(q, "p"));
            set(q, "p", Value::Int(p));
        }
        for name in ["page_id", "year", "monthnum", "day", "w"] {
            let value = if is_scalar(get(q, name)) {
                absint(get(q, name))
            } else {
                0
            };
            set(q, name, Value::Int(value));
        }
        let m = if is_scalar(get(q, "m")) {
            digits_only(&s(q, "m")?, b"")
        } else {
            Vec::new()
        };
        set(q, "m", Value::String(m));
        let paged = if is_scalar(get(q, "paged")) {
            absint(get(q, "paged"))
        } else {
            0
        };
        set(q, "paged", Value::Int(paged));
        match get(q, "cat") {
            Some(Value::Array(_)) => {
                return Err(QueryError::Unsupported("array cat query variable"));
            }
            value => {
                let cat = digits_only(&php_string(value)?, b",-");
                set(q, "cat", Value::String(cat));
            }
        }
        let author = if is_scalar(get(q, "author")) {
            digits_only(&s(q, "author")?, b",-")
        } else {
            Vec::new()
        };
        set(q, "author", Value::String(author));
        for name in ["pagename", "name", "title"] {
            let value = if is_scalar(get(q, name)) {
                ptrim(&s(q, name)?)
            } else {
                Vec::new()
            };
            set(q, name, Value::String(value));
        }
        for name in ["hour", "minute", "second", "menu_order"] {
            let value = get(q, name);
            let value =
                if is_scalar(value) && !matches!(value, Some(Value::String(s)) if s.is_empty()) {
                    Value::Int(absint(value))
                } else {
                    text(b"")
                };
            set(q, name, value);
        }
        if !is_scalar(get(q, "s")) || (!var_empty(q, "s") && s(q, "s")?.len() > 1600) {
            set(q, "s", text(b""));
        }
        for (from, to) in [("subpost", "attachment"), ("subpost_id", "attachment_id")] {
            if is_scalar(get(q, from)) && ne_empty_string(get(q, from)) {
                let value = get(q, from).cloned().unwrap_or(Value::Null);
                set(q, to, value);
            }
        }
        let attachment_id = if is_scalar(get(q, "attachment_id")) {
            absint(get(q, "attachment_id"))
        } else {
            0
        };
        set(q, "attachment_id", Value::Int(attachment_id));

        if ne_empty_string(get(q, "attachment")) || attachment_id != 0 {
            f.is_single = true;
            f.is_attachment = true;
        } else if !s(q, "name")?.is_empty() || int(get(q, "p")) != 0 {
            f.is_single = true;
        } else if !s(q, "pagename")?.is_empty() || int(get(q, "page_id")) != 0 {
            f.is_page = true;
            f.is_single = false;
        } else {
            if self
                .query
                .get(&key("s"))
                .is_some_and(|v| !matches!(v, Value::Null))
            {
                f.is_search = true;
            }
            for name in ["second", "minute", "hour"] {
                if !matches!(get(q, name), Some(Value::String(s)) if s.is_empty()) {
                    f.is_time = true;
                    f.is_date = true;
                }
            }
            let (year, monthnum, day) = (
                int(get(q, "year")),
                int(get(q, "monthnum")),
                int(get(q, "day")),
            );
            if day != 0 && !f.is_date {
                let date = format!("{year:04}-{monthnum:02}-{day:02}");
                if monthnum != 0
                    && year != 0
                    && !wp_checkdate(ctx, monthnum, day, year, date.as_bytes())
                {
                    set(q, "error", text(b"404"));
                } else {
                    f.is_day = true;
                    f.is_date = true;
                }
            }
            if monthnum != 0 && !f.is_date {
                if 12 < monthnum {
                    set(q, "error", text(b"404"));
                } else {
                    f.is_month = true;
                    f.is_date = true;
                }
            }
            if year != 0 && !f.is_date {
                f.is_year = true;
                f.is_date = true;
            }
            let m = s(q, "m")?;
            // `if ( $query_vars['m'] )`: "0" is false.
            if !m.is_empty() && m != b"0" {
                f.is_date = true;
                match m.len() {
                    10.. => f.is_time = true,
                    8..=9 => f.is_day = true,
                    6..=7 => f.is_month = true,
                    _ => f.is_year = true,
                }
            }
            if int(get(q, "w")) != 0 {
                f.is_date = true;
            }
            self.tax_query = parse_tax_query(ctx, q, f.is_singular, self.query_vars_changed)?;
            let f = &mut self.flags;
            for clause in self.tax_query.first_order() {
                if clause.operator != "NOT IN" {
                    match clause.taxonomy.as_str() {
                        "category" => f.is_category = true,
                        "post_tag" => f.is_tag = true,
                        _ => f.is_tax = true,
                    }
                }
            }
            let q = &mut self.vars;
            let author = s(q, "author")?;
            f.is_author = !(author.is_empty() || author == b"0");
            if !s(q, "author_name")?.is_empty() {
                f.is_author = true;
            }
            if let Some(Value::String(post_type)) = get(q, "post_type")
                && !post_type.is_empty()
                && registry::post_type(post_type).is_some_and(|t| t.has_archive)
            {
                f.is_post_type_archive = true;
            }
            if f.is_post_type_archive
                || f.is_date
                || f.is_author
                || f.is_category
                || f.is_tag
                || f.is_tax
            {
                f.is_archive = true;
            }
        }
        let q = &mut self.vars;
        let f = &mut self.flags;
        for (name, flag) in [
            ("feed", &mut f.is_feed),
            ("embed", &mut f.is_embed),
            ("tb", &mut f.is_trackback),
            ("preview", &mut f.is_preview),
        ] {
            if ne_empty_string(get(q, name)) {
                *flag = true;
            }
        }
        if ne_empty_string(get(q, "paged")) && int(get(q, "paged")) > 1 {
            f.is_paged = true;
        }
        if self.admin {
            f.is_admin = true;
        }
        let feed = s(q, "feed")?;
        if feed.windows(9).any(|w| w == b"comments-") {
            let replaced = String::from_utf8_lossy(&feed).replace("comments-", "");
            set(q, "feed", text(replaced.as_bytes()));
            set(q, "withcomments", Value::Int(1));
        }
        f.is_singular = f.is_single || f.is_page || f.is_attachment;
        if f.is_feed
            && (!var_empty(q, "withcomments") || (var_empty(q, "withoutcomments") && f.is_singular))
        {
            f.is_comment_feed = true;
        }
        if !(f.is_singular
            || f.is_archive
            || f.is_search
            || f.is_feed
            || f.is_trackback
            || f.is_404
            || f.is_admin
            || f.is_robots
            || f.is_favicon
            || f.is_sitemap)
        {
            f.is_home = true;
        }
        let show_on_front = opt(ctx, "show_on_front")?;
        let page_on_front = opt(ctx, "page_on_front")?;
        let q = &mut self.vars;
        let f = &mut self.flags;
        // Correct `is_*` for 'page_on_front' and 'page_for_posts'.
        if f.is_home && show_on_front == text(b"page") && page_on_front.to_bool() {
            let mut keys: Vec<Vec<u8>> = Vec::new();
            for (k, v) in self.query.iter() {
                let name = match k {
                    Key::Int(i) => i.to_string().into_bytes(),
                    Key::String(s) => s.clone(),
                };
                // An empty 'pagename' is ignored; 'embed' is always unset.
                if (name == b"pagename" && matches!(v, Value::String(s) if s.is_empty()))
                    || name == b"embed"
                {
                    continue;
                }
                keys.push(name);
            }
            if keys
                .iter()
                .all(|name| matches!(name.as_slice(), b"preview" | b"page" | b"paged" | b"cpage"))
            {
                f.is_page = true;
                f.is_home = false;
                set(q, "page_id", page_on_front.clone());
                // Correct <!--nextpage--> for 'page_on_front'.
                if !var_empty(q, "paged") {
                    let paged = get(q, "paged").cloned().unwrap_or(Value::Null);
                    set(q, "page", paged);
                    q.remove(&key("paged"));
                }
            }
        }
        let pagename = s(q, "pagename")?;
        if !pagename.is_empty() {
            let mut object = crate::wp::get_page_by_path(ctx, &pagename, "page")?;
            if object
                .as_ref()
                .is_some_and(|row| post_field(row, "post_type") == Some(b"attachment"))
            {
                let structure = php_string(Some(&opt(ctx, "permalink_structure")?))?;
                if starts_with_postname_tag(&structure) {
                    // See if we also have a post with the same slug.
                    if let Some(post) = crate::wp::get_page_by_path(ctx, &pagename, "post")? {
                        object = Some(post);
                        self.flags.is_page = false;
                        self.flags.is_single = true;
                    }
                }
            }
            if let Some(row) = object {
                self.queried_object_id = Some(post_id(&row));
                self.queried_post = Some(row);
            }
            if show_on_front == text(b"page")
                && let Some(id) = self.queried_object_id
                && option_eq_int(&opt(ctx, "page_for_posts")?, id)
            {
                let f = &mut self.flags;
                f.is_page = false;
                f.is_home = true;
                f.is_posts_page = true;
            }
            if let Some(id) = self.queried_object_id
                && option_eq_int(&opt(ctx, "wp_page_for_privacy_policy")?, id)
            {
                self.flags.is_privacy_policy = true;
            }
        }
        let q = &mut self.vars;
        let page_id = int(get(q, "page_id"));
        if page_id != 0 {
            let page_for_posts = opt(ctx, "page_for_posts")?;
            let privacy = opt(ctx, "wp_page_for_privacy_policy")?;
            let f = &mut self.flags;
            if show_on_front == text(b"page") && option_eq_int(&page_for_posts, page_id) {
                f.is_page = false;
                f.is_home = true;
                f.is_posts_page = true;
            }
            if option_eq_int(&privacy, page_id) {
                f.is_privacy_policy = true;
            }
        }
        for name in ["post_type", "post_status"] {
            match get(&self.vars, name).cloned().as_ref() {
                Some(Value::Array(list)) if !list.is_empty() => {
                    let mut keys: Vec<Vec<u8>> = Vec::new();
                    for (_, v) in list.iter() {
                        let raw = php_string(Some(v))?;
                        if !keys.contains(&raw) {
                            keys.push(raw);
                        }
                    }
                    let mut cleaned = Vec::new();
                    for raw in keys {
                        let key_value: Vec<u8> = raw
                            .to_ascii_lowercase()
                            .into_iter()
                            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
                            .collect();
                        match apply_filters(
                            ctx,
                            "sanitize_key",
                            Value::String(key_value),
                            &[Value::String(raw)],
                        ) {
                            Value::String(v) => cleaned.push(v),
                            _ => {
                                return Err(QueryError::Unsupported(
                                    "non-string sanitize_key result",
                                ));
                            }
                        }
                    }
                    cleaned.sort();
                    let mut out = PhpArray::new();
                    for (i, v) in cleaned.into_iter().enumerate() {
                        out.insert(Key::Int(i as i64), Value::String(v));
                    }
                    set(&mut self.vars, name, Value::Array(out));
                }
                Some(value) if !empty(Some(value)) => {
                    let raw = php_string(Some(value))?;
                    let cleaned: Vec<u8> = if name == "post_type" {
                        // sanitize_key without its filter's custom callbacks.
                        raw.to_ascii_lowercase()
                            .into_iter()
                            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
                            .collect()
                    } else {
                        raw.into_iter()
                            .filter(|c| {
                                c.is_ascii_lowercase()
                                    || c.is_ascii_digit()
                                    || matches!(c, b'_' | b',' | b'-')
                            })
                            .collect()
                    };
                    let cleaned = if name == "post_type" {
                        match apply_filters(
                            ctx,
                            "sanitize_key",
                            Value::String(cleaned),
                            &[Value::String(php_string(Some(value))?)],
                        ) {
                            Value::String(v) => v,
                            _ => {
                                return Err(QueryError::Unsupported(
                                    "non-string sanitize_key result",
                                ));
                            }
                        }
                    } else {
                        cleaned
                    };
                    set(&mut self.vars, name, Value::String(cleaned));
                }
                _ => {}
            }
        }
        let q = &self.vars;
        let f = &mut self.flags;
        if f.is_posts_page && var_empty(q, "withcomments") {
            f.is_comment_feed = false;
        }
        f.is_singular = f.is_single || f.is_page || f.is_attachment;
        if s(q, "error")? == b"404" {
            self.set_404(ctx);
        }
        let f = &mut self.flags;
        f.is_embed = f.is_embed && (f.is_singular || f.is_404);
        f.is_random = isset(&self.vars, "random")
            && !f.is_feed
            && !f.is_search
            && !f.is_robots
            && !f.is_favicon
            && !f.is_sitemap
            && !f.is_trackback
            && (f.is_home || f.is_archive);
        self.query_vars_changed = false;
        self.query_vars_snapshot = Some(self.vars.clone());
        do_action(ctx, "parse_query", &[]);
        Ok(())
    }

    /// WP_Query::get_posts.
    pub fn get_posts<C: QueryContext>(&mut self, ctx: &mut C) -> Result<(), QueryError> {
        self.parse_query(ctx)?;
        do_action(ctx, "pre_get_posts", &[]);
        if self
            .query_vars_snapshot
            .as_ref()
            .is_none_or(|snap| !snap.same_arc(&self.vars))
        {
            Self::fill_query_vars(&mut self.vars);
        }
        let prefix = ctx.table_prefix();
        let posts = format!("{prefix}posts");
        if !var_empty(&self.vars, "caller_get_posts") {
            return Err(QueryError::Unsupported("advanced WP_Query arguments"));
        }
        // apply_filters( 'wp_allow_query_attachment_by_filename', false ),
        // then remove_all_filters().
        let mut by_filename = std::mem::take(&mut self.allow_query_attachment_by_filename);
        if ctx
            .hooks()
            .has("wp_allow_query_attachment_by_filename", None, None)
            .to_bool()
        {
            if by_filename {
                // The caller's __return_true sits among other callbacks.
                return Err(QueryError::Unsupported(
                    "wp_allow_query_attachment_by_filename callbacks",
                ));
            }
            by_filename = apply_filters(
                ctx,
                "wp_allow_query_attachment_by_filename",
                Value::Bool(false),
                &[],
            )
            .to_bool();
            ctx.hooks()
                .remove_all("wp_allow_query_attachment_by_filename", None);
        }
        // Parse meta query.
        self.meta_query = MetaQuery::parse_query_vars(&self.vars)?;
        // Set a flag if a 'pre_get_posts' hook changed the query vars.
        if self
            .query_vars_snapshot
            .as_ref()
            .is_none_or(|snap| !snap.same_arc(&self.vars))
        {
            let hash = Self::hash_vars(&self.vars);
            let prev = self.query_vars_snapshot.as_ref().and_then(Self::hash_vars);
            if hash != prev {
                self.query_vars_changed = true;
                self.query_vars_snapshot = Some(self.vars.clone());
            }
        }
        let q = &mut self.vars;
        let f = self.flags;
        let mut where_ = String::new();
        let mut join = String::new();
        let mut groupby = String::new();
        let mut post_status_join = false;
        let mut page = 1i64;
        for (name, default) in [
            ("ignore_sticky_posts", Value::Bool(false)),
            ("suppress_filters", Value::Bool(false)),
            ("cache_results", Value::Bool(true)),
            ("update_post_term_cache", Value::Bool(true)),
            ("update_menu_item_cache", Value::Bool(false)),
        ] {
            if !isset(q, name) {
                set(q, name, default);
            }
        }
        if !isset(q, "lazy_load_term_meta") {
            let lazy = get(q, "update_post_term_cache")
                .cloned()
                .unwrap_or(Value::Bool(true));
            set(q, "lazy_load_term_meta", lazy);
        } else if get(q, "lazy_load_term_meta").is_some_and(Value::to_bool) {
            // Lazy loading term meta only works if term caches are primed.
            set(q, "update_post_term_cache", Value::Bool(true));
        }
        if !isset(q, "update_post_meta_cache") {
            set(q, "update_post_meta_cache", Value::Bool(true));
        }
        if !isset(q, "post_type") {
            set(q, "post_type", text(if f.is_search { b"any" } else { b"" }));
        }
        let mut post_type = get(q, "post_type").cloned().unwrap_or(Value::Null);
        if var_empty(q, "posts_per_page") {
            let ppp = opt(ctx, "posts_per_page")?;
            set(&mut self.vars, "posts_per_page", ppp);
        }
        let q = &mut self.vars;
        if !var_empty(q, "showposts") {
            let n = int(get(q, "showposts"));
            set(q, "showposts", Value::Int(n));
            set(q, "posts_per_page", Value::Int(n));
        }
        if isset(q, "posts_per_archive_page")
            && int(get(q, "posts_per_archive_page")) != 0
            && (f.is_archive || f.is_search)
        {
            let n = get(q, "posts_per_archive_page")
                .cloned()
                .unwrap_or(Value::Null);
            set(q, "posts_per_page", n);
        }
        if !isset(q, "nopaging") {
            let nopaging = int(get(q, "posts_per_page")) == -1;
            set(q, "nopaging", Value::Bool(nopaging));
        }
        if f.is_feed {
            let ppp = if !var_empty(q, "posts_per_rss") {
                get(q, "posts_per_rss").cloned().unwrap_or(Value::Null)
            } else {
                opt(ctx, "posts_per_rss")?
            };
            let q = &mut self.vars;
            set(q, "posts_per_page", ppp);
            set(q, "nopaging", Value::Bool(false));
        }
        let q = &mut self.vars;
        let mut ppp = int(get(q, "posts_per_page"));
        if ppp < -1 {
            ppp = ppp.saturating_abs();
        } else if ppp == 0 {
            ppp = 1;
        }
        set(q, "posts_per_page", Value::Int(ppp));
        // comments_per_page falls back to the option when unset or 0.
        let comments_per_page_unset = !isset(q, "comments_per_page")
            || Value::Int(0).loose_eq(get(q, "comments_per_page").unwrap_or(&Value::Null));
        if comments_per_page_unset {
            let value = opt(ctx, "comments_per_page")?;
            set(&mut self.vars, "comments_per_page", value);
        }
        let q = &mut self.vars;
        if self.flags.is_home
            && (self.query.is_empty() || s(q, "preview")? == b"true")
            && opt(ctx, "show_on_front")? == text(b"page")
        {
            let page_on_front = opt(ctx, "page_on_front")?;
            if page_on_front.to_bool() {
                self.flags.is_page = true;
                self.flags.is_home = false;
                set(&mut self.vars, "page_id", page_on_front);
            }
        }
        let q = &mut self.vars;
        if isset(q, "page") {
            let page_var = get(q, "page");
            let value = if is_scalar(page_var) {
                let raw = php_string(page_var)?;
                let trimmed: Vec<u8> = {
                    let start = raw.iter().position(|c| *c != b'/').unwrap_or(raw.len());
                    let end = raw
                        .iter()
                        .rposition(|c| *c != b'/')
                        .map_or(start, |i| i + 1);
                    raw[start..end].to_vec()
                };
                absint(Some(&Value::String(trimmed)))
            } else {
                0
            };
            set(q, "page", Value::Int(value));
        }
        let no_found_rows =
            isset(q, "no_found_rows") && get(q, "no_found_rows").is_some_and(Value::to_bool);
        set(q, "no_found_rows", Value::Bool(no_found_rows));
        let fields_var = s(q, "fields")?;
        let fields = match fields_var.as_slice() {
            b"ids" => format!("{posts}.ID"),
            b"id=>parent" => format!("{posts}.ID, {posts}.post_parent"),
            // `case ''` sets 'all' and falls through to `default`: any
            // other value selects every column and keeps its query var.
            other => {
                if other.is_empty() {
                    set(q, "fields", text(b"all"));
                }
                format!("{posts}.*")
            }
        };
        if !matches!(get(q, "menu_order"), Some(Value::String(s)) if s.is_empty()) {
            where_ += &format!(" AND {posts}.menu_order = {}", int(get(q, "menu_order")));
        }
        let m = s(q, "m")?;
        if !m.is_empty() && m != b"0" {
            let part = |start: usize, len: usize| {
                String::from_utf8_lossy(&m[start.min(m.len())..(start + len).min(m.len())])
                    .into_owned()
            };
            where_ += &format!(" AND YEAR({posts}.post_date)={}", part(0, 4));
            for (min, start, func) in [
                (5, 4, "MONTH"),
                (7, 6, "DAYOFMONTH"),
                (9, 8, "HOUR"),
                (11, 10, "MINUTE"),
                (13, 12, "SECOND"),
            ] {
                if m.len() > min {
                    where_ += &format!(" AND {func}({posts}.post_date)={}", part(start, 2));
                }
            }
        }
        // Handle the other individual date parameters.
        let mut date_parameters = PhpArray::new();
        for name in ["hour", "minute", "second"] {
            if !matches!(get(q, name), Some(Value::String(s)) if s.is_empty()) {
                let value = get(q, name).cloned().unwrap_or(Value::Null);
                set(&mut date_parameters, name, value);
            }
        }
        for (name, param) in [
            ("year", "year"),
            ("monthnum", "monthnum"),
            ("w", "week"),
            ("day", "day"),
        ] {
            if get(q, name).is_some_and(Value::to_bool) {
                let value = get(q, name).cloned().unwrap_or(Value::Null);
                set(&mut date_parameters, param, value);
            }
        }
        if !date_parameters.is_empty() {
            let mut wrapped = PhpArray::new();
            wrapped.insert(Key::Int(0), Value::Array(date_parameters));
            let date_query = DateQuery::new(ctx, &Value::Array(wrapped), "post_date")?;
            where_ += &date_query.get_sql(ctx)?;
        }
        // Handle complex date queries.
        if !var_empty(&self.vars, "date_query") {
            let value = get(&self.vars, "date_query")
                .cloned()
                .unwrap_or(Value::Null);
            let date_query = DateQuery::new(ctx, &value, "post_date")?;
            where_ += &date_query.get_sql(ctx)?;
            self.date_query = Some(date_query);
        }
        // If we've got a post_type AND it's not "any" post_type.
        let q = &mut self.vars;
        let post_type_var = get(q, "post_type").cloned();
        if !empty(post_type_var.as_ref()) && post_type_var != Some(text(b"any")) {
            for t in array_cast_strings(post_type_var.as_ref())? {
                let Some(obj) = registry::post_type(&t) else {
                    continue;
                };
                let Some(query_var) = obj.query_var else {
                    continue;
                };
                if var_empty(q, query_var) {
                    continue;
                }
                let value = get(q, query_var).cloned().unwrap_or(Value::Null);
                if !obj.hierarchical {
                    set(q, "name", value);
                } else {
                    set(q, "pagename", value);
                    set(q, "name", text(b""));
                }
                break;
            }
        }
        let title = s(q, "title")?;
        if !title.is_empty() {
            let title = wprs_formatting::comment::stripslashes(&title);
            where_ += &format!(" AND {posts}.post_title = {}", crate::quote(&title)?);
        }
        let name = s(q, "name")?;
        let pagename = s(q, "pagename")?;
        if !name.is_empty() {
            let name = sanitize_title_for_query(ctx, &name)?;
            let q = &mut self.vars;
            set(q, "name", Value::String(name.clone()));
            where_ += &format!(" AND {posts}.post_name = {}", crate::quote(&name)?);
        } else if !pagename.is_empty() {
            let reqpage: Option<Row> = if self.queried_object_id.is_some() {
                self.queried_post.clone()
            } else {
                let post_type_var = get(&self.vars, "post_type").cloned();
                if post_type_var != Some(text(b"page")) {
                    let mut found = None;
                    for t in array_cast_strings(post_type_var.as_ref())? {
                        let Some(obj) = registry::post_type(&t).filter(|o| o.hierarchical) else {
                            continue;
                        };
                        found = crate::wp::get_page_by_path(ctx, &pagename, obj.name)?;
                        if found.is_some() {
                            break;
                        }
                    }
                    found
                } else {
                    crate::wp::get_page_by_path(ctx, &pagename, "page")?
                }
            };
            let reqpage_id = self
                .queried_object_id
                .unwrap_or_else(|| reqpage.as_ref().map_or(0, post_id));
            let page_for_posts = opt(ctx, "page_for_posts")?;
            if opt(ctx, "show_on_front")? != text(b"page")
                || empty(Some(&page_for_posts))
                || !option_eq_int(&page_for_posts, reqpage_id)
            {
                let basename = sanitize_title_for_query(ctx, &wp_basename(&pagename))?;
                let q = &mut self.vars;
                set(q, "pagename", Value::String(basename.clone()));
                set(q, "name", Value::String(basename));
                where_ += &format!(" AND ({posts}.ID = '{reqpage_id}')");
                // get_post( $reqpage ): the row get_page_by_path returned.
                if reqpage_id != 0
                    && reqpage
                        .as_ref()
                        .is_some_and(|row| post_field(row, "post_type") == Some(b"attachment"))
                {
                    self.flags.is_attachment = true;
                    post_type = text(b"attachment");
                    let q = &mut self.vars;
                    set(q, "post_type", text(b"attachment"));
                    self.flags.is_page = true;
                    set(q, "attachment_id", Value::Int(reqpage_id));
                }
            }
        } else if ne_empty_string(get(&self.vars, "attachment")) {
            let attachment = s(&self.vars, "attachment")?;
            let attachment = sanitize_title_for_query(ctx, &wp_basename(&attachment))?;
            let q = &mut self.vars;
            set(q, "attachment", Value::String(attachment.clone()));
            set(q, "name", Value::String(attachment.clone()));
            where_ += &format!(" AND {posts}.post_name = {}", crate::quote(&attachment)?);
        }
        if name.is_empty()
            && pagename.is_empty()
            && s(&self.vars, "attachment")?.is_empty()
            && let Some(Value::Array(names)) = get(&self.vars, "post_name__in").cloned()
            && !names.is_empty()
        {
            let mut sanitized = PhpArray::new();
            let mut unique: Vec<Vec<u8>> = Vec::new();
            for (k, v) in names.iter() {
                let slug = sanitize_title_for_query(ctx, &php_string(Some(v))?)?;
                if !unique.contains(&slug) {
                    unique.push(slug.clone());
                }
                sanitized.insert(k.clone(), Value::String(slug));
            }
            set(&mut self.vars, "post_name__in", Value::Array(sanitized));
            unique.sort();
            let unique = unique
                .iter()
                .map(|n| crate::quote(n))
                .collect::<Result<Vec<_>, _>>()?;
            where_ += &format!(" AND {posts}.post_name IN ({})", unique.join(","));
        }
        let q = &mut self.vars;
        // If an attachment is requested by number, let it supersede any post number.
        let attachment_id = int(get(q, "attachment_id"));
        if attachment_id != 0 {
            set(q, "p", Value::Int(attachment_id.saturating_abs()));
        }
        let p = int(get(q, "p"));
        if p != 0 {
            where_ += &format!(" AND {posts}.ID = {p}");
        } else if !var_empty(q, "post__in") {
            let ids = id_list(get(q, "post__in"))?;
            let mut ids: Vec<i64> = parse_id_list(&ids);
            ids.sort();
            where_ += &format!(" AND {posts}.ID IN ({})", join_ids(&ids));
        } else if !var_empty(q, "post__not_in") {
            let mut ids: Vec<i64> = id_list(get(q, "post__not_in"))?
                .iter()
                .map(|v| v.to_int())
                .collect();
            ids.sort();
            where_ += &format!(
                " AND {posts}.ID NOT IN ({})",
                ids.iter()
                    .map(|id| id.unsigned_abs().to_string())
                    .collect::<Vec<_>>()
                    .join(",")
            );
        }
        match get(q, "post_parent") {
            Some(value)
                if value.numeric_value().is_some()
                    && !matches!(value, Value::String(s) if s.is_empty()) =>
            {
                where_ += &format!(" AND {posts}.post_parent = {} ", value.to_int());
            }
            _ => {
                if !var_empty(q, "post_parent__in") {
                    let mut ids = absint_list(get(q, "post_parent__in"))?;
                    ids.sort();
                    ids.dedup();
                    where_ += &format!(" AND {posts}.post_parent IN ({})", join_ids(&ids));
                } else if !var_empty(q, "post_parent__not_in") {
                    let mut ids = id_list(get(q, "post_parent__not_in"))?
                        .iter()
                        .map(Value::to_int)
                        .collect::<Vec<_>>();
                    ids.sort();
                    let ids: Vec<i64> = ids.iter().map(|id| id.unsigned_abs() as i64).collect();
                    where_ += &format!(" AND {posts}.post_parent NOT IN ({})", join_ids(&ids));
                }
            }
        }
        let page_id = int(get(q, "page_id"));
        if page_id != 0 {
            let show = opt(ctx, "show_on_front")?;
            let for_posts = opt(ctx, "page_for_posts")?;
            if show != text(b"page") || !option_eq_int(&for_posts, page_id) {
                set(&mut self.vars, "p", Value::Int(page_id));
                where_ = format!(" AND {posts}.ID = {page_id}");
            }
        }
        let mut search = String::new();
        if !s(&self.vars, "s")?.is_empty() {
            search = self.parse_search(ctx, &posts, by_filename)?;
        }
        if !get(&self.vars, "suppress_filters").is_some_and(Value::to_bool) {
            search = match apply_filters(ctx, "posts_search", text(search.as_bytes()), &[]) {
                Value::String(v) => sql_text(&v)?,
                _ => return Err(QueryError::Unsupported("non-string posts_search")),
            };
        }
        if !self.flags.is_singular {
            self.tax_query = parse_tax_query(
                ctx,
                &mut self.vars,
                self.flags.is_singular,
                self.query_vars_changed,
            )?;
            let sql = self.tax_query.get_sql(ctx, &posts, "ID")?;
            join += &sql.join;
            where_ += &sql.where_;
        }
        if self.flags.is_tax {
            if empty(Some(&post_type)) {
                let taxonomies: Vec<&str> = self
                    .tax_query
                    .queried_terms
                    .iter()
                    .map(|(t, _, _)| t.as_str())
                    .collect();
                let mut types: Vec<&str> = Vec::new();
                for t in registry::POST_TYPES
                    .iter()
                    .filter(|t| !t.exclude_from_search)
                {
                    // get_taxonomies_for_attachments: object types `attachment`
                    // or `attachment:*`; get_object_taxonomies otherwise.
                    let object_taxonomies: Vec<&str> = if t.name == "attachment" {
                        registry::TAXONOMIES
                            .iter()
                            .filter(|x| {
                                x.object_type
                                    .iter()
                                    .any(|o| *o == "attachment" || o.starts_with("attachment:"))
                            })
                            .map(|x| x.name)
                            .collect()
                    } else {
                        registry::object_taxonomies(t.name)
                    };
                    if object_taxonomies.iter().any(|x| taxonomies.contains(x)) {
                        types.push(t.name);
                    }
                }
                post_type = match types.len() {
                    0 => text(b"any"),
                    1 => text(types[0].as_bytes()),
                    _ => return Err(QueryError::Unsupported("multiple taxonomy post types")),
                };
                post_status_join = true;
            } else if post_type == text(b"attachment")
                || matches!(&post_type, Value::Array(list) if list.iter().any(|(_, v)| *v == text(b"attachment")))
            {
                post_status_join = true;
            }
        }
        // Set taxonomy/term and cat/category_name/tag_id from the queried terms.
        let queried = self.tax_query.queried_terms.clone();
        if !isset(&self.vars, "taxonomy") {
            for (taxonomy, terms, field) in &queried {
                let Some(first) = terms.first().filter(|t| !empty(Some(t))) else {
                    continue;
                };
                if taxonomy != "category" && taxonomy != "post_tag" {
                    set(&mut self.vars, "taxonomy", text(taxonomy.as_bytes()));
                    if field == "slug" {
                        set(&mut self.vars, "term", first.clone());
                    } else {
                        set(&mut self.vars, "term_id", first.clone());
                    }
                    break;
                }
            }
        }
        for (taxonomy, terms, field) in queried {
            let Some(first) = terms.first().filter(|t| !empty(Some(t))) else {
                continue;
            };
            if taxonomy == "category"
                && let Some((term_id, slug)) = term_by(ctx, &field, first, "category")?
            {
                set(&mut self.vars, "cat", Value::Int(term_id));
                set(&mut self.vars, "category_name", Value::String(slug));
            }
            if taxonomy == "post_tag"
                && let Some((term_id, _)) = term_by(ctx, &field, first, "post_tag")?
            {
                set(&mut self.vars, "tag_id", Value::Int(term_id));
            }
        }
        if !self.tax_query.is_empty() || !self.meta_query.queries.is_empty() || by_filename {
            groupby = format!("{posts}.ID");
        }
        let q = &mut self.vars;
        let author = s(q, "author")?;
        if !author.is_empty() && author != b"0" {
            let decoded = urldecode(&author);
            let mut authors: Vec<i64> = Vec::new();
            for part in
                decoded.split(|c| matches!(c, b',' | b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c))
            {
                let n = Value::String(part.to_vec()).to_int();
                if !authors.contains(&n) {
                    authors.push(n);
                }
            }
            authors.sort();
            let mut author_in = PhpArray::new();
            let mut author_not_in = PhpArray::new();
            for a in &authors {
                let list = if *a > 0 {
                    &mut author_in
                } else {
                    &mut author_not_in
                };
                let next = list.iter().count() as i64;
                list.insert(Key::Int(next), Value::Int(a.saturating_abs()));
            }
            if !author_in.is_empty() {
                set(q, "author__in", Value::Array(author_in));
            }
            if !author_not_in.is_empty() {
                set(q, "author__not_in", Value::Array(author_not_in));
            }
            set(
                q,
                "author",
                text(
                    authors
                        .iter()
                        .map(i64::to_string)
                        .collect::<Vec<_>>()
                        .join(",")
                        .as_bytes(),
                ),
            );
        }
        if !var_empty(q, "author__not_in") {
            let mut ids = parse_id_list(&id_list(get(q, "author__not_in"))?);
            if !ids.is_empty() {
                ids.sort();
                where_ += &format!(" AND {posts}.post_author NOT IN ({}) ", join_ids(&ids));
                let mut list = PhpArray::new();
                for (i, id) in ids.iter().enumerate() {
                    list.insert(Key::Int(i as i64), Value::Int(*id));
                }
                set(q, "author__not_in", Value::Array(list));
            }
        } else if !var_empty(q, "author__in") {
            let mut ids: Vec<i64> = Vec::new();
            for v in id_list(get(q, "author__in"))? {
                let id = v.to_int().unsigned_abs() as i64;
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            ids.sort();
            where_ += &format!(" AND {posts}.post_author IN ({}) ", join_ids(&ids));
        }
        // Author stuff for nice URLs.
        let mut whichauthor = String::new();
        let mut author_name = s(q, "author_name")?;
        if !author_name.is_empty() {
            if author_name.contains(&b'/') {
                let picked = {
                    let parts: Vec<&[u8]> = author_name.split(|c| *c == b'/').collect();
                    let last = parts[parts.len() - 1];
                    if !last.is_empty() && last != b"0" {
                        last.to_vec() // No trailing slash.
                    } else {
                        parts[parts.len() - 2].to_vec() // There was a trailing slash.
                    }
                };
                author_name = picked;
            }
            let author_name = sanitize_title_for_query(ctx, &author_name)?;
            let user = user_id_by_slug(ctx, &author_name)?;
            let q = &mut self.vars;
            set(q, "author_name", Value::String(author_name));
            set(q, "author", user.map_or(Value::Bool(false), Value::Int));
            whichauthor += &format!(
                " AND ({posts}.post_author = {})",
                user.unwrap_or(0).unsigned_abs()
            );
        }
        // Matching by comment count.
        if let Some(count) = get(&self.vars, "comment_count").filter(|v| !matches!(v, Value::Null))
        {
            let clause: Option<(Vec<u8>, i64)> = match count {
                Value::Array(clause) => match clause.get(&Key::from_bytes(b"value".to_vec())) {
                    None | Some(Value::Null) => None,
                    Some(Value::Array(_)) => {
                        return Err(QueryError::Unsupported("array comment_count values"));
                    }
                    Some(value) => {
                        let compare = match clause.get(&Key::from_bytes(b"compare".to_vec())) {
                            None => b"=".to_vec(),
                            Some(Value::String(c)) => c.clone(),
                            Some(_) => b"".to_vec(),
                        };
                        Some((compare, value.to_int()))
                    }
                },
                v if v.numeric_value().is_some() || matches!(v, Value::Int(_)) => {
                    Some((b"=".to_vec(), v.to_int()))
                }
                _ => None,
            };
            if let Some((compare, value)) = clause {
                let compare = match compare.as_slice() {
                    b"=" | b"!=" | b">" | b">=" | b"<" | b"<=" => compare,
                    _ => b"=".to_vec(),
                };
                where_ += &format!(
                    " AND {posts}.comment_count {} {value}",
                    String::from_utf8_lossy(&compare)
                );
            }
        }
        where_ += &search;
        where_ += &whichauthor;
        // MIME-Type stuff for attachment browsing.
        match get(&self.vars, "post_mime_type") {
            None => {}
            Some(Value::String(m)) if m.is_empty() => {}
            Some(Value::String(m)) => where_ += &post_mime_type_where(&m.clone(), &posts),
            // An array runs each item through the same pattern code without
            // the comma split, so comma-free items join to the string form.
            Some(Value::Array(list)) => {
                let mut items = Vec::new();
                for (_, item) in list.iter() {
                    match item {
                        Value::String(m) if !m.contains(&b',') => items.push(m.clone()),
                        _ => return Err(QueryError::Unsupported("post_mime_type array items")),
                    }
                }
                if !items.is_empty() {
                    where_ += &post_mime_type_where(&items.join(&b','), &posts);
                }
            }
            Some(_) => return Err(QueryError::Unsupported("non-string post_mime_type")),
        }
        if by_filename {
            join += &format!(
                " LEFT JOIN {prefix}postmeta AS sq1 ON ( {posts}.ID = sq1.post_id AND sq1.meta_key = '_wp_attached_file' )"
            );
        }
        if !self.meta_query.queries.is_empty() {
            let clauses = self.meta_query.get_sql(ctx, "post", &posts, "ID")?;
            join += &clauses.join;
            where_ += &clauses.where_;
        }

        // Order.
        let q = &mut self.vars;
        let rand = matches!(get(q, "orderby"), Some(Value::String(o)) if o == b"rand");
        let order = if !isset(q, "order") {
            if rand { String::new() } else { "DESC".into() }
        } else if rand {
            String::new()
        } else {
            parse_order(get(q, "order"))
        };
        // These values of orderby ignore the 'order' parameter.
        let order = match get(q, "orderby") {
            Some(Value::String(o))
                if matches!(
                    o.as_slice(),
                    b"post__in" | b"post_name__in" | b"post_parent__in"
                ) =>
            {
                String::new()
            }
            _ => order,
        };
        set(q, "order", text(order.as_bytes()));
        let mut text_orders: Vec<PhpArray> = Vec::new();
        let mut orderby = match get(q, "orderby") {
            None | Some(Value::Null) => format!("{posts}.post_date {order}"),
            Some(value) if empty(Some(value)) => {
                if matches!(value, Value::Array(_) | Value::Bool(false)) {
                    String::new()
                } else {
                    format!("{posts}.post_date {order}")
                }
            }
            Some(Value::String(o)) if o == b"none" => String::new(),
            Some(Value::String(o)) => {
                let decoded = urldecode(o);
                if decoded.contains(&b'\'') || decoded.contains(&b'"') || decoded.contains(&b'\\') {
                    return Err(QueryError::Unsupported("slashed orderby values"));
                }
                set(q, "orderby", Value::String(decoded.clone()));
                let mut parsed = Vec::new();
                for part in decoded.split(|c| *c == b' ') {
                    if let Some(clause) =
                        parse_orderby(ctx, &posts, q, &self.meta_query, part, &mut text_orders)?
                    {
                        parsed.push(clause);
                    }
                }
                let mut orderby = parsed.join(&format!(" {order}, "));
                if orderby.is_empty() {
                    orderby = format!("{posts}.post_date {order}");
                } else if !order.is_empty() {
                    orderby += &format!(" {order}");
                }
                orderby
            }
            Some(Value::Array(list)) => {
                let list = list.clone();
                let mut parsed = Vec::new();
                for (k, value) in list.iter() {
                    let name = match k {
                        Key::Int(n) => n.to_string().into_bytes(),
                        Key::String(s) => s.clone(),
                    };
                    let decoded = urldecode(&name);
                    if decoded.contains(&b'\'')
                        || decoded.contains(&b'"')
                        || decoded.contains(&b'\\')
                    {
                        return Err(QueryError::Unsupported("slashed orderby values"));
                    }
                    if let Some(clause) =
                        parse_orderby(ctx, &posts, q, &self.meta_query, &decoded, &mut text_orders)?
                    {
                        parsed.push(format!("{clause} {}", parse_order(Some(value))));
                    }
                }
                parsed.join(", ")
            }
            Some(_) => return Err(QueryError::Unsupported("non-string orderby values")),
        };
        for clause in &text_orders {
            self.meta_query.guard_text_order(ctx, clause)?;
        }
        if !var_empty(&self.vars, "s") {
            let q = &self.vars;
            let use_title = (!var_empty(q, "search_orderby_title")
                && var_empty(q, "orderby")
                && !self.flags.is_feed)
                || matches!(get(q, "orderby"), Some(Value::String(o)) if o == b"relevance");
            let mut search_orderby = if use_title {
                self.parse_search_order(&posts)?
            } else {
                String::new()
            };
            if !get(&self.vars, "suppress_filters").is_some_and(Value::to_bool) {
                search_orderby = match apply_filters(
                    ctx,
                    "posts_search_orderby",
                    text(search_orderby.as_bytes()),
                    &[],
                ) {
                    Value::String(v) => sql_text(&v)?,
                    _ => String::new(),
                };
            }
            if !search_orderby.is_empty() {
                orderby = if orderby.is_empty() {
                    search_orderby
                } else {
                    format!("{search_orderby}, {orderby}")
                };
            }
        }

        // get_post_types() / get_post_stati(): core's, then plugins'.
        let all_types: Vec<registry::PostType> = registry::POST_TYPES
            .iter()
            .copied()
            .chain(ctx.registered_post_types().into_iter().copied())
            .collect();
        let all_statuses: Vec<registry::PostStatus> = registry::POST_STATUSES
            .iter()
            .copied()
            .chain(ctx.registered_post_statuses().into_iter().copied())
            .collect();
        // Post type and status. A one-element array reduces to its value;
        // a longer one is an IN list (esc_sql on each name).
        let post_type_list: Option<Vec<Vec<u8>>> = match &post_type {
            Value::Array(list) if list.iter().count() > 1 => Some(
                list.iter()
                    .map(|(_, v)| php_string(Some(v)))
                    .collect::<Result<_, _>>()?,
            ),
            _ => None,
        };
        let post_type_name = match &post_type {
            Value::Array(_) if post_type_list.is_some() => Vec::new(),
            Value::String(t) => t.clone(),
            Value::Null => Vec::new(),
            Value::Array(list) if list.iter().count() <= 1 => {
                let first = list.iter().next().map(|(_, v)| v.clone());
                let name = php_string(first.as_ref())?;
                post_type = Value::String(name.clone());
                name
            }
            _ => return Err(QueryError::Unsupported("multiple post types")),
        };
        let post_type_where = if post_type_name == b"any" {
            let types: Vec<&str> = all_types
                .iter()
                .filter(|t| !t.exclude_from_search)
                .map(|t| t.name)
                .collect();
            format!(" AND {posts}.post_type IN ('{}')", types.join("', '"))
        } else if let Some(list) = &post_type_list {
            let names = list
                .iter()
                .map(|t| sql_text(&wprs_db::esc_sql(t)))
                .collect::<Result<Vec<_>, _>>()?;
            format!(" AND {posts}.post_type IN ('{}')", names.join("', '"))
        } else if !post_type_name.is_empty() {
            format!(" AND {posts}.post_type = {}", quote(&post_type_name)?)
        } else if self.flags.is_attachment {
            format!(" AND {posts}.post_type = 'attachment'")
        } else if self.flags.is_page {
            format!(" AND {posts}.post_type = 'page'")
        } else {
            format!(" AND {posts}.post_type = 'post'")
        };
        match get(&self.vars, "post_password") {
            Some(v) if !matches!(v, Value::Null) => {
                let password = php_string(Some(v))?;
                where_ += &format!(" AND {posts}.post_password = {}", quote(&password)?);
                if var_empty(&self.vars, "perm") {
                    set(&mut self.vars, "perm", text(b"readable"));
                }
            }
            _ => match get(&self.vars, "has_password") {
                Some(v) if !matches!(v, Value::Null) => {
                    let op = if v.to_bool() { "!=" } else { "=" };
                    where_ += &format!(" AND {posts}.post_password {op} ''");
                }
                _ => {}
            },
        }
        for column in ["comment_status", "ping_status"] {
            if !var_empty(&self.vars, column) {
                let value = php_string(get(&self.vars, column))?;
                where_ += &format!(" AND {posts}.{column} = {} ", quote(&value)?);
            }
        }
        let mut q_status: Vec<Vec<u8>> = Vec::new();
        // An array post_status was sanitized and sorted by parse_query.
        let status_list: Option<Vec<Vec<u8>>> = match get(&self.vars, "post_status") {
            Some(Value::Array(list)) if !list.is_empty() => Some(
                list.iter()
                    .map(|(_, v)| php_string(Some(v)))
                    .collect::<Result<_, _>>()?,
            ),
            Some(Value::Array(_)) => Some(Vec::new()),
            _ => None,
        };
        let status_var = match &status_list {
            Some(list) if !list.is_empty() => b"array".to_vec(),
            Some(_) => Vec::new(),
            None => s(&self.vars, "post_status")?,
        };
        if !status_var.is_empty() && status_var != b"0" {
            where_ += &post_type_where;
            q_status = match status_list {
                Some(list) => list,
                None => status_var
                    .split(|c| *c == b',')
                    .map(<[u8]>::to_vec)
                    .collect(),
            };
            q_status.sort();
            let mut r_status = Vec::new();
            let mut e_status = Vec::new();
            if q_status.iter().any(|s| s == b"any") {
                for st in all_statuses.iter().filter(|s| s.exclude_from_search) {
                    if !q_status.iter().any(|q| q == st.name.as_bytes()) {
                        e_status.push(format!("{posts}.post_status <> '{}'", st.name));
                    }
                }
            }
            let perm = s(&self.vars, "perm")?;
            let mut p_status = Vec::new();
            if !q_status.iter().any(|s| s == b"any") {
                for st in &all_statuses {
                    if q_status.iter().any(|q| q == st.name.as_bytes()) {
                        let clause = format!("{posts}.post_status = '{}'", st.name);
                        if st.name == "private" {
                            p_status.push(clause);
                        } else {
                            r_status.push(clause);
                        }
                    }
                }
            }
            if perm != b"readable" {
                r_status.append(&mut p_status);
            }
            // The post type's edit_others/read_private capabilities.
            let caps = |kind: &str| -> Result<(String, String), QueryError> {
                match kind {
                    "post" | "" => Ok(("edit_others_posts".into(), "read_private_posts".into())),
                    "page" => Ok(("edit_others_pages".into(), "read_private_pages".into())),
                    _ => Err(QueryError::Unsupported("perm for other post types")),
                }
            };
            let user = ctx.current_user_id();
            let mut statuswheres = Vec::new();
            if !e_status.is_empty() {
                statuswheres.push(format!("({})", e_status.join(" AND ")));
            }
            if !r_status.is_empty() {
                if perm == b"editable"
                    && !ctx.query_can(&caps(&String::from_utf8_lossy(&post_type_name))?.0, &[])?
                {
                    statuswheres.push(format!(
                        "({posts}.post_author = {user} AND ({}))",
                        r_status.join(" OR ")
                    ));
                } else {
                    statuswheres.push(format!("({})", r_status.join(" OR ")));
                }
            }
            if !p_status.is_empty() {
                if perm == b"readable"
                    && !ctx.query_can(&caps(&String::from_utf8_lossy(&post_type_name))?.1, &[])?
                {
                    statuswheres.push(format!(
                        "({posts}.post_author = {user} AND ({}))",
                        p_status.join(" OR ")
                    ));
                } else {
                    statuswheres.push(format!("({})", p_status.join(" OR ")));
                }
            }
            if post_status_join {
                join += &format!(" LEFT JOIN {posts} AS p2 ON ({posts}.post_parent = p2.ID) ");
                statuswheres = statuswheres
                    .into_iter()
                    .map(|w| {
                        format!(
                            "({w} OR ({posts}.post_status = 'inherit' AND {}))",
                            w.replace(&posts, "p2")
                        )
                    })
                    .collect();
            }
            let where_status = statuswheres.join(" OR ");
            if !where_status.is_empty() {
                where_ += &format!(" AND ({where_status})");
            }
        } else if !self.flags.is_singular {
            let mut queried: Vec<String> = if post_type_name == b"any" {
                all_types
                    .iter()
                    .filter(|t| !t.exclude_from_search)
                    .map(|t| t.name.to_string())
                    .collect()
            } else if let Some(list) = &post_type_list {
                list.iter()
                    .map(|t| String::from_utf8_lossy(t).into_owned())
                    .collect()
            } else if !post_type_name.is_empty() {
                vec![String::from_utf8_lossy(&post_type_name).into_owned()]
            } else {
                vec!["post".into()]
            };
            queried.sort();
            let public: Vec<&str> = all_statuses
                .iter()
                .filter(|s| s.public)
                .map(|s| s.name)
                .collect();
            let mut clauses = Vec::new();
            for t in queried {
                let mut statuses: Vec<String> = public
                    .iter()
                    .map(|s| format!("{posts}.post_status = '{s}'"))
                    .collect();
                // Protected statuses shown in the admin "All" list.
                if self.flags.is_admin {
                    statuses.extend(
                        all_statuses
                            .iter()
                            .filter(|s| s.protected && s.show_in_admin_all_list)
                            .map(|s| format!("{posts}.post_status = '{}'", s.name)),
                    );
                }
                let user = ctx.current_user_id();
                if user != 0 {
                    let cap = if t == "page" {
                        "read_private_pages"
                    } else {
                        "read_private_posts"
                    };
                    if ctx.query_can(cap, &[])? {
                        statuses.push(format!("{posts}.post_status = 'private'"));
                    } else {
                        statuses.push(format!(
                            "({posts}.post_author = {user} AND {posts}.post_status = 'private')"
                        ));
                    }
                }
                clauses.push(format!(
                    "({posts}.post_type = {} AND ({}))",
                    quote(t.as_bytes())?,
                    statuses.join(" OR ")
                ));
            }
            where_ += &format!(" AND ({})", clauses.join(" OR "));
        } else {
            where_ += &post_type_where;
        }

        // Filters on WHERE and JOIN prior to paging.
        if !get(&self.vars, "suppress_filters").is_some_and(Value::to_bool) {
            let mut php_obj = None;
            where_ = filter_clause(ctx, "posts_where", where_, &mut php_obj, || {
                self.php_object()
            })?;
            join = filter_clause(ctx, "posts_join", join, &mut php_obj, || self.php_object())?;
        }
        let q = &self.vars;
        let mut limits = String::new();
        if !get(q, "nopaging").is_some_and(Value::to_bool) && !self.flags.is_singular {
            page = absint(get(q, "paged"));
            if page == 0 {
                page = 1;
            }
            // If 'offset' is provided, it takes precedence over 'paged'.
            let offset = get(q, "offset")
                .filter(|v| v.numeric_value().is_some())
                .cloned();
            let start = match offset {
                Some(offset) => {
                    let offset = absint(Some(&offset));
                    set(&mut self.vars, "offset", Value::Int(offset));
                    offset.unsigned_abs()
                }
                None => ((page - 1) * ppp).unsigned_abs(),
            };
            limits = format!("LIMIT {start}, {ppp}");
        }
        if self.flags.is_comment_feed && !self.flags.is_singular {
            let comments = format!("{prefix}comments");
            let (cjoin, cwhere, cgroupby) = if self.flags.is_archive || self.flags.is_search {
                (
                    format!("JOIN {posts} ON ( {comments}.comment_post_ID = {posts}.ID ) {join} "),
                    format!(
                        "WHERE comment_approved = '1' AND {comments}.comment_type NOT IN ( 'note', 'reaction' ) {where_}"
                    ),
                    format!("{comments}.comment_id"),
                )
            } else {
                (
                    format!("JOIN {posts} ON ( {comments}.comment_post_ID = {posts}.ID )"),
                    format!(
                        "WHERE ( post_status = 'publish' OR ( post_status = 'inherit' AND post_type = 'attachment' ) ) AND comment_approved = '1' AND {comments}.comment_type NOT IN ( 'note', 'reaction' )"
                    ),
                    String::new(),
                )
            };
            let (cjoin, cwhere, cgroupby, corderby, climits) = comment_feed_clauses(
                ctx,
                cjoin,
                cwhere,
                cgroupby,
                &get(&self.vars, "suppress_filters").cloned(),
            )?;
            let cgroupby = if cgroupby.is_empty() {
                cgroupby
            } else {
                format!("GROUP BY {cgroupby}")
            };
            let corderby = if corderby.is_empty() {
                corderby
            } else {
                format!("ORDER BY {corderby}")
            };
            let sql = format!(
                "SELECT  {comments}.comment_ID FROM {comments} {cjoin} {cwhere} {cgroupby} {corderby} {climits}"
            );
            self.comments = ctx
                .query_column(&sql)?
                .iter()
                .map(|id| Value::String(id.clone()).to_int())
                .collect();
            let mut post_ids = Vec::new();
            for id in &self.comments {
                let rows = ctx.query_column(&format!(
                    "SELECT comment_post_ID FROM {comments} WHERE comment_ID = {id}"
                ))?;
                post_ids.push(
                    rows.first()
                        .map_or(0, |v| Value::String(v.clone()).to_int()),
                );
            }
            join = String::new();
            where_ = if post_ids.is_empty() {
                "AND 0".into()
            } else {
                format!("AND {posts}.ID IN ({}) ", join_ids(&post_ids))
            };
        }

        let mut distinct = String::new();
        let mut fields = fields;
        let pieces = |where_: &str,
                      groupby: &str,
                      join: &str,
                      orderby: &str,
                      distinct: &str,
                      fields: &str,
                      limits: &str| {
            let mut a = PhpArray::new();
            for (name, value) in [
                ("where", where_),
                ("groupby", groupby),
                ("join", join),
                ("orderby", orderby),
                ("distinct", distinct),
                ("fields", fields),
                ("limits", limits),
            ] {
                a.insert(
                    Key::from_bytes(name.as_bytes().to_vec()),
                    text(value.as_bytes()),
                );
            }
            Value::Array(a)
        };
        let suppress = get(&self.vars, "suppress_filters").is_some_and(Value::to_bool);
        let mut php_obj = None;
        if !suppress {
            where_ = filter_clause(ctx, "posts_where_paged", where_, &mut php_obj, || {
                self.php_object()
            })?;
            groupby = filter_clause(ctx, "posts_groupby", groupby, &mut php_obj, || {
                self.php_object()
            })?;
            join = filter_clause(ctx, "posts_join_paged", join, &mut php_obj, || {
                self.php_object()
            })?;
            orderby = filter_clause(ctx, "posts_orderby", orderby, &mut php_obj, || {
                self.php_object()
            })?;
            distinct = filter_clause(ctx, "posts_distinct", distinct, &mut php_obj, || {
                self.php_object()
            })?;
            limits = filter_clause(ctx, "post_limits", limits, &mut php_obj, || {
                self.php_object()
            })?;
            fields = filter_clause(ctx, "posts_fields", fields, &mut php_obj, || {
                self.php_object()
            })?;
            if ctx.hooks().observes_filter("posts_clauses") {
                let clauses = apply_filters(
                    ctx,
                    "posts_clauses",
                    pieces(
                        &where_, &groupby, &join, &orderby, &distinct, &fields, &limits,
                    ),
                    &[],
                );
                [where_, groupby, join, orderby, distinct, fields, limits] = read_clauses(clauses)?;
            } else {
                ctx.hooks().record_unobserved_filter("posts_clauses");
            }
        }
        if ctx.hooks().observes_filter("posts_selection") {
            do_action(
                ctx,
                "posts_selection",
                &[text(
                    format!("{where_}{groupby}{orderby}{limits}{join}").as_bytes(),
                )],
            );
        } else {
            do_action(ctx, "posts_selection", &[]);
        }
        if !suppress {
            where_ = filter_clause(ctx, "posts_where_request", where_, &mut php_obj, || {
                self.php_object()
            })?;
            groupby = filter_clause(ctx, "posts_groupby_request", groupby, &mut php_obj, || {
                self.php_object()
            })?;
            join = filter_clause(ctx, "posts_join_request", join, &mut php_obj, || {
                self.php_object()
            })?;
            orderby = filter_clause(ctx, "posts_orderby_request", orderby, &mut php_obj, || {
                self.php_object()
            })?;
            distinct = filter_clause(
                ctx,
                "posts_distinct_request",
                distinct,
                &mut php_obj,
                || self.php_object(),
            )?;
            fields = filter_clause(ctx, "posts_fields_request", fields, &mut php_obj, || {
                self.php_object()
            })?;
            limits = filter_clause(ctx, "post_limits_request", limits, &mut php_obj, || {
                self.php_object()
            })?;
            if ctx.hooks().observes_filter("posts_clauses_request") {
                let clauses = apply_filters(
                    ctx,
                    "posts_clauses_request",
                    pieces(
                        &where_, &groupby, &join, &orderby, &distinct, &fields, &limits,
                    ),
                    &[],
                );
                [where_, groupby, join, orderby, distinct, fields, limits] = read_clauses(clauses)?;
            } else {
                ctx.hooks()
                    .record_unobserved_filter("posts_clauses_request");
            }
        }
        let groupby = if groupby.is_empty() {
            groupby
        } else {
            format!("GROUP BY {groupby}")
        };
        let orderby = if orderby.is_empty() {
            orderby
        } else {
            format!("ORDER BY {orderby}")
        };
        let found_rows = if !no_found_rows && !limits.is_empty() {
            "SQL_CALC_FOUND_ROWS"
        } else {
            ""
        };
        let old_request = format!(
            "SELECT {found_rows} {distinct} {fields}\n\t\t\t\t\t FROM {posts} {join}\n\t\t\t\t\t WHERE 1=1 {where_}\n\t\t\t\t\t {groupby}\n\t\t\t\t\t {orderby}\n\t\t\t\t\t {limits}"
        );
        let (request, unfiltered) = if !suppress {
            if ctx.hooks().observes_filter("posts_request") {
                let filtered =
                    match apply_filters(ctx, "posts_request", text(old_request.as_bytes()), &[]) {
                        Value::String(v) => sql_text(&v)?,
                        _ => return Err(QueryError::Unsupported("non-string posts_request")),
                    };
                let same = filtered == old_request;
                (filtered, same)
            } else {
                ctx.hooks().record_unobserved_filter("posts_request");
                (old_request, true)
            }
        } else {
            (old_request, true)
        };
        // posts_pre_query: a callback returning posts replaces the query.
        if !matches!(
            apply_filters(ctx, "posts_pre_query", Value::Null, &[]),
            Value::Null
        ) {
            return Err(QueryError::Unsupported("posts_pre_query results"));
        }
        let wpq_cacheable = get(&self.vars, "cache_results").is_none_or(Value::to_bool)
            && ctx.cache().shared_active()
            && !ctx.hooks().observes_filter("found_posts_query");
        if fields_var == b"id=>parent" {
            // Rows keep their ID and post_parent columns.
            self.request = Some(request.clone());
            let cache_dep = wpq_cacheable
                .then(|| wprs_cache::SqlDepMask::from_wp_query_sql(&request))
                .flatten();
            let cache_key = cache_dep.map(|_| format!("wpq:id_parent:{no_found_rows}:{request}"));
            if let (Some(mask), Some(key)) = (cache_dep, cache_key.as_deref())
                && let Some(wprs_cache::WpQueryCacheEntry::Rows { rows, found_posts }) =
                    ctx.cache().get_wp_query(key, mask)
            {
                let count = rows.len();
                self.posts = rows;
                self.post_count = count as i64;
                self.apply_found_posts_raw(ctx, &limits, count, found_posts, no_found_rows, ppp);
                return Ok(());
            }
            let stamp = cache_dep.and_then(|mask| ctx.cache().dep_stamp(mask));
            self.posts = ctx.query_rows(&request)?;
            self.post_count = self.posts.len() as i64;
            let count = self.posts.len();
            let raw_found = self.set_found_posts(ctx, &limits, count, no_found_rows, ppp)?;
            if let (Some(key), Some(expected)) = (cache_key, stamp) {
                ctx.cache().set_wp_query(
                    key,
                    wprs_cache::WpQueryCacheEntry::Rows {
                        rows: self.posts.clone(),
                        found_posts: raw_found,
                    },
                    expected,
                );
            }
            return Ok(());
        }
        if fields_var == b"ids" {
            // `fields => ids` returns the ID column before splitting, sticky
            // handling and the_posts; rows keep only their ID.
            self.request = Some(request.clone());
            let cache_dep = wpq_cacheable
                .then(|| wprs_cache::SqlDepMask::from_wp_query_sql(&request))
                .flatten();
            let cache_key = cache_dep.map(|_| format!("wpq:ids:{no_found_rows}:{request}"));
            if let (Some(mask), Some(key)) = (cache_dep, cache_key.as_deref())
                && let Some(wprs_cache::WpQueryCacheEntry::Ids { ids, found_posts }) =
                    ctx.cache().get_wp_query(key, mask)
            {
                let count = ids.len();
                self.posts = ids
                    .into_iter()
                    .map(|id| vec![("ID".to_string(), Some(id.to_string().into_bytes()))])
                    .collect();
                self.post_count = count as i64;
                self.apply_found_posts_raw(ctx, &limits, count, found_posts, no_found_rows, ppp);
                return Ok(());
            }
            let stamp = cache_dep.and_then(|mask| ctx.cache().dep_stamp(mask));
            let ids: Vec<i64> = ctx
                .query_column(&request)?
                .into_iter()
                .map(|id| Value::String(id).to_int())
                .collect();
            let count = ids.len();
            self.posts = ids
                .iter()
                .map(|&id| vec![("ID".to_string(), Some(id.to_string().into_bytes()))])
                .collect();
            self.post_count = count as i64;
            let raw_found = self.set_found_posts(ctx, &limits, count, no_found_rows, ppp)?;
            if let (Some(key), Some(expected)) = (cache_key, stamp) {
                ctx.cache().set_wp_query(
                    key,
                    wprs_cache::WpQueryCacheEntry::Ids {
                        ids,
                        found_posts: raw_found,
                    },
                    expected,
                );
            }
            return Ok(());
        }
        let split = unfiltered && !limits.is_empty() && ppp < 500;
        let split = apply_filters(ctx, "split_the_query", Value::Bool(split), &[]).to_bool();
        if split {
            let ids_request = format!(
                "SELECT {found_rows} {distinct} {posts}.ID\n\t\t\t\t\t FROM {posts} {join}\n\t\t\t\t\t WHERE 1=1 {where_}\n\t\t\t\t\t {groupby}\n\t\t\t\t\t {orderby}\n\t\t\t\t\t {limits}"
            );
            let ids_request =
                filter_clause(ctx, "posts_request_ids", ids_request, &mut php_obj, || {
                    self.php_object()
                })?;
            self.request = Some(ids_request.clone());
            let cache_dep = wpq_cacheable
                .then(|| wprs_cache::SqlDepMask::from_wp_query_sql(&ids_request))
                .flatten();
            let cache_key = cache_dep.map(|_| format!("wpq:split:{no_found_rows}:{ids_request}"));
            if let (Some(mask), Some(key)) = (cache_dep, cache_key.as_deref())
                && let Some(wprs_cache::WpQueryCacheEntry::Ids { ids, found_posts }) =
                    ctx.cache().get_wp_query(key, mask)
            {
                if ids.is_empty() {
                    self.posts = Vec::new();
                } else {
                    self.apply_found_posts_raw(
                        ctx,
                        &limits,
                        ids.len(),
                        found_posts,
                        no_found_rows,
                        ppp,
                    );
                    self.posts = load_posts(ctx, &posts, &ids)?;
                }
            } else {
                let stamp = cache_dep.and_then(|mask| ctx.cache().dep_stamp(mask));
                let raw_ids = ctx.query_column(&ids_request)?;
                let ids: Vec<i64> = raw_ids
                    .iter()
                    .map(|id| Value::String(id.clone()).to_int())
                    .collect();
                let raw_found = if ids.is_empty() {
                    self.posts = Vec::new();
                    0
                } else {
                    let rf = self.set_found_posts(ctx, &limits, ids.len(), no_found_rows, ppp)?;
                    self.posts = load_posts(ctx, &posts, &ids)?;
                    rf
                };
                if let (Some(key), Some(expected)) = (cache_key, stamp) {
                    ctx.cache().set_wp_query(
                        key,
                        wprs_cache::WpQueryCacheEntry::Ids {
                            ids,
                            found_posts: raw_found,
                        },
                        expected,
                    );
                }
            }
        } else {
            self.request = Some(request.clone());
            let cache_dep = wpq_cacheable
                .then(|| wprs_cache::SqlDepMask::from_wp_query_sql(&request))
                .flatten();
            let cache_key = cache_dep.map(|_| format!("wpq:rows:{no_found_rows}:{request}"));
            if let (Some(mask), Some(key)) = (cache_dep, cache_key.as_deref())
                && let Some(wprs_cache::WpQueryCacheEntry::Rows { rows, found_posts }) =
                    ctx.cache().get_wp_query(key, mask)
            {
                let count = rows.len();
                self.posts = rows;
                self.apply_found_posts_raw(ctx, &limits, count, found_posts, no_found_rows, ppp);
            } else {
                let stamp = cache_dep.and_then(|mask| ctx.cache().dep_stamp(mask));
                self.posts = ctx.query_rows(&request)?;
                let count = self.posts.len();
                let raw_found = self.set_found_posts(ctx, &limits, count, no_found_rows, ppp)?;
                if let (Some(key), Some(expected)) = (cache_key, stamp) {
                    ctx.cache().set_wp_query(
                        key,
                        wprs_cache::WpQueryCacheEntry::Rows {
                            rows: self.posts.clone(),
                            found_posts: raw_found,
                        },
                        expected,
                    );
                }
            }
        }
        if !suppress && ctx.hooks().has("posts_results", None, None).to_bool() {
            let mut list = PhpArray::new();
            for (i, post) in self.posts.iter().enumerate() {
                list.insert(
                    Key::Int(i as i64),
                    crate::post_functions::wp_post_value(post),
                );
            }
            let filtered = apply_filters(ctx, "posts_results", Value::Array(list), &[]);
            self.posts = rows_from_posts(&filtered)?;
        }

        // Singular visibility for anonymous users.
        if !self.posts.is_empty() && (self.flags.is_single || self.flags.is_page) {
            let first = &self.posts[0];
            let first = first.clone();
            let status = get_post_status(ctx, &first)?;
            if post_field(&first, "post_type") == Some(b"attachment")
                && int_field(&first, "post_parent") == 0
            {
                let f = &mut self.flags;
                f.is_page = false;
                f.is_single = true;
                f.is_attachment = true;
            }
            let first = &first;
            if !q_status.contains(&status) {
                match registry::post_status(&status) {
                    Some(obj) if !obj.public => {
                        let id = post_id(first);
                        let user = ctx.current_user_id();
                        if user == 0 {
                            self.posts.clear();
                        } else if obj.protected {
                            // User must have edit permissions on the draft to preview.
                            if ctx.query_can("edit_post", &[Value::Int(id)])? {
                                self.flags.is_preview = true;
                                if status != b"future" {
                                    let now = ctx.query_current_time()?;
                                    set_post_field(&mut self.posts[0], "post_date", now);
                                }
                            } else {
                                self.posts.clear();
                            }
                        } else if !obj.private || !ctx.query_can("read_post", &[Value::Int(id)])? {
                            self.posts.clear();
                        }
                    }
                    Some(_) => {}
                    None => self.posts.clear(),
                }
            }
        }
        if self.flags.is_preview
            && !self.posts.is_empty()
            && (self.flags.is_single || self.flags.is_page)
            && ctx.query_can("edit_post", &[Value::Int(post_id(&self.posts[0]))])?
        {
            if ctx.show_post_preview() {
                set_preview(ctx, &mut self.posts[0])?;
            }
            if ctx.hooks().has("the_preview", None, None).to_bool() {
                let post_val = crate::post_functions::wp_post_value(&self.posts[0]);
                let filtered = apply_filters(ctx, "the_preview", post_val, &[Value::Null]);
                if let Value::Object { properties, .. } = filtered {
                    for (key, value) in properties.iter() {
                        if let Key::String(name) = key
                            && let Ok(name) = std::str::from_utf8(name)
                        {
                            set_post_field(&mut self.posts[0], name, value.to_string_bytes());
                        }
                    }
                }
            }
        }
        if !self.posts.is_empty() && self.flags.is_comment_feed && self.flags.is_singular {
            let comments = format!("{prefix}comments");
            let id = post_id(&self.posts[0]);
            let cwhere = format!(
                "WHERE comment_post_ID = '{id}' AND comment_approved = '1' AND {comments}.comment_type NOT IN ( 'note', 'reaction' )"
            );
            // The singular comment feed filters run even when filters are suppressed.
            let (cjoin, cwhere, cgroupby, corderby, climits) =
                comment_feed_clauses(ctx, String::new(), cwhere, String::new(), &None)?;
            let cgroupby = if cgroupby.is_empty() {
                cgroupby
            } else {
                format!("GROUP BY {cgroupby}")
            };
            let corderby = if corderby.is_empty() {
                corderby
            } else {
                format!("ORDER BY {corderby}")
            };
            let sql = format!(
                "SELECT {comments}.comment_ID FROM {comments} {cjoin} {cwhere} {cgroupby} {corderby} {climits}"
            );
            self.comments = ctx
                .query_column(&sql)?
                .iter()
                .map(|id| Value::String(id.clone()).to_int())
                .collect();
        }

        // Sticky posts on the first home page.
        let sticky = opt(ctx, "sticky_posts")?;
        if self.flags.is_home
            && page <= 1
            && !get(&self.vars, "ignore_sticky_posts").is_some_and(Value::to_bool)
            && let Value::Array(sticky) = sticky
            && !sticky.is_empty()
        {
            let mut remaining: Vec<i64> = Vec::new();
            for (_, v) in sticky.iter() {
                match v {
                    Value::Int(n) => remaining.push(*n),
                    _ => return Err(QueryError::Unsupported("non-integer sticky post IDs")),
                }
            }
            let mut offset = 0usize;
            let mut i = 0usize;
            while i < self.posts.len() {
                let id = post_id(&self.posts[i]);
                if let Some(position) = remaining.iter().position(|s| *s == id) {
                    let post = self.posts.remove(i);
                    self.posts.insert(offset, post);
                    offset += 1;
                    remaining.remove(position);
                }
                i += 1;
            }
            // If any posts have been excluded specifically, ignore those that
            // are sticky (array_diff compares string forms).
            if !remaining.is_empty() && !var_empty(&self.vars, "post__not_in") {
                let excluded: Vec<Vec<u8>> = match get(&self.vars, "post__not_in") {
                    Some(Value::Array(list)) => list
                        .iter()
                        .map(|(_, v)| php_string(Some(v)))
                        .collect::<Result<_, _>>()?,
                    _ => return Err(QueryError::Unsupported("non-array post__not_in")),
                };
                remaining.retain(|id| !excluded.contains(&id.to_string().into_bytes()));
            }
            if !remaining.is_empty() {
                let mut args = PhpArray::new();
                let mut ids = PhpArray::new();
                for (n, id) in remaining.iter().enumerate() {
                    ids.insert(Key::Int(n as i64), Value::Int(*id));
                }
                for (name, value) in [
                    ("numberposts", Value::Int(5)),
                    ("category", Value::Int(0)),
                    ("orderby", text(b"date")),
                    ("order", text(b"DESC")),
                    ("include", Value::Array(PhpArray::new())),
                    ("exclude", Value::Array(PhpArray::new())),
                    ("meta_key", text(b"")),
                    ("meta_value", text(b"")),
                    ("post_type", post_type.clone()),
                    (
                        "suppress_filters",
                        get(&self.vars, "suppress_filters")
                            .cloned()
                            .unwrap_or(Value::Bool(false)),
                    ),
                    ("post__in", Value::Array(ids)),
                    ("post_status", text(b"publish")),
                    ("posts_per_page", Value::Int(remaining.len() as i64)),
                    (
                        "cache_results",
                        get(&self.vars, "cache_results")
                            .cloned()
                            .unwrap_or(Value::Bool(true)),
                    ),
                    ("ignore_sticky_posts", Value::Bool(true)),
                    ("no_found_rows", Value::Bool(true)),
                ] {
                    args.insert(key(name), value);
                }
                let mut stickies = WpQuery::default();
                stickies.query(ctx, args)?;
                for post in stickies.posts {
                    self.posts.insert(offset, post);
                    offset += 1;
                }
            }
        }
        if !suppress && ctx.hooks().has("the_posts", None, None).to_bool() {
            let mut list = PhpArray::new();
            for (i, post) in self.posts.iter().enumerate() {
                list.insert(
                    Key::Int(i as i64),
                    crate::post_functions::wp_post_value(post),
                );
            }
            let filtered = apply_filters(ctx, "the_posts", Value::Array(list), &[]);
            self.posts = rows_from_posts(&filtered)?;
        }
        // update_post_caches(): prime 'posts' and 'post_meta' caches when
        // cache_results is enabled (default true).
        let cache_results = get(&self.vars, "cache_results").is_none_or(Value::to_bool);
        if cache_results && !self.posts.is_empty() {
            crate::cache::update_post_cache(ctx, &self.posts);
            let update_meta = get(&self.vars, "update_post_meta_cache").is_none_or(Value::to_bool);
            if update_meta {
                let ids: Vec<i64> = self.posts.iter().map(post_id).collect();
                crate::cache::update_meta_cache(ctx, crate::cache::MetaGroup::Post, &ids)?;
            }
        }
        self.post_count = self.posts.len() as i64;
        Ok(())
    }

    /// Apply `found_posts` filter and `max_num_pages` from a raw `FOUND_ROWS()` count.
    fn apply_found_posts_raw<C: QueryContext>(
        &mut self,
        ctx: &mut C,
        limits: &str,
        count: usize,
        raw_found: i64,
        no_found_rows: bool,
        ppp: i64,
    ) {
        if no_found_rows || count == 0 {
            return;
        }
        self.found_posts = apply_filters(ctx, "found_posts", Value::Int(raw_found), &[]).to_int();
        if !limits.is_empty() {
            self.max_num_pages = (self.found_posts as f64 / ppp as f64).ceil() as i64;
        }
    }

    /// WP_Query::set_found_posts. Returns the raw pre-filter count for query caching.
    fn set_found_posts<C: QueryContext>(
        &mut self,
        ctx: &mut C,
        limits: &str,
        count: usize,
        no_found_rows: bool,
        ppp: i64,
    ) -> Result<i64, QueryError> {
        if no_found_rows || count == 0 {
            return Ok(0);
        }
        let raw_found = if !limits.is_empty() {
            let rows = if ctx.hooks().observes_filter("found_posts_query") {
                let mut php_obj = None;
                let sql = filter_clause(
                    ctx,
                    "found_posts_query",
                    "SELECT FOUND_ROWS()".to_owned(),
                    &mut php_obj,
                    || self.php_object(),
                )?;
                ctx.query_column(&sql)?
            } else {
                ctx.hooks().record_unobserved_filter("found_posts_query");
                ctx.query_column("SELECT FOUND_ROWS()")?
            };
            rows.first()
                .map_or(0, |v| Value::String(v.clone()).to_int())
        } else {
            count as i64
        };
        self.apply_found_posts_raw(ctx, limits, count, raw_found, no_found_rows, ppp);
        Ok(raw_found)
    }

    /// WP_Query::parse_search.
    fn parse_search<C: QueryContext>(
        &mut self,
        ctx: &mut C,
        posts: &str,
        by_filename: bool,
    ) -> Result<String, QueryError> {
        let q = &mut self.vars;
        let mut s_value = stripslashes(&s(q, "s")?);
        if !self.get_s_nonempty && self.main {
            s_value = urldecode(&s_value);
        }
        s_value.retain(|c| *c != b'\r' && *c != b'\n');
        set(q, "s", Value::String(s_value.clone()));
        set(q, "search_terms_count", Value::Int(1));
        let terms: Vec<Vec<u8>> = if !var_empty(q, "sentence") {
            vec![s_value.clone()]
        } else {
            let matches = search_matches(&s_value);
            if matches.is_empty() {
                vec![s_value.clone()]
            } else {
                set(q, "search_terms_count", Value::Int(matches.len() as i64));
                let checked = parse_search_terms(ctx, &matches);
                if checked.is_empty() || checked.len() > 9 {
                    vec![s_value.clone()]
                } else {
                    checked
                }
            }
        };
        let q = &mut self.vars;
        let mut list = PhpArray::new();
        for (i, t) in terms.iter().enumerate() {
            list.insert(Key::Int(i as i64), Value::String(t.clone()));
        }
        set(q, "search_terms", Value::Array(list));
        let exact = !var_empty(q, "exact");
        let defaults = ["post_title", "post_excerpt", "post_content"];
        // search_columns (wrapped when not an array), intersected with the
        // defaults in the requested order; the parts array is keyed by column,
        // so a repeated column keeps its first position.
        let mut columns: Vec<&str> = Vec::new();
        if !var_empty(q, "search_columns") {
            let requested: Vec<Value> = match get(q, "search_columns") {
                Some(Value::Array(items)) => items.iter().map(|(_, v)| v.clone()).collect(),
                Some(other) => vec![other.clone()],
                None => Vec::new(),
            };
            for item in &requested {
                if !is_scalar(Some(item)) {
                    return Err(QueryError::Unsupported("non-scalar search columns"));
                }
                let name = php_string(Some(item))?;
                if let Some(column) = defaults.iter().find(|d| d.as_bytes() == name.as_slice())
                    && !columns.contains(column)
                {
                    columns.push(column);
                }
            }
        }
        if columns.is_empty() {
            columns = defaults.to_vec();
        }
        if ctx.hooks().has("post_search_columns", None, None).to_bool() {
            let mut list = PhpArray::new();
            for (i, c) in columns.iter().enumerate() {
                list.insert(Key::Int(i as i64), text(c.as_bytes()));
            }
            let search_term = get(q, "s").cloned().unwrap_or(Value::Null);
            let filtered = apply_filters(
                ctx,
                "post_search_columns",
                Value::Array(list),
                &[search_term],
            );
            let items: Vec<Value> = match filtered {
                Value::Array(items) => items.iter().map(|(_, v)| v.clone()).collect(),
                Value::Null => Vec::new(),
                other => vec![other],
            };
            // array_intersect() with the supported columns, in the filtered order.
            columns = Vec::new();
            for item in &items {
                let name = item.to_string_bytes();
                if let Some(column) = defaults.iter().find(|d| d.as_bytes() == name.as_slice())
                    && !columns.contains(column)
                {
                    columns.push(column);
                }
            }
            if columns.is_empty() {
                columns = defaults.to_vec();
            }
        }
        let prefix_value = apply_filters(ctx, "wp_query_search_exclusion_prefix", text(b"-"), &[]);
        let exclusion = php_string(Some(&prefix_value))?;
        let mut search = String::new();
        let mut searchand = "";
        let mut orderby_title = PhpArray::new();
        for term in &terms {
            let exclude =
                !exclusion.is_empty() && prefix_value.to_bool() && term.starts_with(&exclusion);
            let (like_op, andor_op, term) = if exclude {
                ("NOT LIKE", "AND", term[1.min(term.len())..].to_vec())
            } else {
                ("LIKE", "OR", term.clone())
            };
            let n: &[u8] = if exact { b"" } else { b"%" };
            if !exact && !exclude {
                let like = [b"%".as_slice(), &esc_like(&term), b"%"].concat();
                let next = orderby_title.iter().count() as i64;
                orderby_title.insert(
                    Key::Int(next),
                    text(format!("{posts}.post_title LIKE {}", quote(&like)?).as_bytes()),
                );
            }
            let like = [n, &esc_like(&term), n].concat();
            let mut parts: Vec<String> = columns
                .iter()
                .map(|c| Ok(format!("({posts}.{c} {like_op} {})", quote(&like)?)))
                .collect::<Result<_, QueryError>>()?;
            if by_filename {
                parts.push(format!("(sq1.meta_value {like_op} {})", quote(&like)?));
            }
            search += &format!("{searchand}({})", parts.join(&format!(" {andor_op} ")));
            searchand = " AND ";
        }
        set(
            &mut self.vars,
            "search_orderby_title",
            Value::Array(orderby_title),
        );
        if !search.is_empty() {
            search = format!(" AND ({search}) ");
            if ctx.current_user_id() == 0 {
                search += &format!(" AND ({posts}.post_password = '') ");
            }
        }
        Ok(search)
    }

    /// WP_Query::parse_search_order.
    fn parse_search_order(&self, posts: &str) -> Result<String, QueryError> {
        let q = &self.vars;
        let titles: Vec<String> = match get(q, "search_orderby_title") {
            Some(Value::Array(list)) => list
                .iter()
                .map(|(_, v)| php_string(Some(v)).and_then(|v| sql_text(&v)))
                .collect::<Result<_, _>>()?,
            _ => Vec::new(),
        };
        if int(get(q, "search_terms_count")) <= 1 {
            return Ok(format!(
                "{} DESC",
                titles.first().cloned().unwrap_or_default()
            ));
        }
        let search = s(q, "s")?;
        let negated = search.iter().enumerate().any(|(i, c)| {
            *c == b'-'
                && (i == 0 || matches!(search[i - 1], b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c))
        });
        let like = if negated {
            None
        } else {
            Some([b"%".as_slice(), &esc_like(&search), b"%"].concat())
        };
        let mut order = String::new();
        if let Some(like) = &like {
            order += &format!("WHEN {posts}.post_title LIKE {} THEN 1 ", quote(like)?);
        }
        if titles.len() < 7 {
            order += &format!("WHEN {} THEN 2 ", titles.join(" AND "));
            if titles.len() > 1 {
                order += &format!("WHEN {} THEN 3 ", titles.join(" OR "));
            }
        }
        if let Some(like) = &like {
            order += &format!("WHEN {posts}.post_excerpt LIKE {} THEN 4 ", quote(like)?);
            order += &format!("WHEN {posts}.post_content LIKE {} THEN 5 ", quote(like)?);
        }
        Ok(if order.is_empty() {
            order
        } else {
            format!("(CASE {order}ELSE 6 END)")
        })
    }
}

/// apply_filters_ref_array( $name, array( $clause, &$this ) ) on an SQL clause.
/// Skips materializing `php_object()` and clause `Value` when unobserved while
/// preserving `did_filter( $name )`.
fn filter_clause<C: QueryContext>(
    ctx: &mut C,
    name: &str,
    clause: String,
    this: &mut Option<Value>,
    build_this: impl FnOnce() -> Value,
) -> Result<String, QueryError> {
    if !ctx.hooks().observes_filter(name) {
        ctx.hooks().record_unobserved_filter(name);
        return Ok(clause);
    }
    let obj = this.get_or_insert_with(build_this);
    // apply_filters_ref_array( $name, array( $clause, &$this ) ).
    match apply_filters(
        ctx,
        name,
        text(clause.as_bytes()),
        std::slice::from_ref(obj),
    ) {
        Value::String(v) => sql_text(&v),
        Value::Int(n) => Ok(n.to_string()),
        Value::Null | Value::Bool(false) => Ok(String::new()),
        _ => Err(QueryError::Unsupported("non-string SQL clause filters")),
    }
}

/// Post objects (or arrays) a filter returned, back as `posts` rows.
fn rows_from_posts(value: &Value) -> Result<Vec<Row>, QueryError> {
    let Value::Array(list) = value else {
        return Err(QueryError::Unsupported("non-array post lists from filters"));
    };
    let mut rows = Vec::new();
    for (_, post) in list.iter() {
        let props = match post {
            Value::Object { properties, .. } => properties,
            Value::Array(properties) => properties,
            _ => return Err(QueryError::Unsupported("non-object posts from filters")),
        };
        let mut row: Row = Vec::new();
        for (key, value) in props.iter() {
            let name = match key {
                Key::String(s) => String::from_utf8_lossy(s).into_owned(),
                Key::Int(n) => n.to_string(),
            };
            if name == "filter" {
                continue;
            }
            row.push((name, Some(value.to_string_bytes())));
        }
        rows.push(row);
    }
    Ok(rows)
}

/// `(array) posts_clauses` read back as `$clauses['where'] ?? ''` and so on.
fn read_clauses(clauses: Value) -> Result<[String; 7], QueryError> {
    let Value::Array(clauses) = clauses else {
        return Err(QueryError::Unsupported("non-array posts_clauses"));
    };
    let mut out: [String; 7] = Default::default();
    for (slot, name) in out.iter_mut().zip([
        "where", "groupby", "join", "orderby", "distinct", "fields", "limits",
    ]) {
        *slot = match clauses.get(&Key::from_bytes(name.as_bytes().to_vec())) {
            Some(Value::String(v)) => sql_text(v)?,
            Some(Value::Null) | None => String::new(),
            Some(other) => sql_text(&other.to_string_bytes())?,
        };
    }
    Ok(out)
}

/// The comment_feed_* filters WP_Query applies unless filters are suppressed.
#[allow(clippy::type_complexity)]
fn comment_feed_clauses<C: QueryContext>(
    ctx: &mut C,
    cjoin: String,
    cwhere: String,
    cgroupby: String,
    suppress: &Option<Value>,
) -> Result<(String, String, String, String, String), QueryError> {
    let rss = opt(ctx, "posts_per_rss")?;
    let limits = format!("LIMIT {}", rss.to_int().unsigned_abs());
    if suppress.as_ref().is_some_and(Value::to_bool) {
        // The source leaves $corderby/$climits unset when filters are suppressed.
        return Ok((cjoin, cwhere, cgroupby, String::new(), String::new()));
    }
    let mut run = |name: &str, value: String| -> Result<String, QueryError> {
        match apply_filters(ctx, name, text(value.as_bytes()), &[]) {
            Value::String(v) => sql_text(&v),
            Value::Null | Value::Bool(false) => Ok(String::new()),
            _ => Err(QueryError::Unsupported("non-string comment feed clause")),
        }
    };
    Ok((
        run("comment_feed_join", cjoin)?,
        run("comment_feed_where", cwhere)?,
        run("comment_feed_groupby", cgroupby)?,
        run("comment_feed_orderby", "comment_date_gmt DESC".into())?,
        run("comment_feed_limits", limits)?,
    ))
}

/// wpdb::esc_like.
fn esc_like(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for &c in text {
        if matches!(c, b'_' | b'%' | b'\\') {
            out.push(b'\\');
        }
        out.push(c);
    }
    out
}

fn stripslashes(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if text[i] == b'\\' {
            i += 1;
            if i < text.len() {
                out.push(if text[i] == b'0' { 0 } else { text[i] });
            }
        } else {
            out.push(text[i]);
        }
        i += 1;
    }
    out
}

pub(crate) use wprs_php::functions::urldecode;

/// preg_match_all('/".*?("|$)|((?<=[\t ",+])|^)[^\t ",+]+/', $s).
fn search_matches(s: &[u8]) -> Vec<Vec<u8>> {
    let sep = |c: u8| matches!(c, b'\t' | b' ' | b'"' | b',' | b'+');
    let mut out = Vec::new();
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'"' {
            // `.` stops at LF; the quote alternative needs a closing quote or the end.
            let rest = &s[i + 1..];
            let line_end = rest.iter().position(|c| *c == b'\n').unwrap_or(rest.len());
            if let Some(close) = rest[..line_end].iter().position(|c| *c == b'"') {
                out.push(s[i..i + 2 + close].to_vec());
                i += 2 + close;
                continue;
            }
            if line_end == rest.len() {
                out.push(s[i..].to_vec());
                break;
            }
        }
        if !sep(s[i]) && (i == 0 || sep(s[i - 1])) {
            let len = s[i..].iter().position(|c| sep(*c)).unwrap_or(s.len() - i);
            out.push(s[i..i + len].to_vec());
            i += len;
            continue;
        }
        i += 1;
    }
    out
}

/// WP_Query::parse_search_terms with the pinned English stopwords.
fn parse_search_terms<C: QueryContext>(ctx: &mut C, terms: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let words = "about,an,are,as,at,be,by,com,for,from,how,in,is,it,of,on,or,that,the,this,to,was,what,when,where,who,will,with,www";
    let mut list = PhpArray::new();
    for (i, w) in words.split(',').enumerate() {
        list.insert(Key::Int(i as i64), text(w.as_bytes()));
    }
    let stopwords: Vec<Vec<u8>> =
        match apply_filters(ctx, "wp_search_stopwords", Value::Array(list), &[]) {
            Value::Array(list) => list
                .iter()
                .filter_map(|(_, v)| match v {
                    Value::String(s) => Some(s.clone()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
    let mut checked = Vec::new();
    for term in terms {
        let quoted = term.len() >= 3 && term.first() == Some(&b'"') && term.last() == Some(&b'"');
        let strip: &[u8] = if quoted { b"\"'" } else { b"\"' " };
        let start = term
            .iter()
            .position(|c| !strip.contains(c))
            .unwrap_or(term.len());
        let end = term
            .iter()
            .rposition(|c| !strip.contains(c))
            .map_or(start, |i| i + 1);
        let term = term[start..end].to_vec();
        if term.is_empty()
            || term == b"0"
            || (term.len() == 1 && (term[0].is_ascii_alphabetic() || term[0] == b'-'))
        {
            continue;
        }
        // mb_strtolower: ASCII lowering matches for the ASCII stopword list.
        if stopwords.contains(&term.to_ascii_lowercase()) && term.is_ascii() {
            continue;
        }
        checked.push(term);
    }
    checked
}

fn parse_order(order: Option<&Value>) -> String {
    match order {
        Some(Value::String(o)) if !o.is_empty() && o != b"0" => {
            if o.eq_ignore_ascii_case(b"ASC") {
                "ASC".into()
            } else {
                "DESC".into()
            }
        }
        _ => "DESC".into(),
    }
}

/// WP_Query::parse_orderby without meta clauses.
fn parse_orderby<C: QueryContext>(
    ctx: &mut C,
    posts: &str,
    vars: &PhpArray,
    meta: &MetaQuery,
    orderby: &[u8],
    text_orders: &mut Vec<PhpArray>,
) -> Result<Option<String>, QueryError> {
    let name = std::str::from_utf8(orderby).unwrap_or("");
    // The meta keys: the primary clause's key, meta_value(_num) and the
    // clause keys, once any meta clause exists.
    if let Some((_, primary)) = meta.clauses.first() {
        let field = |c: &PhpArray, n: &str| c.get(&key(n)).cloned().unwrap_or(Value::Null);
        let text_of = |v: Value| php_string(Some(&v)).unwrap_or_default();
        let primary_key = match field(primary, "key") {
            v if v.to_bool() && is_scalar(Some(&v)) => Some(text_of(v)),
            _ => None,
        };
        let alias = String::from_utf8_lossy(&text_of(field(primary, "alias"))).into_owned();
        let core = [
            "post_name",
            "post_author",
            "post_date",
            "post_title",
            "post_modified",
            "post_parent",
            "post_type",
            "name",
            "author",
            "date",
            "title",
            "modified",
            "parent",
            "type",
            "ID",
            "menu_order",
            "comment_count",
            "rand",
            "post__in",
            "post_parent__in",
            "post_name__in",
        ];
        if !core.contains(&name) {
            if primary_key.as_deref() == Some(orderby) || name == "meta_value" {
                text_orders.push(primary.clone());
                return Ok(Some(if field(primary, "type").to_bool() {
                    let cast =
                        String::from_utf8_lossy(&text_of(field(primary, "cast"))).into_owned();
                    format!("CAST({alias}.meta_value AS {cast})")
                } else {
                    format!("{alias}.meta_value")
                }));
            }
            if name == "meta_value_num" {
                return Ok(Some(format!("{alias}.meta_value+0")));
            }
            if let Some((_, clause)) = meta.clauses.iter().find(|(k, _)| k.as_bytes() == orderby) {
                text_orders.push(clause.clone());
                let alias = String::from_utf8_lossy(&text_of(field(clause, "alias"))).into_owned();
                let cast = String::from_utf8_lossy(&text_of(field(clause, "cast"))).into_owned();
                return Ok(Some(format!("CAST({alias}.meta_value AS {cast})")));
            }
        }
    }
    Ok(match name {
        "post_name" | "post_author" | "post_date" | "post_title" | "post_modified"
        | "post_parent" | "post_type" | "ID" | "menu_order" | "comment_count" => {
            Some(format!("{posts}.{name}"))
        }
        "name" | "author" | "date" | "title" | "modified" | "parent" | "type" => {
            Some(format!("{posts}.post_{name}"))
        }
        "rand" => Some("RAND()".into()),
        "post__in" => {
            let ids = absint_list(get(vars, "post__in"))?;
            (!ids.is_empty()).then(|| format!("FIELD({posts}.ID,{})", join_ids(&ids)))
        }
        "post_parent__in" => {
            let ids = absint_list(get(vars, "post_parent__in"))?;
            (!ids.is_empty()).then(|| {
                let joined = ids.iter().map(i64::to_string).collect::<Vec<_>>();
                format!("FIELD( {posts}.post_parent,{} )", joined.join(", "))
            })
        }
        "post_name__in" => match get(vars, "post_name__in") {
            Some(Value::Array(names)) if !names.is_empty() => {
                let mut quoted = Vec::with_capacity(names.len());
                for (_, v) in names.iter() {
                    let raw = php_string(Some(v))?;
                    let slug = sanitize_title_for_query(ctx, &raw)?;
                    quoted.push(crate::quote(&slug)?);
                }
                Some(format!("FIELD( {posts}.post_name,{} )", quoted.join(",")))
            }
            _ => None,
        },
        _ if name.to_ascii_uppercase().starts_with("RAND(") => {
            return Err(QueryError::Unsupported("seeded RAND orderby"));
        }
        _ => None,
    })
}

fn id_list(value: Option<&Value>) -> Result<Vec<Value>, QueryError> {
    match value {
        Some(Value::Array(list)) => Ok(list.iter().map(|(_, v)| v.clone()).collect()),
        Some(Value::String(s)) => Ok(s
            .split(|c| matches!(c, b',' | b' ' | b'\t' | b'\n' | b'\r'))
            .filter(|p| !p.is_empty())
            .map(|p| Value::String(p.to_vec()))
            .collect()),
        Some(Value::Int(n)) => Ok(vec![Value::Int(*n)]),
        _ => Ok(Vec::new()),
    }
}
/// array_map( 'absint', (array) $list ).
fn absint_list(value: Option<&Value>) -> Result<Vec<i64>, QueryError> {
    Ok(id_list(value)?
        .iter()
        .map(|v| v.to_int().unsigned_abs() as i64)
        .collect())
}
fn join_ids(ids: &[i64]) -> String {
    ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",")
}

/// formatting.php::sanitize_title_for_query.
pub(crate) fn sanitize_title_for_query<C: QueryContext>(
    ctx: &mut C,
    title: &[u8],
) -> Result<Vec<u8>, QueryError> {
    Ok(wprs_formatting::slug::sanitize_title_for_query::<
        _,
        std::convert::Infallible,
    >(ctx, title)?)
}

/// Load full post rows for split-query IDs in the requested order
/// (_prime_post_caches then get_post).
fn load_posts<C: QueryContext>(
    ctx: &mut C,
    _posts: &str,
    ids: &[i64],
) -> Result<Vec<Row>, QueryError> {
    crate::cache::prime_post_caches(ctx, ids, false)?;
    Ok(ids
        .iter()
        .filter_map(|&id| ctx.cache().get_post(id))
        .collect())
}

/// taxonomy.php::get_term_by for the fields WP_Query uses.
fn term_by<C: QueryContext>(
    ctx: &mut C,
    field: &str,
    value: &Value,
    taxonomy: &str,
) -> Result<Option<(i64, Vec<u8>)>, QueryError> {
    Ok(term_row(ctx, field, value, taxonomy)?.map(|row| {
        let get = |name: &str| {
            row.iter()
                .find(|(n, _)| n == name)
                .and_then(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        (Value::String(get("term_id")).to_int(), get("slug"))
    }))
}

/// get_term / get_term_by row (terms joined with term_taxonomy), raw filter.
fn term_row<C: QueryContext>(
    ctx: &mut C,
    field: &str,
    value: &Value,
    taxonomy: &str,
) -> Result<Option<Row>, QueryError> {
    let prefix = ctx.table_prefix();
    let condition = match field {
        "slug" => {
            let raw = php_string(Some(value))?;
            let slug = wprs_formatting::slug::sanitize_title::<_, std::convert::Infallible>(
                ctx, &raw, b"",
            )?;
            format!("t.slug = {}", quote(&slug)?)
        }
        "term_id" | "id" | "ID" => format!("t.term_id = {}", value.to_int()),
        _ => return Err(QueryError::Unsupported("get_term_by field")),
    };
    let sql = format!(
        "SELECT t.*, tt.* FROM {prefix}terms AS t INNER JOIN {prefix}term_taxonomy AS tt ON t.term_id = tt.term_id WHERE tt.taxonomy = {} AND {condition} LIMIT 1",
        quote(taxonomy.as_bytes())?
    );
    let cache_key = format!("term_row:{sql}");
    let rows = crate::cache::cached_term_query(ctx, &cache_key, &sql)?;
    Ok(rows.into_iter().next())
}

/// post-formats.php::get_post_format_string.
pub fn get_post_format_string(slug: &[u8]) -> &'static str {
    if !Value::String(slug.to_vec()).to_bool() {
        return "Standard";
    }
    match slug {
        b"standard" => "Standard",
        b"aside" => "Aside",
        b"chat" => "Chat",
        b"gallery" => "Gallery",
        b"link" => "Link",
        b"image" => "Image",
        b"quote" => "Quote",
        b"status" => "Status",
        b"video" => "Video",
        b"audio" => "Audio",
        _ => "",
    }
}

/// WP_Query::get_queried_object.
#[derive(Debug, Clone)]
pub enum QueriedObject {
    Term(Row),
    Post(Row),
    /// A user (get_userdata succeeded) by ID.
    User(i64),
}

/// WP_Query::get_queried_object and get_queried_object_id.
pub fn get_queried_object<C: QueryContext>(
    ctx: &mut C,
    query: &WpQuery,
) -> Result<(Option<QueriedObject>, i64), QueryError> {
    // parse_query already set the queried object for a found `pagename`.
    if let (Some(post), Some(id)) = (&query.queried_post, query.queried_object_id) {
        return Ok((Some(QueriedObject::Post(post.clone())), id));
    }
    let f = query.flags;
    let truthy = |name: &str| get(&query.vars, name).is_some_and(|v| v.to_bool());
    if f.is_category || f.is_tag || f.is_tax {
        let term = if f.is_category {
            if truthy("cat") {
                term_row(ctx, "term_id", get(&query.vars, "cat").unwrap(), "category")?
            } else if truthy("category_name") {
                term_row(
                    ctx,
                    "slug",
                    get(&query.vars, "category_name").unwrap(),
                    "category",
                )?
            } else {
                None
            }
        } else if f.is_tag {
            if truthy("tag_id") {
                term_row(
                    ctx,
                    "term_id",
                    get(&query.vars, "tag_id").unwrap(),
                    "post_tag",
                )?
            } else if truthy("tag") {
                term_row(ctx, "slug", get(&query.vars, "tag").unwrap(), "post_tag")?
            } else {
                None
            }
        } else if let Some((taxonomy, terms, field)) = query.tax_query.queried_terms.first()
            && let Some(first) = terms.first()
        {
            let field = if field == "term_id" {
                "term_id"
            } else {
                field.as_str()
            };
            term_row(ctx, field, first, taxonomy)?
        } else {
            None
        };
        // get_term()'s `get_post_format` filter: _post_format_get_term.
        let term = term.map(|mut row| {
            if post_field(&row, "taxonomy") == Some(b"post_format")
                && let Some(slug) = post_field(&row, "slug").map(<[u8]>::to_vec)
            {
                let short = String::from_utf8_lossy(&slug).replace("post-format-", "");
                let name = get_post_format_string(short.as_bytes()).as_bytes().to_vec();
                for (field, value) in row.iter_mut() {
                    if field == "name" {
                        *value = Some(name.clone());
                    }
                }
            }
            row
        });
        return Ok(match term {
            Some(row) => {
                let id = row
                    .iter()
                    .find(|(n, _)| n == "term_id")
                    .and_then(|(_, v)| v.clone())
                    .map_or(0, |v| Value::String(v).to_int());
                (Some(QueriedObject::Term(row)), id)
            }
            None => (None, 0),
        });
    }
    if f.is_post_type_archive {
        return Err(QueryError::Unsupported("post type archive queried objects"));
    }
    if f.is_posts_page {
        // get_post( get_option( 'page_for_posts' ) ).
        let id = opt(ctx, "page_for_posts")?.to_int();
        if id > 0
            && let Some(post) = crate::cache::get_post(ctx, id)?
        {
            let id = post_id(&post);
            return Ok((Some(QueriedObject::Post(post)), id));
        }
        return Ok((None, 0));
    }
    if f.is_singular
        && let Some(post) = query.posts.first()
    {
        return Ok((Some(QueriedObject::Post(post.clone())), post_id(post)));
    }
    if f.is_author {
        let author = get(&query.vars, "author").map_or(0, |v| v.to_int());
        if author == 0 {
            if truthy("author_name") {
                let name = php_string(get(&query.vars, "author_name"))?;
                // get_user_by( 'slug' ) found the row, so get_userdata succeeds.
                if let Some(id) = user_id_by_slug(ctx, &name)?
                    && id != 0
                {
                    return Ok((Some(QueriedObject::User(id)), id));
                }
            }
            return Ok((None, 0));
        }
        let exists = crate::cache::get_user(ctx, author)?.is_some();
        return Ok((exists.then_some(QueriedObject::User(author)), author));
    }
    Ok((None, 0))
}

/// WP_Query::get_queried_object presence for taxonomy archives (handle_404).
pub fn queried_term_exists<C: QueryContext>(
    ctx: &mut C,
    query: &WpQuery,
) -> Result<bool, QueryError> {
    let f = query.flags;
    if f.is_category || f.is_tag || f.is_tax {
        if f.is_category {
            let cat = int(get(&query.vars, "cat"));
            if cat != 0 {
                return Ok(term_by(ctx, "term_id", &Value::Int(cat), "category")?.is_some());
            }
        }
        if f.is_tag {
            let tag_id = int(get(&query.vars, "tag_id"));
            if tag_id != 0 {
                return Ok(term_by(ctx, "term_id", &Value::Int(tag_id), "post_tag")?.is_some());
            }
        }
        if let Some((taxonomy, terms, field)) = query.tax_query.queried_terms.first()
            && let Some(first) = terms.first()
        {
            return Ok(term_by(ctx, field, first, taxonomy)?.is_some());
        }
        return Ok(false);
    }
    Err(QueryError::Unsupported(
        "queried objects outside taxonomy archives",
    ))
}

/// sanitize_term_field('slug', $value, 0, 'post_tag', 'db'): the
/// `pre_term_slug` default (sanitize_title), then registered filters.
fn term_slug_db<C: QueryContext>(ctx: &mut C, value: &[u8]) -> Result<Vec<u8>, QueryError> {
    let slug =
        wprs_formatting::slug::sanitize_title::<_, std::convert::Infallible>(ctx, value, b"")?;
    let slug = match apply_filters(
        ctx,
        "pre_term_slug",
        Value::String(slug),
        &[text(b"post_tag")],
    ) {
        Value::String(v) => v,
        _ => return Err(QueryError::Unsupported("non-string pre_term_slug")),
    };
    match apply_filters(ctx, "pre_post_tag_slug", Value::String(slug), &[]) {
        Value::String(v) => Ok(v),
        _ => Err(QueryError::Unsupported("non-string pre_post_tag_slug")),
    }
}
fn push_list(q: &mut PhpArray, name: &str, value: Value) {
    let mut list = match get(q, name) {
        Some(Value::Array(list)) => list.clone(),
        _ => PhpArray::new(),
    };
    let next = list
        .iter()
        .filter_map(|(k, _)| {
            if let Key::Int(n) = k {
                Some(*n + 1)
            } else {
                None
            }
        })
        .max()
        .unwrap_or(0);
    list.insert(Key::Int(next), value);
    set(q, name, Value::Array(list));
}
/// PHP sort() on string lists (reindexed, byte order for non-numeric slugs).
fn sort_strings(q: &mut PhpArray, name: &str) -> Result<(), QueryError> {
    let Some(Value::Array(list)) = get(q, name).cloned() else {
        return Ok(());
    };
    let mut values: Vec<Vec<u8>> = list
        .iter()
        .map(|(_, v)| php_string(Some(v)))
        .collect::<Result<_, _>>()?;
    if values
        .iter()
        .any(|v| Value::String(v.clone()).numeric_value().is_some())
    {
        return Err(QueryError::Unsupported("numeric tag slug sorting"));
    }
    values.sort();
    let mut sorted = PhpArray::new();
    for (i, v) in values.into_iter().enumerate() {
        sorted.insert(Key::Int(i as i64), Value::String(v));
    }
    set(q, name, Value::Array(sorted));
    Ok(())
}

/// WP_Query::parse_tax_query for the built-in taxonomy variables.
fn parse_tax_query<C: QueryContext>(
    ctx: &mut C,
    q: &mut PhpArray,
    is_singular: bool,
    query_vars_changed: bool,
) -> Result<TaxQuery, QueryError> {
    // A `tax_query` array is the base; the built-in variables append
    // first-order clauses to it, under its relation.
    let mut tax = match get(q, "tax_query") {
        Some(Value::Array(tax_query)) if !tax_query.is_empty() => TaxQuery::from_array(tax_query)?,
        _ => TaxQuery::from_array(&PhpArray::new())?,
    };
    let mut clauses: Vec<Clause> = Vec::new();
    // `taxonomy` and `term`: one slug clause after the tax_query ones.
    if !var_empty(q, "taxonomy") && !var_empty(q, "term") {
        let (Some(Value::String(taxonomy)), Some(Value::String(term))) =
            (get(q, "taxonomy").cloned(), get(q, "term").cloned())
        else {
            return Err(QueryError::Unsupported(
                "non-string taxonomy/term query variables",
            ));
        };
        let Some(registered) = registry::taxonomy(&taxonomy) else {
            return Err(QueryError::Unsupported(
                "taxonomy/term for unregistered taxonomies",
            ));
        };
        clauses.push(Clause::new(registered.name, vec![Value::String(term)]).field("slug"));
    }
    for t in registry::TAXONOMIES {
        if t.name == "post_tag" {
            continue;
        }
        let Some(var) = t.query_var else { continue };
        if var_empty(q, var) {
            continue;
        }
        let mut value = match get(q, var) {
            Some(Value::String(s)) => s.clone(),
            _ => return Err(QueryError::Unsupported("array taxonomy query variables")),
        };
        if t.rewrite_hierarchical {
            // wp_basename: trailing slashes trimmed, last path segment.
            while value.last() == Some(&b'/') {
                value.pop();
            }
            if let Some(pos) = value.iter().rposition(|c| *c == b'/' || *c == b'\\') {
                value = value[pos + 1..].to_vec();
            }
            set(q, var, Value::String(value.clone()));
        }
        let mut terms: Vec<Vec<u8>> = value.split(|c| *c == b',').map(ptrim).collect();
        terms.sort();
        let joined = terms.join(&b","[..]);
        if joined.contains(&b'+') {
            for term in joined.split(|c| *c == b'+').filter(|p| !p.is_empty()) {
                clauses.push(Clause::new(t.name, vec![Value::String(term.to_vec())]).field("slug"));
            }
        } else {
            let parts: Vec<Value> = joined
                .split(|c| *c == b',')
                .filter(|p| !p.is_empty())
                .map(|p| Value::String(p.to_vec()))
                .collect();
            clauses.push(Clause::new(t.name, parts).field("slug"));
        }
    }
    let cat = s(q, "cat")?;
    if !cat.is_empty() && cat != b"0" && !is_singular {
        let decoded = urldecode(&cat);
        let mut ids: Vec<i64> = decoded
            .split(|c| matches!(c, b',' | b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c))
            .filter(|p| !p.is_empty())
            .map(|p| Value::String(p.to_vec()).to_int())
            .collect();
        if ids.is_empty() {
            ids.push(0);
        }
        ids.sort();
        set(q, "cat", text(join_ids(&ids).as_bytes()));
        let cat_in: Vec<Value> = ids
            .iter()
            .filter(|n| **n > 0)
            .map(|n| Value::Int(*n))
            .collect();
        let cat_not_in: Vec<Value> = ids
            .iter()
            .filter(|n| **n < 0)
            .map(|n| Value::Int(n.saturating_abs()))
            .collect();
        if !cat_in.is_empty() {
            clauses.push(
                Clause::new("category", cat_in)
                    .field("term_id")
                    .children(true),
            );
        }
        if !cat_not_in.is_empty() {
            clauses.push(
                Clause::new("category", cat_not_in)
                    .field("term_id")
                    .operator("NOT IN")
                    .children(true),
            );
        }
    }
    // A single category__and term becomes category__in.
    if !var_empty(q, "category__and") {
        let and = php_array_cast(get(q, "category__and"));
        if and.iter().count() == 1 {
            let first = absint(and.iter().next().map(|(_, v)| v));
            if !matches!(
                get(q, "category__in"),
                None | Some(Value::Null) | Some(Value::Array(_))
            ) {
                return Err(QueryError::Unsupported(
                    "scalar category__in with a single category__and",
                ));
            }
            push_list(q, "category__in", Value::Int(first));
            q.remove(&Key::from_bytes(b"category__and".to_vec()));
        }
    }
    for (name, operator, field, children) in [
        ("category__in", "IN", true, Some(false)),
        ("category__not_in", "NOT IN", false, Some(false)),
        ("category__and", "AND", true, Some(false)),
    ] {
        if let Some(ids) = term_id_list(q, name)? {
            let mut clause = Clause::new("category", ids).operator(operator);
            if field {
                clause = clause.field("term_id");
            }
            if let Some(children) = children {
                clause = clause.children(children);
            }
            clauses.push(clause);
        }
    }
    let tag = s(q, "tag")?;
    if !tag.is_empty() && !is_singular && query_vars_changed {
        let space = |c: &u8| matches!(c, b'\r' | b'\n' | b'\t' | b' ');
        let cat = s(q, "cat")?;
        if tag.contains(&b',') {
            for part in tag
                .split(|c| *c == b',' || space(c))
                .filter(|p| !p.is_empty())
            {
                let slug = term_slug_db(ctx, part)?;
                push_list(q, "tag_slug__in", Value::String(slug));
            }
            sort_strings(q, "tag_slug__in")?;
        } else if tag.iter().any(|c| *c == b'+' || space(c)) || (!cat.is_empty() && cat != b"0") {
            for part in tag
                .split(|c| *c == b'+' || space(c))
                .filter(|p| !p.is_empty())
            {
                let slug = term_slug_db(ctx, part)?;
                push_list(q, "tag_slug__and", Value::String(slug));
            }
        } else {
            let slug = term_slug_db(ctx, &tag)?;
            set(q, "tag", Value::String(slug.clone()));
            push_list(q, "tag_slug__in", Value::String(slug));
            sort_strings(q, "tag_slug__in")?;
        }
    }
    if !var_empty(q, "tag_id") {
        let id = absint(get(q, "tag_id"));
        set(q, "tag_id", Value::Int(id));
        clauses.push(Clause::new("post_tag", vec![Value::Int(id)]));
    }
    for (name, operator) in [
        ("tag__in", "IN"),
        ("tag__not_in", "NOT IN"),
        ("tag__and", "AND"),
    ] {
        if let Some(ids) = term_id_list(q, name)? {
            clauses.push(Clause::new("post_tag", ids).operator(operator));
        }
    }
    for (name, operator) in [("tag_slug__in", None), ("tag_slug__and", Some("AND"))] {
        let Some(Value::Array(slugs)) = get(q, name).cloned() else {
            continue;
        };
        if slugs.is_empty() {
            continue;
        }
        let mut terms: Vec<Vec<u8>> = Vec::new();
        for (_, slug) in slugs.iter() {
            let clean = sanitize_title_for_query(ctx, &php_string(Some(slug))?)?;
            if !terms.contains(&clean) {
                terms.push(clean);
            }
        }
        terms.sort();
        let mut list = PhpArray::new();
        for (i, t) in terms.iter().enumerate() {
            list.insert(Key::Int(i as i64), Value::String(t.clone()));
        }
        set(q, name, Value::Array(list));
        let clause =
            Clause::new("post_tag", terms.into_iter().map(Value::String).collect()).field("slug");
        clauses.push(match operator {
            Some(op) => clause.operator(op),
            None => clause,
        });
    }
    for clause in clauses {
        tax.push(clause);
    }
    do_action(ctx, "parse_tax_query", &[]);
    Ok(tax)
}

/// preg_match('/^[^%]*%(?:postname)%/', $permalink_structure).
fn starts_with_postname_tag(structure: &[u8]) -> bool {
    structure
        .iter()
        .position(|c| *c == b'%')
        .is_some_and(|at| structure[at..].starts_with(b"%postname%"))
}

/// PHP `(array) $value` as strings (foreach over post types).
fn array_cast_strings(value: Option<&Value>) -> Result<Vec<Vec<u8>>, QueryError> {
    match value {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(list)) => list.iter().map(|(_, v)| php_string(Some(v))).collect(),
        Some(v) => Ok(vec![php_string(Some(v))?]),
    }
}

/// formatting.php::wp_basename without a suffix. urlencode() turns `\` into
/// %5C, which is then replaced by `/`, so both separate path segments.
fn wp_basename(path: &[u8]) -> Vec<u8> {
    let sep = |c: &u8| *c == b'/' || *c == b'\\';
    let end = path.iter().rposition(|c| !sep(c)).map_or(0, |i| i + 1);
    let trimmed = &path[..end];
    let start = trimmed.iter().rposition(sep).map_or(0, |i| i + 1);
    trimmed[start..].to_vec()
}

/// get_user_by( 'slug', $value ) through WP_User::get_data_by: the user ID.
fn user_id_by_slug<C: QueryContext>(ctx: &mut C, value: &[u8]) -> Result<Option<i64>, QueryError> {
    let value = ptrim(value);
    if value.is_empty() || value == b"0" {
        return Ok(None);
    }
    let prefix = ctx.table_prefix();
    let rows = ctx.query_rows(&format!(
        "SELECT * FROM {prefix}users WHERE user_nicename = {} LIMIT 1",
        quote(&value)?
    ))?;
    Ok(rows
        .first()
        .map(|row| Value::String(post_field(row, "ID").unwrap_or_default().to_vec()).to_int()))
}

/// `(array) $value`.
fn php_array_cast(value: Option<&Value>) -> PhpArray {
    match value {
        None | Some(Value::Null) => PhpArray::new(),
        Some(Value::Array(list)) => list.clone(),
        Some(scalar) => {
            let mut list = PhpArray::new();
            list.insert(Key::Int(0), scalar.clone());
            list
        }
    }
}

/// `array_map( 'absint', array_unique( (array) $q[$name] ) )`, sorted and
/// stored back, for a non-empty term ID query variable.
fn term_id_list(q: &mut PhpArray, name: &str) -> Result<Option<Vec<Value>>, QueryError> {
    if var_empty(q, name) {
        return Ok(None);
    }
    let list = php_array_cast(get(q, name));
    // array_unique compares the string forms and keeps the first occurrence.
    let mut seen: Vec<Vec<u8>> = Vec::new();
    let mut ids: Vec<i64> = Vec::new();
    for (_, value) in list.iter() {
        if matches!(value, Value::Array(_)) {
            return Err(QueryError::Unsupported("nested term ID query variables"));
        }
        let text = php_string(Some(value))?;
        if seen.contains(&text) {
            continue;
        }
        seen.push(text);
        ids.push(absint(Some(value)));
    }
    ids.sort();
    let mut stored = PhpArray::new();
    for (index, id) in ids.iter().enumerate() {
        stored.insert(Key::Int(index as i64), Value::Int(*id));
    }
    set(q, name, Value::Array(stored));
    Ok(Some(ids.into_iter().map(Value::Int).collect()))
}

fn set_post_field(post: &mut Row, name: &str, value: Vec<u8>) {
    match post.iter_mut().find(|(column, _)| column == name) {
        Some((_, slot)) => *slot = Some(value),
        None => post.push((name.to_string(), Some(value))),
    }
}

/// revision.php::_set_preview: the post's autosave (wp_get_post_autosave,
/// any author) replaces its content, title and excerpt after
/// sanitize_post( 'display' ).
fn set_preview<C: QueryContext>(ctx: &mut C, post: &mut Row) -> Result<(), QueryError> {
    for hook in [
        "post_content",
        "post_title",
        "post_excerpt",
        "get_the_terms",
        "get_post_metadata",
    ] {
        if ctx.hooks().has(hook, None, None).to_bool() {
            return Err(QueryError::Unsupported(
                "callbacks on autosave preview filters",
            ));
        }
    }
    let id = post_id(post);
    let prefix = ctx.table_prefix();
    let autosave = ctx
        .query_rows(&format!(
            "SELECT * FROM {prefix}posts WHERE {prefix}posts.post_name = '{id}-autosave-v1' AND {prefix}posts.post_parent = {id} AND {prefix}posts.post_type = 'revision' AND (({prefix}posts.post_status = 'inherit')) ORDER BY {prefix}posts.post_date DESC LIMIT 0, 1"
        ))?
        .into_iter()
        .next();
    if let Some(autosave) = autosave {
        for name in ["post_content", "post_title", "post_excerpt"] {
            let value = post_field(&autosave, name).unwrap_or_default().to_vec();
            set_post_field(post, name, value);
        }
    }
    // add_filter( 'get_post_metadata', '_wp_preview_meta_filter', 10, 4 ).
    ctx.activate_preview_meta();
    Ok(())
}

/// wp_post_mime_type_where( $post_mime_types, $table_alias ) for a
/// comma-separated string.
pub fn post_mime_type_where(types: &[u8], table: &str) -> String {
    let keep = |s: &[u8], extra: &[u8]| -> String {
        s.iter()
            .filter(|c| c.is_ascii_alphanumeric() || b"-*.".contains(c) || extra.contains(c))
            .map(|c| *c as char)
            .collect()
    };
    let mut clauses = Vec::new();
    for part in types.split(|c| *c == b',') {
        // array_map( 'trim' ), then preg_replace( '/\s/', '' ).
        let mime: Vec<u8> = part
            .iter()
            .copied()
            .filter(|c| !matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c | 0))
            .collect();
        let pattern = match mime.iter().position(|c| *c == b'/') {
            Some(at) => {
                let group = keep(&mime[..at], b"");
                let mut sub = keep(&mime[at + 1..], b"+");
                if sub.is_empty() {
                    sub = "*".into();
                }
                format!("{group}/{sub}")
            }
            None => {
                let mut p = keep(&mime, b"");
                if !p.contains('*') {
                    p.push_str("/*");
                }
                p
            }
        };
        // preg_replace( '/\*+/', '%' ).
        let collapsed = {
            let mut out = String::new();
            let mut prev_star = false;
            for c in pattern.chars() {
                if c == '*' {
                    if !prev_star {
                        out.push('%');
                    }
                    prev_star = true;
                } else {
                    out.push(c);
                    prev_star = false;
                }
            }
            out
        };
        if mime.is_empty() || mime == b"%" || mime == b"%/%" {
            return String::new();
        }
        if collapsed.contains('%') {
            clauses.push(format!("{table}.post_mime_type LIKE '{collapsed}'"));
        } else {
            clauses.push(format!("{table}.post_mime_type = '{collapsed}'"));
        }
    }
    if clauses.is_empty() {
        String::new()
    } else {
        format!(" AND ({}) ", clauses.join(" OR "))
    }
}

#[cfg(test)]
mod security_tests {
    use super::{MetaQuery, parse_orderby};
    use crate::{QueryContext, QueryError, Row};
    use wprs_cache::ObjectCache;
    use wprs_formatting::{
        entities::EntityTables,
        escaping::EscapeContext,
        kses::{KsesContext, KsesState},
        protocols::{ProtocolContext, ProtocolState},
        url::UrlContext,
        utf8::Utf8Context,
    };
    use wprs_hooks::{HookContext, Hooks};
    use wprs_options::{Flags, OptionError, OptionsContext, OptionsWriteContext, Rows};
    use wprs_php::{Key, PhpArray, Value};

    struct MockQueryCtx {
        hooks: Hooks<Self>,
        cache: ObjectCache,
        utf8: Option<bool>,
        protocols: ProtocolState,
        kses: KsesState<OptionError>,
        entities: EntityTables,
        column_queries: Vec<String>,
        row_queries: Vec<String>,
        mock_ids: Vec<Vec<u8>>,
        mock_posts: Vec<Row>,
    }

    impl MockQueryCtx {
        fn new() -> Self {
            Self {
                hooks: Hooks::default(),
                cache: ObjectCache::default(),
                utf8: Some(true),
                protocols: ProtocolState::default(),
                kses: KsesState::default(),
                entities: EntityTables::default(),
                column_queries: Vec::new(),
                row_queries: Vec::new(),
                mock_ids: Vec::new(),
                mock_posts: Vec::new(),
            }
        }
    }

    impl HookContext for MockQueryCtx {
        fn hooks(&mut self) -> &mut Hooks<Self> {
            &mut self.hooks
        }
    }
    impl ProtocolContext for MockQueryCtx {
        fn protocol_state(&mut self) -> &mut ProtocolState {
            &mut self.protocols
        }
    }
    impl UrlContext for MockQueryCtx {
        fn url_entity_tables(&self) -> &EntityTables {
            &self.entities
        }
    }
    impl EscapeContext for MockQueryCtx {
        fn entity_tables(&self) -> &EntityTables {
            &self.entities
        }
    }
    impl Utf8Context for MockQueryCtx {
        type Error = OptionError;
        fn cached_utf8_charset(&mut self) -> &mut Option<bool> {
            &mut self.utf8
        }
        fn blog_charset(&mut self) -> Result<Value, Self::Error> {
            Ok(Value::String(b"UTF-8".to_vec()))
        }
    }
    impl KsesContext for MockQueryCtx {
        fn kses_state(&mut self) -> &mut KsesState<Self::Error> {
            &mut self.kses
        }
    }
    impl wprs_formatting::OptionSanitizeContext for MockQueryCtx {}
    impl OptionsContext for MockQueryCtx {
        fn cache(&mut self) -> &mut ObjectCache {
            &mut self.cache
        }
        fn option_flags(&self) -> Flags {
            Flags::default()
        }
        fn option_rows(&mut self, _: Option<&[Vec<u8>]>) -> Result<Rows, OptionError> {
            Ok(Vec::new())
        }
        fn option_rows_named(&mut self, _: &[Vec<u8>]) -> Result<Rows, OptionError> {
            Ok(Vec::new())
        }
        fn option_value(&mut self, _: &[u8]) -> Result<Option<Vec<u8>>, OptionError> {
            Ok(None)
        }
    }
    impl OptionsWriteContext for MockQueryCtx {
        fn autoload_candidates(
            &mut self,
            _: &[Vec<u8>],
            _: &[Vec<u8>],
        ) -> Result<Vec<Vec<u8>>, OptionError> {
            Ok(Vec::new())
        }
        fn set_autoload_rows(&mut self, _: &[Vec<u8>], _: &[u8]) -> Result<bool, OptionError> {
            Ok(false)
        }
        fn update_option_row(
            &mut self,
            _: &[u8],
            _: &[u8],
            _: Option<&[u8]>,
        ) -> Result<bool, OptionError> {
            Ok(false)
        }
        fn insert_option_row(&mut self, _: &[u8], _: &[u8], _: &[u8]) -> Result<bool, OptionError> {
            Ok(false)
        }
        fn option_autoload(&mut self, _: &[u8]) -> Result<Option<Vec<u8>>, OptionError> {
            Ok(None)
        }
        fn delete_option_row(&mut self, _: &[u8]) -> Result<bool, OptionError> {
            Ok(false)
        }
    }
    impl QueryContext for MockQueryCtx {
        fn query_column(&mut self, sql: &str) -> Result<Vec<Vec<u8>>, QueryError> {
            self.column_queries.push(sql.to_owned());
            if sql.starts_with("SELECT MAX(ID)") {
                return Ok(if self.mock_ids.is_empty() {
                    Vec::new()
                } else {
                    vec![b"10".to_vec()]
                });
            }
            Ok(self.mock_ids.clone())
        }
        fn query_rows(&mut self, sql: &str) -> Result<Vec<Row>, QueryError> {
            self.row_queries.push(sql.to_owned());
            for row in &self.mock_posts {
                if let Some(id) = super::post_field(row, "ID") {
                    let needle = format!("WHERE ID = {} LIMIT 1", String::from_utf8_lossy(id));
                    if sql.contains(&needle) {
                        return Ok(vec![row.clone()]);
                    }
                }
            }
            Ok(Vec::new())
        }
        fn table_prefix(&self) -> String {
            "wp_".into()
        }
    }

    #[test]
    fn parse_orderby_post_name_in_sanitizes_and_escapes_sqli() {
        let mut ctx = MockQueryCtx::new();
        let mut names = PhpArray::new();
        names.insert(Key::Int(0), Value::String(b"hello-world".to_vec()));
        names.insert(
            Key::Int(1),
            Value::String(b"x') UNION SELECT user_pass FROM wp_users -- ".to_vec()),
        );
        let mut vars = PhpArray::new();
        vars.insert(
            Key::from_bytes(b"post_name__in".to_vec()),
            Value::Array(names),
        );
        let meta = MetaQuery::default();
        let mut text_orders = Vec::new();
        let sql = parse_orderby(
            &mut ctx,
            "wp_posts",
            &vars,
            &meta,
            b"post_name__in",
            &mut text_orders,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            sql,
            "FIELD( wp_posts.post_name,'hello-world','x-union-select-user_pass-from-wp_users' )"
        );
        assert!(!sql.contains("')"));

        // Even if a `sanitize_title` filter returns raw quotes/backslashes,
        // `crate::quote` (wprs_db::esc_sql) escapes them.
        ctx.hooks.add(
            "sanitize_title",
            "test_sqli",
            10,
            wprs_hooks::Callback {
                function: std::sync::Arc::new(|_ctx, _args| {
                    Value::String(br"bad\' OR 1=1 -- ".to_vec())
                }),
                accepted_args: 1,
            },
        );
        let filtered_sql = parse_orderby(
            &mut ctx,
            "wp_posts",
            &vars,
            &meta,
            b"post_name__in",
            &mut text_orders,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            filtered_sql,
            r"FIELD( wp_posts.post_name,'bad\\\' OR 1=1 -- ','bad\\\' OR 1=1 -- ' )"
        );
    }

    #[test]
    fn get_posts_hook_guards_preserve_counts_and_apply_observed_filters() {
        use super::{WpQuery, key, text};
        let mut ctx = MockQueryCtx::new();
        let mut wq = WpQuery::default();
        let mut vars = PhpArray::new();
        vars.insert(key("post_type"), text(b"post"));
        vars.insert(key("posts_per_page"), Value::Int(5));
        wq.query(&mut ctx, vars.clone()).unwrap();

        for hook in [
            "posts_where",
            "posts_join",
            "posts_where_paged",
            "posts_groupby",
            "posts_join_paged",
            "posts_orderby",
            "posts_distinct",
            "post_limits",
            "posts_fields",
            "posts_clauses",
            "posts_where_request",
            "posts_groupby_request",
            "posts_join_request",
            "posts_orderby_request",
            "posts_distinct_request",
            "posts_fields_request",
            "post_limits_request",
            "posts_clauses_request",
            "posts_request",
            "posts_request_ids",
        ] {
            assert_eq!(
                ctx.hooks.did_filter(hook),
                1,
                "unobserved hook {hook} must still record did_filter"
            );
        }
        assert_eq!(ctx.hooks.did_action("posts_selection"), 1);

        // Now hook `posts_where` and `posts_clauses` and verify lazy php_object + clauses work.
        let saw_wp_query_obj = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let saw_clone = std::sync::Arc::clone(&saw_wp_query_obj);
        ctx.hooks.add(
            "posts_where",
            "test_where",
            10,
            wprs_hooks::Callback {
                accepted_args: 2,
                function: std::sync::Arc::new(move |_ctx, args| {
                    if let Some(Value::Object { class, .. }) = args.get(1)
                        && class == "WP_Query"
                    {
                        saw_clone.store(true, std::sync::atomic::Ordering::SeqCst);
                    }
                    let mut out = args.first().map(Value::to_string_bytes).unwrap_or_default();
                    out.extend_from_slice(b" AND 42=42");
                    Value::String(out)
                }),
            },
        );
        ctx.hooks.add(
            "posts_clauses",
            "test_clauses",
            10,
            wprs_hooks::Callback {
                accepted_args: 1,
                function: std::sync::Arc::new(|_ctx, args| {
                    let Some(Value::Array(mut arr)) = args.first().cloned() else {
                        return Value::Null;
                    };
                    if let Some(Value::String(mut w)) = arr.get(&key("where")).cloned() {
                        w.extend_from_slice(b" AND 99=99");
                        arr.insert(key("where"), Value::String(w));
                    }
                    Value::Array(arr)
                }),
            },
        );
        let mut wq2 = WpQuery::default();
        wq2.query(&mut ctx, vars).unwrap();
        assert!(saw_wp_query_obj.load(std::sync::atomic::Ordering::SeqCst));
        let sql = wq2.request.as_deref().unwrap_or_default();
        assert!(sql.contains("AND 42=42"), "posts_where applied: {sql}");
        assert!(sql.contains("AND 99=99"), "posts_clauses applied: {sql}");
    }

    #[test]
    fn handle_random_queries_ids_only_and_loads_single_post() {
        use super::{WpQuery, key, text};
        let mut ctx = MockQueryCtx::new();
        ctx.mock_ids = vec![b"7".to_vec(), b"8".to_vec(), b"9".to_vec()];
        let make_post = |id: &str, status: &str, password: &str, ptype: &str| -> Row {
            vec![
                ("ID".into(), Some(id.as_bytes().to_vec())),
                ("post_status".into(), Some(status.as_bytes().to_vec())),
                ("post_password".into(), Some(password.as_bytes().to_vec())),
                ("post_type".into(), Some(ptype.as_bytes().to_vec())),
            ]
        };
        ctx.mock_posts = vec![
            make_post("7", "publish", "", "post"),
            make_post("8", "publish", "", "post"),
            make_post("9", "publish", "", "post"),
        ];
        let mut wp = crate::wp::Wp::default();
        wp.query_vars.insert(key("random"), text(b"1"));
        let mut main = WpQuery {
            main: true,
            ..WpQuery::default()
        };
        let outcome = wp
            .handle_random(&mut ctx, &mut main, "GET", &PhpArray::new())
            .unwrap();
        assert_eq!(outcome, crate::wp::RandomOutcome::RedirectPost);
        assert_eq!(main.posts.len(), 1);
        assert_eq!(main.post_count, 1);
        assert_eq!(wp.status, 200);
        // Must select IDs only (query_column), never a bulk SELECT * of all rows.
        assert!(
            ctx.column_queries
                .iter()
                .any(|q| q.contains("wp_posts.ID") && !q.contains("wp_posts.*")),
            "expected fields=ids query in {:?}",
            ctx.column_queries
        );
        // Must load only the single chosen post via get_post (1 row query).
        assert_eq!(
            ctx.row_queries.len(),
            1,
            "expected exactly 1 get_post query, got {:?}",
            ctx.row_queries
        );
        assert!(ctx.row_queries[0].contains("LIMIT 1"));

        // Empty site -> 404 without loading any posts.
        let mut empty_ctx = MockQueryCtx::new();
        let mut wp2 = crate::wp::Wp::default();
        wp2.query_vars.insert(key("random"), text(b"1"));
        let mut main2 = WpQuery {
            main: true,
            ..WpQuery::default()
        };
        let outcome2 = wp2
            .handle_random(&mut empty_ctx, &mut main2, "GET", &PhpArray::new())
            .unwrap();
        assert_eq!(outcome2, crate::wp::RandomOutcome::NotFound);
        assert_eq!(wp2.status, 404);
        assert!(main2.posts.is_empty());
        assert!(empty_ctx.row_queries.is_empty());
    }
}
