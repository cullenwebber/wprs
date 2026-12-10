//! WP_oEmbed_Controller's embed and proxy endpoints, with
//! get_oembed_response_data, get_oembed_response_data_rich,
//! get_oembed_response_data_for_url, url_to_postid and the audio/video
//! embed handlers under WP_HTTP_BLOCK_EXTERNAL.
use crate::{
    Outcome, RestContext, RestError, RestErrorResponse, RestResponse, assoc, require_unhooked,
    text, unsupported,
};
use wprs_feeds::content;
use wprs_http_client::oembed::{OEmbedArgs, WpOEmbed};
use wprs_php::{Key, PhpArray, Value};
use wprs_query::Row;

pub(crate) const EMBED: &str = "/oembed/1.0/embed";
pub(crate) const PROXY: &str = "/oembed/1.0/proxy";

fn get<'a>(args: &'a PhpArray, name: &str) -> Option<&'a Value> {
    args.get(&Key::from_bytes(name.as_bytes().to_vec()))
}

pub(crate) fn missing_proxy_url(args: &PhpArray) -> bool {
    matches!(get(args, "url"), None | Some(Value::Null))
}

fn host(url: &[u8]) -> Option<Vec<u8>> {
    let Value::String(host) = wprs_formatting::url_parse::wp_parse_url(url, 1) else {
        return None;
    };
    if host.is_empty() || host == b"0" {
        return None;
    }
    let host = host.to_ascii_lowercase();
    // url_to_postid() compares hosts without a leading "www.".
    Some(
        host.strip_prefix(b"www.")
            .map(<[u8]>::to_vec)
            .unwrap_or(host),
    )
}

fn trim_slashes(value: &[u8]) -> &[u8] {
    let start = value.iter().position(|c| *c != b'/').unwrap_or(value.len());
    let end = value
        .iter()
        .rposition(|c| *c != b'/')
        .map_or(start, |i| i + 1);
    &value[start..end.max(start)]
}

/// url_to_postid( $url ) with plain permalinks and static front page support.
pub fn url_to_postid<C: RestContext>(ctx: &mut C, url: &[u8]) -> Result<i64, RestError> {
    let filtered =
        wprs_hooks::apply_filters(ctx, "url_to_postid", Value::String(url.to_vec()), &[])
            .to_string_bytes();
    let url = filtered.as_slice();
    let home = crate::string_of(wprs_options::get(ctx, "home", None)?, "home")?;
    if let Some(url_host) = host(url)
        && Some(url_host) != host(&home)
    {
        return Ok(0);
    }
    if let Some(groups) = wprs_php::pcre::preg_match(b"#[?&](p|page_id|attachment_id)=(\\d+)#", url)
        .map_err(|e| RestError::Unsupported(e.to_string()))?
        && let Some((a, b)) = groups.get(2).copied().flatten()
    {
        let id = Value::String(url[a..b].to_vec()).to_int().abs();
        if id != 0 {
            return Ok(id);
        }
    }
    let no_anchor = url.split(|b| *b == b'#').next().unwrap_or_default();
    let no_query = no_anchor.split(|b| *b == b'?').next().unwrap_or_default();
    let scheme = match wprs_formatting::url_parse::wp_parse_url(&home, 0) {
        Value::String(s) => s,
        _ => Vec::new(),
    };
    let mut normalized = if !scheme.is_empty() {
        if let Some(pos) = no_query.windows(3).position(|w| w == b"://")
            && no_query[..pos]
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
        {
            [scheme.as_slice(), &no_query[pos..]].concat()
        } else if no_query.starts_with(b"//") {
            [scheme.as_slice(), b":", no_query].concat()
        } else {
            no_query.to_vec()
        }
    } else {
        no_query.to_vec()
    };
    let home_has_www = home.windows(7).any(|w| w == b"://www.");
    let url_has_www = normalized.windows(7).any(|w| w == b"://www.");
    if home_has_www && !url_has_www {
        normalized = crate::url::replace_all(&normalized, b"://", b"://www.");
    }
    if !home_has_www {
        normalized = crate::url::replace_all(&normalized, b"://www.", b"://");
    }
    if trim_slashes(&normalized) == trim_slashes(&home)
        && wprs_options::get(ctx, "show_on_front", None)? == Value::String(b"page".to_vec())
    {
        let page_on_front = wprs_options::get(ctx, "page_on_front", None)?.to_int();
        if page_on_front != 0 && crate::posts::get_post(ctx, page_on_front)?.is_some() {
            return Ok(page_on_front);
        }
    }
    if !wprs_options::get(ctx, "permalink_structure", None)?.to_bool() {
        // Without rewrite rules nothing else matches.
        return Ok(0);
    }
    Ok(wprs_query::wp::url_to_postid_rewrite(
        ctx,
        &normalized,
        &home,
    )?)
}

