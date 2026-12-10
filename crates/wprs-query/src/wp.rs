//! wp-includes/class-wp.php::parse_request, query_posts and handle_404 for a
//! plain-permalink site. Rewrite-rule matching is not ported: a configured
//! permalink structure is an explicit error.
use crate::rewrite::{Rewrite, wp_rewrite_rules_compiled};
use crate::wp_query::{WpQuery, post_field, queried_term_exists};
use crate::{QueryContext, QueryError, empty, get, int, key, php_string, text};
use wprs_hooks::{apply_filters, apply_filters_deprecated, do_action};
use wprs_model::registry;
use wprs_php::{Key, PhpArray, Value};

pub const PUBLIC_QUERY_VARS: &[&str] = &[
    "m",
    "p",
    "posts",
    "w",
    "cat",
    "withcomments",
    "withoutcomments",
    "s",
    "search",
    "exact",
    "sentence",
    "calendar",
    "page",
    "paged",
    "more",
    "tb",
    "pb",
    "author",
    "order",
    "orderby",
    "year",
    "monthnum",
    "day",
    "hour",
    "minute",
    "second",
    "name",
    "category_name",
    "tag",
    "feed",
    "author_name",
    "pagename",
    "page_id",
    "error",
    "attachment",
    "attachment_id",
    "subpost",
    "subpost_id",
    "preview",
    "robots",
    "favicon",
    "taxonomy",
    "term",
    "cpage",
    "post_type",
    "embed",
    "post_format",
    "rest_route",
    "sitemap",
    "sitemap-subtype",
    "sitemap-stylesheet",
    "random",
];
pub const PRIVATE_QUERY_VARS: &[&str] = &[
    "offset",
    "posts_per_page",
    "posts_per_archive_page",
    "showposts",
    "nopaging",
    "post_type",
    "post_status",
    "category__in",
    "category__not_in",
    "category__and",
    "tag__in",
    "tag__not_in",
    "tag__and",
    "tag_slug__in",
    "tag_slug__and",
    "tag_id",
    "post_mime_type",
    "perm",
    "comments_per_page",
    "post__in",
    "post__not_in",
    "post_parent",
    "post_parent__in",
    "post_parent__not_in",
    "title",
    "fields",
];

#[derive(Debug, Clone, Default)]
pub struct Wp {
    pub query_vars: PhpArray,
    pub query_string: String,
    /// The HTTP status handle_404 chose.
    pub status: u16,
    /// `$wp->request`, `matched_rule`, `matched_query`, `did_permalink`.
    pub request: String,
    pub matched_rule: Option<String>,
    pub matched_query: Option<String>,
    pub did_permalink: bool,
}

/// The request's `$_GET`/`$_POST` superglobals as parsed by PHP.
pub struct Request<'a> {
    pub get: &'a PhpArray,
    pub post: &'a PhpArray,
    /// The path of REQUEST_URI (without the query string), as sent.
    pub path: &'a str,
    /// $_SERVER['PHP_SELF'] without its leading slash: `index.php`, or the
    /// entry point requested directly (wp-trackback.php).
    pub script: &'a str,
}

fn string_cast(value: &Value) -> Result<Value, QueryError> {
    Ok(match value {
        Value::Array(list) => {
            let mut out = PhpArray::new();
            for (k, v) in list.iter() {
                let v = match v {
                    Value::Array(_) | Value::Object { .. } | Value::Null => v.clone(),
                    v => Value::String(php_string(Some(v))?),
                };
                out.insert(k.clone(), v);
            }
            Value::Array(out)
        }
        value => Value::String(php_string(Some(value))?),
    })
}

