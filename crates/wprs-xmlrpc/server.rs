//! Port of `wp-includes/class-wp-xmlrpc-server.php`: `wp_xmlrpc_server`
//! core registration, authentication, escaping, error handling, multicall,
//! and Slice 1 methods (`demo.*`, `mt.supported*`, `wp.getUsersBlogs`,
//! `blogger.getUsersBlogs`, `metaWeblog.getUsersBlogs`, plus delegation to
//! [`super::options`] and [`super::types`]).

use super::comments;
use super::ixr_server::{
    CallOutcome, IxrError, capabilities, encode_response_xml, key, list_methods, output,
    parse_request_with_hooks, text, unwrap_single_arg,
};
use super::legacy;
use super::media;
use super::options::{self, BlogOption};
use super::pingback;
use super::posts;
use super::terms;
use super::types;
use super::users;
use wprs_auth::capabilities::current_user_can;
use wprs_feeds::Response;
use wprs_formatting::deep::wp_slash;
use wprs_formatting::slug::sanitize_user;
use wprs_hooks::{HookContext, apply_filters, do_action};
use wprs_php::{Key, PhpArray, Value};
use wprs_query::QueryContext;
use wprs_runtime::{Ctx, login};

/// All 77 built-in `wp_xmlrpc_server::$methods` keys in exact PHP registration order.
pub const BUILTIN_METHODS: &[&str] = &[
    // WordPress API.
    "wp.getUsersBlogs",
    "wp.newPost",
    "wp.editPost",
    "wp.deletePost",
    "wp.getPost",
    "wp.getPosts",
    "wp.newTerm",
    "wp.editTerm",
    "wp.deleteTerm",
    "wp.getTerm",
    "wp.getTerms",
    "wp.getTaxonomy",
    "wp.getTaxonomies",
    "wp.getUser",
    "wp.getUsers",
    "wp.getProfile",
    "wp.editProfile",
    "wp.getPage",
    "wp.getPages",
    "wp.newPage",
    "wp.deletePage",
    "wp.editPage",
    "wp.getPageList",
    "wp.getAuthors",
    "wp.getCategories",
    "wp.getTags",
    "wp.newCategory",
    "wp.deleteCategory",
    "wp.suggestCategories",
    "wp.uploadFile",
    "wp.deleteFile",
    "wp.getCommentCount",
    "wp.getPostStatusList",
    "wp.getPageStatusList",
    "wp.getPageTemplates",
    "wp.getOptions",
    "wp.setOptions",
    "wp.getComment",
    "wp.getComments",
    "wp.deleteComment",
    "wp.editComment",
    "wp.newComment",
    "wp.getCommentStatusList",
    "wp.getMediaItem",
    "wp.getMediaLibrary",
    "wp.getPostFormats",
    "wp.getPostType",
    "wp.getPostTypes",
    "wp.getRevisions",
    "wp.restoreRevision",
    // Blogger API.
    "blogger.getUsersBlogs",
    "blogger.getUserInfo",
    "blogger.getPost",
    "blogger.getRecentPosts",
    "blogger.newPost",
    "blogger.editPost",
    "blogger.deletePost",
    // MetaWeblog API.
    "metaWeblog.newPost",
    "metaWeblog.editPost",
    "metaWeblog.getPost",
    "metaWeblog.getRecentPosts",
    "metaWeblog.getCategories",
    "metaWeblog.newMediaObject",
    // MetaWeblog aliases for Blogger API.
    "metaWeblog.deletePost",
    "metaWeblog.getUsersBlogs",
    // MovableType API.
    "mt.getCategoryList",
    "mt.getRecentPostTitles",
    "mt.getPostCategories",
    "mt.setPostCategories",
    "mt.supportedMethods",
    "mt.supportedTextFilters",
    "mt.getTrackbackPings",
    "mt.publishPost",
    // Pingback.
    "pingback.ping",
    "pingback.extensions.getPingbacks",
    // Demo.
    "demo.sayHello",
    "demo.addTwoNumbers",
];

pub struct WpXmlrpcServer {
    pub methods: Vec<String>,
    pub blog_options: Vec<BlogOption>,
    pub auth_failed: bool,
    pub is_enabled: bool,
    pub error: Option<IxrError>,
}

/// Entry point for POST `/xmlrpc.php`.
pub fn serve_post(ctx: &mut Ctx, raw_body: &[u8]) -> Result<Response, String> {
    let mut server = WpXmlrpcServer::new(ctx)?;
    server.serve_request(ctx, raw_body)
}