/// Summary fields extracted from `get_oembed_response_data_for_url()` for local
/// `WP_Embed` / `core/embed` rendering.
pub struct ResponseData {
    pub title: Vec<u8>,
    pub html: Vec<u8>,
}

/// `get_oembed_response_data_for_url( $url, array( 'width' => $width ) )`:
/// returns `None` where it returns false (no local publicly viewable post).
pub fn response_data_for_url<C: RestContext + 'static>(
    ctx: &mut C,
    url: &[u8],
    width: i64,
) -> Result<Option<ResponseData>, RestError> {
    let Some(response) = oembed_response_data(ctx, url, width)? else {
        return Ok(None);
    };
    let Value::Array(fields) = response.data else {
        return Ok(None);
    };
    let title = match get(&fields, "title") {
        Some(Value::String(s)) => s.clone(),
        _ => Vec::new(),
    };
    let html = match get(&fields, "html") {
        Some(Value::String(s)) => s.clone(),
        _ => Vec::new(),
    };
    Ok(Some(ResponseData { title, html }))
}

fn php_to_json(v: &Value) -> serde_json::Value {
    match v {
        Value::Null => serde_json::Value::Null,
        Value::Bool(b) => serde_json::Value::Bool(*b),
        Value::Int(i) => serde_json::Value::Number((*i).into()),
        Value::Float(f) => serde_json::Number::from_f64(*f)
            .map_or(serde_json::Value::Null, serde_json::Value::Number),
        Value::String(s) => serde_json::Value::String(String::from_utf8_lossy(s).into_owned()),
        Value::Array(arr) => {
            let mut map = serde_json::Map::new();
            for (k, val) in arr.iter() {
                let key = match k {
                    Key::Int(i) => i.to_string(),
                    Key::String(s) => String::from_utf8_lossy(s).into_owned(),
                };
                map.insert(key, php_to_json(val));
            }
            serde_json::Value::Object(map)
        }
        Value::Object { class, .. } => serde_json::Value::String(class.clone()),
    }
}

/// `wp_filter_pre_oembed_result( $result, $url, $args )`.
pub fn wp_filter_pre_oembed_result<C: RestContext + wprs_http_client::HttpContext + 'static>(
    ctx: &mut C,
    url: &str,
    args: &OEmbedArgs,
) -> Result<Option<String>, RestError> {
    filter_pre_oembed_result(ctx, None, url, args)
}

/// `wp_filter_pre_oembed_result( $result, $url, $args )` preserving `$result` when `$url` is not local.
pub fn filter_pre_oembed_result<C: RestContext + wprs_http_client::HttpContext + 'static>(
    ctx: &mut C,
    result: Option<String>,
    url: &str,
    args: &OEmbedArgs,
) -> Result<Option<String>, RestError> {
    let Some(fields) =
        get_oembed_response_data_for_url(ctx, url.as_bytes(), args.width.unwrap_or(0))?
    else {
        return Ok(result);
    };
    let mut data = wprs_http_client::oembed::OEmbedData::new();
    for (k, v) in fields.iter() {
        let key = match k {
            Key::Int(i) => i.to_string(),
            Key::String(s) => String::from_utf8_lossy(s).into_owned(),
        };
        data.insert(key, php_to_json(v));
    }
    let client = WpOEmbed::new(ctx);
    Ok(client.data2html(ctx, &data, url))
}

/// wp_attachment_is( 'video', $post ).
fn is_video_attachment<C: RestContext>(
    ctx: &mut C,
    post: &Row,
    post_id: i64,
) -> Result<bool, RestError> {
    let file = wprs_theme::attachment::attached_file(ctx, post_id)
        .map_err(|e| RestError::Unsupported(e.to_string()))?
        .unwrap_or_default();
    if file.is_empty() || file == b"0" {
        return Ok(false);
    }
    let mime = content::field(post, "post_mime_type");
    if mime.starts_with(b"video/") {
        return Ok(true);
    }
    let ext = wprs_media::filename::extension(&file).to_ascii_lowercase();
    if ext.is_empty() {
        return Ok(false);
    }
    if mime != b"import" {
        return Ok(ext == b"video");
    }
    Ok(matches!(
        ext.as_slice(),
        b"mp4" | b"m4v" | b"webm" | b"ogv" | b"flv"
    ))
}

