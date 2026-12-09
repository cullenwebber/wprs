//! Typed WordPress hook catalogue and handle-based hook registration (SPEC §9.2).
//!
//! Core hooks are declared with their value types so wrong filter signatures fail
//! at compile time. Dynamic string-named hooks remain available for plugin-defined
//! hooks and dynamic hook names using [`wprs_php::Value`].

use std::{
    marker::PhantomData,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use wprs_hooks::{Callback, HookContext};
use wprs_php::{Key, PhpArray, Value};

static NEXT_HANDLE_ID: AtomicU64 = AtomicU64::new(1);

fn next_callback_id(prefix: &str) -> String {
    let id = NEXT_HANDLE_ID.fetch_add(1, Ordering::Relaxed);
    format!("wprs_sdk::{prefix}::{id}")
}

/// Handle returned by [`add_filter`], [`add_action`], and dynamic registration
/// functions so closures can be removed with [`remove_hook`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookHandle {
    pub hook: String,
    pub id: String,
    pub priority: i64,
}

/// Conversion between Rust types and [`wprs_php::Value`] for typed filters.
pub trait HookValue: Sized + 'static {
    fn from_value(value: Value) -> Self;
    fn into_value(self) -> Value;
}

impl HookValue for Value {
    fn from_value(value: Value) -> Self {
        value
    }
    fn into_value(self) -> Value {
        self
    }
}

impl HookValue for String {
    fn from_value(value: Value) -> Self {
        match value {
            Value::String(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Value::Int(n) => n.to_string(),
            Value::Float(f) => f.to_string(),
            Value::Bool(true) => "1".into(),
            Value::Bool(false) | Value::Null => String::new(),
            Value::Array(_) => "Array".into(),
            Value::Object { class, .. } => format!("Object({class})"),
        }
    }
    fn into_value(self) -> Value {
        Value::String(self.into_bytes())
    }
}

impl HookValue for Vec<u8> {
    fn from_value(value: Value) -> Self {
        match value {
            Value::String(bytes) => bytes,
            other => String::from_value(other).into_bytes(),
        }
    }
    fn into_value(self) -> Value {
        Value::String(self)
    }
}

impl HookValue for bool {
    fn from_value(value: Value) -> Self {
        value.to_bool()
    }
    fn into_value(self) -> Value {
        Value::Bool(self)
    }
}

impl HookValue for i64 {
    fn from_value(value: Value) -> Self {
        value.to_int()
    }
    fn into_value(self) -> Value {
        Value::Int(self)
    }
}

impl HookValue for u64 {
    fn from_value(value: Value) -> Self {
        u64::try_from(value.to_int()).unwrap_or(0)
    }
    fn into_value(self) -> Value {
        Value::Int(i64::try_from(self).unwrap_or(i64::MAX))
    }
}

impl HookValue for u32 {
    fn from_value(value: Value) -> Self {
        u32::try_from(value.to_int()).unwrap_or(0)
    }
    fn into_value(self) -> Value {
        Value::Int(i64::from(self))
    }
}

impl HookValue for f64 {
    fn from_value(value: Value) -> Self {
        match value {
            Value::Float(f) => f,
            Value::Int(n) => n as f64,
            Value::Bool(b) => {
                if b {
                    1.0
                } else {
                    0.0
                }
            }
            Value::String(bytes) => std::str::from_utf8(&bytes)
                .ok()
                .and_then(|s| s.trim().parse::<f64>().ok())
                .unwrap_or(0.0),
            _ => 0.0,
        }
    }
    fn into_value(self) -> Value {
        Value::Float(self)
    }
}

impl HookValue for PhpArray {
    fn from_value(value: Value) -> Self {
        match value {
            Value::Array(arr) => arr,
            _ => PhpArray::new(),
        }
    }
    fn into_value(self) -> Value {
        Value::Array(self)
    }
}

impl HookValue for Vec<String> {
    fn from_value(value: Value) -> Self {
        match value {
            Value::Array(arr) => arr
                .iter()
                .map(|(_, item)| String::from_value(item.clone()))
                .collect(),
            Value::Null | Value::Bool(false) => Vec::new(),
            other => vec![String::from_value(other)],
        }
    }
    fn into_value(self) -> Value {
        let mut arr = PhpArray::new();
        for (i, item) in self.into_iter().enumerate() {
            arr.insert(Key::Int(i as i64), Value::String(item.into_bytes()));
        }
        Value::Array(arr)
    }
}

/// A typed WordPress filter hook carrying a primary value of type `T`.
#[derive(Debug)]
pub struct FilterHook<T: HookValue> {
    pub name: &'static str,
    _marker: PhantomData<fn(T) -> T>,
}

impl<T: HookValue> Clone for FilterHook<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: HookValue> Copy for FilterHook<T> {}

impl<T: HookValue> FilterHook<T> {
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            _marker: PhantomData,
        }
    }
}

