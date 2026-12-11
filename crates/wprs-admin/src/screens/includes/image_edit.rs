//! wp-admin/includes/image-edit.php and the admin-ajax.php image editor
//! actions (`GET imgedit-preview` / `wp_ajax_imgedit_preview`,
//! `POST image-editor` / `wp_ajax_image_editor`,
//! `POST crop-image` / `wp_ajax_crop_image`).
use super::media_ajax::verify_nonce;
use super::page::{Admin, lossy, nonce, option, option_bytes};
use super::{Result, require_unhooked, unsupported};
use crate::{Ctx, login};
use serde_json::{Map, Value as Json, json};
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use wprs_auth::cookie::AuthContext as _;
use wprs_feeds::Response;
use wprs_media::editor::{Crop, Editor, Saved, SubSize};
use wprs_php::{Key, PhpArray, Value};
use wprs_query::{QueryContext as _, Row};
use wprs_rest::RestContext as _;

fn key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}

fn can(ctx: &mut Ctx, cap: &str, args: &[Value]) -> Result<bool> {
    wprs_auth::capabilities::current_user_can(ctx, cap.as_bytes(), args).map_err(|e| e.to_string())
}

fn field(row: &Row, name: &str) -> Vec<u8> {
    row.iter()
        .find(|(n, _)| n == name)
        .and_then(|(_, v)| v.clone())
        .unwrap_or_default()
}

fn meta(ctx: &mut Ctx, id: i64, name: &str) -> Result<Option<Value>> {
    let p = ctx.table_prefix();
    let rows = ctx
        .query_column(&format!(
            "SELECT meta_value FROM {p}postmeta WHERE post_id = {id} AND meta_key = '{name}' ORDER BY meta_id LIMIT 1"
        ))
        .map_err(|e| e.to_string())?;
    Ok(rows.first().map(|v| wprs_php::storage::decode_stored(v)))
}

fn rand_range(min: u64, max: u64) -> u64 {
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u64(min);
    hasher.write_u64(max);
    let span = max - min + 1;
    min + (hasher.finish() % span)
}

/// _image_get_preview_ratio( $w, $h ).
pub(crate) fn preview_ratio(w: i64, h: i64) -> f64 {
    let max = w.max(h);
    if max > 600 { 600.0 / max as f64 } else { 1.0 }
}

/// Format a PHP float/int value the way PHP `echo` does (precision 14).
fn php_float_string(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        return format!("{}", v as i64);
    }
    let s = format!("{v:.14}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    s.to_string()
}

/// Parse application/x-www-form-urlencoded flat key=value pairs.
fn parse_flat_form(bytes: &[u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut out = Vec::new();
    for pair in bytes.split(|c| *c == b'&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.iter().position(|c| *c == b'=') {
            Some(at) => (&pair[..at], &pair[at + 1..]),
            None => (pair, &b""[..]),
        };
        out.push((
            wprs_php::functions::urldecode(k),
            wprs_php::functions::urldecode(v),
        ));
    }
    out
}

fn last_val(pairs: &[(Vec<u8>, Vec<u8>)], name: &str) -> Option<Vec<u8>> {
    pairs
        .iter()
        .rev()
        .find(|(k, _)| k == name.as_bytes())
        .map(|(_, v)| v.clone())
}

/// admin-ajax.php for `imgedit-preview` (GET) and `image-editor` (POST).
/// Returns `Ok(None)` for all other actions.
pub(crate) fn serve(ctx: &mut Ctx, query: &str) -> Result<Option<Response>> {
    if !matches!(ctx.method.as_str(), "GET" | "POST") {
        return Ok(None);
    }
    let get_pairs = parse_flat_form(query.as_bytes());
    let post_pairs = if ctx.method == "POST" {
        let body = ctx.rest_body.0.clone();
        if !body.is_empty() {
            let content_type = ctx.rest_body.1.clone().unwrap_or_default();
            let form_type = content_type.split(|b| *b == b';').next().is_some_and(|t| {
                t.trim_ascii()
                    .eq_ignore_ascii_case(b"application/x-www-form-urlencoded")
            });
            if !form_type {
                return Ok(None);
            }
        }
        parse_flat_form(&body)
    } else {
        Vec::new()
    };

    let get_action = last_val(&get_pairs, "action");
    let post_action = last_val(&post_pairs, "action");
    // $_REQUEST['action'] (request_order "GP"): POST overrides GET.
    let req_action = post_action.as_deref().or(get_action.as_deref());

    let is_preview = req_action == Some(b"imgedit-preview");
    let is_editor = req_action == Some(b"image-editor");
    let is_crop = req_action == Some(b"crop-image");
    if !is_preview && !is_editor && !is_crop {
        return Ok(None);
    }

    if let Some(constant) = ctx.unported_login_constant {
        return Err(format!("admin-ajax.php with {constant}"));
    }
    match option(ctx, "siteurl")? {
        Value::String(url) if url.starts_with(b"http://") || url.starts_with(b"https://") => (),
        _ => return unsupported("admin-ajax.php for non-HTTP(S) site URLs"),
    }
    for hook in [
        "determine_current_user",
        "nocache_headers",
        "admin_init",
        "wp_ajax_imgedit-preview",
        "wp_ajax_image-editor",
        "check_ajax_referer",
        "image_edit_thumbnails_separately",
        "wp_image_editor_before_change",
        "image_edit_before_change",
        "image_editor_save_pre",
        "wp_save_image_editor_file",
        "wp_save_image_file",
        "load_image_to_edit_filesystempath",
        "load_image_to_edit_attachmenturl",
        "load_image_to_edit_path",
        "wp_image_editors",
        "image_editor_output_format",
        "wp_editor_set_quality",
        "jpeg_quality",
        "get_attached_file",
        "update_attached_file",
        "wp_get_attachment_metadata",
        "wp_update_attachment_metadata",
        "intermediate_image_sizes",
        "intermediate_image_sizes_advanced",
    ] {
        require_unhooked(ctx, hook)?;
    }

    // do_action( 'admin_init' ).
    let mut admin = Admin::new(ctx, "admin-ajax.php")?;
    super::screens::admin_init(ctx, &mut admin)?;

    let charset = lossy(&option_bytes(ctx, "blog_charset")?);
    let mut headers: Vec<(String, String)> = vec![
        ("X-Robots-Tag".into(), "noindex".into()),
        ("X-Content-Type-Options".into(), "nosniff".into()),
        ("Expires".into(), "Wed, 11 Jan 1984 05:00:00 GMT".into()),
        (
            "Cache-Control".into(),
            "no-cache, must-revalidate, max-age=0, no-store, private".into(),
        ),
        ("X-Frame-Options".into(), "SAMEORIGIN".into()),
        (
            "Referrer-Policy".into(),
            "strict-origin-when-cross-origin".into(),
        ),
    ];

    // $_REQUEST: POST overrides GET.
    let mut request = get_pairs.clone();
    request.extend(post_pairs.iter().cloned());

    // admin-ajax.php only registers $core_actions_get when !empty($_GET['action'])
    // and $core_actions_post when !empty($_POST['action']).
    if is_preview {
        if get_action.as_deref() != Some(b"imgedit-preview") {
            headers.insert(
                0,
                (
                    "Content-Type".into(),
                    format!("text/html; charset={charset}"),
                ),
            );
            return Ok(Some(Response {
                status: 400,
                headers,
                body: b"0".to_vec(),
            }));
        }
        return Ok(Some(ajax_imgedit_preview(
            ctx, &get_pairs, &request, &charset, headers,
        )?));
    }

    // is_editor or is_crop
    if is_crop {
        if post_action.as_deref() != Some(b"crop-image") {
            headers.insert(
                0,
                (
                    "Content-Type".into(),
                    format!("text/html; charset={charset}"),
                ),
            );
            return Ok(Some(Response {
                status: 400,
                headers,
                body: b"0".to_vec(),
            }));
        }
        return Ok(Some(ajax_crop_image(
            ctx,
            &post_pairs,
            &request,
            &charset,
            headers,
        )?));
    }

    if post_action.as_deref() != Some(b"image-editor") {
        headers.insert(
            0,
            (
                "Content-Type".into(),
                format!("text/html; charset={charset}"),
            ),
        );
        return Ok(Some(Response {
            status: 400,
            headers,
            body: b"0".to_vec(),
        }));
    }
    Ok(Some(ajax_image_editor(
        ctx,
        &post_pairs,
        &request,
        &charset,
        headers,
    )?))
}

fn die_text(
    mut headers: Vec<(String, String)>,
    charset: &str,
    status: u16,
    body: &[u8],
) -> Response {
    headers.insert(
        0,
        (
            "Content-Type".into(),
            format!("text/html; charset={charset}"),
        ),
    );
    Response {
        status,
        headers,
        body: body.to_vec(),
    }
}

fn send_json(mut headers: Vec<(String, String)>, charset: &str, value: &Json) -> Result<Response> {
    headers.insert(
        0,
        (
            "Content-Type".into(),
            format!("application/json; charset={charset}"),
        ),
    );
    let body = wprs_php::functions::json_encode_decoded(value)
        .ok_or_else(|| "image-editor JSON encoding failed".to_string())?;
    Ok(Response {
        status: 200,
        headers,
        body: body.into_bytes(),
    })
}

/// wp_ajax_imgedit_preview().
fn ajax_imgedit_preview(
    ctx: &mut Ctx,
    get: &[(Vec<u8>, Vec<u8>)],
    request: &[(Vec<u8>, Vec<u8>)],
    charset: &str,
    mut headers: Vec<(String, String)>,
) -> Result<Response> {
    let post_id = last_val(get, "postid").map_or(0, |v| Value::String(v).to_int());
    if post_id == 0 || !can(ctx, "edit_post", &[Value::Int(post_id)])? {
        return Ok(die_text(headers, charset, 200, b"-1"));
    }
    let sent = last_val(request, "_ajax_nonce")
        .or_else(|| last_val(request, "_wpnonce"))
        .unwrap_or_default();
    if !verify_nonce(ctx, &sent, &format!("image_editor-{post_id}"))? {
        return Ok(die_text(headers, charset, 403, b"-1"));
    }
    let history = last_val(request, "history");
    match stream_preview_image(ctx, post_id, history.as_deref())? {
        Some((mime, bytes)) => {
            headers.insert(0, ("Content-Type".into(), mime.to_string()));
            Ok(Response {
                status: 200,
                headers,
                body: bytes,
            })
        }
        None => Ok(die_text(headers, charset, 200, b"-1")),
    }
}