impl Wp {
    /// WP::parse_request with no extra query vars.
    pub fn parse_request<C: QueryContext>(
        &mut self,
        ctx: &mut C,
        request: &Request<'_>,
    ) -> Result<bool, QueryError> {
        if !apply_filters(ctx, "do_parse_request", Value::Bool(true), &[]).to_bool() {
            return Ok(false);
        }
        self.query_vars = PhpArray::new();
        let (perma_query_vars, mut error, unset_get_error) = self.match_rewrite(ctx, request)?;
        let post_type_vars: Vec<(&str, &str)> = registry::POST_TYPES
            .iter()
            .filter(|t| registry::is_post_type_viewable(t))
            .filter_map(|t| t.query_var.map(|v| (v, t.name)))
            .collect();
        let mut apply_var = |var: &[u8]| -> Result<(), QueryError> {
            // match_rewrite unset( $_GET['error'] ) for a matched rule or an
            // empty (or self) request path.
            let from_get = request
                .get
                .get_bytes(var)
                .filter(|v| !matches!(v, Value::Null))
                .filter(|_| !(unset_get_error && var == b"error"));
            let from_post = request
                .post
                .get_bytes(var)
                .filter(|v| !matches!(v, Value::Null));
            let from_perma = perma_query_vars
                .as_ref()
                .and_then(|vars| vars.get_bytes(var))
                .filter(|v| !matches!(v, Value::Null));
            let value = match (from_get, from_post) {
                (Some(g), Some(p)) if g != p => {
                    return Err(QueryError::Die(
                        400,
                        "A variable mismatch has been detected.",
                    ));
                }
                (_, Some(p)) => Some(p.clone()),
                (Some(g), None) => Some(g.clone()),
                (None, None) => from_perma.cloned(),
            };
            let Some(value) = value else {
                return Ok(());
            };
            let value = if empty(Some(&value)) {
                value
            } else {
                string_cast(&value)?
            };
            let nonempty = !empty(Some(&value));
            let name = Key::from_bytes(var.to_vec());
            self.query_vars.insert(name, value.clone());
            if nonempty
                && let Some((_, post_type)) =
                    post_type_vars.iter().find(|(v, _)| v.as_bytes() == var)
            {
                self.query_vars
                    .insert(key("post_type"), text(post_type.as_bytes()));
                self.query_vars.insert(key("name"), value);
            }
            Ok(())
        };
        if ctx.hooks().observes_filter("query_vars") {
            let mut list = PhpArray::new();
            for (i, name) in PUBLIC_QUERY_VARS.iter().enumerate() {
                list.insert(Key::Int(i as i64), text(name.as_bytes()));
            }
            let public: Vec<Vec<u8>> =
                match apply_filters(ctx, "query_vars", Value::Array(list), &[]) {
                    Value::Array(list) => list
                        .iter()
                        .filter_map(|(_, v)| match v {
                            Value::String(s) => Some(s.clone()),
                            _ => None,
                        })
                        .collect(),
                    _ => {
                        return Err(QueryError::Unsupported(
                            "non-array query_vars filter result",
                        ));
                    }
                };
            for var in &public {
                apply_var(var)?;
            }
        } else {
            ctx.hooks().record_unobserved_filter("query_vars");
            if !request.get.is_empty()
                || !request.post.is_empty()
                || perma_query_vars.as_ref().is_some_and(|v| !v.is_empty())
            {
                for name in PUBLIC_QUERY_VARS {
                    apply_var(name.as_bytes())?;
                }
            }
        }
        for t in registry::TAXONOMIES {
            if let Some(var) = t.query_var
                && let Some(value) = self.query_vars.get(&key(var)).cloned()
            {
                match value {
                    Value::String(s) => {
                        let replaced: Vec<u8> = s
                            .iter()
                            .map(|c| if *c == b' ' { b'+' } else { *c })
                            .collect();
                        self.query_vars.insert(key(var), Value::String(replaced));
                    }
                    Value::Array(_) => {
                        return Err(QueryError::Unsupported("array taxonomy request variables"));
                    }
                    _ => {}
                }
            }
        }
        for t in registry::TAXONOMIES
            .iter()
            .filter(|t| !t.publicly_queryable)
        {
            if matches!(self.query_vars.get(&key("taxonomy")), Some(Value::String(s)) if s == t.name.as_bytes())
            {
                self.query_vars.remove(&key("taxonomy"));
                self.query_vars.remove(&key("term"));
            }
        }
        if let Some(post_type) = self.query_vars.get(&key("post_type")).cloned() {
            let queryable: Vec<&str> = registry::POST_TYPES
                .iter()
                .filter(|t| t.publicly_queryable)
                .map(|t| t.name)
                .collect();
            match post_type {
                Value::Array(_) => {
                    return Err(QueryError::Unsupported("array post_type request variables"));
                }
                Value::String(s) if queryable.iter().any(|q| q.as_bytes() == s.as_slice()) => {}
                _ => {
                    self.query_vars.remove(&key("post_type"));
                }
            }
        }
        let vars = std::mem::take(&mut self.query_vars);
        self.query_vars = resolve_numeric_slug_conflicts(ctx, vars)?;
        // Private query vars only come from extra query vars, which are absent.
        if let Some(code) = error.take() {
            self.query_vars.insert(key("error"), text(code.as_bytes()));
        }
        // post-formats.php::_post_format_request, the core `request` default.
        if let Some(format) = self.query_vars.get(&key("post_format")).cloned() {
            const SLUGS: &[&str] = &[
                "aside", "chat", "gallery", "link", "image", "quote", "status", "video", "audio",
            ];
            if let Value::String(slug) = &format
                && SLUGS.iter().any(|s| s.as_bytes() == slug.as_slice())
            {
                let value = [b"post-format-".as_slice(), slug].concat();
                self.query_vars
                    .insert(key("post_format"), Value::String(value));
            }
            let mut types = PhpArray::new();
            let object_types =
                registry::taxonomy(b"post_format").map_or(&[][..], |t| t.object_type);
            for (i, t) in object_types.iter().enumerate() {
                types.insert(Key::Int(i as i64), text(t.as_bytes()));
            }
            self.query_vars
                .insert(key("post_type"), Value::Array(types));
        }
        let vars = std::mem::take(&mut self.query_vars);
        self.query_vars = match apply_filters(ctx, "request", Value::Array(vars), &[]) {
            Value::Array(vars) => vars,
            _ => return Err(QueryError::Unsupported("non-array request filter result")),
        };
        do_action(ctx, "parse_request", &[]);
        Ok(true)
    }