impl WpXmlrpcServer {
    /// `wp_xmlrpc_server::__construct()`.
    pub fn new(ctx: &mut Ctx) -> Result<Self, String> {
        let mut method_map = PhpArray::new();
        for &m in BUILTIN_METHODS {
            method_map.insert(key(m), text(m));
        }
        let filtered = apply_filters(ctx, "xmlrpc_methods", Value::Array(method_map), &[]);
        let methods: Vec<String> = match filtered {
            Value::Array(a) => a
                .iter()
                .map(|(k, _)| match k {
                    Key::Int(i) => i.to_string(),
                    Key::String(s) => String::from_utf8_lossy(s).into_owned(),
                })
                .collect(),
            _ => Vec::new(),
        };
        let blog_options = options::initialise_blog_option_info(ctx)?;
        let is_enabled = set_is_enabled(ctx)?;
        Ok(Self {
            methods,
            blog_options,
            auth_failed: false,
            is_enabled,
            error: None,
        })
    }

    /// `wp_xmlrpc_server::serve_request()` -> `IXR_Server::serve()`.
    pub fn serve_request(&mut self, ctx: &mut Ctx, raw_body: &[u8]) -> Result<Response, String> {
        // xmlrpc.php trims `$HTTP_RAW_POST_DATA` before bootstrap, and
        // IXR_Message::parse() also trims leading/trailing whitespace.
        let (method_name, params) = match parse_request_with_hooks(ctx, raw_body) {
            Ok(parsed) => parsed,
            Err(err) => return self.error_response(ctx, &err),
        };
        let method = String::from_utf8_lossy(&method_name).into_owned();
        match self.call(ctx, &method, params) {
            CallOutcome::Value(val) => {
                let xml = encode_response_xml(&val)?;
                output(ctx, &xml, 200)
            }
            CallOutcome::Fault(err) => self.error_response(ctx, &err),
            CallOutcome::Unsupported(reason) => Err(reason),
        }
    }

    /// `wp_xmlrpc_server::error()`: sends HTTP 200 when `$this->is_enabled`,
    /// else `status_header( $error->code )`.
    fn error_response(&self, ctx: &mut Ctx, err: &IxrError) -> Result<Response, String> {
        let status = if !self.is_enabled {
            u16::try_from(err.code).unwrap_or(500)
        } else {
            200
        };
        let xml = err.get_xml()?;
        output(ctx, &xml, status)
    }

    /// `IXR_Server::hasMethod()`.
    pub fn has_method(&self, method: &str) -> bool {
        matches!(
            method,
            "system.getCapabilities" | "system.listMethods" | "system.multicall"
        ) || self.methods.iter().any(|m| m == method)
    }