/// wp_ajax_image_editor().
fn ajax_image_editor(
    ctx: &mut Ctx,
    post: &[(Vec<u8>, Vec<u8>)],
    request: &[(Vec<u8>, Vec<u8>)],
    charset: &str,
    headers: Vec<(String, String)>,
) -> Result<Response> {
    let attachment_id = last_val(post, "postid").map_or(0, |v| Value::String(v).to_int());
    if attachment_id == 0 || !can(ctx, "edit_post", &[Value::Int(attachment_id)])? {
        return Ok(die_text(headers, charset, 200, b"-1"));
    }
    let sent = last_val(request, "_ajax_nonce")
        .or_else(|| last_val(request, "_wpnonce"))
        .unwrap_or_default();
    if !verify_nonce(ctx, &sent, &format!("image_editor-{attachment_id}"))? {
        return Ok(die_text(headers, charset, 403, b"-1"));
    }

    let do_action = last_val(post, "do").unwrap_or_default();
    let msg: Option<ImageEditMessage> = match do_action.as_slice() {
        b"save" => {
            let m = wp_save_image(ctx, attachment_id, request)?;
            let is_err = m.error.is_some();
            let data = m.to_json();
            return send_json(headers, charset, &json!({"success": !is_err, "data": data}));
        }
        b"scale" => Some(wp_save_image(ctx, attachment_id, request)?),
        b"restore" => Some(wp_restore_image(ctx, attachment_id)?),
        _ => None,
    };

    match wp_image_editor_html(ctx, attachment_id, msg.as_ref())? {
        Ok(html) => {
            let is_err = msg.as_ref().is_some_and(|m| m.error.is_some());
            let message_json = match &msg {
                Some(m) => m.to_json(),
                None => Json::Bool(false),
            };
            send_json(
                headers,
                charset,
                &json!({
                    "success": !is_err,
                    "data": {
                        "message": message_json,
                        "html": html,
                    }
                }),
            )
        }
        Err(die_msg) => Ok(die_text(headers, charset, 200, die_msg.as_bytes())),
    }
}

/// The `stdClass` returned by `wp_save_image()` and `wp_restore_image()`.
#[derive(Debug, Default)]
struct ImageEditMessage {
    error: Option<String>,
    fw: Option<i64>,
    fh: Option<i64>,
    thumbnail: Option<String>,
    msg: Option<String>,
}

impl ImageEditMessage {
    fn err(text: &str) -> Self {
        Self {
            error: Some(text.to_string()),
            ..Self::default()
        }
    }

    fn to_json(&self) -> Json {
        let mut map = Map::new();
        if let Some(error) = &self.error {
            map.insert("error".into(), Json::String(error.clone()));
        }
        if let Some(fw) = self.fw {
            map.insert("fw".into(), json!(fw));
        }
        if let Some(fh) = self.fh {
            map.insert("fh".into(), json!(fh));
        }
        if let Some(thumbnail) = &self.thumbnail {
            map.insert("thumbnail".into(), Json::String(thumbnail.clone()));
        }
        if let Some(msg) = &self.msg {
            map.insert("msg".into(), Json::String(msg.clone()));
        }
        Json::Object(map)
    }
}

/// An expanded change operation in `image_edit_apply_changes()`.
enum ChangeOp {
    Rotate(i64),
    Flip(i64),
    Crop {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        r: Option<f64>,
    },
}

fn crop_number(v: &Json) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
        .filter(|n| n.is_finite())
}

fn json_i64(v: &Json) -> Option<i64> {
    v.as_i64().or_else(|| v.as_f64().map(|n| n as i64))
}

