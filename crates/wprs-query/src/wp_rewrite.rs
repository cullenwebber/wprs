//! wp-includes/class-wp-rewrite.php: permastructs and rewrite rule
//! generation for the core registrations (category, post_tag and post_format
//! permastructs, the REST and sitemap rules). Custom post types, extra
//! endpoints and plugin rules do not exist in this port.
use crate::{QueryContext, QueryError};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;
use wprs_php::{Key, PhpArray, Value};

pub const EP_PERMALINK: u32 = 1;
pub const EP_ROOT: u32 = 64;
pub const EP_COMMENTS: u32 = 128;
pub const EP_SEARCH: u32 = 256;
pub const EP_CATEGORIES: u32 = 512;
pub const EP_TAGS: u32 = 1024;
pub const EP_AUTHORS: u32 = 2048;
pub const EP_PAGES: u32 = 4096;
pub const EP_DATE: u32 = 4;

/// An ordered PHP array of regex => query.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rules(pub Vec<(String, String)>);

impl Rules {
    /// array_merge($self, $other) for string keys.
    pub fn merge(&mut self, other: Rules) {
        for (k, v) in other.0 {
            self.set(k, v);
        }
    }
    pub fn set(&mut self, k: String, v: String) {
        match self.0.iter_mut().find(|(key, _)| *key == k) {
            Some(slot) => slot.1 = v,
            None => self.0.push((k, v)),
        }
    }
    /// array_merge($other, $self).
    pub fn prepend(&mut self, mut other: Rules) {
        std::mem::swap(self, &mut other);
        self.merge(other);
    }
}

#[derive(Debug, Clone)]
struct Permastruct {
    name: String,
    structure: String,
    ep_mask: u32,
}

#[derive(Debug, Clone)]
pub struct Rewrite {
    pub permalink_structure: String,
    pub front: String,
    pub root: String,
    pub index: &'static str,
    pub use_trailing_slashes: bool,
    pub use_verbose_page_rules: bool,
    pub page_on_front: i64,
    pub home_path_empty: bool,
    pub author_base: &'static str,
    pub search_base: &'static str,
    pub comments_base: &'static str,
    pub pagination_base: &'static str,
    pub comments_pagination_base: &'static str,
    pub feed_base: &'static str,
    /// Custom random content permalink base (`wp_random_base` option, `@since 7.2.0`).
    pub random_base: String,
    category_slug: String,
    tag_slug: String,
    /// `$matches`: `true` once rewrite_rules() has set it to 'matches' (the
    /// default for every request); `false` is a fresh WP_Rewrite, whose
    /// generated queries use `$1` instead of `$matches[1]`.
    pub matches: bool,
    code: Vec<String>,
    replace: Vec<String>,
    query: Vec<String>,
    extra: Vec<Permastruct>,
}

#[derive(Debug, PartialEq, Eq)]
struct RewriteSettings {
    permalink_structure: String,
    category_base: String,
    tag_base: String,
    random_base: String,
    page_on_front: i64,
    home_path_empty: bool,
}

impl RewriteSettings {
    fn build(&self) -> Arc<Rewrite> {
        let mut rw = Rewrite::new(
            &self.permalink_structure,
            &self.category_base,
            &self.tag_base,
            self.page_on_front,
            self.home_path_empty,
        );
        rw.random_base = self.random_base.clone();
        Arc::new(rw)
    }
}

#[derive(Debug, Default)]
pub struct RewriteCache(Option<(Option<u64>, RewriteSettings, Arc<Rewrite>)>);

impl RewriteCache {
    fn get_by_version(&self, version: u64) -> Option<Arc<Rewrite>> {
        let (cached_version, _, rewrite) = self.0.as_ref()?;
        (*cached_version == Some(version)).then(|| Arc::clone(rewrite))
    }

    fn resolve(&mut self, version: Option<u64>, settings: RewriteSettings) -> Arc<Rewrite> {
        if let Some((cached_version, previous, rewrite)) = &mut self.0
            && *previous == settings
        {
            *cached_version = version;
            return Arc::clone(rewrite);
        }
        let rewrite = settings.build();
        self.0 = Some((version, settings, Arc::clone(&rewrite)));
        rewrite
    }
}

fn opt_string<C: QueryContext>(ctx: &mut C, name: &str) -> Result<String, QueryError> {
    Ok(match wprs_options::get(ctx, name, None)? {
        Value::String(s) => String::from_utf8_lossy(&s).into_owned(),
        _ => String::new(),
    })
}