fn not_found() -> RestErrorResponse {
    RestErrorResponse {
        code: "oembed_invalid_url",
        message: "Not Found",
        status: 404,
    }
}

/// `get_oembed_response_data_rich( $data, $post, $width, $height )`.
pub fn get_oembed_response_data_rich<C: RestContext + 'static>(
    ctx: &mut C,
    mut data: PhpArray,
    post: &Row,
    width: i64,
    height: i64,
) -> Result<PhpArray, RestError> {
    let post_id = wprs_query::wp_query::post_id(post);
    let post_type = content::field(post, "post_type");
    let html = wprs_theme::page::post_embed_html_for(ctx, post, width, height)
        .map_err(|e| RestError::Unsupported(e.to_string()))?;
    data.insert(Key::from_bytes(b"width".to_vec()), Value::Int(width.abs()));
    data.insert(
        Key::from_bytes(b"height".to_vec()),
        Value::Int(height.abs()),
    );
    data.insert(Key::from_bytes(b"type".to_vec()), text(b"rich"));
    data.insert(Key::from_bytes(b"html".to_vec()), text(&html));

    let meta_thumb = wprs_query::cache::get_meta_single(
        ctx,
        wprs_query::cache::MetaGroup::Post,
        post_id,
        b"_thumbnail_id",
    )?
    .map_or(0, |v| Value::String(v).to_int());
    let mut thumbnail_id = (meta_thumb != 0).then_some(meta_thumb);
    if post_type == b"attachment" {
        if wprs_theme::attachment::wp_attachment_is_image(ctx, post_id)
            .map_err(|e| RestError::Unsupported(e.to_string()))?
        {
            thumbnail_id = Some(post_id);
        } else if is_video_attachment(ctx, post, post_id)? {
            thumbnail_id = (meta_thumb != 0).then_some(meta_thumb);
            data.insert(Key::from_bytes(b"type".to_vec()), text(b"video"));
        }
    }
    if let Some(thumb_id) = thumbnail_id.filter(|&id| id != 0)
        && let Some((src, tw, th)) = wprs_theme::attachment::wp_get_attachment_image_src_dims(
            ctx,
            thumb_id,
            (width, 0),
            None,
        )
        .map_err(|e| RestError::Unsupported(e.to_string()))?
    {
        data.insert(Key::from_bytes(b"thumbnail_url".to_vec()), text(&src));
        data.insert(Key::from_bytes(b"thumbnail_width".to_vec()), Value::Int(tw));
        data.insert(
            Key::from_bytes(b"thumbnail_height".to_vec()),
            Value::Int(th),
        );
    }
    Ok(data)
}

/// `get_oembed_response_data( $post, $width )` including the default `get_oembed_response_data_rich`
/// filter and `oembed_min_max_width` / `oembed_response_data` filters.
pub fn get_oembed_response_data<C: RestContext + 'static>(
    ctx: &mut C,
    post_id: i64,
    width: i64,
) -> Result<Option<PhpArray>, RestError> {
    for hook in [
        "is_post_embeddable",
        "rest_pre_serve_request",
        "has_post_thumbnail",
        "post_thumbnail_id",
    ] {
        require_unhooked(ctx, hook)?;
    }
    if post_id <= 0 {
        return Ok(None);
    }
    let Some(post) = crate::posts::get_post(ctx, post_id)? else {
        return Ok(None);
    };
    let post_type = content::field(&post, "post_type");
    if !matches!(post_type.as_slice(), b"post" | b"page" | b"attachment") {
        return Ok(None);
    }
    if wprs_query::wp_query::get_post_status(ctx, &post)? != b"publish" {
        return Ok(None);
    }
    let default_mm = assoc(vec![("min", Value::Int(200)), ("max", Value::Int(600))]);
    let mm = wprs_hooks::apply_filters(ctx, "oembed_min_max_width", default_mm, &[]);
    let (min_w, max_w) = match mm {
        Value::Array(ref a) => (
            get(a, "min").map_or(200, Value::to_int),
            get(a, "max").map_or(600, Value::to_int),
        ),
        _ => (200, 600),
    };
    let width = width.abs().clamp(min_w, max_w);
    let height = ((width as f64 / 16.0 * 9.0).ceil() as i64).max(200);
    let prefix = ctx.table_prefix();
    let blogname = crate::string_of(wprs_options::get(ctx, "blogname", None)?, "blogname")?;
    let home = crate::string_of(wprs_options::get(ctx, "home", None)?, "home")?;
    let title = content::get_the_title(ctx, &post)?;
    let author_id = Value::String(content::field(&post, "post_author")).to_int();
    let users = ctx.query_rows(&format!(
        "SELECT display_name, user_nicename FROM {prefix}users WHERE ID = {author_id}"
    ))?;
    let (author_name, author_url) = match users.into_iter().next() {
        Some(user) => {
            let nicename = content::field(&user, "user_nicename");
            let url = wprs_feeds::permalinks::get_author_posts_url(ctx, author_id, &nicename)?;
            (content::field(&user, "display_name"), url)
        }
        None => (blogname.clone(), home.clone()),
    };
    let mut base = PhpArray::new();
    for (k, v) in [
        ("version", text(b"1.0")),
        ("provider_name", text(&blogname)),
        ("provider_url", text(&home)),
        ("author_name", text(&author_name)),
        ("author_url", text(&author_url)),
        ("title", text(&title)),
        ("type", text(b"link")),
    ] {
        base.insert(Key::from_bytes(k.as_bytes().to_vec()), v);
    }
    let rich = get_oembed_response_data_rich(ctx, base, &post, width, height)?;
    let filtered = wprs_hooks::apply_filters(
        ctx,
        "oembed_response_data",
        Value::Array(rich.clone()),
        &[Value::Null, Value::Int(width), Value::Int(height)],
    );
    match filtered {
        Value::Array(a) => Ok(Some(a)),
        _ => Ok(Some(rich)),
    }
}