    /// `IXR_Server::call($methodname, $args)`.
    pub fn call(&mut self, ctx: &mut Ctx, method: &str, params: PhpArray) -> CallOutcome {
        if !self.has_method(method) {
            return CallOutcome::Fault(IxrError::new(
                -32601,
                format!("server error. requested method {method} does not exist."),
            ));
        }
        let args = unwrap_single_arg(params);
        match method {
            // IXR_Server built-in system.* callbacks.
            "system.getCapabilities" => CallOutcome::Value(capabilities()),
            "system.listMethods" => CallOutcome::Value(list_methods(&self.methods)),
            "system.multicall" => self.multi_call(ctx, args),

            // Demo methods.
            "demo.sayHello" => CallOutcome::Value(text("Hello!")),
            "demo.addTwoNumbers" => self.add_two_numbers(&args),

            // MovableType discovery methods.
            "mt.supportedMethods" => self.mt_supported_methods(ctx),
            "mt.supportedTextFilters" => self.mt_supported_text_filters(ctx),

            // Users' blogs.
            "wp.getUsersBlogs" => self.wp_get_users_blogs(ctx, args),
            "blogger.getUsersBlogs" | "metaWeblog.getUsersBlogs" => {
                self.blogger_get_users_blogs(ctx, args)
            }

            // Site options, statuses, formats, page templates.
            "wp.getOptions" => options::wp_get_options(self, ctx, args),
            "wp.setOptions" => options::wp_set_options(self, ctx, args),
            "wp.getPostStatusList" => options::wp_get_post_status_list(self, ctx, args),
            "wp.getPageStatusList" => options::wp_get_page_status_list(self, ctx, args),
            "wp.getCommentStatusList" => options::wp_get_comment_status_list(self, ctx, args),
            "wp.getPostFormats" => options::wp_get_post_formats(self, ctx, args),
            "wp.getPageTemplates" => options::wp_get_page_templates(self, ctx, args),

            // Post types and taxonomies.
            "wp.getPostType" => types::wp_get_post_type(self, ctx, args),
            "wp.getPostTypes" => types::wp_get_post_types(self, ctx, args),
            "wp.getTaxonomy" => types::wp_get_taxonomy(self, ctx, args),
            "wp.getTaxonomies" => types::wp_get_taxonomies(self, ctx, args),

            // Users and profiles.
            "wp.getUser" => users::wp_get_user(self, ctx, args),
            "wp.getUsers" => users::wp_get_users(self, ctx, args),
            "wp.getProfile" => users::wp_get_profile(self, ctx, args),
            "wp.editProfile" => users::wp_edit_profile(self, ctx, args),
            "wp.getAuthors" => users::wp_get_authors(self, ctx, args),
            "blogger.getUserInfo" => users::blogger_get_user_info(self, ctx, args),

            // Terms, tags, and categories.
            "wp.getTerm" => terms::wp_get_term(self, ctx, args),
            "wp.getTerms" => terms::wp_get_terms(self, ctx, args),
            "wp.newTerm" => terms::wp_new_term(self, ctx, args),
            "wp.editTerm" => terms::wp_edit_term(self, ctx, args),
            "wp.deleteTerm" => terms::wp_delete_term_method(self, ctx, args),
            "wp.getTags" => terms::wp_get_tags(self, ctx, args),
            "wp.newCategory" => terms::wp_new_category(self, ctx, args),
            "wp.deleteCategory" => terms::wp_delete_category(self, ctx, args),
            "wp.suggestCategories" => terms::wp_suggest_categories(self, ctx, args),
            "wp.getCategories" | "metaWeblog.getCategories" => {
                terms::mw_get_categories(self, ctx, args)
            }
            "mt.getCategoryList" => terms::mt_get_category_list(self, ctx, args),

            // Posts, pages, and revisions.
            "wp.newPost" => posts::wp_new_post(self, ctx, args),
            "wp.editPost" => posts::wp_edit_post(self, ctx, args),
            "wp.deletePost" | "wp.deleteFile" => posts::wp_delete_post_method(self, ctx, args),
            "wp.getPost" => posts::wp_get_post(self, ctx, args),
            "wp.getPosts" => posts::wp_get_posts(self, ctx, args),
            "wp.getPage" => posts::wp_get_page(self, ctx, args),
            "wp.getPages" => posts::wp_get_pages(self, ctx, args),
            "wp.deletePage" => posts::wp_delete_page(self, ctx, args),
            "wp.getPageList" => posts::wp_get_page_list(self, ctx, args),
            "wp.getRevisions" => posts::wp_get_revisions(self, ctx, args),
            "wp.restoreRevision" => posts::wp_restore_revision(self, ctx, args),

            // Comments.
            "wp.getComment" => comments::wp_get_comment(self, ctx, args),
            "wp.getComments" => comments::wp_get_comments(self, ctx, args),
            "wp.deleteComment" => comments::wp_delete_comment(self, ctx, args),
            "wp.editComment" => comments::wp_edit_comment(self, ctx, args),
            "wp.newComment" => comments::wp_new_comment(self, ctx, args),
            "wp.getCommentCount" => comments::wp_get_comment_count(self, ctx, args),

            // Legacy MetaWeblog, Blogger, MovableType, and wp.newPage / wp.editPage.
            "wp.newPage" => legacy::wp_new_page(self, ctx, args),
            "wp.editPage" => legacy::wp_edit_page(self, ctx, args),
            "metaWeblog.newPost" => legacy::mw_new_post(self, ctx, args),
            "metaWeblog.editPost" => legacy::mw_edit_post(self, ctx, args),
            "metaWeblog.getPost" => legacy::mw_get_post(self, ctx, args),
            "metaWeblog.getRecentPosts" => legacy::mw_get_recent_posts(self, ctx, args),
            "blogger.getPost" => legacy::blogger_get_post(self, ctx, args),
            "blogger.getRecentPosts" => legacy::blogger_get_recent_posts(self, ctx, args),
            "blogger.newPost" => legacy::blogger_new_post(self, ctx, args),
            "blogger.editPost" => legacy::blogger_edit_post(self, ctx, args),
            "blogger.deletePost" | "metaWeblog.deletePost" => {
                legacy::blogger_delete_post(self, ctx, args)
            }
            "mt.getRecentPostTitles" => legacy::mt_get_recent_post_titles(self, ctx, args),
            "mt.getPostCategories" => legacy::mt_get_post_categories(self, ctx, args),
            "mt.setPostCategories" => legacy::mt_set_post_categories(self, ctx, args),
            "mt.getTrackbackPings" => legacy::mt_get_trackback_pings(self, ctx, args),
            "mt.publishPost" => legacy::mt_publish_post(self, ctx, args),

            // Media.
            "wp.getMediaItem" => media::wp_get_media_item(self, ctx, args),
            "wp.getMediaLibrary" => media::wp_get_media_library(self, ctx, args),
            "metaWeblog.newMediaObject" | "wp.uploadFile" => {
                media::mw_new_media_object(self, ctx, args)
            }

            // Pingback.
            "pingback.ping" => pingback::pingback_ping(self, ctx, args),
            "pingback.extensions.getPingbacks" => {
                pingback::pingback_extensions_get_pingbacks(self, ctx, args)
            }

            other => CallOutcome::Unsupported(format!("unported XML-RPC method: {other}")),
        }
    }

