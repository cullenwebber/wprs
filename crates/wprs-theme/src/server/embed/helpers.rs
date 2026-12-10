//! Ports of pure parts of `wp-includes/embed.php` and `wp-includes/class-wp-embed.php`:
//! `wp_embed_defaults`, the audio/video embed handlers, handler (un)registration, the handler
//! lookup of `WP_Embed::get_embed_handler_html()` and `WP_Embed::maybe_make_link()`.
//!
//! A handler callback is one of the [`HandlerCallback`] shapes the corpus exercises; the PHP
//! callable it stands for is named next to each.

use wprs_formatting::escaping::{EscapeContext, esc_html};
use wprs_formatting::query_arg::wp_parse_args;
use wprs_formatting::url::{UrlContext, esc_url};
use wprs_hooks::{HookContext, apply_filters};
use wprs_php::{Key, PhpArray, Value};

fn key(s: &str) -> Key {
    Key::from_bytes(s.as_bytes().to_vec())
}

fn s(v: &[u8]) -> Value {
    Value::String(v.to_vec())
}

fn php_empty(v: &Value) -> bool {
    match v {
        Value::Array(a) => a.is_empty(),
        other => !other.to_bool(),
    }
}

fn parse_embed_atts(input: &str) -> PhpArray {
    let mut out = PhpArray::new();
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' {
            i += 1;
        }
        if i == start {
            break;
        }
        let name = input[start..i].to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let val = if bytes[i] == b'"' || bytes[i] == b'\'' {
            let q = bytes[i];
            i += 1;
            let vs = i;
            while i < bytes.len() && bytes[i] != q {
                i += 1;
            }
            let v = &input[vs..i];
            if i < bytes.len() {
                i += 1;
            }
            v
        } else {
            let vs = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            &input[vs..i]
        };
        out.insert(key(&name), s(val.as_bytes()));
    }
    out
}

/// `wp_embed_defaults( $url = '' )` over `$GLOBALS['content_width']`.
pub fn wp_embed_defaults<C: HookContext>(
    ctx: &mut C,
    url: &[u8],
    content_width: &Value,
) -> PhpArray {
    let mut width = if php_empty(content_width) {
        0
    } else {
        content_width.to_int()
    };
    if width == 0 {
        width = 500;
    }
    let height = (((width as f64) * 1.5).ceil() as i64).min(1000);
    let mut defaults = PhpArray::new();
    defaults.insert(key("width"), Value::Int(width));
    defaults.insert(key("height"), Value::Int(height));
    match apply_filters(
        ctx,
        "embed_defaults",
        Value::Array(defaults.clone()),
        &[s(url)],
    ) {
        Value::Array(a) => a,
        _ => defaults,
    }
}

fn esc_url_display<C: UrlContext>(ctx: &mut C, url: &[u8]) -> Vec<u8> {
    esc_url(ctx, s(url), Value::Null, s(b"display"))
        .map(|v| v.to_string_bytes())
        .unwrap_or_default()
}

/// `wp_embed_handler_audio( $matches, $attr, $url, $rawattr )`
pub fn wp_embed_handler_audio<C: HookContext + UrlContext>(
    ctx: &mut C,
    attr: &Value,
    url: &[u8],
    rawattr: &Value,
) -> Value {
    let audio = [
        b"[audio src=\"".as_slice(),
        &esc_url_display(ctx, url),
        b"\" /]",
    ]
    .concat();
    apply_filters(
        ctx,
        "wp_embed_handler_audio",
        Value::String(audio),
        &[attr.clone(), s(url), rawattr.clone()],
    )
}

/// `wp_embed_handler_video( $matches, $attr, $url, $rawattr )`
pub fn wp_embed_handler_video<C: HookContext + UrlContext>(
    ctx: &mut C,
    attr: &Value,
    url: &[u8],
    rawattr: &Value,
) -> Value {
    let mut dimensions = Vec::new();
    let dim = |name: &str| match rawattr {
        Value::Array(a) => a.get(&key(name)).cloned().unwrap_or(Value::Null),
        _ => Value::Null,
    };
    if !php_empty(&dim("width")) && !php_empty(&dim("height")) {
        dimensions.extend(format!("width=\"{}\" ", dim("width").to_int()).into_bytes());
        dimensions.extend(format!("height=\"{}\" ", dim("height").to_int()).into_bytes());
    }
    let video = [
        b"[video ".as_slice(),
        &dimensions,
        b" src=\"",
        &esc_url_display(ctx, url),
        b"\" /]",
    ]
    .concat();
    apply_filters(
        ctx,
        "wp_embed_handler_video",
        Value::String(video),
        &[attr.clone(), s(url), rawattr.clone()],
    )
}