/// image_edit_apply_changes( $image, $changes ).
fn image_edit_apply_changes(editor: &mut Editor, changes: &[Json]) -> Result<()> {
    let mut ops = Vec::new();
    for item in changes {
        let Some(obj) = item.as_object() else {
            continue;
        };
        if let Some(r) = obj.get("r").and_then(json_i64) {
            ops.push(ChangeOp::Rotate(r));
        } else if let Some(f) = obj.get("f").and_then(json_i64) {
            ops.push(ChangeOp::Flip(f));
        } else if let Some(c) = obj.get("c").and_then(Json::as_object) {
            let coordinate = |value: Option<&Json>| -> Result<f64> {
                match value.and_then(crop_number) {
                    Some(number) => Ok(number),
                    None => unsupported("invalid image crop coordinates"),
                }
            };
            let x = coordinate(c.get("x"))?;
            let y = coordinate(c.get("y"))?;
            let w = coordinate(c.get("w"))?;
            let h = coordinate(c.get("h"))?;
            let r = c
                .get("r")
                .filter(|v| !v.is_null())
                .map(|v| coordinate(Some(v)))
                .transpose()?;
            ops.push(ChangeOp::Crop { x, y, w, h, r });
        }
    }

    // Combine consecutive rotate or flip operations.
    let mut combined: Vec<ChangeOp> = Vec::with_capacity(ops.len());
    for op in ops {
        match (combined.last_mut(), op) {
            (Some(ChangeOp::Rotate(a)), ChangeOp::Rotate(b)) => *a += b,
            (Some(ChangeOp::Flip(a)), ChangeOp::Flip(b)) => *a ^= b,
            (_, op) => combined.push(op),
        }
    }

    for op in combined {
        match op {
            ChangeOp::Rotate(angle) => {
                if angle != 0 {
                    editor.rotate(angle).map_err(|e| e.to_string())?;
                }
            }
            ChangeOp::Flip(axis) => {
                if axis != 0 {
                    editor.flip((axis & 1) != 0, (axis & 2) != 0);
                }
            }
            ChangeOp::Crop { x, y, w, h, r } => {
                let scale =
                    r.unwrap_or_else(|| 1.0 / preview_ratio(editor.width(), editor.height()));
                let sx = (x * scale) as i64;
                let sy = (y * scale) as i64;
                let sw = (w * scale) as i64;
                let sh = (h * scale) as i64;
                // GD can pad an out-of-bounds crop. Clamping silently
                // changes the saved dimensions, so refuse it before saving.
                if sx < 0
                    || sy < 0
                    || sw <= 0
                    || sh <= 0
                    || sx.saturating_add(sw) > editor.width()
                    || sy.saturating_add(sh) > editor.height()
                {
                    return unsupported("image crop outside the source bounds");
                }
                editor
                    .crop(sx, sy, sw, sh, None, None, false)
                    .map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(())
}

/// `get_attached_file( $attachment_id )` using the post-meta object cache.
fn is_safe_upload_basename(name: &str) -> bool {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains('/')
        || name.contains('\\')
        || name.contains('\0')
        || name.contains("..")
    {
        return false;
    }
    let mut comps = Path::new(name).components();
    matches!(comps.next(), Some(std::path::Component::Normal(_))) && comps.next().is_none()
}

/// Resolve an attachment path strictly inside `basedir`, rejecting `..`
/// traversal, NUL/backslash escapes, absolute paths outside `basedir`, and
/// symlinks whose canonical target escapes `basedir`.
fn resolve_contained_upload_path(basedir: &Path, raw: &str) -> Option<PathBuf> {
    if raw.is_empty() || raw.contains('\0') || (cfg!(not(windows)) && raw.contains('\\')) {
        return None;
    }
    let raw_path = Path::new(raw);
    if raw_path
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return None;
    }
    let candidate = if raw_path.is_absolute() {
        raw_path.to_path_buf()
    } else {
        basedir.join(raw_path)
    };
    if let Ok(canon_base) = std::fs::canonicalize(basedir) {
        if std::fs::symlink_metadata(&candidate).is_ok() {
            let canon_candidate = std::fs::canonicalize(&candidate).ok()?;
            if !canon_candidate.starts_with(&canon_base) || canon_candidate == canon_base {
                return None;
            }
            return Some(canon_candidate);
        }
        // Target does not exist yet: canonicalize nearest existing ancestor to
        // catch symlinked parent directories escaping `basedir`.
        let mut ancestor = candidate.parent();
        let mut tail = vec![candidate.file_name()?.to_os_string()];
        while let Some(dir) = ancestor {
            if dir.exists() {
                let canon_anc = std::fs::canonicalize(dir).ok()?;
                if !canon_anc.starts_with(&canon_base) {
                    return None;
                }
                let mut resolved = canon_anc;
                for seg in tail.into_iter().rev() {
                    resolved.push(seg);
                }
                if !resolved.starts_with(&canon_base) || resolved == canon_base {
                    return None;
                }
                return Some(resolved);
            }
            if let Some(name) = dir.file_name() {
                tail.push(name.to_os_string());
            }
            ancestor = dir.parent();
        }
        return None;
    }
    // `basedir` does not exist on disk yet: still enforce lexical containment.
    if !candidate.starts_with(basedir) || candidate == basedir {
        return None;
    }
    Some(candidate)
}

fn cached_attached_file_path(ctx: &mut Ctx, attachment_id: i64) -> Result<Option<PathBuf>> {
    if attachment_id <= 0 {
        return Ok(None);
    }
    let Some(raw) = wprs_query::cache::get_meta_single(
        ctx,
        wprs_query::cache::MetaGroup::Post,
        attachment_id,
        b"_wp_attached_file",
    )
    .map_err(|e| e.to_string())?
    else {
        return Ok(None);
    };
    if raw.is_empty() || raw == b"0" {
        return Ok(None);
    }
    let file_str = String::from_utf8(raw)
        .map_err(|_| "Unsupported: non-UTF-8 _wp_attached_file path".to_string())?;
    let Some(basedir) = ctx.uploads_basedir() else {
        return Ok(None);
    };
    Ok(resolve_contained_upload_path(&basedir, &file_str))
}

fn path_join(base: &Path, child: &str) -> String {
    if child.starts_with('/') {
        child.to_string()
    } else {
        let base_str = base.to_string_lossy();
        format!(
            "{}/{}",
            base_str.trim_end_matches('/'),
            child.trim_start_matches('/')
        )
    }
}

/// `_load_image_to_edit_path( $attachment_id, $size = 'full' )`
/// (`wp-admin/includes/image.php`).
pub(crate) fn _load_image_to_edit_path(
    ctx: &mut Ctx,
    attachment_id: i64,
    size: &Value,
) -> Result<Option<String>> {
    use wprs_hooks::HookContext as _;
    let filepath = cached_attached_file_path(ctx, attachment_id)?;
    let filepath = if ctx.hooks().has("get_attached_file", None, None).to_bool() {
        let initial = match filepath {
            Some(p) => Value::String(p.to_string_lossy().into_owned().into_bytes()),
            None => Value::Bool(false),
        };
        let filtered = wprs_hooks::apply_filters(
            ctx,
            "get_attached_file",
            initial,
            &[Value::Int(attachment_id)],
        );
        match filtered {
            Value::Bool(false) | Value::Null => None,
            v => Some(PathBuf::from(
                String::from_utf8_lossy(&v.to_string_bytes()).into_owned(),
            )),
        }
    } else {
        filepath
    };
    let raw_val = if let Some(path) = filepath
        && path.exists()
    {
        let is_full = matches!(size, Value::String(b) if b == b"full");
        if !is_full
            && let Some(file) =
                wprs_theme::attachment::image_get_intermediate_size_file(ctx, attachment_id, size)
                    .map_err(|e| e.to_string())?
        {
            let dir = path.parent().unwrap_or(Path::new(""));
            let file_str = String::from_utf8_lossy(&file);
            let joined = path_join(dir, &file_str);
            wprs_hooks::apply_filters(
                ctx,
                "load_image_to_edit_filesystempath",
                Value::String(joined.into_bytes()),
                &[Value::Int(attachment_id), size.clone()],
            )
        } else {
            Value::String(path.to_string_lossy().into_owned().into_bytes())
        }
    } else {
        let url = wprs_theme::attachment::wp_get_attachment_url(ctx, attachment_id)
            .map_err(|e| e.to_string())?;
        let url_val = match url {
            Some(u) => Value::String(u),
            None => Value::Bool(false),
        };
        wprs_hooks::apply_filters(
            ctx,
            "load_image_to_edit_attachmenturl",
            url_val,
            &[Value::Int(attachment_id), size.clone()],
        )
    };
    let filtered = wprs_hooks::apply_filters(
        ctx,
        "load_image_to_edit_path",
        raw_val,
        &[Value::Int(attachment_id), size.clone()],
    );
    match filtered {
        Value::Bool(false) | Value::Null => Ok(None),
        v => Ok(Some(
            String::from_utf8_lossy(&v.to_string_bytes()).into_owned(),
        )),
    }
}

/// `load_image_to_edit( $attachment_id, $mime_type, $size = 'full' )`
/// (`wp-admin/includes/image.php`).
pub(crate) fn load_image_to_edit(
    ctx: &mut Ctx,
    attachment_id: i64,
    mime_type: &str,
    size: &Value,
) -> Result<Option<Editor>> {
    let Some(filepath) = _load_image_to_edit_path(ctx, attachment_id, size)? else {
        return Ok(None);
    };
    if filepath.is_empty() {
        return Ok(None);
    }
    let expected_mime: &'static str = match mime_type {
        "image/jpeg" => "image/jpeg",
        "image/png" => "image/png",
        "image/gif" => "image/gif",
        "image/webp" => "image/webp",
        _ => return Ok(None),
    };
    let Ok(data) = std::fs::read(&filepath) else {
        return Ok(None);
    };
    let Ok(Some(info)) = wprs_media::image::getimagesize(&data) else {
        return Ok(None);
    };
    if info.mime != expected_mime {
        return Ok(None);
    }
    let Ok(editor) = Editor::load(Path::new(&filepath), &data, expected_mime) else {
        return Ok(None);
    };
    let filtered = wprs_hooks::apply_filters(
        ctx,
        "load_image_to_edit",
        Value::Bool(true),
        &[Value::Int(attachment_id), size.clone()],
    );
    if !filtered.to_bool() {
        return Ok(None);
    }
    Ok(Some(editor))
}

/// `_copy_image_file( $attachment_id )` (`wp-admin/includes/image.php`).
pub(crate) fn _copy_image_file(ctx: &mut Ctx, attachment_id: i64) -> Result<Option<PathBuf>> {
    let dst_file = cached_attached_file_path(ctx, attachment_id)?;
    let src_file = match &dst_file {
        Some(path) if path.exists() => Some(path.to_string_lossy().into_owned()),
        _ => _load_image_to_edit_path(ctx, attachment_id, &Value::String(b"full".to_vec()))?,
    };
    let Some(src_file) = src_file.filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let Some(dst_file) = dst_file else {
        return Ok(None);
    };
    let dst_bytes = dst_file.to_string_lossy().into_owned().into_bytes();
    let base = wprs_media::filename::basename(&dst_bytes);
    let mut prefixed = b"copy-".to_vec();
    prefixed.extend_from_slice(base);
    let replaced = wprs_media::filename::str_replace(&dst_bytes, base, &prefixed);
    let dst_prefixed = PathBuf::from(String::from_utf8_lossy(&replaced).into_owned());
    let dir = dst_prefixed.parent().unwrap_or(Path::new("."));
    let prefixed_bytes = dst_prefixed.to_string_lossy().into_owned().into_bytes();
    let prefixed_base = wprs_media::filename::basename(&prefixed_bytes);
    for hook in [
        "wp_unique_filename",
        "pre_wp_unique_filename_file_list",
        "image_editor_output_format",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let Some(basedir) = ctx.uploads_basedir() else {
        return unsupported("uploads without a configured content directory");
    };
    let unfiltered = can(ctx, "unfiltered_html", &[])?;
    let allowed = wprs_media::mime::allowed_mime_types(unfiltered);
    let locale = site_locale(ctx)?;
    let unique =
        wprs_media::filename::unique_filename(dir, prefixed_base, &basedir, &allowed, &locale)
            .map_err(|e| e.to_string())?;
    let final_dst = dir.join(String::from_utf8_lossy(&unique).into_owned());
    let _ = std::fs::create_dir_all(dir);
    if std::fs::copy(&src_file, &final_dst).is_ok() {
        Ok(Some(final_dst))
    } else {
        Ok(None)
    }
}

/// Load the image editor for `_load_image_to_edit_path( $post_id, 'full' )`.
fn load_editor(ctx: &mut Ctx, post_id: i64) -> Result<Option<(PathBuf, Editor)>> {
    let Some(path_str) = _load_image_to_edit_path(ctx, post_id, &Value::String(b"full".to_vec()))?
    else {
        return Ok(None);
    };
    open_editor(PathBuf::from(path_str))
}

fn open_editor(path: PathBuf) -> Result<Option<(PathBuf, Editor)>> {
    let Ok(data) = std::fs::read(&path) else {
        return Ok(None);
    };
    let Some(size) = wprs_media::image::getimagesize(&data).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let Ok(editor) = Editor::load(&path, &data, size.mime) else {
        return Ok(None);
    };
    Ok(Some((path, editor)))
}

/// stream_preview_image( $post_id ) + wp_stream_image().
fn stream_preview_image(
    ctx: &mut Ctx,
    post_id: i64,
    history: Option<&[u8]>,
) -> Result<Option<(&'static str, Vec<u8>)>> {
    let Some(post) = wprs_theme::comments::get_post(ctx, post_id).map_err(|e| e.to_string())?
    else {
        return Ok(None);
    };
    let post_mime = lossy(&field(&post, "post_mime_type"));
    // Preview only files stored relative to the upload directory.
    let Some(Value::String(file)) = meta(ctx, post_id, "_wp_attached_file")? else {
        return Ok(None);
    };
    let file = String::from_utf8(file).map_err(|e| e.to_string())?;
    let Some(dir) = ctx.uploads_basedir() else {
        return Ok(None);
    };
    let Some(safe_path) = resolve_contained_upload_path(&dir, &file) else {
        return Ok(None);
    };
    let Some((_, mut editor)) = open_editor(safe_path)? else {
        return Ok(None);
    };
    if let Some(raw_history) = history
        && !raw_history.is_empty()
        && let Ok(Json::Array(changes)) = serde_json::from_slice::<Json>(raw_history)
        && !changes.is_empty()
    {
        image_edit_apply_changes(&mut editor, &changes)?;
    }

    let w = editor.width();
    let h = editor.height();
    let ratio = preview_ratio(w, h);
    let w2 = ((w as f64 * ratio).max(1.0).round() as i64).min(w);
    let h2 = ((h as f64 * ratio).max(1.0).round() as i64).min(h);
    if editor.resize(w2, h2, Crop::None).is_err() {
        return Ok(None);
    }

    // wp_stream_image( $img, $post->post_mime_type, $post_id ).
    match editor.stream(Some(&post_mime)) {
        Ok((mime, bytes)) => Ok(Some((mime, bytes))),
        Err(_) => Ok(None),
    }
}

/// wp_image_editor( $post_id, $msg = false ).
/// Returns `Ok(html)` or `Err(die_message)` when metadata is missing.
fn wp_image_editor_html(
    ctx: &mut Ctx,
    post_id: i64,
    msg: Option<&ImageEditMessage>,
) -> Result<std::result::Result<String, &'static str>> {
    let editor_nonce = nonce(ctx, &format!("image_editor-{post_id}"))?;
    let meta_arr = match meta(ctx, post_id, "_wp_attachment_metadata")? {
        Some(Value::Array(a)) => a,
        _ => {
            return Ok(Err(
                "Image data does not exist. Please re-upload the image.",
            ));
        }
    };
    let (Some(w_val), Some(h_val)) = (meta_arr.get(&key("width")), meta_arr.get(&key("height")))
    else {
        return Ok(Err(
            "Image data does not exist. Please re-upload the image.",
        ));
    };
    let width = w_val.to_int();
    let height = h_val.to_int();
    let big = width.max(height);
    let sizer = if big > 600 {
        php_float_string(600.0 / big as f64)
    } else {
        "1".to_string()
    };

    let backup_sizes = match meta(ctx, post_id, "_wp_attachment_backup_sizes")? {
        Some(Value::Array(a)) => Some(a),
        _ => None,
    };
    let mut can_restore = false;
    if let Some(ref backups) = backup_sizes
        && let Some(Value::Array(full_orig)) = backups.get(&key("full-orig"))
        && let Some(Value::String(orig_file)) = full_orig.get(&key("file"))
        && let Some(Value::String(meta_file)) = meta_arr.get(&key("file"))
    {
        let meta_base = meta_file.rsplit(|b| *b == b'/').next().unwrap_or(meta_file);
        can_restore = meta_base != orig_file.as_slice();
    }

    let note = match msg {
        Some(m) if m.error.is_some() => format!(
            "<div class='notice notice-error' role='alert'><p>{}</p></div>",
            m.error.as_deref().unwrap_or_default()
        ),
        Some(m) if m.msg.is_some() => format!(
            "<div class='notice notice-success' role='alert'><p>{}</p></div>",
            m.msg.as_deref().unwrap_or_default()
        ),
        _ => String::new(),
    };

    let ajax_rel = lossy(&login::admin_url(ctx, "admin-ajax.php", "relative")?);
    let rand_val = rand_range(1, 99999);

    let restore_section = if can_restore {
        format!(
            "\t\t\t\t<div class=\"imgedit-group\">\n\
\t\t\t\t<div class=\"imgedit-group-top\">\n\
\t\t\t\t\t<h2><button type=\"button\" onclick=\"imageEdit.toggleHelp(this);\" class=\"button-link\" aria-expanded=\"false\">Restore original image <span class=\"dashicons dashicons-arrow-down imgedit-help-toggle\"></span></button></h2>\n\
\t\t\t\t\t<div class=\"imgedit-help imgedit-restore\">\n\
\t\t\t\t\t<p>\n\
\t\t\t\t\tDiscard any changes and restore the original image. Previously edited copies of the image will not be deleted.\t\t\t\t\t</p>\n\
\t\t\t\t\t<div class=\"imgedit-submit\">\n\
\t\t\t\t\t\t<input type=\"button\" onclick=\"imageEdit.action({post_id}, '{editor_nonce}', 'restore')\" class=\"button button-primary\" value=\"Restore image\" 1 />\n\
\t\t\t\t\t</div>\n\
\t\t\t\t</div>\n\
\t\t\t</div>\n\
\t\t\t</div>\n"
        )
    } else {
        String::new()
    };

    let html = format!(
        "\t<div class=\"imgedit-wrap wp-clearfix\">\n\
\t<div id=\"imgedit-panel-{post_id}\">\n\
\t{note}\t<div class=\"imgedit-panel-content imgedit-panel-tools wp-clearfix\">\n\
\t\t<div class=\"imgedit-menu wp-clearfix\">\n\
\t\t\t<button type=\"button\" onclick=\"imageEdit.toggleCropTool( {post_id}, '{editor_nonce}', this );\" aria-expanded=\"false\" aria-controls=\"imgedit-crop\" class=\"imgedit-crop button disabled\" disabled>Crop</button>\n\
\t\t\t<button type=\"button\" class=\"imgedit-scale button\" onclick=\"imageEdit.toggleControls(this);\" aria-expanded=\"false\" aria-controls=\"imgedit-scale\">Scale</button>\n\
\t\t\t<div class=\"imgedit-rotate-menu-container\">\n\
\t\t\t\t<button type=\"button\" aria-controls=\"imgedit-rotate-menu\" class=\"imgedit-rotate button\" aria-expanded=\"false\" onclick=\"imageEdit.togglePopup(this)\" onblur=\"imageEdit.monitorPopup()\">Image Rotation</button>\n\
\t\t\t\t<div id=\"imgedit-rotate-menu\" class=\"imgedit-popup-menu\">\n\
\t\t\t\t\t\t\t\t<button type=\"button\" class=\"imgedit-rleft button\" onkeydown=\"imageEdit.browsePopup(event, this)\" onclick=\"imageEdit.rotate( 90, {post_id}, '{editor_nonce}', this)\" onblur=\"imageEdit.monitorPopup()\">Rotate 90&deg; left</button>\n\
\t\t\t\t\t<button type=\"button\" class=\"imgedit-rright button\" onkeydown=\"imageEdit.browsePopup(event, this)\" onclick=\"imageEdit.rotate(-90, {post_id}, '{editor_nonce}', this)\" onblur=\"imageEdit.monitorPopup()\">Rotate 90&deg; right</button>\n\
\t\t\t\t\t<button type=\"button\" class=\"imgedit-rfull button\" onkeydown=\"imageEdit.browsePopup(event, this)\" onclick=\"imageEdit.rotate(180, {post_id}, '{editor_nonce}', this)\" onblur=\"imageEdit.monitorPopup()\">Rotate 180&deg;</button>\n\
\t\t\t\t\t\t\t\t<hr />\n\
\t\t\t\t\t<button type=\"button\" onkeydown=\"imageEdit.browsePopup(event, this)\" onclick=\"imageEdit.flip(1, {post_id}, '{editor_nonce}', this)\" onblur=\"imageEdit.monitorPopup()\" class=\"imgedit-flipv button\">Flip vertical</button>\n\
\t\t\t\t\t<button type=\"button\" onkeydown=\"imageEdit.browsePopup(event, this)\" onclick=\"imageEdit.flip(2, {post_id}, '{editor_nonce}', this)\" onblur=\"imageEdit.monitorPopup()\" class=\"imgedit-fliph button\">Flip horizontal</button>\n\
\t\t\t\t\t\t\t\t</div>\n\
\t\t\t</div>\n\
\t\t</div>\n\
\t\t<div class=\"imgedit-submit imgedit-menu\">\n\
\t\t\t<button type=\"button\" id=\"image-undo-{post_id}\" onclick=\"imageEdit.undo({post_id}, '{editor_nonce}', this)\" class=\"imgedit-undo button disabled\" disabled>Undo</button>\n\
\t\t\t<button type=\"button\" id=\"image-redo-{post_id}\" onclick=\"imageEdit.redo({post_id}, '{editor_nonce}', this)\" class=\"imgedit-redo button disabled\" disabled>Redo</button>\n\
\t\t\t<button type=\"button\" onclick=\"imageEdit.close({post_id}, 1)\" class=\"button imgedit-cancel-btn\">Cancel Editing</button>\n\
\t\t\t<button type=\"button\" onclick=\"imageEdit.save({post_id}, '{editor_nonce}')\" disabled=\"disabled\" class=\"button button-primary imgedit-submit-btn\">Save Edits</button>\n\
\t\t</div>\n\
\t</div>\n\
\n\
\t<div class=\"imgedit-panel-content wp-clearfix\">\n\
\t\t<div class=\"imgedit-tools\">\n\
\t\t\t<input type=\"hidden\" id=\"imgedit-nonce-{post_id}\" value=\"{editor_nonce}\" />\n\
\t\t\t<input type=\"hidden\" id=\"imgedit-sizer-{post_id}\" value=\"{sizer}\" />\n\
\t\t\t<input type=\"hidden\" id=\"imgedit-history-{post_id}\" value=\"\" />\n\
\t\t\t<input type=\"hidden\" id=\"imgedit-undone-{post_id}\" value=\"0\" />\n\
\t\t\t<input type=\"hidden\" id=\"imgedit-selection-{post_id}\" value=\"\" />\n\
\t\t\t<input type=\"hidden\" id=\"imgedit-x-{post_id}\" value=\"{width}\" />\n\
\t\t\t<input type=\"hidden\" id=\"imgedit-y-{post_id}\" value=\"{height}\" />\n\
\n\
\t\t\t<div id=\"imgedit-crop-{post_id}\" class=\"imgedit-crop-wrap\">\n\
\t\t\t<div class=\"imgedit-crop-grid\"></div>\n\
\t\t\t<img id=\"image-preview-{post_id}\" onload=\"imageEdit.imgLoaded('{post_id}')\"\n\
\t\t\t\tsrc=\"{ajax_rel}?action=imgedit-preview&amp;_ajax_nonce={editor_nonce}&amp;postid={post_id}&amp;rand={rand_val}\" alt=\"\" />\n\
\t\t\t</div>\n\
\t\t</div>\n\
\t\t<div class=\"imgedit-settings\">\n\
\t\t\t<div class=\"imgedit-tool-active\">\n\
\t\t\t\t<div class=\"imgedit-group\">\n\
\t\t\t\t<div id=\"imgedit-scale\" tabindex=\"-1\" class=\"imgedit-group-controls\">\n\
\t\t\t\t\t<div class=\"imgedit-group-top\">\n\
\t\t\t\t\t\t<h2>Scale Image</h2>\n\
\t\t\t\t\t\t<button type=\"button\" class=\"dashicons dashicons-editor-help imgedit-help-toggle\" onclick=\"imageEdit.toggleHelp(this);\" aria-expanded=\"false\"><span class=\"screen-reader-text\">\n\
\t\t\t\t\t\tScale Image Help\t\t\t\t\t\t</span></button>\n\
\t\t\t\t\t\t<div class=\"imgedit-help\">\n\
\t\t\t\t\t\t<p>You can proportionally scale the original image. For best results, scaling should be done before you crop, flip, or rotate. Images can only be scaled down, not up.</p>\n\
\t\t\t\t\t\t</div>\n\
\t\t\t\t\t\t\t\t\t\t<p>\n\
\t\t\t\t\t\t\tOriginal dimensions <span class=\"imgedit-original-dimensions\">{width} &times; {height}</span>\t\t\t\t\t\t</p>\n\
\t\t\t\t\t\t\t\t\t\t<div class=\"imgedit-submit\">\n\
\t\t\t\t\t\t<fieldset class=\"imgedit-scale-controls\">\n\
\t\t\t\t\t\t\t<legend>New dimensions:</legend>\n\
\t\t\t\t\t\t\t<div class=\"nowrap\">\n\
\t\t\t\t\t\t\t<label for=\"imgedit-scale-width-{post_id}\" class=\"screen-reader-text\">\n\
\t\t\t\t\t\t\tWidth\t\t\t\t\t\t\t</label>\n\
\t\t\t\t\t\t\t<input type=\"number\" step=\"1\" min=\"0\" max=\"{width}\" aria-describedby=\"imgedit-scale-warn-{post_id}\"  id=\"imgedit-scale-width-{post_id}\" onkeyup=\"imageEdit.scaleChanged({post_id}, 1, this)\" onblur=\"imageEdit.scaleChanged({post_id}, 1, this)\" value=\"{width}\" />\n\
\t\t\t\t\t\t\t<span class=\"imgedit-separator\" aria-hidden=\"true\">&times;</span>\n\
\t\t\t\t\t\t\t<label for=\"imgedit-scale-height-{post_id}\" class=\"screen-reader-text\">\n\
\t\t\t\t\t\t\tHeight\t\t\t\t\t\t\t</label>\n\
\t\t\t\t\t\t\t<input type=\"number\" step=\"1\" min=\"0\" max=\"{height}\" aria-describedby=\"imgedit-scale-warn-{post_id}\" id=\"imgedit-scale-height-{post_id}\" onkeyup=\"imageEdit.scaleChanged({post_id}, 0, this)\" onblur=\"imageEdit.scaleChanged({post_id}, 0, this)\" value=\"{height}\" />\n\
\t\t\t\t\t\t\t<button id=\"imgedit-scale-button\" type=\"button\" onclick=\"imageEdit.action({post_id}, '{editor_nonce}', 'scale')\" class=\"button button-primary\">Scale</button>\n\
\t\t\t\t\t\t\t</div>\n\
\t\t\t\t\t\t\t<span class=\"imgedit-scale-warn\" id=\"imgedit-scale-warn-{post_id}\"><span class=\"dashicons dashicons-warning\" aria-hidden=\"true\"></span>Images cannot be scaled to a size larger than the original.</span>\n\
\t\t\t\t\t\t</fieldset>\n\
\t\t\t\t\t\t</div>\n\
\t\t\t\t\t</div>\n\
\t\t\t\t</div>\n\
\t\t\t</div>\n\
\n\
{restore_section}\t\t\t<div class=\"imgedit-group\">\n\
\t\t\t\t<div id=\"imgedit-crop\" tabindex=\"-1\" class=\"imgedit-group-controls\">\n\
\t\t\t\t<div class=\"imgedit-group-top\">\n\
\t\t\t\t\t<h2>Crop Image</h2>\n\
\t\t\t\t\t<button type=\"button\" class=\"dashicons dashicons-editor-help imgedit-help-toggle\" onclick=\"imageEdit.toggleHelp(this);\" aria-expanded=\"false\"><span class=\"screen-reader-text\">\n\
\t\t\t\t\tImage Crop Help\t\t\t\t\t</span></button>\n\
\t\t\t\t\t<div class=\"imgedit-help\">\n\
\t\t\t\t\t\t<p>To crop the image, click on it and drag to make your selection.</p>\n\
\t\t\t\t\t\t<p><strong>Crop Aspect Ratio</strong><br />\n\
\t\t\t\t\t\tThe aspect ratio is the relationship between the width and height. You can preserve the aspect ratio by holding down the shift key while resizing your selection. Use the input box to specify the aspect ratio, e.g. 1:1 (square), 4:3, 16:9, etc.</p>\n\
\n\
\t\t\t\t\t\t<p><strong>Crop Selection</strong><br />\n\
\t\t\t\t\t\tOnce you have made your selection, you can adjust it by entering the size in pixels. The minimum selection size is the thumbnail size as set in the Media settings.</p>\n\
\t\t\t\t\t</div>\n\
\t\t\t\t</div>\n\
\t\t\t\t<fieldset class=\"imgedit-crop-ratio\">\n\
\t\t\t\t\t<legend>Aspect ratio:</legend>\n\
\t\t\t\t\t<div class=\"nowrap\">\n\
\t\t\t\t\t<label for=\"imgedit-crop-width-{post_id}\" class=\"screen-reader-text\">\n\
\t\t\t\t\tcrop ratio width\t\t\t\t\t</label>\n\
\t\t\t\t\t<input type=\"number\" step=\"1\" min=\"1\" id=\"imgedit-crop-width-{post_id}\" onkeyup=\"imageEdit.setRatioSelection({post_id}, 0, this)\" onblur=\"imageEdit.setRatioSelection({post_id}, 0, this)\" />\n\
\t\t\t\t\t<span class=\"imgedit-separator\" aria-hidden=\"true\">:</span>\n\
\t\t\t\t\t<label for=\"imgedit-crop-height-{post_id}\" class=\"screen-reader-text\">\n\
\t\t\t\t\tcrop ratio height\t\t\t\t\t</label>\n\
\t\t\t\t\t<input  type=\"number\" step=\"1\" min=\"0\" id=\"imgedit-crop-height-{post_id}\" onkeyup=\"imageEdit.setRatioSelection({post_id}, 1, this)\" onblur=\"imageEdit.setRatioSelection({post_id}, 1, this)\" />\n\
\t\t\t\t\t</div>\n\
\t\t\t\t</fieldset>\n\
\t\t\t\t<fieldset id=\"imgedit-crop-sel-{post_id}\" class=\"imgedit-crop-sel\">\n\
\t\t\t\t\t<legend>Selection:</legend>\n\
\t\t\t\t\t<div class=\"nowrap\">\n\
\t\t\t\t\t<label for=\"imgedit-sel-width-{post_id}\" class=\"screen-reader-text\">\n\
\t\t\t\t\tselection width\t\t\t\t\t</label>\n\
\t\t\t\t\t<input  type=\"number\" step=\"1\" min=\"0\" id=\"imgedit-sel-width-{post_id}\" onkeyup=\"imageEdit.setNumSelection({post_id}, this)\" onblur=\"imageEdit.setNumSelection({post_id}, this)\" />\n\
\t\t\t\t\t<span class=\"imgedit-separator\" aria-hidden=\"true\">&times;</span>\n\
\t\t\t\t\t<label for=\"imgedit-sel-height-{post_id}\" class=\"screen-reader-text\">\n\
\t\t\t\t\tselection height\t\t\t\t\t</label>\n\
\t\t\t\t\t<input  type=\"number\" step=\"1\" min=\"0\" id=\"imgedit-sel-height-{post_id}\" onkeyup=\"imageEdit.setNumSelection({post_id}, this)\" onblur=\"imageEdit.setNumSelection({post_id}, this)\" />\n\
\t\t\t\t\t</div>\n\
\t\t\t\t</fieldset>\n\
\t\t\t\t<fieldset id=\"imgedit-crop-sel-{post_id}\" class=\"imgedit-crop-sel\">\n\
\t\t\t\t\t<legend>Starting Coordinates:</legend>\n\
\t\t\t\t\t<div class=\"nowrap\">\n\
\t\t\t\t\t<label for=\"imgedit-start-x-{post_id}\" class=\"screen-reader-text\">\n\
\t\t\t\t\thorizontal start position\t\t\t\t\t</label>\n\
\t\t\t\t\t<input  type=\"number\" step=\"1\" min=\"0\" id=\"imgedit-start-x-{post_id}\" onkeyup=\"imageEdit.setNumSelection({post_id}, this)\" onblur=\"imageEdit.setNumSelection({post_id}, this)\" value=\"0\" />\n\
\t\t\t\t\t<span class=\"imgedit-separator\" aria-hidden=\"true\">&times;</span>\n\
\t\t\t\t\t<label for=\"imgedit-start-y-{post_id}\" class=\"screen-reader-text\">\n\
\t\t\t\t\tvertical start position\t\t\t\t\t</label>\n\
\t\t\t\t\t<input  type=\"number\" step=\"1\" min=\"0\" id=\"imgedit-start-y-{post_id}\" onkeyup=\"imageEdit.setNumSelection({post_id}, this)\" onblur=\"imageEdit.setNumSelection({post_id}, this)\" value=\"0\" />\n\
\t\t\t\t\t</div>\n\
\t\t\t\t</fieldset>\n\
\t\t\t\t<div class=\"imgedit-crop-apply imgedit-menu container\">\n\
\t\t\t\t\t<button class=\"button button-primary\" type=\"button\" onclick=\"imageEdit.handleCropToolClick( {post_id}, '{editor_nonce}', this );\" class=\"imgedit-crop-apply button\">Apply Crop</button> <button type=\"button\" onclick=\"imageEdit.handleCropToolClick( {post_id}, '{editor_nonce}', this );\" class=\"imgedit-crop-clear button\" disabled=\"disabled\">Clear Crop</button>\n\
\t\t\t\t</div>\n\
\t\t\t</div>\n\
\t\t</div>\n\
\t</div>\n\
\n\
\t\t\t</div>\n\
\t</div>\n\
\n\
\t</div>\n\
\n\
\t<div class=\"imgedit-wait\" id=\"imgedit-wait-{post_id}\"></div>\n\
\t<div class=\"hidden\" id=\"imgedit-leaving-{post_id}\">There are unsaved changes that will be lost. 'OK' to continue, 'Cancel' to return to the Image Editor.</div>\n\
\t</div>\n\t"
    );
    Ok(Ok(html))
}

/// Strip a trailing `-e[0-9]+` edit suffix from a filename stem.
fn strip_edit_suffix(stem: &str) -> &str {
    if let Some(pos) = stem.rfind("-e") {
        let digits = &stem[pos + 2..];
        if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
            return &stem[..pos];
        }
    }
    stem
}