    /// `wp_xmlrpc_server::__call( $name, $arguments )`: exposes
    /// `_multisite_getUsersBlogs` (multisite-only, deferred) and returns `false`
    /// for any other unknown method name.
    #[allow(dead_code)]
    pub fn magic_call(&self, name: &str) -> CallOutcome {
        if name == "_multisite_getUsersBlogs" {
            return CallOutcome::Unsupported("multisite _multisite_getUsersBlogs".into());
        }
        CallOutcome::Value(Value::Bool(false))
    }

    /// `IXR_Server::multiCall($methodcalls)`.
    fn multi_call(&mut self, ctx: &mut Ctx, args: Value) -> CallOutcome {
        const MAX_MULTICALL_BATCH: usize = 50;
        let mut results = PhpArray::new();
        let Value::Array(calls) = args else {
            return CallOutcome::Value(Value::Array(results));
        };
        if calls.len() > MAX_MULTICALL_BATCH {
            return CallOutcome::Fault(IxrError::new(
                -32600,
                "Too many subcalls in system.multicall request",
            ));
        }
        let mut pingback_calls = 0usize;
        for (idx, (_, call)) in (0_i64..).zip(calls.iter()) {
            let (method, params) = match call {
                Value::Array(map) => {
                    let m = map
                        .get(&key("methodName"))
                        .map(Value::to_string_bytes)
                        .unwrap_or_default();
                    let p = match map.get(&key("params")) {
                        Some(Value::Array(a)) => a.clone(),
                        _ => PhpArray::new(),
                    };
                    (String::from_utf8_lossy(&m).into_owned(), p)
                }
                _ => (String::new(), PhpArray::new()),
            };
            let outcome = if let Some(fault) = check_multicall_subcall(&method, &mut pingback_calls)
            {
                CallOutcome::Fault(fault)
            } else {
                self.call(ctx, &method, params)
            };
            match outcome {
                CallOutcome::Unsupported(reason) => return CallOutcome::Unsupported(reason),
                CallOutcome::Fault(err) => {
                    let mut fault = PhpArray::new();
                    fault.insert(key("faultCode"), Value::Int(err.code));
                    fault.insert(key("faultString"), Value::String(err.message));
                    results.insert(Key::Int(idx), Value::Array(fault));
                }
                CallOutcome::Value(val) => {
                    let mut wrapped = PhpArray::new();
                    wrapped.insert(Key::Int(0), val);
                    results.insert(Key::Int(idx), Value::Array(wrapped));
                }
            }
        }
        CallOutcome::Value(Value::Array(results))
    }