    /// The rewrite half of WP::parse_request: returns `$perma_query_vars`
    /// and the pending `$error`.
    fn match_rewrite<C: QueryContext>(
        &mut self,
        ctx: &mut C,
        request: &Request<'_>,
    ) -> Result<(Option<PhpArray>, Option<&'static str>, bool), QueryError> {
        self.request.clear();
        self.matched_rule = None;
        self.matched_query = None;
        self.did_permalink = false;
        let rw = Rewrite::load(ctx)?;
        let rewrite = wp_rewrite_rules_compiled(ctx, &rw)?;
        if rewrite.is_empty() {
            return Ok((None, None, false));
        }
        let mut error = Some("404");
        let mut perma: Option<PhpArray> = None;
        self.did_permalink = true;
        // PATH_INFO: what follows the script name in /index.php/...
        let raw_path = request.path.as_bytes();
        let pathinfo: Vec<u8> = raw_path
            .strip_prefix(b"/index.php/")
            .map(|rest| [b"/".as_slice(), rest].concat())
            .unwrap_or_default();
        let pathinfo: Vec<u8> = replace_bytes(&pathinfo, b"%", b"%25");
        let req_uri = raw_path.to_vec();
        let mut self_script: Vec<u8> = request.script.as_bytes().to_vec();
        let home = match wprs_options::get(ctx, "home", None)? {
            Value::String(s) => String::from_utf8_lossy(&s).into_owned(),
            _ => String::new(),
        };
        let home_path = {
            let rest = home.split_once("://").map_or(home.as_str(), |(_, r)| r);
            let path = rest.find(['/', '?', '#']).map_or("", |i| &rest[i..]);
            path.split(['?', '#'])
                .next()
                .unwrap_or("")
                .trim_matches('/')
                .to_string()
        };
        let mut req_uri = trim_slashes(&replace_bytes(&req_uri, &pathinfo, b""));
        let mut pathinfo = trim_slashes(&pathinfo);
        if !home_path.is_empty() {
            let strip = |v: &[u8]| -> Vec<u8> {
                let h = home_path.as_bytes();
                if v.len() >= h.len() && v[..h.len()].eq_ignore_ascii_case(h) {
                    trim_slashes(&v[h.len()..])
                } else {
                    trim_slashes(v)
                }
            };
            req_uri = strip(&req_uri);
            pathinfo = strip(&pathinfo);
            self_script = strip(&self_script);
        }
        let requested_path: Vec<u8> =
            if !pathinfo.is_empty() && !pathinfo.ends_with(rw.index.as_bytes()) {
                pathinfo.clone()
            } else {
                if req_uri == rw.index.as_bytes() {
                    req_uri = Vec::new();
                }
                req_uri.clone()
            };
        let requested_file = req_uri.clone();
        self.request = String::from_utf8_lossy(&requested_path).into_owned();
        let mut request_match = requested_path.clone();
        let mut matched: Option<(String, Vec<Vec<u8>>, String)> = None;
        if !request_match.is_empty() {
            let static_match = requested_file.is_empty() || requested_file == requested_path;
            let mut decoded = maybe_urldecode(&request_match);
            if static_match
                && let Some(candidates) =
                    rewrite.matching_indices(&request_match, decoded.as_deref())
            {
                for idx in candidates {
                    let (rule, query) = &rewrite.rules.0[idx];
                    let caps = rewrite
                        .capture_at(idx, &request_match)
                        .or_else(|| decoded.as_deref().and_then(|d| rewrite.capture_at(idx, d)));
                    let Some(caps) = caps else { continue };
                    if rw.use_verbose_page_rules
                        && let Some(n) = pagename_index(query)
                    {
                        let path = caps.get(n).cloned().unwrap_or_default();
                        let Some(page) = get_page_by_path(ctx, &path, "page")? else {
                            continue;
                        };
                        let status = post_field(&page, "post_status").unwrap_or_default();
                        if let Some(st) = registry::post_status(status)
                            && !st.public
                            && !st.protected
                            && !st.private
                            && st.exclude_from_search
                        {
                            continue;
                        }
                    }
                    matched = Some((rule.clone(), caps, query.clone()));
                    break;
                }
            } else {
                for (idx, (rule, query)) in rewrite.rules.0.iter().enumerate() {
                    if !static_match && rule.as_bytes().starts_with(&requested_file) {
                        request_match =
                            [requested_file.as_slice(), b"/", requested_path.as_slice()].concat();
                        decoded = maybe_urldecode(&request_match);
                    }
                    let caps = rewrite
                        .capture_at(idx, &request_match)
                        .or_else(|| decoded.as_deref().and_then(|d| rewrite.capture_at(idx, d)));
                    let Some(caps) = caps else { continue };
                    if rw.use_verbose_page_rules
                        && let Some(n) = pagename_index(query)
                    {
                        let path = caps.get(n).cloned().unwrap_or_default();
                        let Some(page) = get_page_by_path(ctx, &path, "page")? else {
                            continue;
                        };
                        let status = post_field(&page, "post_status").unwrap_or_default();
                        if let Some(st) = registry::post_status(status)
                            && !st.public
                            && !st.protected
                            && !st.private
                            && st.exclude_from_search
                        {
                            continue;
                        }
                    }
                    matched = Some((rule.clone(), caps, query.clone()));
                    break;
                }
            }
        }
        if let Some((rule, caps, query)) = matched {
            self.matched_rule = Some(rule);
            let query = match query.find('?') {
                Some(i) => &query[i + 1..],
                None => &query,
            };
            let query = apply_matches(query, &caps);
            self.matched_query = Some(query.clone());
            perma = wprs_php::functions::parse_str(query.as_bytes());
            if perma.is_none() {
                return Err(QueryError::Unsupported("array rewrite query variables"));
            }
            error = None;
        }
        if requested_path.is_empty() || requested_file == self_script {
            error = None;
            self.did_permalink = false;
        }
        let unset_get_error = error.is_none();
        Ok((perma, error, unset_get_error))
    }

    /// WP::build_query_string.
    pub fn build_query_string<C: QueryContext>(&mut self, ctx: &mut C) -> Result<(), QueryError> {
        let mut out = String::new();
        for (name, value) in self.query_vars.iter() {
            if matches!(value, Value::String(s) if s.is_empty()) {
                continue;
            }
            if !out.is_empty() {
                out.push('&');
            }
            if matches!(value, Value::Array(_) | Value::Object { .. } | Value::Null) {
                continue;
            }
            let name = match name {
                Key::String(s) => String::from_utf8_lossy(s).into_owned(),
                Key::Int(n) => n.to_string(),
            };
            out += &format!("{name}={}", rawurlencode(&php_string(Some(value))?));
        }
        if ctx.hooks().has("query_string", None, None).to_bool() {
            return Err(QueryError::Unsupported(
                "deprecated query_string filter adapters",
            ));
        }
        self.query_string = out;
        Ok(())
    }

    /// WP::query_posts.
    pub fn query_posts<C: QueryContext>(
        &mut self,
        ctx: &mut C,
        query: &mut WpQuery,
    ) -> Result<(), QueryError> {
        self.build_query_string(ctx)?;
        query.query(ctx, self.query_vars.clone())
    }