/// A typed WordPress action hook.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActionHook {
    pub name: &'static str,
}

impl ActionHook {
    pub const fn new(name: &'static str) -> Self {
        Self { name }
    }
}

/// Declare a typed plugin filter hook (SPEC §9.2).
#[macro_export]
macro_rules! define_filter_hook {
    ($vis:vis $ident:ident : $ty:ty = $name:literal) => {
        $vis const $ident: $crate::hooks::FilterHook<$ty> = $crate::hooks::FilterHook::new($name);
    };
}

/// Declare a typed plugin action hook (SPEC §9.2).
#[macro_export]
macro_rules! define_action_hook {
    ($vis:vis $ident:ident = $name:literal) => {
        $vis const $ident: $crate::hooks::ActionHook = $crate::hooks::ActionHook::new($name);
    };
}

// ---------------------------------------------------------------------------
// Core Filter Catalogue (wp-includes/ & wp-admin/)
// ---------------------------------------------------------------------------

/// `the_content` — filters the post content (`wp-includes/post-template.php`).
pub const THE_CONTENT: FilterHook<String> = FilterHook::new("the_content");
/// `the_title` — filters the post title (`wp-includes/post-template.php`).
pub const THE_TITLE: FilterHook<String> = FilterHook::new("the_title");
/// `the_excerpt` — filters the displayed post excerpt (`wp-includes/post-template.php`).
pub const THE_EXCERPT: FilterHook<String> = FilterHook::new("the_excerpt");
/// `body_class` — filters the list of CSS body classes (`wp-includes/post-template.php`).
pub const BODY_CLASS: FilterHook<Vec<String>> = FilterHook::new("body_class");
/// `post_class` — filters the list of CSS post classes (`wp-includes/post-template.php`).
pub const POST_CLASS: FilterHook<Vec<String>> = FilterHook::new("post_class");
/// `document_title_parts` — filters the parts of the document title (`wp-includes/general-template.php`).
pub const DOCUMENT_TITLE_PARTS: FilterHook<PhpArray> = FilterHook::new("document_title_parts");
/// `wp_title` — filters the text of the page title (`wp-includes/general-template.php`).
pub const WP_TITLE: FilterHook<String> = FilterHook::new("wp_title");
/// `login_message` — filters the message displayed above the login form (`wp-login.php`).
pub const LOGIN_MESSAGE: FilterHook<String> = FilterHook::new("login_message");
/// `admin_footer_text` — filters the "Thank you" text in the admin footer (`wp-admin/admin-footer.php`).
pub const ADMIN_FOOTER_TEXT: FilterHook<String> = FilterHook::new("admin_footer_text");
/// `rest_pre_dispatch` — filters the REST API response before dispatch (`wp-includes/rest-api/class-wp-rest-server.php`).
pub const REST_PRE_DISPATCH: FilterHook<Value> = FilterHook::new("rest_pre_dispatch");
/// `wp_mail` — filters the `wp_mail()` arguments (`wp-includes/pluggable.php`).
pub const WP_MAIL: FilterHook<PhpArray> = FilterHook::new("wp_mail");
/// `http_request_args` — filters the HTTP request arguments (`wp-includes/class-wp-http.php`).
pub const HTTP_REQUEST_ARGS: FilterHook<PhpArray> = FilterHook::new("http_request_args");
/// `upload_mimes` — filters the list of allowed mime types (`wp-includes/functions.php`).
pub const UPLOAD_MIMES: FilterHook<PhpArray> = FilterHook::new("upload_mimes");
/// `script_loader_tag` — filters the HTML script tag of an enqueued script (`wp-includes/class-wp-scripts.php`).
pub const SCRIPT_LOADER_TAG: FilterHook<String> = FilterHook::new("script_loader_tag");
/// `style_loader_tag` — filters the HTML link tag of an enqueued style (`wp-includes/class-wp-styles.php`).
pub const STYLE_LOADER_TAG: FilterHook<String> = FilterHook::new("style_loader_tag");
/// `render_block` — filters the rendered content of a single block (`wp-includes/class-wp-block.php`).
pub const RENDER_BLOCK: FilterHook<String> = FilterHook::new("render_block");
/// `excerpt_length` — filters the maximum number of words in a post excerpt (`wp-includes/formatting.php`).
pub const EXCERPT_LENGTH: FilterHook<i64> = FilterHook::new("excerpt_length");
/// `excerpt_more` — filters the string in the "more" link displayed after a trimmed excerpt.
pub const EXCERPT_MORE: FilterHook<String> = FilterHook::new("excerpt_more");
/// `request` — filters the array of parsed query variables (`wp-includes/class-wp.php`, `wp-admin/edit.php`, `wp-admin/upload.php`).
pub const REQUEST: FilterHook<PhpArray> = FilterHook::new("request");
/// `post_row_actions` — filters the array of row action links on the Posts list table.
pub const POST_ROW_ACTIONS: FilterHook<PhpArray> = FilterHook::new("post_row_actions");
/// `page_row_actions` — filters the array of row action links on the Pages list table.
pub const PAGE_ROW_ACTIONS: FilterHook<PhpArray> = FilterHook::new("page_row_actions");