fn saved_to_meta_entry(saved: &Saved) -> Value {
    let mut entry = PhpArray::new();
    entry.insert(key("file"), Value::String(saved.file.clone()));
    entry.insert(key("width"), Value::Int(saved.width));
    entry.insert(key("height"), Value::Int(saved.height));
    entry.insert(
        key("mime-type"),
        Value::String(saved.mime.as_bytes().to_vec()),
    );
    entry.insert(key("filesize"), Value::Int(saved.filesize));
    Value::Array(entry)
}

fn update_attached_file(ctx: &mut Ctx, post_id: i64, new_path: &Path) -> Result<bool> {
    let Some(basedir) = ctx.uploads_basedir() else {
        return unsupported("image editing without a configured content directory");
    };
    let relative = wprs_rest::media_writes::relative_upload_path(new_path, &basedir);
    let current = meta(ctx, post_id, "_wp_attached_file")?;
    if matches!(&current, Some(Value::String(s)) if *s == relative) {
        return Ok(false);
    }
    wprs_rest::media_writes::set_meta(ctx, post_id, "_wp_attached_file", &Value::String(relative))
        .map_err(|e| e.to_string())?;
    Ok(true)
}

/// wp_save_image( $post_id ).
fn wp_save_image(
    ctx: &mut Ctx,
    post_id: i64,
    request: &[(Vec<u8>, Vec<u8>)],
) -> Result<ImageEditMessage> {
    let Some(post) = wprs_theme::comments::get_post(ctx, post_id).map_err(|e| e.to_string())?
    else {
        return Ok(ImageEditMessage::err("Unable to create new image."));
    };
    let Some((path, mut img)) = load_editor(ctx, post_id)? else {
        return Ok(ImageEditMessage::err("Unable to create new image."));
    };

    let full_width = last_val(request, "fwidth").map_or(0, |v| Value::String(v).to_int());
    let full_height = last_val(request, "fheight").map_or(0, |v| Value::String(v).to_int());
    let target: String = last_val(request, "target")
        .map(|v| {
            lossy(&v)
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .collect()
        })
        .unwrap_or_default();
    let scale = last_val(request, "do").as_deref() == Some(b"scale");

    let mut scaled = false;
    if scale {
        let orig_w = img.width();
        let orig_h = img.height();
        if full_width > orig_w || full_height > orig_h {
            return Ok(ImageEditMessage::err(
                "Images cannot be scaled to a size larger than the original.",
            ));
        }
        if full_width > 0 && full_height > 0 {
            let r1 = ((orig_w as f64 / orig_h as f64) * 100.0).round() / 100.0;
            let r2 = ((full_width as f64 / full_height as f64) * 100.0).round() / 100.0;
            let diff = r1 - r2;
            if -0.1 < diff && diff < 0.1 {
                // In PHP: `if ( $img->resize( $full_width, $full_height ) ) { $scaled = true; }`
                // (both true and WP_Error are truthy, though valid scale succeeds).
                let _ = img.resize(full_width, full_height, Crop::None);
                scaled = true;
            }
            if !scaled {
                return Ok(ImageEditMessage::err(
                    "Error while saving the scaled image. Please reload the page and try again.",
                ));
            }
        }
    } else if let Some(raw_history) = last_val(request, "history").filter(|h| !h.is_empty()) {
        if let Ok(Json::Array(changes)) = serde_json::from_slice::<Json>(&raw_history)
            && !changes.is_empty()
        {
            image_edit_apply_changes(&mut img, &changes)?;
        }
    } else {
        return Ok(ImageEditMessage::err(
            "Nothing to save, the image has not changed.",
        ));
    }

    let mut meta_arr = match meta(ctx, post_id, "_wp_attachment_metadata")? {
        Some(Value::Array(a)) => a,
        _ => {
            return Ok(ImageEditMessage::err(
                "Image data does not exist. Please re-upload the image.",
            ));
        }
    };
    if !matches!(meta_arr.get(&key("sizes")), Some(Value::Array(_))) {
        meta_arr.insert(key("sizes"), Value::Array(PhpArray::new()));
    }
    let mut backup_sizes = match meta(ctx, post_id, "_wp_attachment_backup_sizes")? {
        Some(Value::Array(a)) => a,
        _ => PhpArray::new(),
    };

    let basename = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let dirname = path.parent().unwrap_or(Path::new("."));
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_default();
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut suffix: u64 = (ctx.now() as u64) * 1000 + rand_range(100, 999);
    let base_stem = strip_edit_suffix(&stem).to_string();
    let new_path = loop {
        let candidate = dirname.join(format!("{base_stem}-e{suffix}.{ext}"));
        if candidate.exists() {
            suffix += 1;
        } else {
            break candidate;
        }
    };

    // wp_save_image_file( $new_path, $img, $post->post_mime_type, $post_id ).
    let Ok(saved_image) = img.save_in_place(&new_path) else {
        return Ok(ImageEditMessage::err("Unable to save the image."));
    };

    let mut ret = ImageEditMessage::default();
    let mut success = false;
    let mut delete = false;
    let mut sizes_to_make: Option<Vec<SubSize>> = None;

    if matches!(target.as_str(), "nothumb" | "all" | "full") || scaled {
        let tag = if let Some(Value::Array(full_orig)) = backup_sizes.get(&key("full-orig")) {
            let orig_file = match full_orig.get(&key("file")) {
                Some(Value::String(s)) => lossy(s),
                _ => String::new(),
            };
            if orig_file != basename {
                Some(format!("full-{suffix}"))
            } else {
                None
            }
        } else {
            Some("full-orig".to_string())
        };
        if let Some(tag) = tag {
            let mut backup = PhpArray::new();
            backup.insert(
                key("width"),
                meta_arr.get(&key("width")).cloned().unwrap_or(Value::Null),
            );
            backup.insert(
                key("height"),
                meta_arr.get(&key("height")).cloned().unwrap_or(Value::Null),
            );
            backup.insert(
                key("filesize"),
                meta_arr
                    .get(&key("filesize"))
                    .cloned()
                    .unwrap_or(Value::Null),
            );
            backup.insert(key("file"), Value::String(basename.as_bytes().to_vec()));
            backup_sizes.insert(key(&tag), Value::Array(backup));
        }

        success = (path == new_path) || update_attached_file(ctx, post_id, &new_path)?;

        let Some(basedir) = ctx.uploads_basedir() else {
            return unsupported("image editing without a configured content directory");
        };
        let rel = wprs_rest::media_writes::relative_upload_path(&new_path, &basedir);
        meta_arr.insert(key("file"), Value::String(rel));
        meta_arr.insert(key("width"), Value::Int(img.width()));
        meta_arr.insert(key("height"), Value::Int(img.height()));
        meta_arr.insert(key("filesize"), Value::Int(saved_image.filesize));

        if success && matches!(target.as_str(), "nothumb" | "all") {
            let registered =
                wprs_rest::media_writes::registered_subsizes(ctx).map_err(|e| e.to_string())?;
            sizes_to_make = Some(registered);
        }

        ret.fw = Some(img.width());
        ret.fh = Some(img.height());
    }

    if let Some(sizes) = sizes_to_make {
        for size in &sizes {
            if let Some(Value::Array(meta_sizes)) = meta_arr.get(&key("sizes"))
                && let Some(Value::Array(cur_size)) = meta_sizes.get(&key(&size.name))
            {
                let orig_key = format!("{}-orig", size.name);
                let tag = if let Some(Value::Array(orig)) = backup_sizes.get(&key(&orig_key)) {
                    let orig_file = orig.get(&key("file"));
                    let cur_file = cur_size.get(&key("file"));
                    if orig_file != cur_file {
                        Some(format!("{}-{suffix}", size.name))
                    } else {
                        None
                    }
                } else {
                    Some(orig_key)
                };
                if let Some(tag) = tag {
                    backup_sizes.insert(key(&tag), Value::Array(cur_size.clone()));
                }
            }
        }

        let generated = img.multi_resize(&sizes).map_err(|e| e.to_string())?;
        if let Some(Value::Array(meta_sizes)) = meta_arr.get_mut(&key("sizes")) {
            for (name, saved) in generated {
                meta_sizes.insert(key(&name), saved_to_meta_entry(&saved));
            }
        }
    }

    if success {
        wprs_rest::media_writes::update_attachment_metadata(ctx, post_id, meta_arr.clone())
            .map_err(|e| e.to_string())?;
        wprs_rest::media_writes::set_meta(
            ctx,
            post_id,
            "_wp_attachment_backup_sizes",
            &Value::Array(backup_sizes),
        )
        .map_err(|e| e.to_string())?;

        if matches!(target.as_str(), "thumbnail" | "all" | "full") {
            let is_edit_attachment =
                last_val(request, "context").as_deref() == Some(b"edit-attachment");
            if is_edit_attachment {
                if let Some((src, _, _)) = wprs_theme::attachment::wp_get_attachment_image_src_dims(
                    ctx,
                    post_id,
                    (900, 600),
                    None,
                )
                .map_err(|e| e.to_string())?
                {
                    ret.thumbnail = Some(lossy(&src));
                }
            } else {
                let file_url = attachment_url(ctx, post_id, &post)?;
                let thumb_file = match meta_arr.get(&key("sizes")) {
                    Some(Value::Array(sizes)) => match sizes.get(&key("thumbnail")) {
                        Some(Value::Array(thumb)) => match thumb.get(&key("file")) {
                            Some(Value::String(f)) if !f.is_empty() => Some(lossy(f)),
                            _ => None,
                        },
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(tf) = thumb_file {
                    let base = file_url
                        .rsplit_once('/')
                        .map_or(file_url.as_str(), |(d, _)| d);
                    ret.thumbnail = Some(format!("{base}/{tf}"));
                } else {
                    ret.thumbnail = Some(format!("{file_url}?w=128&h=128"));
                }
            }
        }
    } else {
        delete = true;
    }

    if delete {
        let _ = std::fs::remove_file(&new_path);
    }

    ret.msg = Some("Image saved".to_string());
    Ok(ret)
}

/// wp_get_attachment_url( $post_id ).
fn attachment_url(ctx: &mut Ctx, post_id: i64, post: &Row) -> Result<String> {
    let file = match meta(ctx, post_id, "_wp_attached_file")? {
        Some(Value::String(s)) => lossy(&s),
        _ => String::new(),
    };
    if file.is_empty() {
        require_unhooked(ctx, "get_the_guid")?;
        return Ok(lossy(&field(post, "guid")));
    }
    let site = lossy(&option_bytes(ctx, "siteurl")?);
    Ok(format!("{site}/wp-content/uploads/{file}"))
}

/// wp_restore_image( $post_id ).
fn wp_restore_image(ctx: &mut Ctx, post_id: i64) -> Result<ImageEditMessage> {
    let Some(Value::Array(mut meta_arr)) = meta(ctx, post_id, "_wp_attachment_metadata")? else {
        return Ok(ImageEditMessage::err("Cannot load image metadata."));
    };
    let Some(Value::Array(mut backup_sizes)) = meta(ctx, post_id, "_wp_attachment_backup_sizes")?
    else {
        return Ok(ImageEditMessage::err("Cannot load image metadata."));
    };
    let Some(file) =
        wprs_rest::media_writes::get_attached_file(ctx, post_id).map_err(|e| e.to_string())?
    else {
        return Ok(ImageEditMessage::err("Cannot load image metadata."));
    };

    let old_backup_sizes = backup_sizes.clone();
    let mut restored = false;

    if !matches!(meta_arr.get(&key("sizes")), Some(Value::Array(_))) {
        meta_arr.insert(key("sizes"), Value::Array(PhpArray::new()));
    }

    let basename = file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let dirname = file.parent().unwrap_or(Path::new("."));
    let suffix: u64 = (ctx.now() as u64) * 1000 + rand_range(100, 999);
    let default_sizes =
        wprs_rest::media_writes::registered_subsizes(ctx).map_err(|e| e.to_string())?;

    if let Some(Value::Array(data)) = backup_sizes.get(&key("full-orig")).cloned() {
        let orig_file = match data.get(&key("file")) {
            Some(Value::String(s)) => lossy(s),
            _ => String::new(),
        };
        if basename != orig_file
            && meta_arr.get(&key("width")).is_some()
            && meta_arr.get(&key("height")).is_some()
        {
            let mut backup = PhpArray::new();
            backup.insert(
                key("width"),
                meta_arr.get(&key("width")).cloned().unwrap_or(Value::Null),
            );
            backup.insert(
                key("height"),
                meta_arr.get(&key("height")).cloned().unwrap_or(Value::Null),
            );
            backup.insert(
                key("filesize"),
                meta_arr
                    .get(&key("filesize"))
                    .cloned()
                    .unwrap_or(Value::Null),
            );
            backup.insert(key("file"), Value::String(basename.as_bytes().to_vec()));
            backup_sizes.insert(key(&format!("full-{suffix}")), Value::Array(backup));
        }

        let Some(basedir) = ctx.uploads_basedir() else {
            return unsupported("image restore without a configured content directory");
        };
        if !is_safe_upload_basename(&orig_file) {
            return Ok(ImageEditMessage::err("Image metadata is inconsistent."));
        }
        let candidate = dirname.join(&orig_file);
        let Some(restored_file) =
            resolve_contained_upload_path(&basedir, &candidate.to_string_lossy())
        else {
            return Ok(ImageEditMessage::err("Image metadata is inconsistent."));
        };
        restored = update_attached_file(ctx, post_id, &restored_file)?;

        let rel = wprs_rest::media_writes::relative_upload_path(&restored_file, &basedir);
        meta_arr.insert(key("file"), Value::String(rel));
        if let Some(w) = data.get(&key("width")).cloned() {
            meta_arr.insert(key("width"), w);
        }
        if let Some(h) = data.get(&key("height")).cloned() {
            meta_arr.insert(key("height"), h);
        }
        if let Some(fs) = data.get(&key("filesize")).cloned() {
            meta_arr.insert(key("filesize"), fs);
        }
    }

    for default_size in &default_sizes {
        let orig_key = format!("{}-orig", default_size.name);
        if let Some(Value::Array(data)) = backup_sizes.get(&key(&orig_key)).cloned() {
            let subsize_file_ok = match data.get(&key("file")) {
                Some(Value::String(s)) => is_safe_upload_basename(&lossy(s)),
                _ => false,
            };
            if !subsize_file_ok {
                continue;
            }
            if let Some(Value::Array(meta_sizes)) = meta_arr.get(&key("sizes"))
                && let Some(Value::Array(cur)) = meta_sizes.get(&key(&default_size.name))
                && cur.get(&key("file")) != data.get(&key("file"))
            {
                backup_sizes.insert(
                    key(&format!("{}-{suffix}", default_size.name)),
                    Value::Array(cur.clone()),
                );
            }
            if let Some(Value::Array(meta_sizes)) = meta_arr.get_mut(&key("sizes")) {
                meta_sizes.insert(key(&default_size.name), Value::Array(data));
            }
        } else if let Some(Value::Array(meta_sizes)) = meta_arr.get_mut(&key("sizes")) {
            meta_sizes.remove(&key(&default_size.name));
        }
    }

    wprs_rest::media_writes::update_attachment_metadata(ctx, post_id, meta_arr)
        .map_err(|e| e.to_string())?;
    if old_backup_sizes != backup_sizes {
        wprs_rest::media_writes::set_meta(
            ctx,
            post_id,
            "_wp_attachment_backup_sizes",
            &Value::Array(backup_sizes),
        )
        .map_err(|e| e.to_string())?;
    }

    let mut msg = ImageEditMessage::default();
    if !restored {
        msg.error = Some("Image metadata is inconsistent.".to_string());
    } else {
        msg.msg = Some("Image restored successfully.".to_string());
    }
    Ok(msg)
}

fn trim_php(bytes: &[u8]) -> &[u8] {
    let is_ws = |b: &u8| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b'\0' | 0x0b);
    let start = bytes.iter().position(|b| !is_ws(b)).unwrap_or(bytes.len());
    let end = bytes[start..]
        .iter()
        .rposition(|b| !is_ws(b))
        .map_or(start, |i| start + i + 1);
    &bytes[start..end]
}

fn site_locale(ctx: &mut Ctx) -> Result<String> {
    let raw = option_bytes(ctx, "WPLANG")?;
    if raw.is_empty() {
        Ok("en_US".to_string())
    } else {
        Ok(lossy(&raw))
    }
}

fn attached_file_path(ctx: &mut Ctx, post_id: i64) -> Result<Option<PathBuf>> {
    let Some(Value::String(rel)) = meta(ctx, post_id, "_wp_attached_file")? else {
        return Ok(None);
    };
    if rel.is_empty() {
        return Ok(None);
    }
    let rel_str = String::from_utf8_lossy(&rel);
    let Some(basedir) = ctx.uploads_basedir() else {
        return unsupported("image cropping without a configured content directory");
    };
    Ok(resolve_contained_upload_path(&basedir, &rel_str))
}

/// `WP_Site_Icon::additional_sizes()`: the 5 site icon sub-sizes (< 512px) in
/// descending order. Note WP core's `'width ' => $size` typo leaves `'width'`
/// unset (0), so `make_subsize` computes width from height and aspect ratio.
fn site_icon_extra_sizes() -> Vec<SubSize> {
    [270, 192, 180, 64, 32]
        .into_iter()
        .map(|s| SubSize {
            name: format!("site_icon-{s}"),
            width: 0,
            height: s,
            crop: Crop::from_bool(true),
        })
        .collect()
}

/// `wp_crop_image( $src, $src_x, $src_y, $src_w, $src_h, $dst_w, $dst_h, $src_abs, $dst_file )`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn wp_crop_image(
    ctx: &mut Ctx,
    attachment_id: i64,
    src_x: i64,
    src_y: i64,
    src_w: i64,
    src_h: i64,
    dst_w: i64,
    dst_h: i64,
    src_abs: bool,
    dst_file: Option<&Path>,
) -> Result<std::result::Result<PathBuf, String>> {
    let Some(src_path) = attached_file_path(ctx, attachment_id)? else {
        return Ok(Err("image_no_editor".to_string()));
    };
    let mut editor = match wprs_media::editor::open(&src_path) {
        Ok(ed) => ed,
        Err(e) => return Ok(Err(e.to_string())),
    };
    if let Err(e) = editor.crop(
        src_x,
        src_y,
        src_w,
        src_h,
        (dst_w > 0).then_some(dst_w),
        (dst_h > 0).then_some(dst_h),
        src_abs,
    ) {
        return Ok(Err(e.to_string()));
    }
    let Some(basedir) = ctx.uploads_basedir() else {
        return unsupported("wp_crop_image without a configured content directory");
    };
    let target = match dst_file {
        Some(p) => p.to_path_buf(),
        None => {
            let src_bytes = src_path.to_string_lossy().into_owned().into_bytes();
            let base = wprs_media::filename::basename(&src_bytes);
            let mut prefixed = b"cropped-".to_vec();
            prefixed.extend_from_slice(base);
            let replaced = wprs_media::filename::str_replace(&src_bytes, base, &prefixed);
            PathBuf::from(String::from_utf8_lossy(&replaced).into_owned())
        }
    };
    let dir = target.parent().unwrap_or(Path::new("."));
    if let Err(e) = std::fs::create_dir_all(dir) {
        return Ok(Err(e.to_string()));
    }
    let target_bytes = target.to_string_lossy().into_owned().into_bytes();
    let base = wprs_media::filename::basename(&target_bytes);
    let unfiltered = can(ctx, "unfiltered_html", &[])?;
    let allowed = wprs_media::mime::allowed_mime_types(unfiltered);
    let locale = site_locale(ctx)?;
    let unique = wprs_media::filename::unique_filename(dir, base, &basedir, &allowed, &locale)
        .map_err(|e| e.to_string())?;
    let dst_path = dir.join(String::from_utf8_lossy(&unique).into_owned());
    match editor.save_in_place(&dst_path) {
        Ok(saved) => Ok(Ok(saved.path)),
        Err(e) => Ok(Err(e.to_string())),
    }
}