    /// `WP::handle_random()` (`@since 7.2.0`).
    ///
    /// Runs the main query for random content requests, selects a single
    /// random published non-password-protected post from the eligible archive,
    /// and reports whether to redirect, 404, or continue normally.
    pub fn handle_random<C: QueryContext>(
        &mut self,
        ctx: &mut C,
        query: &mut WpQuery,
        request_method: &str,
        get_params: &PhpArray,
    ) -> Result<RandomOutcome, QueryError> {
        if self.query_vars.get(&key("random")).is_none()
            || !crate::query_tags::wp_is_random_content_redirect_enabled(ctx)
        {
            return Ok(RandomOutcome::NotRandom);
        }
        for var in ["robots", "favicon", "sitemap", "feed", "tb"] {
            if !empty(self.query_vars.get(&key(var))) {
                return Ok(RandomOutcome::NotRandom);
            }
        }
        if self.query_vars.get(&key("s")).is_some() {
            if let Some(location) =
                self.build_random_search_redirect(ctx, request_method, get_params)?
            {
                return Ok(RandomOutcome::RedirectSearch(location));
            }
            return Ok(RandomOutcome::NotRandom);
        }

        // Parse the main query first so is_random / is_home / is_archive / tax_query are populated.
        self.build_query_string(ctx)?;
        let (main, get_s, admin) = (query.main, query.get_s_nonempty, query.admin);
        query.query = self.query_vars.clone();
        query.vars = self.query_vars.clone();
        query.main = main;
        query.get_s_nonempty = get_s;
        query.admin = admin;
        query.parse_query(ctx)?;

        if !crate::query_tags::wp_is_random_content_query(ctx, query, request_method) {
            query.query(ctx, self.query_vars.clone())?;
            if query.flags.is_random
                && crate::query_tags::wp_get_random_content_post_types(query).is_empty()
                && self.matched_query_has_random()
            {
                query.set_404(ctx);
                self.status = 404;
                return Ok(RandomOutcome::NotFound);
            }
            return Ok(RandomOutcome::Handled);
        }

        let post_types = crate::query_tags::wp_get_random_content_post_types(query);
        let mut base_vars = self.query_vars.clone();
        let mut pt_arr = PhpArray::new();
        for (i, pt) in post_types.iter().enumerate() {
            pt_arr.insert(Key::Int(i as i64), text(pt.as_bytes()));
        }
        base_vars.insert(key("post_type"), Value::Array(pt_arr));
        base_vars.insert(key("post_status"), text(b"publish"));
        base_vars.insert(key("has_password"), Value::Bool(false));
        base_vars.insert(key("ignore_sticky_posts"), Value::Bool(true));
        base_vars.insert(key("no_found_rows"), Value::Bool(true));
        base_vars.insert(key("orderby"), text(b"none"));
        base_vars.insert(key("posts_per_page"), Value::Int(1000));
        base_vars.insert(key("fields"), text(b"ids"));
        base_vars.insert(key("update_post_meta_cache"), Value::Bool(false));
        base_vars.insert(key("update_post_term_cache"), Value::Bool(false));
        base_vars.remove(&key("paged"));
        base_vars.remove(&key("page"));
        base_vars.remove(&key("offset"));

        let prefix = ctx.table_prefix();
        let max_id: i64 = ctx
            .query_column(&format!("SELECT MAX(ID) FROM {prefix}posts"))?
            .into_iter()
            .next()
            .and_then(|bytes| String::from_utf8_lossy(&bytes).trim().parse().ok())
            .unwrap_or(0);
        if max_id <= 0 {
            query.posts.clear();
            query.post_count = 0;
            query.found_posts = 0;
            query.set_404(ctx);
            self.status = 404;
            return Ok(RandomOutcome::NotFound);
        }

        let mut chosen = None;
        if max_id > 1000 {
            // WP 7.2 sampling strategy: up to 3 attempts of 50 distinct random IDs.
            for _ in 0..3 {
                let sample = random_sample_ids(max_id as u64, 50);
                let mut sample_vars = base_vars.clone();
                let mut ids = PhpArray::new();
                for (i, id) in sample.into_iter().enumerate() {
                    ids.insert(Key::Int(i as i64), Value::Int(id as i64));
                }
                sample_vars.insert(key("post__in"), Value::Array(ids));
                query.query(ctx, sample_vars)?;
                if let Some(post) = pick_random_eligible_from_ids(ctx, &query.posts, &post_types)? {
                    chosen = Some(post);
                    break;
                }
            }
        }
        if chosen.is_none() {
            query.query(ctx, base_vars)?;
            chosen = pick_random_eligible_from_ids(ctx, &query.posts, &post_types)?;
        }

        if let Some(post) = chosen {
            query.posts = vec![post];
            query.post_count = 1;
            query.found_posts = 1;
            self.status = 200;
            Ok(RandomOutcome::RedirectPost)
        } else {
            query.posts.clear();
            query.post_count = 0;
            query.found_posts = 0;
            query.set_404(ctx);
            self.status = 404;
            Ok(RandomOutcome::NotFound)
        }
    }

    fn matched_query_has_random(&self) -> bool {
        self.matched_query.as_deref().is_some_and(|mq| {
            wprs_php::functions::parse_str(mq.as_bytes())
                .is_some_and(|parsed| parsed.get(&key("random")).is_some())
        })
    }