// ---------------------------------------------------------------------------
// Core Action Catalogue (wp-includes/ & wp-admin/)
// ---------------------------------------------------------------------------

/// `plugins_loaded` — fires once activated plugins have loaded (`wp-settings.php`).
pub const PLUGINS_LOADED: ActionHook = ActionHook::new("plugins_loaded");
/// `after_setup_theme` — fires after the theme is loaded (`wp-settings.php`).
pub const AFTER_SETUP_THEME: ActionHook = ActionHook::new("after_setup_theme");
/// `init` — fires after WordPress has finished loading (`wp-settings.php`).
pub const INIT: ActionHook = ActionHook::new("init");
/// `wp_loaded` — fires once WP, all plugins, and the theme are fully loaded (`wp-settings.php`).
pub const WP_LOADED: ActionHook = ActionHook::new("wp_loaded");
/// `admin_init` — fires as an admin screen or script is being initialized (`wp-admin/admin.php`).
pub const ADMIN_INIT: ActionHook = ActionHook::new("admin_init");
/// `load-edit.php` — fires when the Posts/Pages list screen loads (`wp-admin/admin.php`).
pub const LOAD_EDIT: ActionHook = ActionHook::new("load-edit.php");
/// `load-post.php` — fires when the Edit Post screen loads (`wp-admin/admin.php`).
pub const LOAD_POST: ActionHook = ActionHook::new("load-post.php");
/// `load-post-new.php` — fires when the Add New Post screen loads (`wp-admin/admin.php`).
pub const LOAD_POST_NEW: ActionHook = ActionHook::new("load-post-new.php");
/// `load-upload.php` — fires when the Media Library screen loads (`wp-admin/admin.php`).
pub const LOAD_UPLOAD: ActionHook = ActionHook::new("load-upload.php");
/// `admin_menu` — fires before the administration menu loads (`wp-admin/includes/menu.php`).
pub const ADMIN_MENU: ActionHook = ActionHook::new("admin_menu");
/// `wp_enqueue_scripts` — fires when scripts and styles are enqueued (`wp-includes/script-loader.php`).
pub const WP_ENQUEUE_SCRIPTS: ActionHook = ActionHook::new("wp_enqueue_scripts");
/// `admin_enqueue_scripts` — fires when enqueuing scripts for admin pages (`wp-admin/admin-header.php`).
pub const ADMIN_ENQUEUE_SCRIPTS: ActionHook = ActionHook::new("admin_enqueue_scripts");
/// `wp_head` — prints scripts or data in the `<head>` tag (`wp-includes/general-template.php`).
///
/// The block-theme document builder refuses callbacks on this hook. Public meta
/// tags belong on [`WPRS_HEAD_META_TAGS`], which that builder applies.
pub const WP_HEAD: ActionHook = ActionHook::new("wp_head");
/// `wprs_head_meta_tags` — HTML appended inside the public `<head>`.
///
/// The value is a string of complete tags. The block theme and classic `wp_head`
/// both print the filter result. An empty string adds nothing.
pub const WPRS_HEAD_META_TAGS: FilterHook<String> = FilterHook::new("wprs_head_meta_tags");
/// `wp_body_open` — triggered after the opening `<body>` tag (`wp-includes/general-template.php`).
pub const WP_BODY_OPEN: ActionHook = ActionHook::new("wp_body_open");
/// `wp_footer` — prints scripts or data before closing `</body>` (`wp-includes/general-template.php`).
pub const WP_FOOTER: ActionHook = ActionHook::new("wp_footer");
/// `admin_head` — fires in `<head>` for all admin pages (`wp-admin/admin-header.php`).
pub const ADMIN_HEAD: ActionHook = ActionHook::new("admin_head");
/// `admin_footer` — prints scripts or data before closing `</body>` in admin (`wp-admin/admin-footer.php`).
pub const ADMIN_FOOTER: ActionHook = ActionHook::new("admin_footer");
/// `admin_notices` — prints admin screen notices (`wp-admin/admin-header.php`).
pub const ADMIN_NOTICES: ActionHook = ActionHook::new("admin_notices");
/// `save_post` — fires once a post has been saved (`wp-includes/post.php`).
pub const SAVE_POST: ActionHook = ActionHook::new("save_post");
/// `delete_post` — fires immediately before a post is deleted (`wp-includes/post.php`).
pub const DELETE_POST: ActionHook = ActionHook::new("delete_post");
/// `wp_trash_post` — fires before a post is sent to the Trash (`wp-includes/post.php`).
pub const WP_TRASH_POST: ActionHook = ActionHook::new("wp_trash_post");
/// `untrash_post` — fires before a post is restored from the Trash (`wp-includes/post.php`).
pub const UNTRASH_POST: ActionHook = ActionHook::new("untrash_post");
/// `transition_post_status` — fires when a post transitions from one status to another (`wp-includes/post.php`).
pub const TRANSITION_POST_STATUS: ActionHook = ActionHook::new("transition_post_status");
/// `rest_api_init` — fires when preparing to serve a REST API request (`wp-includes/rest-api.php`).
pub const REST_API_INIT: ActionHook = ActionHook::new("rest_api_init");
/// `template_redirect` — fires before determining which template to load (`wp-includes/template-loader.php`).
pub const TEMPLATE_REDIRECT: ActionHook = ActionHook::new("template_redirect");
/// `pre_get_posts` — fires after the query variable object is created (`wp-includes/class-wp-query.php`).
pub const PRE_GET_POSTS: ActionHook = ActionHook::new("pre_get_posts");
/// `user_register` — fires immediately after a new user is registered (`wp-includes/user.php`).
pub const USER_REGISTER: ActionHook = ActionHook::new("user_register");
/// `wp_login` — fires after the user has successfully logged in (`wp-includes/user.php`).
pub const WP_LOGIN: ActionHook = ActionHook::new("wp_login");
/// `wp_logout` — fires after a user is logged out (`wp-includes/pluggable.php`).
pub const WP_LOGOUT: ActionHook = ActionHook::new("wp_logout");
/// `comment_post` — fires immediately after a comment is inserted (`wp-includes/comment.php`).
pub const COMMENT_POST: ActionHook = ActionHook::new("comment_post");
/// `switch_theme` — fires after the theme is switched (`wp-includes/theme.php`).
pub const SWITCH_THEME: ActionHook = ActionHook::new("switch_theme");
/// `activated_plugin` — fires after a plugin has been activated (`wp-admin/includes/plugin.php`).
pub const ACTIVATED_PLUGIN: ActionHook = ActionHook::new("activated_plugin");
/// `deactivated_plugin` — fires after a plugin is deactivated (`wp-admin/includes/plugin.php`).
pub const DEACTIVATED_PLUGIN: ActionHook = ActionHook::new("deactivated_plugin");