fn tokens(s: &str) -> Vec<&str> {
    // preg_match_all('/%.+?%/')
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let mut j = i + 2;
            let mut found = None;
            while j < b.len() {
                if b[j] == b'%' && b[i + 1..j].iter().all(|c| *c != b'\n') {
                    found = Some(j);
                    break;
                }
                j += 1;
            }
            if let Some(j) = found {
                out.push(&s[i..=j]);
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// str_replace(array, array, subject): each search over the running result.
fn replace_tags(code: &[String], with: &[String], subject: &str) -> String {
    let mut s = subject.to_string();
    for (c, r) in code.iter().zip(with) {
        if !c.is_empty() {
            s = s.replace(c.as_str(), r);
        }
    }
    s
}

/// rewrite.php::_wp_filter_taxonomy_base: no `/index.php/` prefix and no
/// surrounding slashes.
pub fn filter_taxonomy_base(base: &str) -> String {
    if base.is_empty() || base == "0" {
        return base.to_string();
    }
    base.strip_prefix("/index.php/")
        .unwrap_or(base)
        .trim_matches('/')
        .to_string()
}

impl Rewrite {
    /// WP_Rewrite::init() plus the registrations of create_initial_taxonomies,
    /// WP_Sitemaps and the REST API for the stored options.
    pub fn load<C: QueryContext>(ctx: &mut C) -> Result<Arc<Self>, QueryError> {
        let flags = ctx.option_flags();
        let cache_eligible = !flags.installing
            && !flags.setup_config_defined
            && !ctx.hooks().observes_filter("pre_option")
            && !ctx.hooks().observes_filter("pre_wp_load_alloptions")
            && !ctx.hooks().observes_filter("alloptions")
            && !ctx
                .hooks()
                .observes_filter("pre_option_permalink_structure")
            && !ctx.hooks().observes_filter("option_permalink_structure")
            && !ctx.hooks().observes_filter("pre_option_category_base")
            && !ctx.hooks().observes_filter("option_category_base")
            && !ctx.hooks().observes_filter("pre_option_tag_base")
            && !ctx.hooks().observes_filter("option_tag_base")
            && !ctx.hooks().observes_filter("pre_option_wp_random_base")
            && !ctx.hooks().observes_filter("option_wp_random_base")
            && !ctx.hooks().observes_filter("pre_option_page_on_front")
            && !ctx.hooks().observes_filter("option_page_on_front")
            && !ctx.hooks().observes_filter("pre_option_home")
            && !ctx.hooks().observes_filter("option_home")
            && !ctx.hooks().observes_filter("pre_option_siteurl")
            && !ctx.hooks().observes_filter("option_siteurl");
        if cache_eligible {
            let version = ctx.cache().options_version();
            if let Some(cached) = ctx
                .rewrite_cache()
                .and_then(|cache| cache.get_by_version(version))
            {
                return Ok(cached);
            }
            if let Some(shared_rw) = ctx.cache().get_options_derived::<Self>("wp_rewrite") {
                return Ok(shared_rw);
            }
        }
        let permalink_structure = opt_string(ctx, "permalink_structure")?;
        // get_option() runs the option_{name} filter _wp_filter_taxonomy_base.
        for hook in ["option_category_base", "option_tag_base"] {
            if ctx.hooks().has(hook, None, None).to_bool() {
                return Err(QueryError::Unsupported("taxonomy base option filters"));
            }
        }
        let category_base = filter_taxonomy_base(&opt_string(ctx, "category_base")?);
        let tag_base = filter_taxonomy_base(&opt_string(ctx, "tag_base")?);
        let random_base = filter_taxonomy_base(&opt_string(ctx, "wp_random_base")?);
        let page_on_front = wprs_options::get(ctx, "page_on_front", None)?.to_int();
        let home = opt_string(ctx, "home")?;
        let home_path_empty = {
            let rest = home.split_once("://").map_or(home.as_str(), |(_, r)| r);
            let path = rest.find(['/', '?', '#']).map_or("", |i| &rest[i..]);
            let path = path.split(['?', '#']).next().unwrap_or("");
            path.is_empty() || path == "/"
        };
        let settings = RewriteSettings {
            permalink_structure,
            category_base,
            tag_base,
            random_base,
            page_on_front,
            home_path_empty,
        };
        let post_version = cache_eligible.then(|| ctx.cache().options_version());
        let built = match ctx.rewrite_cache() {
            Some(cache) => cache.resolve(post_version, settings),
            None => settings.build(),
        };
        if cache_eligible {
            ctx.cache()
                .set_options_derived("wp_rewrite", Arc::clone(&built));
        }
        Ok(built)
    }

    pub fn new(
        permalink_structure: &str,
        category_base: &str,
        tag_base: &str,
        page_on_front: i64,
        home_path_empty: bool,
    ) -> Self {
        let cat_slug = if category_base.is_empty() || category_base == "0" {
            "category"
        } else {
            category_base
        };
        let tag_slug = if tag_base.is_empty() || tag_base == "0" {
            "tag"
        } else {
            tag_base
        };
        let mut rw = Rewrite {
            permalink_structure: permalink_structure.to_string(),
            front: String::new(),
            root: String::new(),
            index: "index.php",
            use_trailing_slashes: permalink_structure.ends_with('/'),
            use_verbose_page_rules: false,
            page_on_front,
            home_path_empty,
            author_base: "author",
            search_base: "search",
            comments_base: "comments",
            pagination_base: "page",
            comments_pagination_base: "comment-page",
            feed_base: "feed",
            random_base: String::new(),
            category_slug: cat_slug.to_string(),
            tag_slug: tag_slug.to_string(),
            matches: true,
            code: Vec::new(),
            replace: Vec::new(),
            query: Vec::new(),
            extra: Vec::new(),
        };
        rw.front = match permalink_structure.find('%') {
            Some(i) => permalink_structure[..i].to_string(),
            None => String::new(),
        };
        if rw.using_index_permalinks() {
            rw.root = format!("{}/", rw.index);
        }
        // ^[^%]*%(?:postname|category|tag|author)%
        rw.use_verbose_page_rules = permalink_structure.find('%').is_some_and(|i| {
            let rest = &permalink_structure[i..];
            ["%postname%", "%category%", "%tag%", "%author%"]
                .iter()
                .any(|t| rest.starts_with(t))
        });
        for (c, r, q) in [
            ("%year%", "([0-9]{4})", "year="),
            ("%monthnum%", "([0-9]{1,2})", "monthnum="),
            ("%day%", "([0-9]{1,2})", "day="),
            ("%hour%", "([0-9]{1,2})", "hour="),
            ("%minute%", "([0-9]{1,2})", "minute="),
            ("%second%", "([0-9]{1,2})", "second="),
            ("%postname%", "([^/]+)", "name="),
            ("%post_id%", "([0-9]+)", "p="),
            ("%author%", "([^/]+)", "author_name="),
            ("%pagename%", "([^/]+?)", "pagename="),
            ("%search%", "(.+)", "s="),
        ] {
            rw.add_tag(c, r, q);
        }
        if rw.using_permalinks() {
            // WP_Taxonomy::add_rewrite_rules, in registration order.
            rw.add_tag("%category%", "(.+?)", "category_name=");
            rw.add_tag("%post_tag%", "([^/]+)", "tag=");
            rw.add_tag("%post_format%", "([^/]+)", "post_format=");
            let using_index = rw.using_index_permalinks();
            for (name, base, slug_default, ep_mask) in [
                ("category", category_base, "category", EP_CATEGORIES),
                ("post_tag", tag_base, "tag", EP_TAGS),
            ] {
                // `get_option( 'tag_base' ) ? ... : 'tag'`: '0' is falsy.
                let falsy = base.is_empty() || base == "0";
                let slug = if falsy { slug_default } else { base };
                let with_front = falsy || using_index;
                rw.add_permastruct(name, &format!("{slug}/%{name}%"), with_front, ep_mask);
            }
            rw.add_permastruct("post_format", "type/%post_format%", true, 0);
            // WP_Sitemaps::register_rewrites.
            rw.add_tag("%sitemap%", "([^?]+)", "sitemap=");
            rw.add_tag("%sitemap-subtype%", "([^?]+)", "sitemap-subtype=");
            rw.add_tag("%sitemap-stylesheet%", "([^?]+)", "sitemap-stylesheet=");
        }
        rw
    }

    fn add_tag(&mut self, code: &str, regex: &str, query: &str) {
        self.add_rewrite_tag(code, regex, query);
    }

    /// `WP_Rewrite::add_rewrite_tag( $tag, $regex, $query )`.
    pub fn add_rewrite_tag(&mut self, tag: &str, regex: &str, query: &str) {
        match self.code.iter().position(|c| c == tag) {
            Some(i) => {
                self.replace[i] = regex.to_string();
                self.query[i] = query.to_string();
            }
            None => {
                self.code.push(tag.to_string());
                self.replace.push(regex.to_string());
                self.query.push(query.to_string());
            }
        }
    }

    /// `WP_Rewrite::remove_rewrite_tag( $tag )`.
    pub fn remove_rewrite_tag(&mut self, tag: &str) {
        if let Some(i) = self.code.iter().position(|c| c == tag) {
            self.code.remove(i);
            self.replace.remove(i);
            self.query.remove(i);
        }
    }

    fn add_permastruct(&mut self, name: &str, structure: &str, with_front: bool, ep_mask: u32) {
        self.add_permastruct_args(name, structure, with_front, ep_mask);
    }

    /// `WP_Rewrite::add_permastruct( $name, $struct, $args )`.
    pub fn add_permastruct_args(
        &mut self,
        name: &str,
        structure: &str,
        with_front: bool,
        ep_mask: u32,
    ) {
        let prefix = if with_front { &self.front } else { &self.root };
        let full = format!("{prefix}{structure}");
        if let Some(existing) = self.extra.iter_mut().find(|p| p.name == name) {
            existing.structure = full;
            existing.ep_mask = ep_mask;
        } else {
            self.extra.push(Permastruct {
                name: name.to_string(),
                structure: full,
                ep_mask,
            });
        }
    }

    /// `WP_Rewrite::remove_permastruct( $name )`.
    pub fn remove_permastruct(&mut self, name: &str) {
        self.extra.retain(|p| p.name != name);
    }

    pub fn rewrite_code(&self) -> &[String] {
        &self.code
    }

    pub fn rewrite_replace(&self) -> &[String] {
        &self.replace
    }

    pub fn query_replace(&self) -> &[String] {
        &self.query
    }

    pub fn extra_permastruct_entries(&self) -> Vec<(&str, &str, u32)> {
        self.extra
            .iter()
            .map(|p| (p.name.as_str(), p.structure.as_str(), p.ep_mask))
            .collect()
    }

    /// `WP_Rewrite::page_rewrite_rules()`: `%pagename%` is `(.?.+?)` while
    /// the page structure generates (the tag stays that way afterwards).
    pub fn page_rewrite_rules(&self) -> Rules {
        let mut page_gen = self.clone();
        page_gen.add_tag("%pagename%", "(.?.+?)", "pagename=");
        page_gen.generate_rewrite_rules(
            &self.page_permastruct().unwrap_or_default(),
            EP_PAGES,
            true,
            true,
            false,
            false,
        )
    }

    /// `WP_Rewrite::preg_index( $number )`.
    pub fn preg_index(&self, number: usize) -> String {
        if self.matches {
            format!("$matches[{number}]")
        } else {
            format!("${number}")
        }
    }

    pub fn using_permalinks(&self) -> bool {
        !self.permalink_structure.is_empty() && self.permalink_structure != "0"
    }

    pub fn using_index_permalinks(&self) -> bool {
        if !self.using_permalinks() {
            return false;
        }
        let rest = self.permalink_structure.trim_start_matches('/').as_bytes();
        rest.len() >= 9 && &rest[..5] == b"index" && &rest[6..9] == b"php"
    }

    pub fn extra_permastruct(&self, name: &str) -> Option<&str> {
        if !self.using_permalinks() {
            return None;
        }
        self.extra
            .iter()
            .find(|p| p.name == name)
            .map(|p| p.structure.as_str())
    }

    /// get_date_permastruct.
    pub fn date_permastruct(&self) -> Option<String> {
        if !self.using_permalinks() {
            return None;
        }
        let endians = [
            "%year%/%monthnum%/%day%",
            "%day%/%monthnum%/%year%",
            "%monthnum%/%day%/%year%",
        ];
        let endian = endians
            .iter()
            .find(|e| self.permalink_structure.contains(**e))
            .copied()
            .unwrap_or("%year%/%monthnum%/%day%");
        let mut front = self.front.clone();
        for (i, token) in tokens(&self.permalink_structure).iter().enumerate() {
            if *token == "%post_id%" && i < 3 {
                front.push_str("date/");
                break;
            }
        }
        Some(format!("{front}{endian}"))
    }

    pub fn year_permastruct(&self) -> Option<String> {
        let s = self.date_permastruct()?;
        Some(collapse_slashes(
            &s.replace("%monthnum%", "").replace("%day%", ""),
        ))
    }

    pub fn month_permastruct(&self) -> Option<String> {
        let s = self.date_permastruct()?;
        Some(collapse_slashes(&s.replace("%day%", "")))
    }

    pub fn author_permastruct(&self) -> Option<String> {
        self.using_permalinks()
            .then(|| format!("{}{}/%author%", self.front, self.author_base))
    }

    pub fn search_permastruct(&self) -> Option<String> {
        self.using_permalinks()
            .then(|| format!("{}{}/%search%", self.root, self.search_base))
    }

    pub fn page_permastruct(&self) -> Option<String> {
        self.using_permalinks()
            .then(|| format!("{}%pagename%", self.root))
    }

    pub fn feed_permastruct(&self) -> Option<String> {
        self.using_permalinks()
            .then(|| format!("{}{}/%feed%", self.root, self.feed_base))
    }

    pub fn comment_feed_permastruct(&self) -> Option<String> {
        self.using_permalinks().then(|| {
            format!(
                "{}{}/{}/%feed%",
                self.root, self.comments_base, self.feed_base
            )
        })
    }

    /// WP_Rewrite::generate_rewrite_rules.
    #[allow(clippy::too_many_arguments)]
    pub fn generate_rewrite_rules(
        &self,
        permalink_structure: &str,
        ep_mask: u32,
        paged: bool,
        feed: bool,
        forcomments: bool,
        walk_dirs: bool,
    ) -> Rules {
        let feedregex2 = "(feed|rdf|rss|rss2|atom)/?$".to_string();
        let feedregex = format!("{}/{}", self.feed_base, feedregex2);
        let trackbackregex = "trackback/?$";
        let pageregex = format!("{}/?([0-9]{{1,}})/?$", self.pagination_base);
        let commentregex = format!("{}-([0-9]{{1,}})/?$", self.comments_pagination_base);
        let embedregex = "embed/?$";
        let mut front = match permalink_structure.find('%') {
            Some(i) => permalink_structure[..i].to_string(),
            None => String::new(),
        };
        let toks = tokens(permalink_structure);
        let index = self.index;
        let mut queries: Vec<String> = Vec::new();
        for (i, tok) in toks.iter().enumerate() {
            let mut q = if i > 0 {
                format!("{}&", queries[i - 1])
            } else {
                String::new()
            };
            q.push_str(&replace_tags(&self.code, &self.query, tok));
            q.push_str(&self.preg_index(i + 1));
            queries.push(q);
        }
        let mut structure = permalink_structure.to_string();
        if front != "/" && !front.is_empty() {
            structure = structure.replace(front.as_str(), "");
        }
        let structure = structure.trim_matches('/');
        let dirs: Vec<&str> = if walk_dirs {
            structure.split('/').collect()
        } else {
            vec![structure]
        };
        front = front.trim_start_matches('/').to_string();
        let mut post_rewrite = Rules::default();
        let mut strukt = front;
        for dir in &dirs {
            strukt.push_str(dir);
            strukt.push('/');
            strukt = strukt.trim_start_matches('/').to_string();
            let mut mat = replace_tags(&self.code, &self.replace, &strukt);
            let num_toks = tokens(&strukt).len();
            let query = if num_toks > 0 {
                queries.get(num_toks - 1).cloned().unwrap_or_default()
            } else {
                String::new()
            };
            let pagematch = format!("{mat}{pageregex}");
            let pagequery = format!("{index}?{query}&paged={}", self.preg_index(num_toks + 1));
            let commentmatch = format!("{mat}{commentregex}");
            let commentquery = format!("{index}?{query}&cpage={}", self.preg_index(num_toks + 1));
            let rootcommentquery = format!(
                "{index}?{query}&page_id={}&cpage={}",
                self.page_on_front,
                self.preg_index(num_toks + 1)
            );
            let feedmatch = format!("{mat}{feedregex}");
            let mut feedquery = format!("{index}?{query}&feed={}", self.preg_index(num_toks + 1));
            let feedmatch2 = format!("{mat}{feedregex2}");
            let mut feedquery2 = feedquery.clone();
            let embedmatch = format!("{mat}{embedregex}");
            let embedquery = format!("{index}?{query}&embed=true");
            if forcomments {
                feedquery.push_str("&withcomments=1");
                feedquery2.push_str("&withcomments=1");
            }
            let mut rewrite = Rules::default();
            if feed {
                rewrite.set(feedmatch, feedquery);
                rewrite.set(feedmatch2, feedquery2);
                rewrite.set(embedmatch, embedquery.clone());
            }
            if paged {
                rewrite.set(pagematch, pagequery);
            }
            if ep_mask & EP_PAGES != 0 || ep_mask & EP_PERMALINK != 0 {
                rewrite.set(commentmatch, commentquery);
            } else if ep_mask & EP_ROOT != 0 && self.page_on_front != 0 {
                rewrite.set(format!("{mat}{commentregex}"), rootcommentquery);
            }
            if num_toks > 0 {
                let mut post = false;
                let mut page = false;
                let has = |t: &str| strukt.contains(t);
                if has("%postname%")
                    || has("%post_id%")
                    || has("%pagename%")
                    || (has("%year%")
                        && has("%monthnum%")
                        && has("%day%")
                        && has("%hour%")
                        && has("%minute%")
                        && has("%second%"))
                {
                    post = true;
                    if has("%pagename%") {
                        page = true;
                    }
                }
                let mut trackback = None;
                let mut sub = None;
                if post {
                    let trackbackmatch = format!("{mat}{trackbackregex}");
                    let trackbackquery = format!("{index}?{query}&tb=1");
                    let embedmatch = format!("{mat}{embedregex}");
                    mat = mat.trim_end_matches('/').to_string();
                    let submatchbase = mat.replace(['(', ')'], "");
                    let sub1 = format!("{submatchbase}/([^/]+)/");
                    let sub2 = format!("{submatchbase}/attachment/([^/]+)/");
                    let subquery = format!("{index}?attachment={}", self.preg_index(1));
                    let subtbquery = format!("{subquery}&tb=1");
                    let subfeedquery = format!("{subquery}&feed={}", self.preg_index(2));
                    let subcommentquery = format!("{subquery}&cpage={}", self.preg_index(2));
                    let subembedquery = format!("{subquery}&embed=true");
                    let mk = |base: &str| {
                        vec![
                            (base.to_string(), subquery.clone()),
                            (format!("{base}{trackbackregex}"), subtbquery.clone()),
                            (format!("{base}{feedregex}"), subfeedquery.clone()),
                            (format!("{base}{feedregex2}"), subfeedquery.clone()),
                            (format!("{base}{commentregex}"), subcommentquery.clone()),
                            (format!("{base}{embedregex}"), subembedquery.clone()),
                        ]
                    };
                    let mut r1 = mk(&sub1);
                    r1[0].0.push_str("?$");
                    let mut r2 = mk(&sub2);
                    r2[0].0.push_str("?$");
                    sub = Some((r1, r2));
                    trackback = Some((
                        trackbackmatch,
                        trackbackquery,
                        embedmatch,
                        embedquery.clone(),
                    ));
                    mat = format!("{mat}(?:/([0-9]+))?/?$");
                } else {
                    mat.push_str("?$");
                }
                let final_query = if post {
                    format!("{index}?{query}&page={}", self.preg_index(num_toks + 1))
                } else {
                    format!("{index}?{query}")
                };
                rewrite.set(mat, final_query);
                if let Some((tbm, tbq, em, eq)) = trackback {
                    rewrite.prepend(Rules(vec![(tbm, tbq)]));
                    rewrite.prepend(Rules(vec![(em, eq)]));
                    let (r1, r2) = sub.unwrap();
                    if !page {
                        rewrite.merge(Rules(r1));
                    }
                    rewrite.prepend(Rules(r2));
                }
            }
            let mut merged = rewrite;
            merged.merge(post_rewrite);
            post_rewrite = merged;
        }
        post_rewrite
    }

    /// The rule sets `wp rewrite list` (Rewrite_Command::list_) attributes
    /// stored rules to, in its order: post, date, root, comments, search,
    /// author, page (page_rewrite_rules), then the extra permastructs. A
    /// false permastruct generates from '' as PHP's string conversion does.
    pub fn rules_by_source(&self) -> Vec<(String, Rules)> {
        let generate = |s: &str, ep: u32, paged: bool, feed: bool, comments: bool, walk: bool| {
            self.generate_rewrite_rules(s, ep, paged, feed, comments, walk)
        };
        let mut out = vec![
            (
                "post".to_string(),
                generate(
                    &self.permalink_structure,
                    EP_PERMALINK,
                    true,
                    true,
                    false,
                    true,
                ),
            ),
            (
                "date".to_string(),
                generate(
                    &self.date_permastruct().unwrap_or_default(),
                    EP_DATE,
                    true,
                    true,
                    false,
                    true,
                ),
            ),
            (
                "root".to_string(),
                generate(&format!("{}/", self.root), EP_ROOT, true, true, false, true),
            ),
            (
                "comments".to_string(),
                generate(
                    &format!("{}{}", self.root, self.comments_base),
                    EP_COMMENTS,
                    false,
                    true,
                    true,
                    false,
                ),
            ),
            (
                "search".to_string(),
                generate(
                    &self.search_permastruct().unwrap_or_default(),
                    EP_SEARCH,
                    true,
                    true,
                    false,
                    true,
                ),
            ),
            (
                "author".to_string(),
                generate(
                    &self.author_permastruct().unwrap_or_default(),
                    EP_AUTHORS,
                    true,
                    true,
                    false,
                    true,
                ),
            ),
        ];
        let mut page_gen = self.clone();
        page_gen.add_tag("%pagename%", "(.?.+?)", "pagename=");
        out.push((
            "page".to_string(),
            page_gen.generate_rewrite_rules(
                &self.page_permastruct().unwrap_or_default(),
                EP_PAGES,
                true,
                true,
                false,
                false,
            ),
        ));
        for p in &self.extra {
            out.push((
                p.name.clone(),
                page_gen.generate_rewrite_rules(&p.structure, p.ep_mask, true, true, false, true),
            ));
        }
        out
    }

    /// `WP_Rewrite::get_random_base()` (`@since 7.2.0`).
    pub fn get_random_base(&self) -> &str {
        if self.random_base.is_empty() {
            "random"
        } else {
            &self.random_base
        }
    }

    /// `WP_Rewrite::post_permalinks_share_random_base()` (`@since 7.2.0`).
    pub fn post_permalinks_share_random_base(&self) -> bool {
        if !self.using_permalinks() {
            return false;
        }
        let expected = format!("/{}%postname%", self.root);
        self.permalink_structure == expected || self.permalink_structure == format!("{expected}/")
    }

    /// `WP_Rewrite::random_rewrite_rules()` (`@since 7.2.0`).
    pub fn random_rewrite_rules(&self) -> Rules {
        self.random_rewrite_rules_with(true, false, &[])
    }

    /// `WP_Rewrite::random_rewrite_rules()` with explicit enablement, slug
    /// collision state, and extra randomable post types `(name, slug)`.
    pub fn random_rewrite_rules_with(
        &self,
        enabled: bool,
        random_base_is_taken: bool,
        extra_post_types: &[(&str, &str)],
    ) -> Rules {
        if !enabled {
            return Rules::default();
        }
        let random_slug = self.get_random_base();
        let random_base = format!("{}{}", self.root, random_slug);
        let mut rules = Rules::default();
        if !random_base_is_taken {
            rules.set(
                format!("{random_base}/?$"),
                format!("{}?random=1", self.index),
            );
        }
        let mut archive_structures = vec![format!("{random_base}/{}/%author%", self.author_base)];
        for p in &self.extra {
            let tax_slug = match p.name.as_str() {
                "category" => self.category_slug.as_str(),
                "post_tag" => self.tag_slug.as_str(),
                "post_format" => "type",
                other => {
                    let suffix = format!("/%{other}%");
                    let stripped = p
                        .structure
                        .strip_prefix(&self.front)
                        .or_else(|| p.structure.strip_prefix(&self.root))
                        .unwrap_or(&p.structure);
                    match stripped.strip_suffix(&suffix) {
                        Some(slug) if !slug.is_empty() => slug.trim_matches('/'),
                        _ => continue,
                    }
                }
            };
            if !tax_slug.is_empty() {
                archive_structures.push(format!("{random_base}/{tax_slug}/%{}%", p.name));
            }
        }
        for archive_structure in archive_structures {
            let archive_rules =
                self.generate_rewrite_rules(&archive_structure, 0, false, false, false, false);
            for (regex, query) in archive_rules.0 {
                rules.set(regex, format!("{query}&random=1"));
            }
        }
        for &(post_type_name, post_type_slug) in extra_post_types {
            if !post_type_slug.is_empty() {
                rules.set(
                    format!("{random_base}/{post_type_slug}/?$"),
                    format!("{}?post_type={post_type_name}&random=1", self.index),
                );
            }
        }
        rules
    }

    /// WP_Rewrite::rewrite_rules without callbacks on its filters.
    pub fn rewrite_rules(&self) -> Rules {
        let unfiltered: Result<Rules, std::convert::Infallible> =
            self.rewrite_rules_with(&mut |_, rules| Ok(rules));
        match unfiltered {
            Ok(rules) => rules,
            Err(never) => match never {},
        }
    }

    /// WP_Rewrite::rewrite_rules, passing each section through `filter`
    /// with its hook name (`post_rewrite_rules`, ...) as PHP applies them.
    pub fn rewrite_rules_with<E>(
        &self,
        filter: &mut dyn FnMut(&str, Rules) -> Result<Rules, E>,
    ) -> Result<Rules, E> {
        self.rewrite_rules_with_random(true, false, &[], filter)
    }

    /// `WP_Rewrite::rewrite_rules` with explicit random-redirect state.
    pub fn rewrite_rules_with_random<E>(
        &self,
        random_enabled: bool,
        random_base_is_taken: bool,
        extra_post_types: &[(&str, &str)],
        filter: &mut dyn FnMut(&str, Rules) -> Result<Rules, E>,
    ) -> Result<Rules, E> {
        if !self.using_permalinks() {
            return Ok(Rules::default());
        }
        let index = self.index;
        let mut rules = Rules::default();
        let mut top = Rules::default();
        let add = |r: &mut Rules, k: String, v: String| r.set(k, v);
        // rest_api_register_rewrites, then WP_Sitemaps::register_rewrites.
        add(
            &mut top,
            "^wp-json/?$".into(),
            format!("{index}?rest_route=/"),
        );
        add(
            &mut top,
            "^wp-json/(.*)?".into(),
            format!("{index}?rest_route=/$matches[1]"),
        );
        add(
            &mut top,
            format!("^{index}/wp-json/?$"),
            format!("{index}?rest_route=/"),
        );
        add(
            &mut top,
            format!("^{index}/wp-json/(.*)?"),
            format!("{index}?rest_route=/$matches[1]"),
        );
        add(
            &mut top,
            r"^wp-sitemap\.xml$".into(),
            format!("{index}?sitemap=index"),
        );
        add(
            &mut top,
            r"^wp-sitemap\.xsl$".into(),
            format!("{index}?sitemap-stylesheet=sitemap"),
        );
        add(
            &mut top,
            r"^wp-sitemap-index\.xsl$".into(),
            format!("{index}?sitemap-stylesheet=index"),
        );
        add(
            &mut top,
            r"^wp-sitemap-([a-z]+?)-([a-z\d_-]+?)-(\d+?)\.xml$".into(),
            format!("{index}?sitemap=$matches[1]&sitemap-subtype=$matches[2]&paged=$matches[3]"),
        );
        add(
            &mut top,
            r"^wp-sitemap-([a-z]+?)-(\d+?)\.xml$".into(),
            format!("{index}?sitemap=$matches[1]&paged=$matches[2]"),
        );
        let mut robots = Rules::default();
        let mut favicon = Rules::default();
        let mut sitemap = Rules::default();
        if self.home_path_empty {
            robots.set(r"robots\.txt$".into(), format!("{index}?robots=1"));
            favicon.set(r"favicon\.ico$".into(), format!("{index}?favicon=1"));
            sitemap.set(r"sitemap\.xml".into(), format!("{index}?sitemap=index"));
        }
        let mut deprecated = Rules::default();
        deprecated.set(
            r".*wp-(atom|rdf|rss|rss2|feed|commentsrss2)\.php$".into(),
            format!("{index}?feed=old"),
        );
        deprecated.set(r".*wp-app\.php(/.*)?$".into(), format!("{index}?error=403"));
        let mut registration = Rules::default();
        registration.set(
            r".*wp-register.php$".into(),
            format!("{index}?register=true"),
        );
        let post_rewrite = filter(
            "post_rewrite_rules",
            self.generate_rewrite_rules(
                &self.permalink_structure,
                EP_PERMALINK,
                true,
                true,
                false,
                true,
            ),
        )?;
        let date_rewrite = filter(
            "date_rewrite_rules",
            match self.date_permastruct() {
                Some(s) => self.generate_rewrite_rules(&s, EP_DATE, true, true, false, true),
                None => Rules::default(),
            },
        )?;
        let root_rewrite = filter(
            "root_rewrite_rules",
            self.generate_rewrite_rules(
                &format!("{}/", self.root),
                EP_ROOT,
                true,
                true,
                false,
                true,
            ),
        )?;
        let comments_rewrite = filter(
            "comments_rewrite_rules",
            self.generate_rewrite_rules(
                &format!("{}{}", self.root, self.comments_base),
                EP_COMMENTS,
                false,
                true,
                true,
                false,
            ),
        )?;
        let search_rewrite = filter(
            "search_rewrite_rules",
            self.generate_rewrite_rules(
                &self.search_permastruct().unwrap_or_default(),
                EP_SEARCH,
                true,
                true,
                false,
                true,
            ),
        )?;
        let author_rewrite = filter(
            "author_rewrite_rules",
            self.generate_rewrite_rules(
                &self.author_permastruct().unwrap_or_default(),
                EP_AUTHORS,
                true,
                true,
                false,
                true,
            ),
        )?;
        // page_rewrite_rules: %pagename% is (.?.+?) while generating.
        let mut page_gen = self.clone();
        page_gen.add_tag("%pagename%", "(.?.+?)", "pagename=");
        let page_rewrite = filter(
            "page_rewrite_rules",
            page_gen.generate_rewrite_rules(
                &self.page_permastruct().unwrap_or_default(),
                EP_PAGES,
                true,
                true,
                false,
                false,
            ),
        )?;
        for p in &self.extra {
            let r = self.generate_rewrite_rules(&p.structure, p.ep_mask, true, true, false, true);
            let mut r = filter(&format!("{}_rewrite_rules", p.name), r)?;
            if p.name == "post_tag" {
                // apply_filters_deprecated( 'tag_rewrite_rules', ... ).
                r = filter("tag_rewrite_rules", r)?;
            }
            top.merge(r);
        }
        let mut random_rewrite =
            self.random_rewrite_rules_with(random_enabled, random_base_is_taken, extra_post_types);
        random_rewrite
            .0
            .retain(|(regex, _)| !top.0.iter().any(|(top_regex, _)| top_regex == regex));
        let random_rewrite = filter("random_rewrite_rules", random_rewrite)?;
        rules.merge(top);
        for part in [
            robots,
            favicon,
            sitemap,
            deprecated,
            registration,
            random_rewrite,
            root_rewrite,
            comments_rewrite,
            search_rewrite,
            author_rewrite,
            date_rewrite,
        ] {
            rules.merge(part);
        }
        if self.use_verbose_page_rules {
            rules.merge(page_rewrite);
            rules.merge(post_rewrite);
        } else {
            rules.merge(post_rewrite);
            rules.merge(page_rewrite);
        }
        Ok(rules)
    }
}

/// The section filters `WP_Rewrite::rewrite_rules` applies, plus the
/// `generate_rewrite_rules` action and the `rewrite_rules_array` filter.
const RULE_HOOKS: [&str; 10] = [
    "post_rewrite_rules",
    "date_rewrite_rules",
    "root_rewrite_rules",
    "comments_rewrite_rules",
    "search_rewrite_rules",
    "author_rewrite_rules",
    "page_rewrite_rules",
    "random_rewrite_rules",
    "generate_rewrite_rules",
    "rewrite_rules_array",
];

fn random_base_is_taken<C: QueryContext>(ctx: &mut C, rw: &Rewrite) -> Result<bool, QueryError> {
    let slug = rw.get_random_base().as_bytes();
    let is_public_post = |row: &crate::Row| -> bool {
        let status = crate::wp_query::post_field(row, "post_status").unwrap_or_default();
        status == b"publish"
    };
    if let Some(page) = crate::wp::get_page_by_path(ctx, slug, "page")?
        && is_public_post(&page)
    {
        return Ok(true);
    }
    if rw.post_permalinks_share_random_base()
        && let Some(post) = crate::wp::get_page_by_path(ctx, slug, "post")?
        && is_public_post(&post)
    {
        return Ok(true);
    }
    Ok(false)
}

/// WP_Rewrite::rewrite_rules with its hooks: each section filter, then
/// `generate_rewrite_rules` (without the rewrite object, so callbacks cannot
/// add rules through it) and `rewrite_rules_array`.
pub fn rewrite_rules_filtered<C: QueryContext>(
    ctx: &mut C,
    rw: &Rewrite,
) -> Result<Rules, QueryError> {
    if !rw.using_permalinks() {
        return Ok(Rules::default());
    }
    let random_enabled = crate::query_tags::wp_is_random_content_redirect_enabled(ctx);
    let base_taken = if random_enabled {
        random_base_is_taken(ctx, rw)?
    } else {
        false
    };
    let mut hooked = RULE_HOOKS
        .iter()
        .any(|hook| ctx.hooks().callback_count(hook) > 0);
    for p in &rw.extra {
        hooked |= ctx
            .hooks()
            .callback_count(&format!("{}_rewrite_rules", p.name))
            > 0;
    }
    hooked |= ctx.hooks().callback_count("tag_rewrite_rules") > 0;
    if !hooked {
        let unfiltered: Result<Rules, std::convert::Infallible> =
            rw.rewrite_rules_with_random(random_enabled, base_taken, &[], &mut |_, rules| {
                Ok(rules)
            });
        return Ok(match unfiltered {
            Ok(rules) => rules,
            Err(never) => match never {},
        });
    }
    let mut rules =
        rw.rewrite_rules_with_random(random_enabled, base_taken, &[], &mut |hook, rules| {
            let filtered = if hook == "tag_rewrite_rules" {
                wprs_hooks::apply_filters_deprecated(
                    ctx,
                    hook,
                    &[rules_to_value(&rules)],
                    b"3.1.0",
                    b"post_tag_rewrite_rules",
                    b"",
                    false,
                )
            } else {
                wprs_hooks::apply_filters(ctx, hook, rules_to_value(&rules), &[])
            };
            rules_from_value(&filtered)
                .ok_or(QueryError::Unsupported("non-array rewrite rules filters"))
        })?;
    wprs_hooks::do_action(ctx, "generate_rewrite_rules", &[]);
    let filtered =
        wprs_hooks::apply_filters(ctx, "rewrite_rules_array", rules_to_value(&rules), &[]);
    rules = rules_from_value(&filtered).ok_or(QueryError::Unsupported(
        "non-array rewrite_rules_array results",
    ))?;
    Ok(rules)
}

fn collapse_slashes(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last = false;
    for c in s.chars() {
        if c == '/' {
            if !last {
                out.push(c);
            }
            last = true;
        } else {
            out.push(c);
            last = false;
        }
    }
    out
}

/// Converts the stored `rewrite_rules` option into ordered rules.
pub fn rules_from_value(value: &Value) -> Option<Rules> {
    let Value::Array(list) = value else {
        return None;
    };
    let mut out = Vec::new();
    for (k, v) in list.iter() {
        let k = match k {
            Key::String(s) => String::from_utf8_lossy(s).into_owned(),
            Key::Int(n) => n.to_string(),
        };
        let Value::String(v) = v else { return None };
        out.push((k, String::from_utf8_lossy(v).into_owned()));
    }
    Some(Rules(out))
}

pub fn rules_to_value(rules: &Rules) -> Value {
    let mut arr = PhpArray::new();
    for (k, v) in &rules.0 {
        arr.insert(
            Key::from_bytes(k.as_bytes().to_vec()),
            Value::String(v.as_bytes().to_vec()),
        );
    }
    Value::Array(arr)
}

/// Compiled rewrite rules cached per options epoch in `options_derived("wp_rewrite_rules")`.
pub struct CompiledRewriteRules {
    pub rules: Rules,
    permalink_structure: String,
    compiled: Vec<Option<regex::bytes::Regex>>,
    regex_set: Option<regex::bytes::RegexSet>,
    set_to_rule: Vec<usize>,
}

impl CompiledRewriteRules {
    pub fn compile(rules: Rules, permalink_structure: String) -> Self {
        let mut compiled = Vec::with_capacity(rules.0.len());
        let mut valid_patterns = Vec::with_capacity(rules.0.len());
        let mut set_to_rule = Vec::with_capacity(rules.0.len());
        for (idx, (rule, _)) in rules.0.iter().enumerate() {
            let pattern = format!("^(?:{rule})");
            let re = compile_rule_pattern(&pattern);
            if re.is_some() {
                valid_patterns.push(pattern);
                set_to_rule.push(idx);
            }
            compiled.push(re);
        }
        let regex_set = if valid_patterns.is_empty() {
            None
        } else {
            regex::bytes::RegexSetBuilder::new(&valid_patterns)
                .unicode(false)
                .build()
                .ok()
        };
        Self {
            rules,
            permalink_structure,
            compiled,
            regex_set,
            set_to_rule,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.rules.0.is_empty()
    }

    /// Match a specific precompiled rule at `index` against `subject`.
    pub fn capture_at(&self, index: usize, subject: &[u8]) -> Option<Vec<Vec<u8>>> {
        let re = self.compiled.get(index)?.as_ref()?;
        extract_captures(re, subject)
    }

    /// Return rule indices matching `primary` (or `decoded`, if provided) in ascending rule order
    /// using the compiled `RegexSet` prefilter, or `None` if no `RegexSet` was built.
    pub fn matching_indices(&self, primary: &[u8], decoded: Option<&[u8]>) -> Option<Vec<usize>> {
        let set = self.regex_set.as_ref()?;
        let m1 = set.matches(primary);
        let Some(decoded) = decoded else {
            return Some(m1.into_iter().map(|i| self.set_to_rule[i]).collect());
        };
        let m2 = set.matches(decoded);
        let mut i1 = m1.into_iter().peekable();
        let mut i2 = m2.into_iter().peekable();
        let mut out = Vec::new();
        loop {
            match (i1.peek().copied(), i2.peek().copied()) {
                (Some(a), Some(b)) if a < b => {
                    i1.next();
                    out.push(self.set_to_rule[a]);
                }
                (Some(a), Some(b)) if b < a => {
                    i2.next();
                    out.push(self.set_to_rule[b]);
                }
                (Some(a), Some(_)) => {
                    i1.next();
                    i2.next();
                    out.push(self.set_to_rule[a]);
                }
                (Some(a), None) => {
                    i1.next();
                    out.push(self.set_to_rule[a]);
                }
                (None, Some(b)) => {
                    i2.next();
                    out.push(self.set_to_rule[b]);
                }
                (None, None) => break,
            }
        }
        Some(out)
    }
}

/// WP_Rewrite::wp_rewrite_rules compiled and cached in `options_derived("wp_rewrite_rules")`.
pub fn wp_rewrite_rules_compiled<C: QueryContext>(
    ctx: &mut C,
    rw: &Rewrite,
) -> Result<Arc<CompiledRewriteRules>, QueryError> {
    let flags = ctx.option_flags();
    let cache_eligible = !flags.installing
        && !flags.setup_config_defined
        && !ctx.hooks().observes_filter("pre_option")
        && !ctx.hooks().observes_filter("pre_wp_load_alloptions")
        && !ctx.hooks().observes_filter("alloptions")
        && !ctx.hooks().observes_filter("pre_option_rewrite_rules")
        && !ctx.hooks().observes_filter("option_rewrite_rules")
        && !ctx.hooks().observes_filter("default_option_rewrite_rules");
    if cache_eligible
        && let Some(cached) = ctx
            .cache()
            .get_options_derived::<CompiledRewriteRules>("wp_rewrite_rules")
        && cached.permalink_structure == rw.permalink_structure
    {
        return Ok(cached);
    }
    // PHP reads cached rules before considering the current permalink structure.
    let rules = if let Some(rules) =
        rules_from_value(&wprs_options::get(ctx, "rewrite_rules", None)?)
        && !rules.0.is_empty()
    {
        rules
    } else if !rw.using_permalinks() {
        Rules::default()
    } else {
        // refresh_rewrite_rules (after wp_loaded): generate and store.
        let rules = rewrite_rules_filtered(ctx, rw)?;
        wprs_options::update(ctx, "rewrite_rules", rules_to_value(&rules), &Value::Null)?;
        rules
    };
    let compiled = Arc::new(CompiledRewriteRules::compile(
        rules,
        rw.permalink_structure.clone(),
    ));
    if cache_eligible {
        ctx.cache()
            .set_options_derived("wp_rewrite_rules", Arc::clone(&compiled));
    }
    Ok(compiled)
}

/// WP_Rewrite::wp_rewrite_rules: the stored option, regenerated when empty.
pub fn wp_rewrite_rules<C: QueryContext>(ctx: &mut C, rw: &Rewrite) -> Result<Rules, QueryError> {
    Ok(wp_rewrite_rules_compiled(ctx, rw)?.rules.clone())
}

const MATCHER_CAPACITY: usize = 1024;
const MAX_CACHED_RULE_BYTES: usize = 1024;

thread_local! {
    static MATCHER: RefCell<Matcher> = RefCell::new(Matcher::new());
}

fn compile_rule_pattern(pattern: &str) -> Option<regex::bytes::Regex> {
    regex::bytes::RegexBuilder::new(pattern)
        .unicode(false)
        .build()
        .ok()
}

fn extract_captures(re: &regex::bytes::Regex, subject: &[u8]) -> Option<Vec<Vec<u8>>> {
    let caps = re.captures(subject)?;
    // PHP drops trailing unmatched groups and gives '' to inner ones.
    let mut out: Vec<Vec<u8>> = (0..caps.len())
        .map(|i| caps.get(i).map_or_else(Vec::new, |m| m.as_bytes().to_vec()))
        .collect();
    while out.len() > 1 && caps.get(out.len() - 1).is_none() {
        out.pop();
    }
    Some(out)
}

#[allow(dead_code)]
pub(crate) fn match_rule(rule: &str, subject: &[u8]) -> Option<Vec<Vec<u8>>> {
    MATCHER.with_borrow_mut(|matcher| matcher.matches(rule, subject))
}

/// Bounded cache of compiled rules, independent of their order and query values.
pub struct Matcher {
    cache: HashMap<String, Option<regex::bytes::Regex>>,
}

impl Default for Matcher {
    fn default() -> Self {
        Self::new()
    }
}

impl Matcher {
    pub fn new() -> Self {
        Matcher {
            cache: HashMap::new(),
        }
    }

    /// preg_match("#^$match#", $subject, $matches).
    pub fn matches(&mut self, rule: &str, subject: &[u8]) -> Option<Vec<Vec<u8>>> {
        let compile = || compile_rule_pattern(&format!("^(?:{rule})"));
        let uncached;
        let re = if let Some(cached) = self.cache.get(rule) {
            cached
        } else if rule.len() > MAX_CACHED_RULE_BYTES {
            uncached = compile();
            &uncached
        } else {
            if self.cache.len() == MATCHER_CAPACITY {
                self.cache.clear();
            }
            self.cache.entry(rule.to_owned()).or_insert_with(compile)
        };
        extract_captures(re.as_ref()?, subject)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matcher_reuses_patterns_without_caching_subjects_or_growth() {
        let mut matcher = Matcher::new();
        assert_eq!(
            matcher.matches("post/([a-z]+)(/edit)?$", b"post/one"),
            Some(vec![b"post/one".to_vec(), b"one".to_vec()])
        );
        assert_eq!(
            matcher.matches("post/([a-z]+)(/edit)?$", b"post/two/edit"),
            Some(vec![
                b"post/two/edit".to_vec(),
                b"two".to_vec(),
                b"/edit".to_vec()
            ])
        );
        assert_eq!(matcher.matches("post/([0-9]+)$", b"post/two"), None);
        assert_eq!(matcher.matches("[", b"anything"), None);
        assert!(matches!(matcher.cache.get("["), Some(None)));
        let long_rule = "a".repeat(MAX_CACHED_RULE_BYTES + 1);
        assert!(matcher.matches(&long_rule, long_rule.as_bytes()).is_some());
        assert!(!matcher.cache.contains_key(&long_rule));

        for index in 0..MATCHER_CAPACITY {
            let rule = format!("rule-{index}$");
            assert!(
                matcher
                    .matches(&rule, rule.trim_end_matches('$').as_bytes())
                    .is_some()
            );
            assert!(matcher.cache.len() <= MATCHER_CAPACITY);
        }
        assert!(!matcher.cache.contains_key("["));
    }

    #[test]
    fn rewrite_cache_reuses_only_matching_settings() {
        let settings = || RewriteSettings {
            permalink_structure: "/%postname%/".into(),
            category_base: "topics".into(),
            tag_base: "labels".into(),
            random_base: String::new(),
            page_on_front: 7,
            home_path_empty: true,
        };
        let mut cache = RewriteCache::default();
        for changed in [
            RewriteSettings {
                permalink_structure: "/index.php/%postname%/".into(),
                ..settings()
            },
            RewriteSettings {
                category_base: "news".into(),
                ..settings()
            },
            RewriteSettings {
                tag_base: "tags".into(),
                ..settings()
            },
            RewriteSettings {
                page_on_front: 12,
                ..settings()
            },
            RewriteSettings {
                home_path_empty: false,
                ..settings()
            },
        ] {
            let original = cache.resolve(Some(1), settings());
            assert!(Arc::ptr_eq(&original, &cache.get_by_version(1).unwrap()));
            assert!(cache.get_by_version(2).is_none());
            assert!(Arc::ptr_eq(&original, &cache.resolve(Some(2), settings())));
            assert!(Arc::ptr_eq(&original, &cache.get_by_version(2).unwrap()));
            assert!(!Arc::ptr_eq(&original, &cache.resolve(Some(3), changed)));
        }
    }

    #[test]
    fn compiled_rewrite_rules_prefilter_preserves_order_and_decoded_matches() {
        let rules = Rules(vec![
            ("[invalid".into(), "index.php?bad=1".into()),
            (
                "category/([^/]+)/?$".into(),
                "index.php?category_name=$matches[1]".into(),
            ),
            (
                "([^/]+)(?:/([0-9]+))?/?$".into(),
                "index.php?name=$matches[1]&page=$matches[2]".into(),
            ),
        ]);
        let compiled = CompiledRewriteRules::compile(rules, "/%postname%/".into());
        assert_eq!(
            compiled.matching_indices(b"category/news", None),
            Some(vec![1])
        );
        assert_eq!(
            compiled.capture_at(1, b"category/news"),
            Some(vec![b"category/news".to_vec(), b"news".to_vec()])
        );
        // Decoded fallback merges cleanly without duplicates in ascending rule order.
        let merged = compiled
            .matching_indices(b"hello%20world/2", Some(b"hello world/2"))
            .expect("regex set");
        assert_eq!(merged, vec![2]);
        assert_eq!(
            compiled.capture_at(2, b"hello world/2"),
            Some(vec![
                b"hello world/2".to_vec(),
                b"hello world".to_vec(),
                b"2".to_vec()
            ])
        );
        const {
            assert!(MATCHER_CAPACITY >= 1024);
        }
    }
}