    /// `WP::redirect_random_search()` (`@since 7.2.0`): builds the 301 target
    /// URL stripping `random` from search requests.
    fn build_random_search_redirect<C: QueryContext>(
        &self,
        ctx: &mut C,
        request_method: &str,
        get_params: &PhpArray,
    ) -> Result<Option<String>, QueryError> {
        if !request_method.eq_ignore_ascii_case("GET")
            && !request_method.eq_ignore_ascii_case("HEAD")
        {
            return Ok(None);
        }
        let rw = Rewrite::load(ctx)?;
        let home = match wprs_options::get(ctx, "home", None)? {
            Value::String(s) => String::from_utf8_lossy(&s)
                .trim_end_matches('/')
                .to_string(),
            _ => String::new(),
        };
        let mut requested_path = String::new();
        if !self.request.is_empty() {
            let mut safe = String::new();
            for &b in self.request.as_bytes() {
                if b.is_ascii_alphanumeric()
                    || matches!(b, b'-' | b'.' | b'_' | b'~' | b'+' | b'%' | b'/')
                {
                    safe.push(char::from(b));
                } else {
                    safe.push_str(&format!("%{b:02X}"));
                }
            }
            if rw.use_trailing_slashes && !safe.ends_with('/') {
                safe.push('/');
            }
            if !rw.root.is_empty() && !safe.starts_with(&rw.root) {
                requested_path = format!("{}{safe}", rw.root);
            } else {
                requested_path = safe;
            }
        }
        let mut path = requested_path.clone();
        let mut query_args = get_params.clone();
        if self.matched_query_has_random() {
            path.clear();
            for (k, v) in self.query_vars.iter() {
                query_args.insert(k.clone(), v.clone());
            }
        }
        query_args.remove(&key("random"));

        let build_url = |p: &str, args: &PhpArray| -> String {
            let mut pairs = Vec::new();
            for (k, v) in args.iter() {
                let name = match k {
                    Key::String(s) => rawurlencode(s),
                    Key::Int(n) => n.to_string(),
                };
                match v {
                    Value::String(s) => pairs.push(format!("{name}={}", rawurlencode(s))),
                    Value::Int(n) => pairs.push(format!("{name}={n}")),
                    Value::Bool(b) => pairs.push(format!("{name}={}", if *b { "1" } else { "" })),
                    _ => {}
                }
            }
            let base = format!("{home}/{p}");
            if pairs.is_empty() {
                base
            } else {
                format!("{base}?{}", pairs.join("&"))
            }
        };

        let location = build_url(&path, &query_args);
        let original = build_url(&requested_path, get_params);
        if location == original || location.is_empty() {
            return Ok(None);
        }
        Ok(Some(location))
    }

    /// WP::handle_404. Records the status handle_404 sends.
    pub fn handle_404<C: QueryContext>(
        &mut self,
        ctx: &mut C,
        query: &mut WpQuery,
    ) -> Result<(), QueryError> {
        if apply_filters(ctx, "pre_handle_404", Value::Bool(false), &[]) != Value::Bool(false) {
            return Ok(());
        }
        if query.flags.is_404 {
            return Ok(());
        }
        let f = query.flags;
        let mut set_404 = true;
        let stylesheet = query
            .vars
            .get(&key("sitemap-stylesheet"))
            .is_some_and(|v| !empty(Some(v)));
        if f.is_admin || f.is_robots || f.is_favicon || f.is_sitemap || stylesheet {
            set_404 = false;
        } else if !query.posts.is_empty() {
            let mut content_found = true;
            if f.is_singular && !empty(self.query_vars.get(&key("page"))) {
                let content = post_field(&query.posts[0], "post_content").unwrap_or_default();
                let next = b"<!--nextpage-->";
                let count = content.windows(next.len()).filter(|w| w == next).count();
                content_found = if count > 0 {
                    let page = php_string(self.query_vars.get(&key("page")))?;
                    let page: Vec<u8> = page.into_iter().filter(|c| *c != b'/').collect();
                    Value::String(page).to_int() <= count as i64 + 1
                } else {
                    false
                };
            }
            if f.is_posts_page && !empty(self.query_vars.get(&key("page"))) {
                content_found = false;
            }
            if content_found {
                set_404 = false;
            }
        } else if !f.is_paged {
            let author = get(&query.vars, "author");
            let author_ok = f.is_author
                && author.and_then(Value::numeric_value).is_some()
                && int(author) > 0
                && user_exists(ctx, int(author))?;
            let taxonomy_ok = (f.is_tag || f.is_category || f.is_tax || f.is_post_type_archive)
                && queried_term_exists(ctx, query)?;
            if author_ok || taxonomy_ok || f.is_home || f.is_search || f.is_feed {
                set_404 = false;
            }
        }
        if set_404 {
            let is_feed = query.flags.is_feed;
            let is_embed = query.flags.is_embed;
            query.flags = crate::wp_query::Flags {
                is_404: true,
                is_feed,
                is_embed,
                ..Default::default()
            };
            do_action(ctx, "set_404", &[]);
            self.status = 404;
        } else {
            self.status = 200;
        }
        Ok(())
    }

    /// `WP::build_query_string()` deprecated `query_string` filter (`class-wp.php:633`).
    pub fn build_query_string_filtered<C: QueryContext>(&self, ctx: &mut C, raw: &str) -> String {
        let v = apply_filters_deprecated(
            ctx,
            "query_string",
            &[Value::String(raw.as_bytes().to_vec())],
            b"2.1.0",
            b"query_vars",
            b"",
            false,
        );
        String::from_utf8_lossy(&v.to_string_bytes()).into_owned()
    }

    /// `WP::send_headers()` `wp_headers` filter and `send_headers` action (`class-wp.php:563,598`).
    pub fn send_headers_hooks<C: QueryContext>(&self, ctx: &mut C, headers: PhpArray) -> PhpArray {
        let filtered = apply_filters(ctx, "wp_headers", Value::Array(headers), &[]);
        do_action(ctx, "send_headers", &[]);
        match filtered {
            Value::Array(a) => a,
            _ => PhpArray::new(),
        }
    }

    /// `WP::main()` `wp` action (`class-wp.php:839`).
    pub fn dispatch_wp_action<C: QueryContext>(&self, ctx: &mut C) {
        do_action(ctx, "wp", &[]);
    }
}

/// user.php::is_user_member_of_blog on a single site: the user exists.
fn user_exists<C: QueryContext>(ctx: &mut C, id: i64) -> Result<bool, QueryError> {
    Ok(crate::cache::get_user(ctx, id)?.is_some())
}

/// PHP rawurlencode.
fn rawurlencode(bytes: &[u8]) -> String {
    let mut out = String::new();
    for &c in bytes {
        if c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(c));
        } else {
            out += &format!("%{c:02X}");
        }
    }
    out
}