/// `get_oembed_response_data_for_url( $url, $args )`.
pub fn get_oembed_response_data_for_url<C: RestContext + 'static>(
    ctx: &mut C,
    url: &[u8],
    width: i64,
) -> Result<Option<PhpArray>, RestError> {
    let post_id = url_to_postid(ctx, url)?;
    let post_id = wprs_hooks::apply_filters(
        ctx,
        "oembed_request_post_id",
        Value::Int(post_id),
        &[Value::String(url.to_vec())],
    )
    .to_int();
    if post_id == 0 {
        return Ok(None);
    }
    get_oembed_response_data(ctx, post_id, width)
}

/// get_oembed_response_data_for_url / get_oembed_response_data with the
/// default get_oembed_response_data_rich filter.
fn oembed_response_data<C: RestContext + 'static>(
    ctx: &mut C,
    url: &[u8],
    width: i64,
) -> Result<Option<RestResponse>, RestError> {
    match get_oembed_response_data_for_url(ctx, url, width)? {
        Some(arr) => Ok(Some(RestResponse::new(Value::Array(arr)))),
        None => Ok(None),
    }
}

/// WP_oEmbed_Controller::get_item.
fn embed_response<C: RestContext + 'static>(ctx: &mut C, args: &PhpArray) -> Outcome {
    let url = match get(args, "url") {
        Some(Value::String(url)) => url.clone(),
        _ => return unsupported("non-string oEmbed URLs"),
    };
    let width = match get(args, "maxwidth") {
        Some(v) => wprs_php::absint(v).to_int(),
        None => 600,
    };
    match oembed_response_data(ctx, &url, width)? {
        Some(response) => Ok(Ok(response)),
        None => Ok(Err(not_found())),
    }
}