    /// `wp_xmlrpc_server::minimum_args( $args, $count )`.
    pub fn minimum_args<'a>(
        &mut self,
        args: &'a Value,
        count: usize,
    ) -> Result<&'a PhpArray, IxrError> {
        match args {
            Value::Array(arr) if arr.iter().count() >= count => Ok(arr),
            _ => {
                let err =
                    IxrError::new(400, "Insufficient arguments passed to this XML-RPC method.");
                self.error = Some(err.clone());
                Err(err)
            }
        }
    }

    /// `wp_xmlrpc_server::escape( &$data )`: recursive `wp_slash` on non-objects,
    /// bounded by `MAX_ESCAPE_DEPTH` to prevent stack overflow on pathological trees.
    pub fn escape(data: &mut Value) {
        const MAX_ESCAPE_DEPTH: usize = 64;
        Self::escape_with_depth(data, 0, MAX_ESCAPE_DEPTH);
    }

    fn escape_with_depth(data: &mut Value, depth: usize, max_depth: usize) {
        if depth >= max_depth {
            return;
        }
        match data {
            Value::Array(arr) => {
                let mut next = PhpArray::new();
                for (k, v) in arr.iter() {
                    let mut item = v.clone();
                    match &mut item {
                        Value::Array(_) => Self::escape_with_depth(&mut item, depth + 1, max_depth),
                        Value::Object { .. } => {}
                        _ => item = wp_slash(item),
                    }
                    next.insert(k.clone(), item);
                }
                *arr = next;
            }
            _ => *data = wp_slash(data.clone()),
        }
    }

    /// `wp_xmlrpc_server::login( $username, $password )`.
    pub fn login(
        &mut self,
        ctx: &mut Ctx,
        username: &[u8],
        password: &[u8],
    ) -> Result<u64, LoginFailure> {
        if !self.is_enabled {
            let err = IxrError::new(405, "XML-RPC services are disabled on this site.");
            self.error = Some(err.clone());
            return Err(LoginFailure::Fault(err));
        }

        for hook in ["authenticate", "wp_authenticate_user", "wp_login_failed"] {
            if ctx.hooks().has(hook, None, None).to_bool() {
                return Err(LoginFailure::Unsupported(format!("{hook} callbacks")));
            }
        }

        if self.auth_failed {
            let err = IxrError::new(403, "Incorrect username or password.");
            self.error = Some(err.clone());
            return Err(LoginFailure::Fault(err));
        }

        let policy = ctx.plugin_extensions.security_policy.clone();
        let client_ip = ctx.request_ip.clone().unwrap_or_else(|| "unknown".into());
        let username_str = String::from_utf8_lossy(username).into_owned();
        if let Some(ref sec) = policy
            && sec.rate_limit_enabled
            && let Some(ref gate) = ctx.plugin_extensions.security_gate
            && let Some(remaining_mins) = gate.check_lockout(&client_ip)
        {
            gate.record_block(
                &client_ip,
                &username_str,
                "xmlrpc",
                &format!("rejected (locked out, {remaining_mins}m remaining)"),
            );
            let plural = if remaining_mins == 1 { "" } else { "s" };
            let err = IxrError::new(
                403,
                format!(
                    "Too many failed login attempts. Please try again in {remaining_mins} minute{plural}."
                ),
            );
            self.auth_failed = true;
            self.error = Some(err.clone());
            return Err(LoginFailure::Fault(err));
        }

        let fail_login = |server: &mut Self, ctx: &mut Ctx, wp_code: &str| -> LoginFailure {
            server.auth_failed = true;
            if matches!(wp_code, "invalid_username" | "incorrect_password")
                && let Some(ref sec) = policy
                && sec.rate_limit_enabled
                && let Some(ref gate) = ctx.plugin_extensions.security_gate
                && let wprs_sdk::SecurityFailureOutcome::LockedOut { remaining_mins } = gate
                    .record_failure(
                        &client_ip,
                        &username_str,
                        "xmlrpc",
                        sec.max_login_attempts,
                        sec.attempt_window_mins,
                        sec.lockout_duration_mins,
                    )
            {
                let plural = if remaining_mins == 1 { "" } else { "s" };
                let err = IxrError::new(
                    403,
                    format!(
                        "Too many failed login attempts. Please try again in {remaining_mins} minute{plural}."
                    ),
                );
                server.error = Some(err.clone());
                return LoginFailure::Fault(err);
            }
            let base = IxrError::new(403, "Incorrect username or password.");
            let mut wp_err_props = PhpArray::new();
            let mut errors = PhpArray::new();
            let mut msgs = PhpArray::new();
            msgs.insert(Key::Int(0), text("Incorrect username or password."));
            errors.insert(key(wp_code), Value::Array(msgs));
            wp_err_props.insert(key("errors"), Value::Array(errors));
            wp_err_props.insert(key("error_data"), Value::Array(PhpArray::new()));
            let wp_err = Value::Object {
                class: "WP_Error".into(),
                properties: wp_err_props,
            };
            let filtered = apply_filters(ctx, "xmlrpc_login_error", base.to_value(), &[wp_err]);
            let err = IxrError::from_value(&filtered).unwrap_or(base);
            server.error = Some(err.clone());
            LoginFailure::Fault(err)
        };

        // wp_authenticate( $username, $password ):
        //   $username = sanitize_user( $username );
        //   $password = trim( $password );
        let clean_user = sanitize_user::<Ctx, String>(ctx, username, false)
            .map_err(|e| LoginFailure::Unsupported(format!("{e:?}")))?;
        let clean_pass = wprs_auth::pluggable::php_trim(password);

        if clean_user.is_empty()
            || clean_user == b"0"
            || clean_pass.is_empty()
            || clean_pass == b"0"
        {
            return Err(fail_login(self, ctx, "empty_username"));
        }

        // Try username lookup first (wp_authenticate_username_password), then email
        // lookup if is_email() matches (wp_authenticate_email_password).
        let mut found =
            user_by_column(ctx, "user_login", &clean_user).map_err(LoginFailure::Unsupported)?;
        if found.is_none() && wprs_formatting::email::is_email(ctx, &clean_user).to_bool() {
            found = user_by_column(ctx, "user_email", &clean_user)
                .map_err(LoginFailure::Unsupported)?;
        }

        let Some((user_id, hash)) = found else {
            return Err(fail_login(self, ctx, "invalid_username"));
        };

        let valid = wprs_auth::pluggable::check_password(clean_pass, &hash);
        let valid = apply_filters(
            ctx,
            "check_password",
            Value::Bool(valid),
            &[
                Value::String(clean_pass.to_vec()),
                Value::String(hash),
                Value::Int(user_id as i64),
            ],
        )
        .to_bool();

        if !valid {
            return Err(fail_login(self, ctx, "incorrect_password"));
        }

        if policy.as_ref().is_some_and(|s| s.rate_limit_enabled)
            && let Some(ref gate) = ctx.plugin_extensions.security_gate
        {
            gate.clear_failures(&client_ip);
        }

        ctx.current_user = user_id;
        Ok(user_id)
    }

    /// `wp_xmlrpc_server::login_pass_ok( $username, $password )`.
    #[allow(dead_code)]
    pub fn login_pass_ok(
        &mut self,
        ctx: &mut Ctx,
        username: &[u8],
        password: &[u8],
    ) -> Result<bool, String> {
        match self.login(ctx, username, password) {
            Ok(_) => Ok(true),
            Err(LoginFailure::Fault(_)) => Ok(false),
            Err(LoginFailure::Unsupported(e)) => Err(e),
        }
    }

    /// `wp_xmlrpc_server::addTwoNumbers( $args )`.
    fn add_two_numbers(&mut self, args: &Value) -> CallOutcome {
        let Value::Array(arr) = args else {
            let err = IxrError::new(
                400,
                "Invalid arguments passed to this XML-RPC method. Requires two integers.",
            );
            self.error = Some(err.clone());
            return CallOutcome::Fault(err);
        };
        if arr.iter().count() != 2 {
            let err = IxrError::new(
                400,
                "Invalid arguments passed to this XML-RPC method. Requires two integers.",
            );
            self.error = Some(err.clone());
            return CallOutcome::Fault(err);
        }
        match (arr.get(&Key::Int(0)), arr.get(&Key::Int(1))) {
            (Some(Value::Int(a)), Some(Value::Int(b))) => {
                CallOutcome::Value(Value::Int(a.wrapping_add(*b)))
            }
            _ => {
                let err = IxrError::new(
                    400,
                    "Invalid arguments passed to this XML-RPC method. Requires two integers.",
                );
                self.error = Some(err.clone());
                CallOutcome::Fault(err)
            }
        }
    }

    /// `wp_xmlrpc_server::mt_supportedMethods()`.
    fn mt_supported_methods(&self, ctx: &mut Ctx) -> CallOutcome {
        do_action(
            ctx,
            "xmlrpc_call",
            &[text("mt.supportedMethods"), Value::Array(PhpArray::new())],
        );
        let mut out = PhpArray::new();
        for (i, name) in self.methods.iter().enumerate() {
            out.insert(Key::Int(i as i64), text(name));
        }
        CallOutcome::Value(Value::Array(out))
    }

    /// `wp_xmlrpc_server::mt_supportedTextFilters()`.
    fn mt_supported_text_filters(&self, ctx: &mut Ctx) -> CallOutcome {
        do_action(
            ctx,
            "xmlrpc_call",
            &[
                text("mt.supportedTextFilters"),
                Value::Array(PhpArray::new()),
            ],
        );
        let filters = apply_filters(
            ctx,
            "xmlrpc_text_filters",
            Value::Array(PhpArray::new()),
            &[],
        );
        CallOutcome::Value(filters)
    }

    /// `wp_xmlrpc_server::wp_getUsersBlogs( $args )` (single-site path).
    fn wp_get_users_blogs(&mut self, ctx: &mut Ctx, args: Value) -> CallOutcome {
        let arr = match self.minimum_args(&args, 2) {
            Ok(a) => a,
            Err(err) => return CallOutcome::Fault(err),
        };
        // Single-site: array_unshift( $args, 1 ); return $this->blogger_getUsersBlogs( $args );
        let mut shifted = PhpArray::new();
        shifted.insert(Key::Int(0), Value::Int(1));
        for (i, (_, v)) in arr.iter().enumerate() {
            shifted.insert(Key::Int((i + 1) as i64), v.clone());
        }
        self.blogger_get_users_blogs(ctx, Value::Array(shifted))
    }

    /// `wp_xmlrpc_server::blogger_getUsersBlogs( $args )`.
    fn blogger_get_users_blogs(&mut self, ctx: &mut Ctx, mut args: Value) -> CallOutcome {
        if let Err(err) = self.minimum_args(&args, 3) {
            return CallOutcome::Fault(err);
        }
        Self::escape(&mut args);
        let (username, password) = extract_credentials(&args, 1, 2);
        if let Err(fail) = self.login(ctx, &username, &password) {
            return fail.into_outcome();
        }

        do_action(
            ctx,
            "xmlrpc_call",
            &[text("blogger.getUsersBlogs"), args.clone()],
        );

        let is_admin = match current_user_can(ctx, b"manage_options", &[]) {
            Ok(v) => v,
            Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
        };
        let home = match wprs_options::get(ctx, "home", None) {
            Ok(v) => v.to_string_bytes(),
            Err(e) => return CallOutcome::Unsupported(e.to_string()),
        };
        let mut url = home;
        url.push(b'/');
        let blog_name = match wprs_options::get(ctx, "blogname", None) {
            Ok(v) => v,
            Err(e) => return CallOutcome::Unsupported(e.to_string()),
        };
        let xmlrpc_url = match login::site_url(ctx, "xmlrpc.php", Some("rpc")) {
            Ok(u) => u,
            Err(e) => return CallOutcome::Unsupported(e),
        };

        let mut blog = PhpArray::new();
        blog.insert(key("isAdmin"), Value::Bool(is_admin));
        blog.insert(key("url"), Value::String(url));
        blog.insert(key("blogid"), text("1"));
        blog.insert(key("blogName"), blog_name);
        blog.insert(key("xmlrpc"), Value::String(xmlrpc_url));

        let mut out = PhpArray::new();
        out.insert(Key::Int(0), Value::Array(blog));
        CallOutcome::Value(Value::Array(out))
    }

    /// `wp_xmlrpc_server::_multisite_getUsersBlogs( $args )` blog-filtering logic
    /// (lines 4920–4941 of `wp-includes/class-wp-xmlrpc-server.php`).
    pub fn filter_multisite_users_blogs(
        domain: &str,
        site_path: &str,
        http_host: &str,
        request_uri: &str,
        blogs: Value,
    ) -> Value {
        let expected_path = format!("{site_path}xmlrpc.php");
        if http_host == domain && request_uri == expected_path {
            return blogs;
        }
        let mut out = PhpArray::new();
        if let Value::Array(arr) = blogs {
            for (_, blog) in arr.iter() {
                if let Value::Array(map) = blog
                    && let Some(url) = map.get(&key("url"))
                    && String::from_utf8_lossy(&url.to_string_bytes()).contains(http_host)
                {
                    out.insert(Key::Int(0), blog.clone());
                    return Value::Array(out);
                }
            }
        }
        Value::Array(out)
    }

    /// `wp_xmlrpc_server::_multisite_getUsersBlogs( $args )`.
    #[allow(dead_code)]
    pub fn multisite_get_users_blogs(
        &mut self,
        ctx: &mut Ctx,
        args: Value,
        domain: &str,
        site_path: &str,
        http_host: &str,
        request_uri: &str,
    ) -> CallOutcome {
        let mut inner_args = PhpArray::new();
        if let Value::Array(ref arr) = args {
            inner_args.insert(
                Key::Int(0),
                arr.get(&Key::Int(1)).cloned().unwrap_or(Value::Null),
            );
            inner_args.insert(
                Key::Int(1),
                arr.get(&Key::Int(2)).cloned().unwrap_or(Value::Null),
            );
        }
        match self.wp_get_users_blogs(ctx, Value::Array(inner_args)) {
            CallOutcome::Value(blogs) => CallOutcome::Value(Self::filter_multisite_users_blogs(
                domain,
                site_path,
                http_host,
                request_uri,
                blogs,
            )),
            other => other,
        }
    }
}