// ---------------------------------------------------------------------------
// Typed Hook Registration & Dispatch
// ---------------------------------------------------------------------------

/// Mirrors `wp-includes/plugin.php::add_filter()` with compile-time value typing.
pub fn add_filter<C, T, F>(
    cx: &mut C,
    hook: FilterHook<T>,
    priority: i64,
    callback: F,
) -> HookHandle
where
    C: HookContext + 'static,
    T: HookValue,
    F: Fn(&mut C, T) -> T + Send + Sync + 'static,
{
    let id = next_callback_id(hook.name);
    let cb = Callback {
        function: Arc::new(move |ctx: &mut C, args: &[Value]| {
            let value = args.first().cloned().unwrap_or(Value::Null);
            let typed = T::from_value(value);
            callback(ctx, typed).into_value()
        }),
        accepted_args: 1,
    };
    cx.hooks().add(hook.name, &id, priority, cb);
    HookHandle {
        hook: hook.name.to_owned(),
        id,
        priority,
    }
}

/// Mirrors `wp-includes/plugin.php::add_filter()` when the callback also reads extra arguments.
pub fn add_filter_with_args<C, T, F>(
    cx: &mut C,
    hook: FilterHook<T>,
    priority: i64,
    accepted_args: i64,
    callback: F,
) -> HookHandle
where
    C: HookContext + 'static,
    T: HookValue,
    F: Fn(&mut C, T, &[Value]) -> T + Send + Sync + 'static,
{
    let id = next_callback_id(hook.name);
    let cb = Callback {
        function: Arc::new(move |ctx: &mut C, args: &[Value]| {
            let value = args.first().cloned().unwrap_or(Value::Null);
            let rest = args.get(1..).unwrap_or(&[]);
            let typed = T::from_value(value);
            callback(ctx, typed, rest).into_value()
        }),
        accepted_args: accepted_args.max(1),
    };
    cx.hooks().add(hook.name, &id, priority, cb);
    HookHandle {
        hook: hook.name.to_owned(),
        id,
        priority,
    }
}