/// WP_oEmbed_Controller::get_proxy_item.
fn proxy_response<C: RestContext + 'static>(ctx: &mut C, args: &PhpArray) -> Outcome {
    for hook in [
        "embed_handler_html",
        "wp_embed_handler_audio",
        "wp_embed_handler_video",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let raw_url = match get(args, "url") {
        Some(Value::String(url)) => url.clone(),
        _ => return unsupported("non-string oEmbed URLs"),
    };
    let sanitized = wprs_formatting::url::sanitize_url(ctx, Value::String(raw_url), Value::Null)
        .map_err(|error| RestError::Unsupported(error.to_string()))?;
    let url = crate::string_of(sanitized, "oEmbed proxy URL")?;
    let width = match get(args, "maxwidth") {
        Some(v) => wprs_php::absint(v).to_int(),
        None => 600,
    };
    let discover = match get(args, "discover") {
        Some(v) => crate::params::boolean(v).unwrap_or(true),
        None => true,
    };
    let format = match get(args, "format") {
        Some(Value::String(f)) => f.clone(),
        _ => b"json".to_vec(),
    };
    let mut cache_args = PhpArray::new();
    cache_args.insert(Key::from_bytes(b"format".to_vec()), Value::String(format));
    cache_args.insert(Key::from_bytes(b"maxwidth".to_vec()), Value::Int(width));
    cache_args.insert(Key::from_bytes(b"discover".to_vec()), Value::Bool(discover));
    let permalinks = wprs_options::get(ctx, "permalink_structure", None)?.to_bool();
    for (k, v) in args.iter() {
        let Key::String(name) = k else {
            cache_args.insert(k.clone(), v.clone());
            continue;
        };
        match name.as_slice() {
            b"_wpnonce" => continue,
            b"rest_route" if !permalinks => continue,
            b"url" => {
                cache_args.insert(k.clone(), Value::String(url.clone()));
            }
            b"format" => {
                cache_args.insert(k.clone(), v.clone());
            }
            b"maxwidth" => {
                cache_args.insert(k.clone(), Value::Int(width));
            }
            b"maxheight" => {
                cache_args.insert(k.clone(), wprs_php::absint(v));
            }
            b"discover" => {
                cache_args.insert(k.clone(), Value::Bool(discover));
            }
            _ => {
                cache_args.insert(k.clone(), v.clone());
            }
        }
    }
    let serialized = wprs_php::storage::php_serialize(&Value::Array(cache_args))
        .map_err(|e| RestError::Unsupported(format!("{e:?}")))?;
    let cache_key = format!("oembed_{}", wprs_php::functions::md5_hex(&serialized));
    let cached = wprs_options::transients::get(ctx, &cache_key)?;
    if cached.to_bool() {
        let data = match cached {
            Value::Array(ref a)
                if a.get(&Key::from_bytes(b"__php_class".to_vec())).is_some()
                    && a.get(&Key::from_bytes(b"__php_properties".to_vec()))
                        .is_some() =>
            {
                a.get(&Key::from_bytes(b"__php_properties".to_vec()))
                    .cloned()
                    .unwrap_or(cached)
            }
            other => other,
        };
        return Ok(Ok(RestResponse::new(data)));
    }
    if let Some(response) = oembed_response_data(ctx, &url, width)? {
        return Ok(Ok(response));
    }
    proxy_remote(ctx, args, &url, width)
}

fn json_to_php(v: &serde_json::Value) -> Value {
    match v {
        serde_json::Value::Null => Value::Null,
        serde_json::Value::Bool(b) => Value::Bool(*b),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Value::Int(i)
            } else if let Some(f) = n.as_f64() {
                Value::Float(f)
            } else {
                Value::String(n.to_string().into_bytes())
            }
        }
        serde_json::Value::String(s) => Value::String(s.as_bytes().to_vec()),
        serde_json::Value::Array(arr) => {
            let mut out = PhpArray::new();
            for (idx, item) in arr.iter().enumerate() {
                out.insert(Key::Int(idx as i64), json_to_php(item));
            }
            Value::Array(out)
        }
        serde_json::Value::Object(map) => {
            let mut out = PhpArray::new();
            for (k, val) in map {
                out.insert(Key::String(k.as_bytes().to_vec()), json_to_php(val));
            }
            Value::Array(out)
        }
    }
}

fn proxy_remote<C: RestContext + 'static>(
    ctx: &mut C,
    args: &PhpArray,
    url: &[u8],
    width: i64,
) -> Outcome {
    let url_str = String::from_utf8_lossy(url).into_owned();
    let maxheight = get(args, "maxheight").map(|v| wprs_php::absint(v).to_int());
    let discover = get(args, "discover")
        .and_then(crate::params::boolean)
        .unwrap_or(true);
    let oembed_args = OEmbedArgs {
        width: Some(width),
        height: maxheight,
        discover,
    };
    let client = WpOEmbed::new(ctx);
    let Some(mut data) = client.get_data(ctx, &url_str, &oembed_args) else {
        return Ok(Err(RestErrorResponse {
            code: "oembed_invalid_url",
            message: "Not Found",
            status: 404,
        }));
    };
    let html_raw = match client.data2html(ctx, &data, &url_str) {
        Some(h) => Value::String(h.into_bytes()),
        None => Value::Bool(false),
    };
    let mut filter_args = args.clone();
    filter_args.remove(&Key::from_bytes(b"url".to_vec()));
    let html_filtered = wprs_hooks::apply_filters(
        ctx,
        "oembed_result",
        html_raw,
        &[
            Value::String(url.to_vec()),
            Value::Array(filter_args.clone()),
        ],
    );
    let html_val = match html_filtered {
        Value::String(s) => serde_json::Value::String(String::from_utf8_lossy(&s).into_owned()),
        Value::Bool(b) => serde_json::Value::Bool(b),
        _ => serde_json::Value::Bool(false),
    };
    data.insert("html".to_string(), html_val);

    let mut out = PhpArray::new();
    for (k, v) in &data {
        out.insert(Key::String(k.as_bytes().to_vec()), json_to_php(v));
    }

    let mut cache_args = args.clone();
    cache_args.remove(&Key::from_bytes(b"_wpnonce".to_vec()));
    let serialized = wprs_php::php_serialize(&Value::Array(cache_args))
        .map_err(|e| RestError::Unsupported(e.to_string()))?;
    let cache_key = format!("oembed_{}", wprs_php::functions::md5_hex(&serialized));
    let ttl = wprs_hooks::apply_filters(
        ctx,
        "rest_oembed_ttl",
        Value::Int(86_400),
        &[Value::String(url.to_vec()), Value::Array(filter_args)],
    )
    .to_int();
    wprs_options::transients::set(ctx, &cache_key, Value::Array(out.clone()), &Value::Int(ttl))?;

    Ok(Ok(RestResponse::new(Value::Array(out))))
}