pub enum LoginFailure {
    Fault(IxrError),
    Unsupported(String),
}

impl LoginFailure {
    pub fn into_outcome(self) -> CallOutcome {
        match self {
            Self::Fault(err) => CallOutcome::Fault(err),
            Self::Unsupported(msg) => CallOutcome::Unsupported(msg),
        }
    }
}

/// Extract string arguments `$args[u_idx]` and `$args[p_idx]` from a method's `$args`.
pub fn extract_credentials(args: &Value, u_idx: i64, p_idx: i64) -> (Vec<u8>, Vec<u8>) {
    match args {
        Value::Array(arr) => (
            arr.get(&Key::Int(u_idx))
                .map(Value::to_string_bytes)
                .unwrap_or_default(),
            arr.get(&Key::Int(p_idx))
                .map(Value::to_string_bytes)
                .unwrap_or_default(),
        ),
        _ => (Vec::new(), Vec::new()),
    }
}

/// `wp_xmlrpc_server::set_is_enabled()`.
fn set_is_enabled(ctx: &mut Ctx) -> Result<bool, String> {
    let mut is_enabled = apply_filters(
        ctx,
        "pre_option_enable_xmlrpc",
        Value::Bool(false),
        &[text("enable_xmlrpc"), Value::Bool(false)],
    );
    if is_enabled == Value::Bool(false) {
        is_enabled = apply_filters(
            ctx,
            "option_enable_xmlrpc",
            Value::Bool(true),
            &[text("enable_xmlrpc")],
        );
    }
    let is_enabled = apply_filters(ctx, "xmlrpc_enabled", is_enabled, &[]);
    Ok(is_enabled.to_bool())
}