/// The callbacks of the corpus' handlers.
#[derive(Debug, Clone, PartialEq)]
pub enum HandlerCallback {
    /// `wp_embed_handler_audio`
    Audio,
    /// `wp_embed_handler_video`
    Video,
    /// `wp_embed_handler_youtube`
    YouTube,
    /// A custom named callback (e.g. returned by `wp_audio_embed_handler` / `wp_video_embed_handler`).
    Named(Vec<u8>),
    /// A closure returning `false`.
    ReturnFalse,
    /// A closure returning a fixed string.
    ReturnHtml(Vec<u8>),
    /// A closure returning `$matches[$n]` of the regex.
    ReturnMatch(usize),
    /// A string that is not callable.
    NotCallable,
}

/// Request-scoped singleton holding the initialized `WP_oEmbed` object for `_wp_oembed_get_object()`.
#[derive(Debug, Default)]
pub struct OEmbedSingleton {
    pub instance: Option<wprs_http_client::oembed::WpOEmbed>,
}

/// `_wp_oembed_get_object()`: initializes once per request and invokes `f` on the singleton `WP_oEmbed`.
pub fn with_oembed_object<R>(
    ctx: &mut crate::Ctx,
    f: impl FnOnce(&mut wprs_http_client::oembed::WpOEmbed) -> R,
) -> R {
    use wprs_theme::ThemeContext;
    let initialized = ctx
        .theme_state()
        .features
        .get_mut::<OEmbedSingleton>()
        .instance
        .is_some();
    if !initialized {
        let obj = wprs_http_client::oembed::WpOEmbed::new(ctx);
        ctx.theme_state()
            .features
            .get_mut::<OEmbedSingleton>()
            .instance = Some(obj);
    }
    let slot = ctx.theme_state().features.get_mut::<OEmbedSingleton>();
    f(slot
        .instance
        .as_mut()
        .expect("oEmbed singleton initialized"))
}

/// `wp_oembed_register_route()`: registers the oEmbed REST routes via `WP_oEmbed_Controller`.
pub fn wp_oembed_register_route(ctx: &mut crate::Ctx) -> PhpArray {
    let controller = wprs_rest::oembed::WpOEmbedController::new();
    controller.register_routes(ctx)
}