/// `WP_oEmbed_Controller` (`wp-includes/class-wp-oembed-controller.php`).
#[derive(Debug, Default, Clone, Copy)]
pub struct WpOEmbedController;

impl WpOEmbedController {
    pub fn new() -> Self {
        Self
    }

    /// `WP_oEmbed_Controller::register_routes()`: returns route definitions for `/oembed/1.0/embed` and `/oembed/1.0/proxy`.
    pub fn register_routes<C: RestContext>(&self, ctx: &mut C) -> PhpArray {
        let maxwidth =
            wprs_hooks::apply_filters(ctx, "oembed_default_width", Value::Int(600), &[]).to_int();
        let mut embed_args = PhpArray::new();
        embed_args.insert(
            Key::from_bytes(b"url".to_vec()),
            assoc(vec![
                ("required", Value::Bool(true)),
                ("type", text(b"string")),
                ("format", text(b"uri")),
            ]),
        );
        embed_args.insert(
            Key::from_bytes(b"format".to_vec()),
            assoc(vec![
                ("default", text(b"json")),
                ("sanitize_callback", text(b"wp_oembed_ensure_format")),
            ]),
        );
        embed_args.insert(
            Key::from_bytes(b"maxwidth".to_vec()),
            assoc(vec![
                ("default", Value::Int(maxwidth)),
                ("sanitize_callback", text(b"absint")),
            ]),
        );

        let mut proxy_enum = PhpArray::new();
        proxy_enum.insert(Key::Int(0), text(b"json"));
        proxy_enum.insert(Key::Int(1), text(b"xml"));

        let mut proxy_args = PhpArray::new();
        proxy_args.insert(
            Key::from_bytes(b"url".to_vec()),
            assoc(vec![
                ("required", Value::Bool(true)),
                ("type", text(b"string")),
                ("format", text(b"uri")),
            ]),
        );
        proxy_args.insert(
            Key::from_bytes(b"format".to_vec()),
            assoc(vec![
                ("type", text(b"string")),
                ("default", text(b"json")),
                ("enum", Value::Array(proxy_enum)),
            ]),
        );
        proxy_args.insert(
            Key::from_bytes(b"maxwidth".to_vec()),
            assoc(vec![
                ("type", text(b"integer")),
                ("default", Value::Int(maxwidth)),
                ("sanitize_callback", text(b"absint")),
            ]),
        );
        proxy_args.insert(
            Key::from_bytes(b"maxheight".to_vec()),
            assoc(vec![
                ("type", text(b"integer")),
                ("sanitize_callback", text(b"absint")),
            ]),
        );
        proxy_args.insert(
            Key::from_bytes(b"discover".to_vec()),
            assoc(vec![
                ("type", text(b"boolean")),
                ("default", Value::Bool(true)),
            ]),
        );

        let mut routes = PhpArray::new();
        routes.insert(
            Key::from_bytes(EMBED.as_bytes().to_vec()),
            assoc(vec![
                ("methods", text(b"GET")),
                ("args", Value::Array(embed_args)),
            ]),
        );
        routes.insert(
            Key::from_bytes(PROXY.as_bytes().to_vec()),
            assoc(vec![
                ("methods", text(b"GET")),
                ("args", Value::Array(proxy_args)),
            ]),
        );
        routes
    }