fn user_by_column(
    ctx: &mut Ctx,
    column: &str,
    value: &[u8],
) -> Result<Option<(u64, Vec<u8>)>, String> {
    let escaped =
        String::from_utf8(wprs_db::esc_sql(value)).map_err(|_| "non-UTF8 login identifier")?;
    let prefix = ctx.table_prefix();
    let rows = ctx
        .query_rows(&format!(
            "SELECT ID, user_pass FROM {prefix}users WHERE {column} = '{escaped}' LIMIT 1"
        ))
        .map_err(|e| e.to_string())?;
    let Some(row) = rows.first() else {
        return Ok(None);
    };
    let id = row
        .iter()
        .find(|(k, _)| k == "ID")
        .and_then(|(_, v)| v.as_ref())
        .map(|b| Value::String(b.clone()).to_int())
        .unwrap_or(0);
    let pass = row
        .iter()
        .find(|(k, _)| k == "user_pass")
        .and_then(|(_, v)| v.clone())
        .unwrap_or_default();
    if id <= 0 {
        return Ok(None);
    }
    Ok(Some((id as u64, pass)))
}

/// Maximum pingback/outbound-fetching subcalls permitted within a single
/// `system.multicall` batch to prevent worker-pool starvation amplification.
const MAX_MULTICALL_PINGBACKS: usize = 1;