/// Copied properties returned by `wp_copy_parent_attachment_properties()`.
struct CopiedAttachmentProps {
    fields: wprs_rest::media_writes::AttachmentFields,
    mime: &'static str,
    guid: Vec<u8>,
    alt: Option<Vec<u8>>,
}

/// `wp_copy_parent_attachment_properties( $cropped, $parent_attachment_id, $context )`.
fn wp_copy_parent_attachment_properties(
    ctx: &mut Ctx,
    cropped: &Path,
    parent_id: i64,
) -> Result<CopiedAttachmentProps> {
    let Some(parent) = wprs_theme::comments::get_post(ctx, parent_id).map_err(|e| e.to_string())?
    else {
        return unsupported("wp_copy_parent_attachment_properties with missing parent");
    };
    let site = lossy(&option_bytes(ctx, "siteurl")?);
    let rel = match meta(ctx, parent_id, "_wp_attached_file")? {
        Some(Value::String(s)) => lossy(&s),
        _ => String::new(),
    };
    let parent_url = if rel.is_empty() {
        lossy(&field(&parent, "guid"))
    } else {
        format!("{site}/wp-content/uploads/{rel}")
    };
    let parent_basename = wprs_media::filename::basename(parent_url.as_bytes());
    let cropped_str = cropped.to_string_lossy();
    let cropped_basename = wprs_media::filename::basename(cropped_str.as_bytes());
    let url =
        wprs_media::filename::str_replace(parent_url.as_bytes(), parent_basename, cropped_basename);

    let cropped_bytes = std::fs::read(cropped).map_err(|e| e.to_string())?;
    let mime = wprs_media::image::getimagesize(&cropped_bytes)
        .map_err(|e| e.to_string())?
        .map(|s| s.mime)
        .unwrap_or("image/jpeg");

    let parent_title = field(&parent, "post_title");
    let unfiltered = can(ctx, "unfiltered_html", &[])?;
    let allowed = wprs_media::mime::allowed_mime_types(unfiltered);
    let locale = site_locale(ctx)?;
    let sanitized_post_title =
        wprs_media::filename::sanitize_file_name(&parent_title, &allowed, &locale)
            .map_err(|e| e.to_string())?;
    let parent_stem = wprs_media::filename::filename_stem(parent_basename);
    let use_original_title = !trim_php(&parent_title).is_empty()
        && parent_basename != sanitized_post_title.as_slice()
        && parent_stem != sanitized_post_title.as_slice();

    let parent_content = field(&parent, "post_content");
    let use_original_description = !trim_php(&parent_content).is_empty();

    let parent_excerpt = field(&parent, "post_excerpt");
    let excerpt = if !trim_php(&parent_excerpt).is_empty() {
        Some(parent_excerpt)
    } else {
        None
    };

    let alt = match meta(ctx, parent_id, "_wp_attachment_image_alt")? {
        Some(Value::String(s)) if !trim_php(&s).is_empty() => Some(s),
        _ => None,
    };

    Ok(CopiedAttachmentProps {
        fields: wprs_rest::media_writes::AttachmentFields {
            title: Some(if use_original_title {
                parent_title
            } else {
                cropped_basename.to_vec()
            }),
            excerpt,
            content: Some(if use_original_description {
                parent_content
            } else {
                url.clone()
            }),
            parent: Some(parent_id),
        },
        mime,
        guid: url,
        alt,
    })
}