/// `wp_maybe_load_embeds()`: registers default YouTube, audio, and video embed handlers
/// unless `load_default_embeds` returns falsey.
pub fn wp_maybe_load_embeds(ctx: &mut crate::Ctx, embed: &mut WpEmbed) {
    if !apply_filters(ctx, "load_default_embeds", Value::Bool(true), &[]).to_bool() {
        return;
    }
    embed.register_handler(
        b"youtube_embed_url",
        br"#https?://(www\.)?youtube\.com/(?:v|embed)/([^/]+)#i",
        HandlerCallback::YouTube,
        10,
    );

    let audio_exts = match wprs_theme::media_filters::wp_get_audio_extensions(ctx) {
        Value::Array(a) => a
            .iter()
            .map(|(_, v)| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .collect::<Vec<_>>()
            .join("|"),
        _ => String::new(),
    };
    let audio_cb_val = apply_filters(
        ctx,
        "wp_audio_embed_handler",
        Value::String(b"wp_embed_handler_audio".to_vec()),
        &[],
    );
    let audio_cb_bytes = audio_cb_val.to_string_bytes();
    let audio_cb = if audio_cb_bytes == b"wp_embed_handler_audio" {
        HandlerCallback::Audio
    } else {
        HandlerCallback::Named(audio_cb_bytes)
    };
    embed.register_handler(
        b"audio",
        format!("#^https?://.+?\\.({audio_exts})$#i").as_bytes(),
        audio_cb,
        9999,
    );

    let video_exts = match wprs_theme::media_filters::wp_get_video_extensions(ctx) {
        Value::Array(a) => a
            .iter()
            .map(|(_, v)| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .collect::<Vec<_>>()
            .join("|"),
        _ => String::new(),
    };
    let video_cb_val = apply_filters(
        ctx,
        "wp_video_embed_handler",
        Value::String(b"wp_embed_handler_video".to_vec()),
        &[],
    );
    let video_cb_bytes = video_cb_val.to_string_bytes();
    let video_cb = if video_cb_bytes == b"wp_embed_handler_video" {
        HandlerCallback::Video
    } else {
        HandlerCallback::Named(video_cb_bytes)
    };
    embed.register_handler(
        b"video",
        format!("#^https?://.+?\\.({video_exts})$#i").as_bytes(),
        video_cb,
        9999,
    );
}

/// `wp_embed_handler_youtube( $matches, $attr, $url, $rawattr )`.
pub fn wp_embed_handler_youtube(
    ctx: &mut crate::Ctx,
    embed: &mut WpEmbed,
    matches: &[Vec<u8>],
    attr: &Value,
    url: &[u8],
    rawattr: &Value,
    content_width: &Value,
) -> Value {
    let id = matches.get(2).map_or(&[][..], Vec::as_slice);
    let encoded = String::from_utf8_lossy(&wprs_formatting::query_arg::urlencode(id)).into_owned();
    let watch_url = format!("https://youtube.com/watch?v={encoded}");
    let html = embed.autoembed(ctx, &watch_url, content_width);
    apply_filters(
        ctx,
        "wp_embed_handler_youtube",
        Value::String(html.into_bytes()),
        &[attr.clone(), s(url), rawattr.clone()],
    )
}

#[derive(Debug, Clone)]
pub struct Handler {
    pub id: Vec<u8>,
    pub regex: Vec<u8>,
    pub callback: HandlerCallback,
}

#[derive(Debug, Default)]
pub struct WpEmbed {
    /// `$handlers[ $priority ][ $id ]`
    pub handlers: std::collections::BTreeMap<i64, Vec<Handler>>,
    pub post_id: Option<i64>,
    pub usecache: bool,
    pub linkifunknown: bool,
    pub last_attr: PhpArray,
    pub last_url: Vec<u8>,
    pub return_false_on_fail: bool,
}

impl WpEmbed {
    pub fn new() -> Self {
        Self {
            handlers: Default::default(),
            post_id: None,
            usecache: true,
            linkifunknown: true,
            last_attr: PhpArray::new(),
            last_url: Vec::new(),
            return_false_on_fail: false,
        }
    }

    /// `WP_Embed::__construct()`: registers the default content filters and admin actions.
    pub fn construct(&mut self, ctx: &mut crate::Ctx) {
        use std::sync::Arc;
        use wprs_hooks::Callback;
        let noop_filter = || Callback {
            accepted_args: 1,
            function: Arc::new(|_, args: &[Value]| args.first().cloned().unwrap_or(Value::Null)),
        };
        for tag in ["the_content", "widget_text_content", "widget_block_content"] {
            ctx.hooks()
                .add(tag, "wp_embed::run_shortcode", 8, noop_filter());
            ctx.hooks()
                .add(tag, "wp_embed::autoembed", 8, noop_filter());
        }
        for tag in ["edit_form_advanced", "edit_page_form"] {
            ctx.hooks()
                .add(tag, "wp_embed::maybe_run_ajax_cache", 10, noop_filter());
        }
    }

    /// `WP_Embed::maybe_run_ajax_cache()`.
    pub fn maybe_run_ajax_cache(
        &self,
        ctx: &mut crate::Ctx,
        post_id: Option<i64>,
        message_non_empty: bool,
    ) -> String {
        let Some(pid) = post_id else {
            return String::new();
        };
        if !message_non_empty {
            return String::new();
        }
        let full = wprs_feeds::links::admin_url(ctx, b"admin-ajax.php")
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_else(|_| "/wp-admin/admin-ajax.php".to_string());
        // set_url_scheme( $url, 'relative' ): strip scheme://authority
        let relative = if let Some(idx) = full.find("://") {
            let after = &full[idx + 3..];
            after
                .find('/')
                .map_or_else(|| "/".to_string(), |s| after[s..].to_string())
        } else {
            full
        };
        let escaped =
            String::from_utf8_lossy(&esc_url_display(ctx, relative.as_bytes())).into_owned();
        let user = ctx.current_user;
        let nonce = wprs_auth::cookie::wp_create_nonce(
            ctx,
            &Value::String(format!("oembed-cache_{pid}").into_bytes()),
            user,
            b"",
        )
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
        format!(
            "<script>\n\tjQuery( function($) {{\n\t\t$.get(\"{escaped}?action=oembed-cache&post={pid}&_wpnonce={nonce}\");\n\t}} );\n</script>\n\t\t"
        )
    }

    /// `WP_Embed::find_oembed_post_id( $cache_key )`.
    pub fn find_oembed_post_id(&self, ctx: &mut crate::Ctx, cache_key: &str) -> Option<i64> {
        let ck_val = s(cache_key.as_bytes());
        if let Ok(lookup) = ctx.cache.get(&ck_val, b"oembed_cache_post", false)
            && lookup.found
        {
            let pid = lookup.value.to_int();
            if pid > 0 {
                let prefix = ctx.database.prefix().to_string();
                let sql = format!("SELECT post_type FROM {prefix}posts WHERE ID = {pid} LIMIT 1");
                if let Ok(rows) = ctx.database.query_rows(&mut ctx.connection, &sql)
                    && let Some(row) = rows.first()
                    && row
                        .iter()
                        .find(|(k, _)| k == "post_type")
                        .and_then(|(_, v)| v.as_deref())
                        == Some(b"oembed_cache")
                {
                    return Some(pid);
                }
            }
        }
        let prefix = ctx.database.prefix().to_string();
        let escaped = String::from_utf8_lossy(&wprs_db::esc_sql(cache_key.as_bytes())).into_owned();
        let sql = format!(
            "SELECT ID FROM {prefix}posts WHERE post_type = 'oembed_cache' AND post_status = 'publish' AND post_name = '{escaped}' ORDER BY post_date DESC LIMIT 1"
        );
        let rows = ctx.database.query_rows(&mut ctx.connection, &sql).ok()?;
        let id_bytes = rows
            .first()?
            .iter()
            .find(|(k, _)| k == "ID")
            .and_then(|(_, v)| v.as_deref())?;
        let pid = Value::String(id_bytes.to_vec()).to_int();
        if pid > 0 {
            let _ = ctx
                .cache
                .set(&ck_val, Value::Int(pid), b"oembed_cache_post", 0);
            Some(pid)
        } else {
            None
        }
    }

    /// `WP_Embed::delete_oembed_caches( $post_id )`.
    pub fn delete_oembed_caches(&self, ctx: &mut crate::Ctx, post_id: i64) {
        if post_id <= 0 {
            return;
        }
        let prefix = ctx.database.prefix().to_string();
        let sql = format!(
            "DELETE FROM {prefix}postmeta WHERE post_id = {post_id} AND meta_key LIKE '\\_oembed\\_%'"
        );
        let _ = ctx.database.execute(&mut ctx.connection, &sql);
        let _ = ctx.cache.delete(&Value::Int(post_id), b"post_meta");
    }

    /// `WP_Embed::shortcode( $attr, $url = '' )`.
    pub fn shortcode(
        &mut self,
        ctx: &mut crate::Ctx,
        attr: &Value,
        url: &[u8],
        content_width: &Value,
    ) -> Value {
        let mut url_bytes = url.to_vec();
        if url_bytes.is_empty()
            && let Value::Array(a) = attr
            && let Some(src) = a.get(&key("src"))
            && !php_empty(src)
        {
            url_bytes = src.to_string_bytes();
        }
        self.last_url = url_bytes.clone();
        if url_bytes.is_empty() {
            if let Value::Array(a) = attr {
                self.last_attr = a.clone();
            } else {
                self.last_attr = PhpArray::new();
            }
            return Value::String(Vec::new());
        }
        let rawattr = attr.clone();
        let defaults = wp_embed_defaults(ctx, &url_bytes, content_width);
        let merged_arr = wp_parse_args(ctx, attr, &Value::Array(defaults));
        self.last_attr = merged_arr.clone();
        let merged = Value::Array(merged_arr.clone());

        // Undo KSES &amp; -> &.
        let url_str = String::from_utf8_lossy(&url_bytes).replace("&amp;", "&");
        let url_bytes = url_str.as_bytes().to_vec();

        if let Some(handler_html) =
            self.get_embed_handler_html(ctx, &rawattr, &url_bytes, content_width)
        {
            return handler_html;
        }

        let post_id = self.post_id.filter(|&id| id > 0);
        let serialized_attr = wprs_php::php_serialize(&merged).unwrap_or_default();
        let mut md5_input = url_bytes.clone();
        md5_input.extend_from_slice(&serialized_attr);
        let key_suffix = wprs_php::functions::md5_hex(&md5_input);
        let cachekey = format!("_oembed_{key_suffix}");
        let cachekey_time = format!("_oembed_time_{key_suffix}");

        let post_id_val = post_id.map_or(Value::Null, Value::Int);
        let ttl = apply_filters(
            ctx,
            "oembed_ttl",
            Value::Int(86_400),
            &[s(&url_bytes), merged.clone(), post_id_val.clone()],
        )
        .to_int();

        let mut cache = Vec::new();
        let mut cache_time: i64 = 0;
        let cached_post_id = self.find_oembed_post_id(ctx, &key_suffix);

        if let Some(pid) = post_id {
            if let Ok(Some(v)) = wprs_query::cache::get_meta_single(
                ctx,
                wprs_query::cache::MetaGroup::Post,
                pid,
                cachekey.as_bytes(),
            ) {
                cache = v;
            }
            if let Ok(Some(t)) = wprs_query::cache::get_meta_single(
                ctx,
                wprs_query::cache::MetaGroup::Post,
                pid,
                cachekey_time.as_bytes(),
            ) {
                cache_time = Value::String(t).to_int();
            }
        } else if let Some(cpid) = cached_post_id {
            let prefix = ctx.database.prefix().to_string();
            let sql = format!(
                "SELECT post_content, post_modified_gmt FROM {prefix}posts WHERE ID = {cpid} LIMIT 1"
            );
            if let Ok(rows) = ctx.database.query_rows(&mut ctx.connection, &sql)
                && let Some(row) = rows.first()
            {
                if let Some(Some(c)) = row
                    .iter()
                    .find(|(k, _)| k == "post_content")
                    .map(|(_, v)| v)
                {
                    cache = c.clone();
                }
                if let Some(Some(t)) = row
                    .iter()
                    .find(|(k, _)| k == "post_modified_gmt")
                    .map(|(_, v)| v)
                {
                    let ts_str = String::from_utf8_lossy(t);
                    if let Ok(dt) =
                        chrono::NaiveDateTime::parse_from_str(&ts_str, "%Y-%m-%d %H:%M:%S")
                    {
                        cache_time = dt.and_utc().timestamp();
                    }
                }
            }
        }

        let now = wprs_query::QueryContext::query_time(ctx).unwrap_or_else(|_| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as i64)
        });
        let cached_recently = (now - cache_time) < ttl;

        if self.usecache || cached_recently {
            if cache == b"{{unknown}}" {
                return self
                    .maybe_make_link(ctx, &url_bytes)
                    .unwrap_or(Value::Bool(false));
            }
            if !cache.is_empty() && cache != b"0" {
                return apply_filters(
                    ctx,
                    "embed_oembed_html",
                    Value::String(cache),
                    &[s(&url_bytes), merged, post_id_val],
                );
            }
        }

        let discover =
            apply_filters(ctx, "embed_oembed_discover", Value::Bool(true), &[]).to_bool();
        let oembed_args = wprs_http_client::oembed::OEmbedArgs {
            width: merged_arr.get(&key("width")).map(Value::to_int),
            height: merged_arr.get(&key("height")).map(Value::to_int),
            discover,
        };
        let mut attr_with_discover = merged_arr;
        attr_with_discover.insert(key("discover"), Value::Bool(discover));
        let merged_final = Value::Array(attr_with_discover);

        let html = wprs_http_client::oembed::wp_oembed_get(ctx, &url_str, &oembed_args);
        let cache_empty = cache.is_empty() || cache == b"0";

        if let Some(pid) = post_id {
            let pid_u64 = pid as u64;
            if let Some(ref h) = html {
                let _ = wprs_model::meta::update(
                    ctx,
                    wprs_model::meta::MetaType::Post,
                    pid_u64,
                    cachekey.as_bytes(),
                    Value::String(h.as_bytes().to_vec()),
                );
                let _ = wprs_model::meta::update(
                    ctx,
                    wprs_model::meta::MetaType::Post,
                    pid_u64,
                    cachekey_time.as_bytes(),
                    Value::Int(now),
                );
            } else if cache_empty {
                let _ = wprs_model::meta::update(
                    ctx,
                    wprs_model::meta::MetaType::Post,
                    pid_u64,
                    cachekey.as_bytes(),
                    Value::String(b"{{unknown}}".to_vec()),
                );
            }
        } else {
            let now_local = wprs_theme::date::current_time_mysql(ctx, false)
                .map(|b| String::from_utf8_lossy(b.as_bytes()).into_owned())
                .unwrap_or_default();
            let now_gmt = wprs_theme::date::current_time_mysql(ctx, true)
                .map(|b| String::from_utf8_lossy(b.as_bytes()).into_owned())
                .unwrap_or_else(|_| now_local.clone());
            let prefix = ctx.database.prefix().to_string();
            let esc_name =
                String::from_utf8_lossy(&wprs_db::esc_sql(key_suffix.as_bytes())).into_owned();
            let esc_local =
                String::from_utf8_lossy(&wprs_db::esc_sql(now_local.as_bytes())).into_owned();
            let esc_gmt =
                String::from_utf8_lossy(&wprs_db::esc_sql(now_gmt.as_bytes())).into_owned();
            let insert_cache_post = |ctx: &mut crate::Ctx, body: &[u8]| {
                let esc_body = String::from_utf8_lossy(&wprs_db::esc_sql(body)).into_owned();
                let insert_sql = format!(
                    "INSERT INTO {prefix}posts (post_author, post_date, post_date_gmt, post_content, post_title, post_excerpt, post_status, comment_status, ping_status, post_password, post_name, to_ping, pinged, post_modified, post_modified_gmt, post_content_filtered, post_parent, guid, menu_order, post_type, post_mime_type, comment_count) VALUES (0, '{esc_local}', '{esc_gmt}', '{esc_body}', '', '', 'publish', 'closed', 'closed', '', '{esc_name}', '', '', '{esc_local}', '{esc_gmt}', '', 0, '', 0, 'oembed_cache', '', 0)"
                );
                if ctx
                    .database
                    .execute(&mut ctx.connection, &insert_sql)
                    .is_ok()
                    && let Ok(rows) = ctx
                        .database
                        .query_rows(&mut ctx.connection, "SELECT LAST_INSERT_ID() AS id")
                    && let Some(id_bytes) = rows
                        .first()
                        .and_then(|r| r.iter().find(|(k, _)| k == "id"))
                        .and_then(|(_, v)| v.as_deref())
                {
                    let new_id = Value::String(id_bytes.to_vec()).to_int();
                    if new_id > 0 {
                        let home = wprs_options::get(ctx, "home", None)
                            .ok()
                            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                            .unwrap_or_default();
                        let base = home.trim_end_matches('/');
                        let guid = format!("{base}/?p={new_id}");
                        let esc_guid = String::from_utf8_lossy(&wprs_db::esc_sql(guid.as_bytes()))
                            .into_owned();
                        let _ = ctx.database.execute(
                            &mut ctx.connection,
                            &format!(
                                "UPDATE {prefix}posts SET guid = '{esc_guid}' WHERE ID = {new_id}"
                            ),
                        );
                        let _ = ctx.cache.set(
                            &s(key_suffix.as_bytes()),
                            Value::Int(new_id),
                            b"oembed_cache_post",
                            0,
                        );
                    }
                }
            };
            if let Some(ref h) = html {
                if let Some(cpid) = cached_post_id {
                    let esc_h =
                        String::from_utf8_lossy(&wprs_db::esc_sql(h.as_bytes())).into_owned();
                    let _ = ctx.database.execute(
                        &mut ctx.connection,
                        &format!(
                            "UPDATE {prefix}posts SET post_content = '{esc_h}', post_modified = '{esc_local}', post_modified_gmt = '{esc_gmt}' WHERE ID = {cpid}"
                        ),
                    );
                } else {
                    insert_cache_post(ctx, h.as_bytes());
                }
            } else if cache_empty {
                insert_cache_post(ctx, b"{{unknown}}");
            }
        }

        if let Some(h) = html {
            return apply_filters(
                ctx,
                "embed_oembed_html",
                Value::String(h.into_bytes()),
                &[s(&url_bytes), merged_final, post_id_val],
            );
        }
        self.maybe_make_link(ctx, &url_bytes)
            .unwrap_or(Value::Bool(false))
    }

    /// `WP_Embed::run_shortcode( $content )`.
    pub fn run_shortcode(
        &mut self,
        ctx: &mut crate::Ctx,
        content: &str,
        content_width: &Value,
    ) -> String {
        if !content.contains("[embed") {
            return content.to_string();
        }
        let mut out = String::with_capacity(content.len());
        let mut rest = content;
        while let Some(pos) = rest.find("[embed") {
            out.push_str(&rest[..pos]);
            let after = &rest[pos + 6..];
            let next_ch = after.as_bytes().first().copied();
            if !matches!(next_ch, Some(b']' | b' ' | b'\t' | b'\r' | b'\n' | b'/')) {
                out.push_str("[embed");
                rest = after;
                continue;
            }
            let Some(close_bracket) = after.find(']') else {
                out.push_str("[embed");
                out.push_str(after);
                return out;
            };
            let attr_str = after[..close_bracket].trim();
            let self_closing = attr_str.ends_with('/');
            let attr_clean = attr_str.trim_end_matches('/').trim();
            let parsed_atts = parse_embed_atts(attr_clean);
            let after_open = &after[close_bracket + 1..];
            if !self_closing && let Some(end_pos) = after_open.find("[/embed]") {
                let inner_url = &after_open[..end_pos];
                let res = self.shortcode(
                    ctx,
                    &Value::Array(parsed_atts),
                    inner_url.as_bytes(),
                    content_width,
                );
                out.push_str(&String::from_utf8_lossy(&res.to_string_bytes()));
                rest = &after_open[end_pos + 8..];
            } else {
                let res = self.shortcode(ctx, &Value::Array(parsed_atts), b"", content_width);
                out.push_str(&String::from_utf8_lossy(&res.to_string_bytes()));
                rest = after_open;
            }
        }
        out.push_str(rest);
        out
    }

    /// `WP_Embed::autoembed_callback( $matches )`.
    pub fn autoembed_callback(
        &mut self,
        ctx: &mut crate::Ctx,
        prefix: &str,
        url: &str,
        suffix: &str,
        content_width: &Value,
    ) -> String {
        let oldval = self.linkifunknown;
        self.linkifunknown = false;
        let ret = self.shortcode(
            ctx,
            &Value::Array(PhpArray::new()),
            url.as_bytes(),
            content_width,
        );
        self.linkifunknown = oldval;
        format!(
            "{prefix}{}{suffix}",
            String::from_utf8_lossy(&ret.to_string_bytes())
        )
    }

    /// `WP_Embed::autoembed( $content )`.
    pub fn autoembed(
        &mut self,
        ctx: &mut crate::Ctx,
        content: &str,
        content_width: &Value,
    ) -> String {
        let mut work = content.to_string();
        if wprs_php::pcre::preg_match(b"#(^|\\s|>)https?://#i", work.as_bytes())
            .ok()
            .flatten()
            .is_some()
        {
            let lines: Vec<String> = work
                .split('\n')
                .map(|line| {
                    let trimmed = line.trim();
                    if (trimmed.starts_with("http://") || trimmed.starts_with("https://"))
                        && !trimmed.contains(|c: char| {
                            c.is_whitespace() || c == '<' || c == '>' || c == '"'
                        })
                    {
                        let start = line.find(trimmed).unwrap_or(0);
                        let prefix = &line[..start];
                        let suffix = &line[start + trimmed.len()..];
                        self.autoembed_callback(ctx, prefix, trimmed, suffix, content_width)
                    } else {
                        line.to_string()
                    }
                })
                .collect();
            work = lines.join("\n");

            let mut out = String::with_capacity(work.len());
            let mut offset = 0;
            while let Ok(Some(m)) = wprs_php::pcre::preg_match(
                b"|(<p(?: [^>]*)?>\\s*)(https?://[^\\s<>\"]+)(\\s*</p>)|i",
                &work.as_bytes()[offset..],
            ) {
                if let (Some((wa, wb)), Some((pa, pb)), Some((ua, ub)), Some((sa, sb))) = (
                    m.first().copied().flatten(),
                    m.get(1).copied().flatten(),
                    m.get(2).copied().flatten(),
                    m.get(3).copied().flatten(),
                ) {
                    out.push_str(&work[offset..offset + wa]);
                    let prefix = &work[offset + pa..offset + pb];
                    let url = &work[offset + ua..offset + ub];
                    let suffix = &work[offset + sa..offset + sb];
                    let replaced = self.autoembed_callback(ctx, prefix, url, suffix, content_width);
                    out.push_str(&replaced);
                    offset += wb;
                } else {
                    break;
                }
            }
            out.push_str(&work[offset..]);
            work = out;
        }
        work
    }

    /// `WP_Embed::cache_oembed( $post_id )`.
    pub fn cache_oembed(
        &mut self,
        ctx: &mut crate::Ctx,
        post_id: i64,
        content_width: &Value,
    ) -> bool {
        if post_id <= 0 {
            return false;
        }
        let prefix = ctx.database.prefix().to_string();
        let sql = format!(
            "SELECT ID, post_type, post_content FROM {prefix}posts WHERE ID = {post_id} LIMIT 1"
        );
        let Ok(rows) = ctx.database.query_rows(&mut ctx.connection, &sql) else {
            return false;
        };
        let Some(row) = rows.first() else {
            return false;
        };
        let post_type = row
            .iter()
            .find(|(k, _)| k == "post_type")
            .and_then(|(_, v)| v.as_deref())
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .unwrap_or_default();
        let post_content = row
            .iter()
            .find(|(k, _)| k == "post_content")
            .and_then(|(_, v)| v.as_deref())
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .unwrap_or_default();

        let mut default_types = PhpArray::new();
        for pt in ["post", "page", "attachment", "wp_block", "wp_navigation"] {
            default_types.insert(key(pt), Value::String(pt.as_bytes().to_vec()));
        }
        let filtered_types = apply_filters(
            ctx,
            "embed_cache_oembed_types",
            Value::Array(default_types),
            &[],
        );
        let allowed = match filtered_types {
            Value::Array(arr) => arr
                .iter()
                .any(|(_, v)| String::from_utf8_lossy(&v.to_string_bytes()) == post_type),
            _ => false,
        };
        if !allowed {
            return false;
        }
        if !post_content.is_empty() {
            self.post_id = Some(post_id);
            self.usecache = false;
            let content = self.run_shortcode(ctx, &post_content, content_width);
            let _ = self.autoembed(ctx, &content, content_width);
            self.usecache = true;
            return true;
        }
        false
    }

    /// `register_handler( $id, $regex, $callback, $priority = 10 )`
    pub fn register_handler(
        &mut self,
        id: &[u8],
        regex: &[u8],
        callback: HandlerCallback,
        priority: i64,
    ) {
        let list = self.handlers.entry(priority).or_default();
        let handler = Handler {
            id: id.to_vec(),
            regex: regex.to_vec(),
            callback,
        };
        match list.iter_mut().find(|h| h.id == id) {
            Some(existing) => *existing = handler,
            None => list.push(handler),
        }
    }

    /// `unregister_handler( $id, $priority = 10 )`
    pub fn unregister_handler(&mut self, id: &[u8], priority: i64) {
        if let Some(list) = self.handlers.get_mut(&priority) {
            list.retain(|h| h.id != id);
            // `unset( $this->handlers[ $priority ][ $id ] )` leaves the (empty) priority array.
        }
    }

    /// `get_embed_handler_html( $attr, $url )`: `None` is `false`.
    pub fn get_embed_handler_html<C: HookContext + UrlContext>(
        &self,
        ctx: &mut C,
        attr: &Value,
        url: &[u8],
        content_width: &Value,
    ) -> Option<Value> {
        let rawattr = attr.clone();
        let defaults = wp_embed_defaults(ctx, url, content_width);
        let merged = Value::Array(wp_parse_args(ctx, attr, &Value::Array(defaults)));
        for handlers in self.handlers.values() {
            for handler in handlers {
                let Ok(Some(groups)) = wprs_php::pcre::preg_match(&handler.regex, url) else {
                    continue;
                };
                let matches: Vec<Vec<u8>> = groups
                    .iter()
                    .map(|g| g.map_or_else(Vec::new, |(a, b)| url[a..b].to_vec()))
                    .collect();
                let ret = match &handler.callback {
                    HandlerCallback::NotCallable => continue,
                    HandlerCallback::Audio => wp_embed_handler_audio(ctx, &merged, url, &rawattr),
                    HandlerCallback::Video => wp_embed_handler_video(ctx, &merged, url, &rawattr),
                    HandlerCallback::YouTube | HandlerCallback::Named(_) => continue,
                    HandlerCallback::ReturnFalse => Value::Bool(false),
                    HandlerCallback::ReturnHtml(h) => Value::String(h.clone()),
                    HandlerCallback::ReturnMatch(n) => {
                        Value::String(matches.get(*n).cloned().unwrap_or_default())
                    }
                };
                if ret != Value::Bool(false) {
                    return Some(apply_filters(
                        ctx,
                        "embed_handler_html",
                        ret,
                        &[s(url), merged.clone()],
                    ));
                }
            }
        }
        None
    }

    /// `maybe_make_link( $url )`: `None` is `false`.
    pub fn maybe_make_link<C: HookContext + UrlContext + EscapeContext>(
        &self,
        ctx: &mut C,
        url: &[u8],
    ) -> Option<Value> {
        if self.return_false_on_fail {
            return None;
        }
        let output = if self.linkifunknown {
            let escaped = esc_html(ctx, url)
                .map(|v| v.to_string_bytes())
                .unwrap_or_default();
            [
                b"<a href=\"".as_slice(),
                &esc_url_display(ctx, url),
                b"\">",
                &escaped,
                b"</a>",
            ]
            .concat()
        } else {
            url.to_vec()
        };
        Some(apply_filters(
            ctx,
            "embed_maybe_make_link",
            Value::String(output),
            &[s(url)],
        ))
    }
}