/// Mirrors `wp-includes/plugin.php::apply_filters()` with compile-time value typing.
pub fn apply_filters<C, T>(cx: &mut C, hook: FilterHook<T>, value: T, extra_args: &[Value]) -> T
where
    C: HookContext,
    T: HookValue,
{
    let out = wprs_hooks::apply_filters(cx, hook.name, value.into_value(), extra_args);
    T::from_value(out)
}

/// Mirrors `wp-includes/plugin.php::add_action()`.
pub fn add_action<C, F>(cx: &mut C, hook: ActionHook, priority: i64, callback: F) -> HookHandle
where
    C: HookContext + 'static,
    F: Fn(&mut C) + Send + Sync + 'static,
{
    let id = next_callback_id(hook.name);
    let cb = Callback {
        function: Arc::new(move |ctx: &mut C, _args: &[Value]| {
            callback(ctx);
            Value::Null
        }),
        accepted_args: 0,
    };
    cx.hooks().add_action(hook.name, &id, priority, cb);
    HookHandle {
        hook: hook.name.to_owned(),
        id,
        priority,
    }
}

/// Mirrors `wp-includes/plugin.php::add_action()` when the callback accepts hook arguments.
pub fn add_action_with_args<C, F>(
    cx: &mut C,
    hook: ActionHook,
    priority: i64,
    accepted_args: i64,
    callback: F,
) -> HookHandle
where
    C: HookContext + 'static,
    F: Fn(&mut C, &[Value]) + Send + Sync + 'static,
{
    let id = next_callback_id(hook.name);
    let cb = Callback {
        function: Arc::new(move |ctx: &mut C, args: &[Value]| {
            callback(ctx, args);
            Value::Null
        }),
        accepted_args: accepted_args.max(0),
    };
    cx.hooks().add_action(hook.name, &id, priority, cb);
    HookHandle {
        hook: hook.name.to_owned(),
        id,
        priority,
    }
}

/// Mirrors `wp-includes/plugin.php::do_action()`.
pub fn do_action<C: HookContext>(cx: &mut C, hook: ActionHook, args: &[Value]) {
    wprs_hooks::do_action(cx, hook.name, args);
}

// ---------------------------------------------------------------------------
// Dynamic String-Named Hook Registration & Dispatch
// ---------------------------------------------------------------------------