    /// `WP_oEmbed_Controller::get_item( $request )`.
    pub fn get_item<C: RestContext + 'static>(
        &self,
        ctx: &mut C,
        request: &PhpArray,
    ) -> Result<Result<Value, (&'static str, u16)>, RestError> {
        match embed_response(ctx, request)? {
            Ok(resp) => Ok(Ok(resp.data)),
            Err(e) => Ok(Err((e.code, e.status))),
        }
    }

    /// `WP_oEmbed_Controller::get_proxy_item_permissions_check()`.
    pub fn get_proxy_item_permissions_check<C: RestContext>(
        &self,
        ctx: &mut C,
    ) -> Result<Result<(), (&'static str, u16)>, RestError> {
        if crate::can(ctx, b"edit_posts", &[])? {
            return Ok(Ok(()));
        }
        Ok(Err(("rest_forbidden", crate::auth_required_code(ctx))))
    }

    /// `WP_oEmbed_Controller::get_proxy_item( $request )`.
    pub fn get_proxy_item<C: RestContext + 'static>(
        &self,
        ctx: &mut C,
        request: &PhpArray,
    ) -> Result<Result<Value, (&'static str, u16)>, RestError> {
        match proxy_response(ctx, request)? {
            Ok(resp) => Ok(Ok(resp.data)),
            Err(e) => Ok(Err((e.code, e.status))),
        }
    }
}

/// esc_html() and then SimpleXMLElement::addChild()'s text: the escaped
/// value's predefined and numeric entities are decoded into the text node,
/// which asXML() escapes again (`&`, `<`, `>`).
fn xml_text<C: RestContext>(ctx: &mut C, value: &[u8]) -> Result<Vec<u8>, RestError> {
    let escaped = match wprs_formatting::escaping::esc_html(ctx, value) {
        Ok(Value::String(s)) => s,
        Ok(_) => return unsupported("non-string esc_html"),
        Err(e) => return unsupported(e.to_string()),
    };
    let mut decoded = Vec::new();
    let mut i = 0;
    while i < escaped.len() {
        if escaped[i] == b'&'
            && let Some(end) = escaped[i..].iter().position(|b| *b == b';')
        {
            let entity = &escaped[i + 1..i + end];
            let ch = match entity {
                b"amp" => Some('&'),
                b"lt" => Some('<'),
                b"gt" => Some('>'),
                b"quot" => Some('"'),
                b"apos" => Some('\''),
                _ if entity.first() == Some(&b'#') => {
                    let digits = std::str::from_utf8(&entity[1..]).unwrap_or("");
                    let code = match digits.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok(),
                        None => digits.parse::<u32>().ok(),
                    };
                    code.and_then(char::from_u32)
                }
                _ => return unsupported("oEmbed XML values with named HTML entities"),
            };
            if let Some(ch) = ch {
                let mut buf = [0u8; 4];
                decoded.extend(ch.encode_utf8(&mut buf).as_bytes());
                i += end + 1;
                continue;
            }
        }
        decoded.push(escaped[i]);
        i += 1;
    }
    let mut out = Vec::new();
    for b in decoded {
        match b {
            b'&' => out.extend(b"&amp;"),
            b'<' => out.extend(b"&lt;"),
            b'>' => out.extend(b"&gt;"),
            other => out.push(other),
        }
    }
    Ok(out)
}

fn xml_children<C: RestContext>(
    ctx: &mut C,
    data: &PhpArray,
    out: &mut Vec<u8>,
) -> Result<(), RestError> {
    for (key, value) in data.iter() {
        let name = match key {
            Key::Int(_) => b"oembed".to_vec(),
            Key::String(s) if Value::String(s.clone()).numeric_value().is_some() => {
                b"oembed".to_vec()
            }
            Key::String(s) => s.clone(),
        };
        if !name
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
        {
            return unsupported("oEmbed XML element names");
        }
        out.push(b'<');
        out.extend(&name);
        match value {
            Value::Array(items) => {
                out.push(b'>');
                xml_children(ctx, items, out)?;
            }
            other => {
                let text_value = match other {
                    Value::String(s) => s.clone(),
                    Value::Int(n) => n.to_string().into_bytes(),
                    Value::Bool(true) => b"1".to_vec(),
                    Value::Bool(false) | Value::Null => Vec::new(),
                    _ => return unsupported("oEmbed XML values of other types"),
                };
                let text_value = xml_text(ctx, &text_value)?;
                if text_value.is_empty() {
                    out.extend(b"/>");
                    continue;
                }
                out.push(b'>');
                out.extend(text_value);
            }
        }
        out.extend(b"</");
        out.extend(&name);
        out.push(b'>');
    }
    Ok(())
}