/// `wp_ajax_crop_image()`.
fn ajax_crop_image(
    ctx: &mut Ctx,
    post: &[(Vec<u8>, Vec<u8>)],
    request: &[(Vec<u8>, Vec<u8>)],
    charset: &str,
    headers: Vec<(String, String)>,
) -> Result<Response> {
    for hook in [
        "wp_ajax_crop-image",
        "wp_ajax_crop_image_pre_save",
        "wp_create_file_in_uploads",
        "wp_ajax_cropped_attachment_metadata",
        "wp_ajax_cropped_attachment_id",
        "site_icon_image_sizes",
        "site_icon_attachment_metadata",
        "wp_insert_attachment_data",
        "wp_generate_attachment_metadata",
        "wp_unique_filename",
        "pre_wp_unique_filename_file_list",
        "sanitize_file_name",
        "wp_get_attachment_url",
        "wp_prepare_attachment_for_js",
    ] {
        require_unhooked(ctx, hook)?;
    }

    let attachment_id = last_val(post, "id").map_or(0, |v| Value::String(v).to_int().abs());
    let sent = last_val(request, "nonce").unwrap_or_default();
    if !verify_nonce(ctx, &sent, &format!("image_editor-{attachment_id}"))? {
        return Ok(die_text(headers, charset, 403, b"-1"));
    }

    if attachment_id == 0 || !can(ctx, "edit_post", &[Value::Int(attachment_id)])? {
        return send_json(headers, charset, &json!({"success": false}));
    }

    let context = last_val(post, "context")
        .map(|v| String::from_utf8_lossy(&v).replace('_', "-"))
        .unwrap_or_default();

    let crop_int = |name: &str| {
        let key = format!("cropDetails[{name}]");
        last_val(post, &key).map_or(0, |v| Value::String(v).to_int().abs())
    };
    let x1 = crop_int("x1");
    let y1 = crop_int("y1");
    let width = crop_int("width");
    let height = crop_int("height");
    let dst_width = crop_int("dst_width");
    let dst_height = crop_int("dst_height");

    let cropped = match wp_crop_image(
        ctx,
        attachment_id,
        x1,
        y1,
        width,
        height,
        dst_width,
        dst_height,
        false,
        None,
    )? {
        Ok(path) => path,
        Err(_) => {
            return send_json(
                headers,
                charset,
                &json!({"success": false, "data": {"message": "Image could not be processed."}}),
            );
        }
    };

    let Some(basedir) = ctx.uploads_basedir() else {
        return unsupported("crop-image without a configured content directory");
    };

    let is_site_icon = context == "site-icon";
    let final_id = if is_site_icon {
        let existing_context = match meta(ctx, attachment_id, "_wp_attachment_context")? {
            Some(Value::String(s)) => s == b"site-icon",
            _ => false,
        };
        if existing_context {
            let _ = std::fs::remove_file(&cropped);
            attachment_id
        } else {
            let props = wp_copy_parent_attachment_properties(ctx, &cropped, attachment_id)?;
            let new_id = wprs_rest::media_writes::insert_attachment_post(
                ctx,
                &props.fields,
                props.mime,
                &props.guid,
                &cropped,
                &basedir,
            )
            .map_err(|e| e.to_string())?;
            wprs_rest::media_writes::set_meta(
                ctx,
                new_id,
                "_wp_attachment_context",
                &Value::String(b"site-icon".to_vec()),
            )
            .map_err(|e| e.to_string())?;
            if let Some(alt) = props.alt {
                wprs_rest::media_writes::set_meta(
                    ctx,
                    new_id,
                    "_wp_attachment_image_alt",
                    &Value::String(alt),
                )
                .map_err(|e| e.to_string())?;
            }
            let extra = site_icon_extra_sizes();
            let metadata = wprs_rest::media_writes::generate_attachment_metadata_with_extra_sizes(
                ctx, new_id, &cropped, props.mime, &basedir, true, &extra,
            )
            .map_err(|e| e.to_string())?;
            wprs_rest::media_writes::update_attachment_metadata(ctx, new_id, metadata)
                .map_err(|e| e.to_string())?;
            new_id
        }
    } else {
        let props = wp_copy_parent_attachment_properties(ctx, &cropped, attachment_id)?;
        let new_id = wprs_rest::media_writes::insert_attachment_post(
            ctx,
            &props.fields,
            props.mime,
            &props.guid,
            &cropped,
            &basedir,
        )
        .map_err(|e| e.to_string())?;
        if !context.is_empty() {
            wprs_rest::media_writes::set_meta(
                ctx,
                new_id,
                "_wp_attachment_context",
                &Value::String(context.as_bytes().to_vec()),
            )
            .map_err(|e| e.to_string())?;
        }
        if let Some(alt) = props.alt {
            wprs_rest::media_writes::set_meta(
                ctx,
                new_id,
                "_wp_attachment_image_alt",
                &Value::String(alt),
            )
            .map_err(|e| e.to_string())?;
        }
        let metadata = wprs_rest::media_writes::generate_attachment_metadata(
            ctx, new_id, &cropped, props.mime, &basedir,
        )
        .map_err(|e| e.to_string())?;
        wprs_rest::media_writes::update_attachment_metadata(ctx, new_id, metadata)
            .map_err(|e| e.to_string())?;
        new_id
    };

    let Some(post_row) =
        wprs_theme::comments::get_post(ctx, final_id).map_err(|e| e.to_string())?
    else {
        return send_json(headers, charset, &json!({"success": true, "data": null}));
    };
    let prepared = if is_site_icon {
        super::media_ajax::prepare_attachment_for_js_site_icon(ctx, &post_row)?
    } else {
        super::media_ajax::prepare_attachment_for_js(ctx, &post_row)?
    };
    send_json(
        headers,
        charset,
        &json!({"success": true, "data": prepared}),
    )
}