fn check_multicall_subcall(method: &str, pingback_calls: &mut usize) -> Option<IxrError> {
    if method == "system.multicall" {
        return Some(IxrError::new(
            -32600,
            "Recursive calls to system.multicall are forbidden",
        ));
    }
    if matches!(method, "pingback.ping" | "pingback.extensions.getPingbacks") {
        if *pingback_calls >= MAX_MULTICALL_PINGBACKS {
            return Some(IxrError::new(
                -32600,
                "Too many pingback subcalls in system.multicall request",
            ));
        }
        *pingback_calls += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn builtin_methods_has_exact_77_unique_entries() {
        assert_eq!(BUILTIN_METHODS.len(), 77);
        let set: HashSet<&str> = BUILTIN_METHODS.iter().copied().collect();
        assert_eq!(set.len(), 77);
    }

    #[test]
    fn escape_respects_max_depth_without_stack_overflow() {
        // Build a 120-level nested array containing a slashable string at the leaf.
        let mut val = Value::String(b"a'b".to_vec());
        for _ in 0..120 {
            let mut arr = PhpArray::new();
            arr.insert(Key::Int(0), val);
            val = Value::Array(arr);
        }
        // Shallow slashable sibling at depth 1 must still be escaped.
        if let Value::Array(ref mut top) = val {
            top.insert(Key::Int(1), Value::String(b"x'y".to_vec()));
        }
        WpXmlrpcServer::escape(&mut val);
        if let Value::Array(ref top) = val {
            assert_eq!(
                top.get(&Key::Int(1)),
                Some(&Value::String(b"x\\'y".to_vec()))
            );
        }
        // Leaf beyond MAX_ESCAPE_DEPTH (64) is left untouched rather than recursing unboundedly.
        let mut cur = &val;
        for _ in 0..120 {
            match cur {
                Value::Array(a) => cur = a.get(&Key::Int(0)).unwrap(),
                _ => panic!("expected nested array"),
            }
        }
        assert_eq!(cur, &Value::String(b"a'b".to_vec()));
    }

    #[test]
    fn multi_call_caps_pingback_subcalls() {
        let mut pingback_calls = 0usize;

        // First pingback.ping subcall is permitted.
        assert!(check_multicall_subcall("pingback.ping", &mut pingback_calls).is_none());
        assert_eq!(pingback_calls, 1);

        // Excess pingback.ping and pingback.extensions.getPingbacks subcalls fault -32600.
        let err1 = check_multicall_subcall("pingback.ping", &mut pingback_calls)
            .expect("second pingback.ping must be rejected");
        assert_eq!(err1.code, -32600);
        assert!(String::from_utf8_lossy(&err1.message).contains("Too many pingback subcalls"));

        let err2 = check_multicall_subcall("pingback.extensions.getPingbacks", &mut pingback_calls)
            .expect("subsequent getPingbacks must be rejected");
        assert_eq!(err2.code, -32600);

        // Recursive system.multicall remains forbidden, while benign methods still pass.
        let rec = check_multicall_subcall("system.multicall", &mut pingback_calls).unwrap();
        assert_eq!(rec.code, -32600);
        assert!(check_multicall_subcall("demo.sayHello", &mut pingback_calls).is_none());
    }
}