/// Mirrors `wp-includes/plugin.php::add_filter()` for dynamic or plugin-defined hook names.
pub fn add_filter_dynamic<C, F>(
    cx: &mut C,
    name: &str,
    priority: i64,
    accepted_args: i64,
    callback: F,
) -> HookHandle
where
    C: HookContext + 'static,
    F: Fn(&mut C, &[Value]) -> Value + Send + Sync + 'static,
{
    let id = next_callback_id(name);
    let cb = Callback {
        function: Arc::new(callback),
        accepted_args: accepted_args.max(0),
    };
    cx.hooks().add(name, &id, priority, cb);
    HookHandle {
        hook: name.to_owned(),
        id,
        priority,
    }
}

/// Mirrors `wp-includes/plugin.php::add_action()` for dynamic or plugin-defined hook names.
pub fn add_action_dynamic<C, F>(
    cx: &mut C,
    name: &str,
    priority: i64,
    accepted_args: i64,
    callback: F,
) -> HookHandle
where
    C: HookContext + 'static,
    F: Fn(&mut C, &[Value]) + Send + Sync + 'static,
{
    let id = next_callback_id(name);
    let cb = Callback {
        function: Arc::new(move |ctx: &mut C, args: &[Value]| {
            callback(ctx, args);
            Value::Null
        }),
        accepted_args: accepted_args.max(0),
    };
    cx.hooks().add_action(name, &id, priority, cb);
    HookHandle {
        hook: name.to_owned(),
        id,
        priority,
    }
}

/// Mirrors `wp-includes/plugin.php::apply_filters()` for dynamic hook names.
pub fn apply_filters_dynamic<C: HookContext>(
    cx: &mut C,
    name: &str,
    value: Value,
    extra_args: &[Value],
) -> Value {
    wprs_hooks::apply_filters(cx, name, value, extra_args)
}

/// Mirrors `wp-includes/plugin.php::do_action()` for dynamic hook names.
pub fn do_action_dynamic<C: HookContext>(cx: &mut C, name: &str, args: &[Value]) {
    wprs_hooks::do_action(cx, name, args);
}

// ---------------------------------------------------------------------------
// Removal & Inspection
// ---------------------------------------------------------------------------

/// Remove a previously registered filter or action using its [`HookHandle`].
pub fn remove_hook<C: HookContext>(cx: &mut C, handle: &HookHandle) -> bool {
    cx.hooks().remove(&handle.hook, &handle.id, handle.priority)
}

/// Mirrors `wp-includes/plugin.php::remove_filter()` by explicit callback ID.
pub fn remove_filter<C: HookContext>(
    cx: &mut C,
    name: &str,
    callback_id: &str,
    priority: i64,
) -> bool {
    cx.hooks().remove(name, callback_id, priority)
}

/// Mirrors `wp-includes/plugin.php::remove_action()` by explicit callback ID.
pub fn remove_action<C: HookContext>(
    cx: &mut C,
    name: &str,
    callback_id: &str,
    priority: i64,
) -> bool {
    cx.hooks().remove_action(name, callback_id, priority)
}

/// Mirrors `wp-includes/plugin.php::has_filter()`.
pub fn has_filter<C: HookContext>(cx: &mut C, name: &str) -> bool {
    cx.hooks().has(name, None, None).to_bool()
}

/// Mirrors `wp-includes/plugin.php::has_action()`.
pub fn has_action<C: HookContext>(cx: &mut C, name: &str) -> bool {
    cx.hooks().has_action(name, None, None).to_bool()
}

/// Mirrors `wp-includes/plugin.php::did_action()`.
pub fn did_action<C: HookContext>(cx: &mut C, name: &str) -> u64 {
    cx.hooks().did_action(name)
}

/// Mirrors `wp-includes/plugin.php::did_filter()`.
pub fn did_filter<C: HookContext>(cx: &mut C, name: &str) -> u64 {
    cx.hooks().did_filter(name)
}

/// Mirrors `wp-includes/plugin.php::current_filter()`.
pub fn current_filter<C: HookContext>(cx: &mut C) -> Option<String> {
    cx.hooks().current().map(str::to_owned)
}

/// Mirrors `wp-includes/plugin.php::doing_filter()`.
pub fn doing_filter<C: HookContext>(cx: &mut C, name: Option<&str>) -> bool {
    cx.hooks().doing(name)
}