#[cfg(test)]
mod path_containment_tests {
    use super::*;

    #[test]
    fn upload_containment_rejects_traversal_absolute_and_symlinks() {
        let root =
            std::env::temp_dir().join(format!("wprs-image-edit-test-{}", std::process::id()));
        let uploads = root.join("uploads");
        let sub = uploads.join("2026/04");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&sub).expect("create uploads");

        let valid_img = sub.join("photo.png");
        std::fs::write(&valid_img, b"png").expect("write valid");
        let outside = root.join("secret.txt");
        std::fs::write(&outside, b"secret").expect("write outside");

        assert!(is_safe_upload_basename("photo.png"));
        assert!(!is_safe_upload_basename("../secret.txt"));
        assert!(!is_safe_upload_basename("/etc/passwd"));
        assert!(!is_safe_upload_basename("sub/photo.png"));
        assert!(!is_safe_upload_basename("a\\b.png"));
        assert!(!is_safe_upload_basename("bad\0.png"));

        assert!(resolve_contained_upload_path(&uploads, "2026/04/photo.png").is_some());
        assert!(
            resolve_contained_upload_path(&uploads, &valid_img.to_string_lossy()).is_some(),
            "absolute path strictly inside uploads should be allowed"
        );
        assert!(resolve_contained_upload_path(&uploads, "../../secret.txt").is_none());
        assert!(resolve_contained_upload_path(&uploads, "2026/04/../../../secret.txt").is_none());
        assert!(resolve_contained_upload_path(&uploads, "/etc/passwd").is_none());
        assert!(resolve_contained_upload_path(&uploads, &outside.to_string_lossy()).is_none());
        assert!(resolve_contained_upload_path(&uploads, "2026/04/bad\0.png").is_none());

        #[cfg(unix)]
        {
            let link = sub.join("escape.png");
            std::os::unix::fs::symlink(&outside, &link).expect("symlink");
            assert!(
                resolve_contained_upload_path(&uploads, "2026/04/escape.png").is_none(),
                "symlink pointing outside uploads must be rejected"
            );
        }

        let _ = std::fs::remove_dir_all(&root);
    }
}