/// _oembed_create_xml( $data ): SimpleXMLElement's asXML() output.
pub(crate) fn create_xml<C: RestContext>(ctx: &mut C, data: &Value) -> Result<Vec<u8>, RestError> {
    let Value::Array(data) = data else {
        return unsupported("oEmbed XML for non-array data");
    };
    if data.is_empty() {
        return unsupported("oEmbed XML for empty data (501)");
    }
    let mut out = b"<?xml version=\"1.0\"?>\n<oembed>".to_vec();
    xml_children(ctx, data, &mut out)?;
    out.extend(b"</oembed>\n");
    Ok(out)
}

/// `_oembed_create_xml( $data )` returning `None` (PHP `false`) for non-array or empty input.
pub fn oembed_create_xml<C: RestContext>(
    ctx: &mut C,
    data: &Value,
) -> Result<Option<Vec<u8>>, RestError> {
    let Value::Array(arr) = data else {
        return Ok(None);
    };
    if arr.is_empty() {
        return Ok(None);
    }
    Ok(Some(create_xml(ctx, data)?))
}

/// Result of `_oembed_rest_pre_serve_request()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OEmbedPreServe {
    pub served: bool,
    pub content_type: Option<String>,
    pub body: Option<Vec<u8>>,
}

/// `_oembed_rest_pre_serve_request( $served, $result, $request, $server )`.
pub fn rest_pre_serve_request<C: RestContext>(
    ctx: &mut C,
    served: bool,
    data: &Value,
    route: &str,
    method: &str,
    format: Option<&str>,
) -> Result<OEmbedPreServe, RestError> {
    if route != EMBED || method != "GET" {
        return Ok(OEmbedPreServe {
            served,
            content_type: None,
            body: None,
        });
    }
    if format != Some("xml") {
        return Ok(OEmbedPreServe {
            served,
            content_type: None,
            body: None,
        });
    }
    let Some(xml) = oembed_create_xml(ctx, data)? else {
        return Ok(OEmbedPreServe {
            served: false,
            content_type: None,
            body: None,
        });
    };
    let charset = crate::string_of(
        wprs_options::get(ctx, "blog_charset", None)?,
        "blog_charset",
    )?;
    let content_type = format!("text/xml; charset={}", String::from_utf8_lossy(&charset));
    Ok(OEmbedPreServe {
        served: true,
        content_type: Some(content_type),
        body: Some(xml),
    })
}

/// This module's REST handlers (see `crate::handlers`).
pub(crate) fn handlers<C: RestContext + 'static>() -> Vec<crate::handlers::Handler<C>> {
    use crate::handlers::{Handler, READABLE};
    vec![
        Handler::new(EMBED, READABLE, |ctx, c| embed_response(ctx, c.args)),
        // get_oembed_response_data_for_url returns JSON data even for format=xml.
        Handler::new(PROXY, READABLE, |ctx, c| proxy_response(ctx, c.args)),
    ]
}

/// The argument check of each endpoint: `url` is required.
pub(crate) fn validators<C: RestContext>() -> Vec<crate::handlers::Validator<C>> {
    use crate::handlers::{READABLE, Validator, missing_params_response};
    vec![
        Validator::new(EMBED, READABLE, |_, v| {
            Ok(get(v.args, "url")
                .is_none()
                .then(|| missing_params_response(&["url"])))
        }),
        Validator::new(PROXY, READABLE, |_, v| {
            Ok(missing_proxy_url(v.args).then(|| missing_params_response(&["url"])))
        }),
    ]
}

/// The permission_callback of each endpoint.
pub(crate) fn permissions<C: RestContext>() -> Vec<crate::handlers::Permission<C>> {
    use crate::handlers::{Permission, READABLE};
    vec![
        // WP_oEmbed_Controller: permission_callback __return_true.
        Permission::new(EMBED, READABLE, |_, _| Ok(Ok(()))),
        Permission::new(PROXY, READABLE, |ctx, _| {
            if crate::can(ctx, b"edit_posts", &[])? {
                return Ok(Ok(()));
            }
            Ok(Err(RestErrorResponse {
                code: "rest_forbidden",
                message: "Sorry, you are not allowed to make proxied oEmbed requests.",
                status: crate::auth_required_code(ctx),
            }))
        }),
    ]
}