fn replace_bytes(subject: &[u8], search: &[u8], with: &[u8]) -> Vec<u8> {
    if search.is_empty() {
        return subject.to_vec();
    }
    let mut out = Vec::with_capacity(subject.len());
    let mut i = 0;
    while i < subject.len() {
        if subject[i..].starts_with(search) {
            out.extend_from_slice(with);
            i += search.len();
        } else {
            out.push(subject[i]);
            i += 1;
        }
    }
    out
}

fn trim_slashes(value: &[u8]) -> Vec<u8> {
    let start = value.iter().position(|c| *c != b'/').unwrap_or(value.len());
    let end = value
        .iter()
        .rposition(|c| *c != b'/')
        .map_or(start, |i| i + 1);
    value[start..end.max(start)].to_vec()
}

/// preg_match('/pagename=\$matches\[([0-9]+)\]/').
fn pagename_index(query: &str) -> Option<usize> {
    let at = query.find("pagename=$matches[")? + "pagename=$matches[".len();
    let digits: String = query[at..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    if digits.is_empty() || !query[at + digits.len()..].starts_with(']') {
        return None;
    }
    digits.parse().ok()
}

/// WP_MatchesMapRegex::apply.
fn apply_matches(subject: &str, matches: &[Vec<u8>]) -> String {
    let mut out = String::new();
    let mut rest = subject;
    while let Some(at) = rest.find("$matches[") {
        let after = &rest[at + 9..];
        let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
        let valid = !digits.is_empty()
            && !digits.starts_with('0')
            && after[digits.len()..].starts_with(']');
        if valid {
            out.push_str(&rest[..at]);
            let index: usize = digits.parse().unwrap_or(usize::MAX);
            if let Some(m) = matches.get(index) {
                out.push_str(&String::from_utf8_lossy(
                    &wprs_formatting::query_arg::urlencode(m),
                ));
            }
            rest = &after[digits.len() + 1..];
        } else {
            out.push_str(&rest[..at + 9]);
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// post.php::get_page_by_path for a hierarchical post type, as a full row.
pub fn get_page_by_path<C: QueryContext>(
    ctx: &mut C,
    path: &[u8],
    post_type: &str,
) -> Result<Option<crate::Row>, QueryError> {
    let decoded = wprs_php::functions::urldecode(path);
    let encoded = wprs_formatting::query_arg::rawurlencode(&decoded);
    let encoded = replace_bytes(&replace_bytes(&encoded, b"%2F", b"/"), b"%20", b" ");
    let trimmed = trim_slashes(&encoded);
    let mut parts: Vec<Vec<u8>> = Vec::new();
    for part in trimmed.split(|c| *c == b'/') {
        parts.push(crate::wp_query::sanitize_title_for_query(ctx, part)?);
    }
    let mut quoted = Vec::new();
    for part in &parts {
        quoted.push(crate::quote(part)?);
    }
    let prefix = ctx.table_prefix();
    let post_type_quoted = crate::quote(post_type.as_bytes())?;
    let rows = ctx.query_rows(&format!(
        "\n\t\tSELECT ID, post_name, post_parent, post_type\n\t\tFROM {prefix}posts\n\t\tWHERE post_name IN ({})\n\t\tAND post_type IN ({post_type_quoted},'attachment')\n\t",
        quoted.join(",")
    ))?;
    struct P {
        id: i64,
        name: Vec<u8>,
        parent: i64,
        kind: Vec<u8>,
    }
    let pages: Vec<P> = rows
        .iter()
        .map(|r| P {
            id: int(Some(&Value::String(
                post_field(r, "ID").unwrap_or_default().to_vec(),
            ))),
            name: post_field(r, "post_name").unwrap_or_default().to_vec(),
            parent: int(Some(&Value::String(
                post_field(r, "post_parent").unwrap_or_default().to_vec(),
            ))),
            kind: post_field(r, "post_type").unwrap_or_default().to_vec(),
        })
        .collect();
    let revparts: Vec<&Vec<u8>> = parts.iter().rev().collect();
    let mut found = 0;
    for page in &pages {
        if page.name != *revparts[0] {
            continue;
        }
        let mut count = 0;
        let mut p = page;
        while p.parent != 0
            && let Some(parent) = pages.iter().find(|x| x.id == p.parent)
        {
            count += 1;
            if revparts.get(count).is_none_or(|r| parent.name != **r) {
                break;
            }
            p = parent;
        }
        if p.parent == 0 && revparts.len() == count + 1 && p.name == *revparts[count] {
            found = page.id;
            if page.kind == post_type.as_bytes() {
                break;
            }
        }
    }
    if found == 0 {
        return Ok(None);
    }
    // get_post: WP_Post::get_instance.
    let rows = ctx.query_rows(&format!(
        "SELECT * FROM {prefix}posts WHERE ID = {found} LIMIT 1"
    ))?;
    Ok(rows.into_iter().next())
}

/// rewrite.php::wp_resolve_numeric_slug_conflicts.
pub fn resolve_numeric_slug_conflicts<C: QueryContext>(
    ctx: &mut C,
    mut vars: PhpArray,
) -> Result<PhpArray, QueryError> {
    let isset = |v: &PhpArray, n: &str| v.get(&key(n)).is_some_and(|x| !matches!(x, Value::Null));
    if !isset(&vars, "year") && !isset(&vars, "monthnum") && !isset(&vars, "day") {
        return Ok(vars);
    }
    let structure = match wprs_options::get(ctx, "permalink_structure", None)? {
        Value::String(s) => String::from_utf8_lossy(&s).into_owned(),
        _ => String::new(),
    };
    let parts: Vec<&str> = structure
        .split('/')
        .filter(|p| !p.is_empty() && *p != "0")
        .collect();
    let Some(idx) = parts.iter().position(|p| *p == "%postname%") else {
        return Ok(vars);
    };
    let compare = if idx == 0 && (isset(&vars, "year") || isset(&vars, "monthnum")) {
        "year"
    } else if idx > 0
        && parts[idx - 1] == "%year%"
        && (isset(&vars, "monthnum") || isset(&vars, "day"))
    {
        "monthnum"
    } else if idx > 0 && parts[idx - 1] == "%monthnum%" && isset(&vars, "day") {
        "day"
    } else {
        return Ok(vars);
    };
    let value = match vars.get(&key(compare)) {
        Some(v) => php_string(Some(v))?,
        None => Vec::new(),
    };
    let Some(post) = get_page_by_path(ctx, &value, "post")? else {
        return Ok(vars);
    };
    let date = post_field(&post, "post_date").unwrap_or_default().to_vec();
    let year_of_post = std::str::from_utf8(date.get(0..4).unwrap_or_default())
        .ok()
        .and_then(|y| y.parse::<i64>().ok());
    let month_of_post = std::str::from_utf8(date.get(5..7).unwrap_or_default())
        .ok()
        .and_then(|y| y.parse::<i64>().ok());
    let date_ok = date.len() >= 7 && date[4] == b'-' && year_of_post.is_some();
    if date_ok && isset(&vars, "year") && (compare == "monthnum" || compare == "day") {
        if int(vars.get(&key("year"))) != year_of_post.unwrap_or(0) {
            return Ok(vars);
        }
        if compare == "day"
            && isset(&vars, "monthnum")
            && int(vars.get(&key("monthnum"))) != month_of_post.unwrap_or(0)
        {
            return Ok(vars);
        }
    }
    let maybe_page = if compare == "year" && isset(&vars, "monthnum") {
        php_string(vars.get(&key("monthnum")))?
    } else if compare == "monthnum" && isset(&vars, "day") {
        php_string(vars.get(&key("day")))?
    } else {
        Vec::new()
    };
    let maybe_page = Value::String(trim_slashes(&maybe_page)).to_int();
    let content = post_field(&post, "post_content").unwrap_or_default();
    let pages = 1 + content
        .windows(15)
        .filter(|w| *w == b"<!--nextpage-->")
        .count() as i64;
    if pages == 1 && maybe_page != 0 {
        return Ok(vars);
    }
    if pages > 1 && maybe_page > pages {
        return Ok(vars);
    }
    vars.insert(key("page"), Value::Int(maybe_page));
    vars.remove(&key("year"));
    vars.remove(&key("monthnum"));
    vars.remove(&key("day"));
    vars.insert(
        key("name"),
        Value::String(post_field(&post, "post_name").unwrap_or_default().to_vec()),
    );
    Ok(vars)
}

/// rewrite.php::url_to_postid() rewrite-rule matching branch.
///
/// Expects `normalized` to already have query/fragment stripped, scheme aligned
/// to `home`, and `www.` normalized to match `home`.
pub fn url_to_postid_rewrite<C: QueryContext>(
    ctx: &mut C,
    normalized: &[u8],
    home: &[u8],
) -> Result<i64, QueryError> {
    let rw = Rewrite::load(ctx)?;
    let rewrite = wp_rewrite_rules_compiled(ctx, &rw)?;
    if rewrite.is_empty() {
        return Ok(0);
    }
    let mut url = normalized.to_vec();
    if !rw.using_index_permalinks() {
        let index_prefix = [rw.index.as_bytes(), b"/"].concat();
        url = replace_bytes(&url, &index_prefix, b"");
    }
    let mut home_no_slash = home.to_vec();
    while home_no_slash.ends_with(b"/") {
        home_no_slash.pop();
    }
    let home_with_slash = [home_no_slash.as_slice(), b"/"].concat();
    let url_with_slash = if url.ends_with(b"/") {
        url.clone()
    } else {
        [url.as_slice(), b"/"].concat()
    };
    let url = if url_with_slash
        .windows(home_with_slash.len())
        .any(|w| w == home_with_slash.as_slice())
    {
        replace_bytes(&url, &home_no_slash, b"")
    } else {
        let rest = home_with_slash
            .windows(3)
            .position(|w| w == b"://")
            .map_or(home_with_slash.as_slice(), |i| &home_with_slash[i + 3..]);
        let home_path = rest
            .iter()
            .position(|b| *b == b'/')
            .map_or(b"/".as_slice(), |i| &rest[i..]);
        url_with_slash
            .strip_prefix(home_path)
            .unwrap_or(&url_with_slash)
            .to_vec()
    };
    let request = trim_slashes(&url);
    let decoded = maybe_urldecode(&request);
    let candidate_indices: Vec<usize> = rewrite
        .matching_indices(&request, decoded.as_deref())
        .unwrap_or_else(|| (0..rewrite.rules.0.len()).collect());
    for idx in candidate_indices {
        let (_, query) = &rewrite.rules.0[idx];
        let caps = rewrite
            .capture_at(idx, &request)
            .or_else(|| decoded.as_deref().and_then(|d| rewrite.capture_at(idx, d)));
        let Some(caps) = caps else { continue };
        if rw.use_verbose_page_rules
            && let Some(n) = pagename_index(query)
        {
            let path = caps.get(n).cloned().unwrap_or_default();
            let Some(page) = get_page_by_path(ctx, &path, "page")? else {
                continue;
            };
            let status = post_field(&page, "post_status").unwrap_or_default();
            if let Some(st) = registry::post_status(status)
                && !st.public
                && !st.protected
                && !st.private
                && st.exclude_from_search
            {
                continue;
            }
        }
        let query = match query.find('?') {
            Some(i) => &query[i + 1..],
            None => query.as_str(),
        };
        let query = apply_matches(query, &caps);
        let Some(parsed) = wprs_php::functions::parse_str(query.as_bytes()) else {
            return Err(QueryError::Unsupported("array rewrite query variables"));
        };
        let mut vars = PhpArray::new();
        for (k, v) in parsed.iter() {
            if let Key::String(k_bytes) = k
                && let Ok(k_str) = std::str::from_utf8(k_bytes)
                && PUBLIC_QUERY_VARS.contains(&k_str)
            {
                vars.insert(k.clone(), v.clone());
                if let Some(pt) = registry::POST_TYPES
                    .iter()
                    .find(|t| t.query_var == Some(k_str))
                {
                    vars.insert(key("post_type"), text(pt.name.as_bytes()));
                    vars.insert(key("name"), v.clone());
                }
            }
        }
        let vars = resolve_numeric_slug_conflicts(ctx, vars)?;
        let mut wq = WpQuery::default();
        wq.query(ctx, vars)?;
        if !wq.posts.is_empty() && wq.flags.is_singular {
            return Ok(crate::wp_query::post_id(&wq.posts[0]));
        }
        return Ok(0);
    }
    Ok(0)
}

/// Outcome of `WP::handle_random()` (`@since 7.2.0`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RandomOutcome {
    /// Not a random content request (or disabled); caller should run `query_posts()`.
    NotRandom,
    /// Search request with `random` query var: send 301 redirect to `location`.
    RedirectSearch(String),
    /// Random content request selected a post (`query.posts[0]`): send 302 redirect.
    RedirectPost,
    /// Random content request found no eligible post (or non-randomable rewrite rule): 404 set.
    NotFound,
    /// Main query already ran for a non-randomable query-string request; continue normally.
    Handled,
}

fn next_random_u64() -> u64 {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u64(count);
    hasher.write_u64(nanos);
    let mut x = hasher.finish();
    // SplitMix64 finalizer for uniform bit distribution.
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

fn random_sample_ids(max_id: u64, count: usize) -> Vec<u64> {
    if max_id <= count as u64 {
        return (1..=max_id.max(1)).collect();
    }
    let mut ids = Vec::with_capacity(count);
    while ids.len() < count {
        let candidate = (next_random_u64() % max_id) + 1;
        if !ids.contains(&candidate) {
            ids.push(candidate);
        }
    }
    ids
}

fn maybe_urldecode(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.contains(&b'%') || bytes.contains(&b'+') {
        let decoded = wprs_php::functions::urldecode(bytes);
        if decoded.as_slice() != bytes {
            return Some(decoded);
        }
    }
    None
}

fn is_eligible_random_post(row: &crate::Row, post_types: &[String]) -> bool {
    let status = post_field(row, "post_status").unwrap_or_default();
    let password = post_field(row, "post_password").unwrap_or_default();
    let ptype = post_field(row, "post_type").unwrap_or_default();
    status == b"publish" && password.is_empty() && post_types.iter().any(|t| t.as_bytes() == ptype)
}

fn pick_random_eligible_from_ids<C: QueryContext>(
    ctx: &mut C,
    id_rows: &[crate::Row],
    post_types: &[String],
) -> Result<Option<crate::Row>, QueryError> {
    let mut ids: Vec<i64> = id_rows
        .iter()
        .map(crate::wp_query::post_id)
        .filter(|&id| id > 0)
        .collect();
    while !ids.is_empty() {
        let idx = (next_random_u64() as usize) % ids.len();
        let id = ids.swap_remove(idx);
        if let Some(post) = crate::cache::get_post(ctx, id)?
            && is_eligible_random_post(&post, post_types)
        {
            return Ok(Some(post));
        }
    }
    Ok(None)
}

#[cfg(test)]
fn pick_random_eligible_post(posts: &[crate::Row], post_types: &[String]) -> Option<crate::Row> {
    let eligible: Vec<&crate::Row> = posts
        .iter()
        .filter(|row| is_eligible_random_post(row, post_types))
        .collect();
    if eligible.is_empty() {
        return None;
    }
    let idx = (next_random_u64() as usize) % eligible.len();
    Some(eligible[idx].clone())
}

#[cfg(test)]
mod random_tests {
    use super::*;
    use crate::query_tags::is_post_type_randomable;

    #[test]
    fn randomable_post_types_match_wp72_defaults() {
        assert!(is_post_type_randomable("post"));
        assert!(!is_post_type_randomable("page"));
        assert!(!is_post_type_randomable("attachment"));
        assert!(!is_post_type_randomable("revision"));
    }

    #[test]
    fn random_sample_ids_returns_distinct_in_range_ids() {
        let small = random_sample_ids(10, 50);
        assert_eq!(small, (1..=10).collect::<Vec<_>>());
        let large = random_sample_ids(5000, 50);
        assert_eq!(large.len(), 50);
        for &id in &large {
            assert!((1..=5000).contains(&id));
        }
        let mut dedup = large.clone();
        dedup.sort_unstable();
        dedup.dedup();
        assert_eq!(dedup.len(), 50);
    }

    #[test]
    fn pick_random_eligible_post_excludes_password_and_drafts() {
        let make_row = |id: &str, status: &str, password: &str, ptype: &str| -> crate::Row {
            vec![
                ("ID".into(), Some(id.as_bytes().to_vec())),
                ("post_status".into(), Some(status.as_bytes().to_vec())),
                ("post_password".into(), Some(password.as_bytes().to_vec())),
                ("post_type".into(), Some(ptype.as_bytes().to_vec())),
            ]
        };
        let rows = vec![
            make_row("1", "draft", "", "post"),
            make_row("2", "publish", "secret", "post"),
            make_row("3", "publish", "", "page"),
            make_row("4", "publish", "", "post"),
        ];
        let picked =
            pick_random_eligible_post(&rows, &["post".to_string()]).expect("eligible post");
        assert_eq!(post_field(&picked, "ID"), Some(b"4".as_slice()));
        assert!(pick_random_eligible_post(&rows[..3], &["post".to_string()]).is_none());
    }

    #[test]
    fn maybe_urldecode_skips_clean_and_unchanged_inputs() {
        assert_eq!(maybe_urldecode(b"2026/05/hello-world"), None);
        assert_eq!(maybe_urldecode(b"100%ZZ"), None);
        assert_eq!(
            maybe_urldecode(b"hello%20world+post"),
            Some(b"hello world post".to_vec())
        );
    }
}
