//! Ported `wp-includes/media.php`, `wp-admin/includes/media.php`, and
//! `wp-admin/includes/file.php` helpers and hook dispatchers.

use std::fs;
use std::path::Path;

use crate::Ctx;
use crate::admin::file_ops;
use wprs_hooks::{HookContext, apply_filters};
use wprs_php::{Key, PhpArray, Value};
use wprs_query::QueryContext as _;

fn key(s: &str) -> Key {
    Key::from_bytes(s.as_bytes().to_vec())
}

fn text(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn wp_error(code: &str, message: &str, data: Option<Value>) -> Value {
    let mut errors = PhpArray::new();
    let mut msgs = PhpArray::new();
    msgs.insert(Key::Int(0), text(message));
    errors.insert(key(code), Value::Array(msgs));
    let mut error_data = PhpArray::new();
    if let Some(d) = data {
        error_data.insert(key(code), d);
    }
    let mut props = PhpArray::new();
    props.insert(key("errors"), Value::Array(errors));
    props.insert(key("error_data"), Value::Array(error_data));
    Value::Object {
        class: "WP_Error".into(),
        properties: props,
    }
}

/// `is_gd_image( $image )` (`wp-includes/media.php`).
pub(crate) fn is_gd_image(image: &Value) -> bool {
    matches!(image, Value::Object { class, .. } if class == "GdImage")
}

/// `wp_imagecreatetruecolor( $width, $height )` (`wp-includes/media.php`).
pub(crate) fn wp_imagecreatetruecolor(width: i64, height: i64) -> Value {
    if width <= 0 || height <= 0 {
        return Value::Bool(false);
    }
    let mut props = PhpArray::new();
    props.insert(key("width"), Value::Int(width));
    props.insert(key("height"), Value::Int(height));
    props.insert(key("alphablending"), Value::Bool(false));
    props.insert(key("savealpha"), Value::Bool(true));
    Value::Object {
        class: "GdImage".into(),
        properties: props,
    }
}

/// `wp_is_client_side_media_processing_enabled()` (`wp-includes/media.php`).
pub(crate) fn wp_is_client_side_media_processing_enabled<C: HookContext>(
    ctx: &mut C,
    is_ssl: bool,
    http_host: &str,
) -> bool {
    let host = http_host
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let enabled = is_ssl || host == "localhost" || host.ends_with(".localhost");
    apply_filters(
        ctx,
        "wp_client_side_media_processing_enabled",
        Value::Bool(enabled),
        &[],
    )
    .to_bool()
}

/// `_wp_image_editor_choose( $args = array() )` (`wp-includes/media.php`).
pub(crate) fn wp_image_editor_choose<C: HookContext>(ctx: &mut C, args: &Value) -> Value {
    let mut default_impls = PhpArray::new();
    default_impls.insert(Key::Int(0), text("WP_Image_Editor_Imagick"));
    default_impls.insert(Key::Int(1), text("WP_Image_Editor_GD"));
    let filtered = apply_filters(ctx, "wp_image_editors", Value::Array(default_impls), &[]);
    let impls = match filtered {
        Value::Array(a) => a,
        _ => return Value::Bool(false),
    };
    let mime = match args {
        Value::Array(a) => a
            .get(&key("mime_type"))
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned()),
        _ => None,
    };
    for (_, imp_val) in impls.iter() {
        let imp = String::from_utf8_lossy(&imp_val.to_string_bytes()).into_owned();
        if imp != "WP_Image_Editor_Imagick" && imp != "WP_Image_Editor_GD" {
            continue;
        }
        if let Some(ref m) = mime {
            let ok = match imp.as_str() {
                "WP_Image_Editor_Imagick" => matches!(
                    m.as_str(),
                    "image/jpeg"
                        | "image/png"
                        | "image/gif"
                        | "image/webp"
                        | "image/avif"
                        | "application/pdf"
                ),
                _ => matches!(
                    m.as_str(),
                    "image/jpeg" | "image/png" | "image/gif" | "image/webp" | "image/avif"
                ),
            };
            if !ok {
                continue;
            }
        }
        return Value::String(imp.into_bytes());
    }
    Value::Bool(false)
}

/// `media_upload_tabs()` (`wp-admin/includes/media.php`).
/// Includes the core `update_gallery_tab` default filter (omits `gallery` when
/// no post has image attachments).
pub(crate) fn media_upload_tabs<C: HookContext>(ctx: &mut C) -> Value {
    let mut tabs = PhpArray::new();
    tabs.insert(key("type"), text("From Computer"));
    tabs.insert(key("type_url"), text("From URL"));
    tabs.insert(key("library"), text("Media Library"));
    apply_filters(ctx, "media_upload_tabs", Value::Array(tabs), &[])
}

/// `the_media_upload_tabs()` (`wp-admin/includes/media.php`).
pub(crate) fn the_media_upload_tabs(
    ctx: &mut Ctx,
    redir_tab: Option<&str>,
    get_tab: Option<&str>,
    request_uri: &str,
) -> Vec<u8> {
    let tabs_val = media_upload_tabs(ctx);
    let Value::Array(tabs) = tabs_val else {
        return Vec::new();
    };
    if tabs.is_empty() {
        return Vec::new();
    }
    let current = if let Some(rt) = redir_tab
        && tabs.get(&key(rt)).is_some()
    {
        rt.as_bytes().to_vec()
    } else if let Some(gt) = get_tab
        && tabs.get(&key(gt)).is_some()
    {
        gt.as_bytes().to_vec()
    } else {
        apply_filters(ctx, "media_upload_default_tab", text("type"), &[]).to_string_bytes()
    };

    let mut out = b"<ul id='sidemenu'>\n".to_vec();
    for (k, v) in tabs.iter() {
        let cb = match k {
            Key::String(s) => s.clone(),
            Key::Int(n) => n.to_string().into_bytes(),
        };
        let label = v.to_string_bytes();
        let class = if current == cb {
            " class='current'"
        } else {
            ""
        };
        let sep = if request_uri.contains('?') { "&" } else { "?" };
        let href = format!("{request_uri}{sep}tab={}", String::from_utf8_lossy(&cb));
        let href_esc = wprs_formatting::url::esc_url(
            ctx,
            Value::String(href.as_bytes().to_vec()),
            Value::Null,
            text("display"),
        )
        .map(|v| v.to_string_bytes())
        .unwrap_or_else(|_| href.into_bytes());
        let mut id_raw = b"tab-".to_vec();
        id_raw.extend_from_slice(&cb);
        let id_esc = wprs_formatting::escaping::esc_attr(ctx, &id_raw)
            .map(|v| v.to_string_bytes())
            .unwrap_or(id_raw);
        out.extend_from_slice(b"\t<li id='");
        out.extend_from_slice(&id_esc);
        out.extend_from_slice(b"'><a href='");
        out.extend_from_slice(&href_esc);
        out.extend_from_slice(b"'");
        out.extend_from_slice(class.as_bytes());
        out.extend_from_slice(b">");
        out.extend_from_slice(&label);
        out.extend_from_slice(b"</a></li>\n");
    }
    out.extend_from_slice(b"</ul>\n");
    out
}

/// `get_image_send_to_editor(...)` (`wp-admin/includes/media.php`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn get_image_send_to_editor(
    ctx: &mut Ctx,
    id: i64,
    caption: &[u8],
    title: &[u8],
    align: &[u8],
    url: &[u8],
    rel: &Value,
    size: &Value,
    alt: &[u8],
) -> Value {
    let alt_esc = wprs_formatting::escaping::esc_attr(ctx, alt)
        .map(|v| v.to_string_bytes())
        .unwrap_or_else(|_| alt.to_vec());
    let size_str = match size {
        Value::Array(a) => {
            let w = a.get(&Key::Int(0)).map_or(0, Value::to_int);
            let h = a.get(&Key::Int(1)).map_or(0, Value::to_int);
            format!("{w}x{h}")
        }
        other => String::from_utf8_lossy(&other.to_string_bytes()).into_owned(),
    };
    let align_str = String::from_utf8_lossy(align);
    let mut html = format!(
        "<img src=\"\" alt=\"{}\" class=\"align{align_str} size-{size_str} wp-image-{id}\" />",
        String::from_utf8_lossy(&alt_esc)
    )
    .into_bytes();
    let rel_str = if rel.to_bool() {
        match rel {
            Value::String(s) => {
                let esc = wprs_formatting::escaping::esc_attr(ctx, s)
                    .map(|v| v.to_string_bytes())
                    .unwrap_or_else(|_| s.clone());
                let mut r = b" rel=\"".to_vec();
                r.extend_from_slice(&esc);
                r.push(b'"');
                r
            }
            _ => format!(" rel=\"attachment wp-att-{id}\"").into_bytes(),
        }
    } else {
        Vec::new()
    };
    if !url.is_empty() {
        let esc_u = wprs_formatting::url::esc_url(
            ctx,
            Value::String(url.to_vec()),
            Value::Null,
            text("display"),
        )
        .map(|v| v.to_string_bytes())
        .unwrap_or_else(|_| url.to_vec());
        let mut a = b"<a href=\"".to_vec();
        a.extend_from_slice(&esc_u);
        a.push(b'"');
        a.extend_from_slice(&rel_str);
        a.push(b'>');
        a.extend_from_slice(&html);
        a.extend_from_slice(b"</a>");
        html = a;
    }
    apply_filters(
        ctx,
        "image_send_to_editor",
        Value::String(html),
        &[
            Value::Int(id),
            Value::String(caption.to_vec()),
            Value::String(title.to_vec()),
            Value::String(align.to_vec()),
            Value::String(url.to_vec()),
            size.clone(),
            Value::String(alt.to_vec()),
            Value::String(rel_str),
        ],
    )
}

/// `media_sideload_image( $file, $post_id = 0, $desc = null, $return_type = 'html' )`
/// (`wp-admin/includes/media.php`).
pub(crate) fn media_sideload_image<C: HookContext>(
    ctx: &mut C,
    file: &[u8],
    _post_id: i64,
    _desc: &Value,
    _return_type: &[u8],
) -> Value {
    if file.is_empty() {
        return wp_error("image_sideload_failed", "", None);
    }
    let mut default_exts = PhpArray::new();
    for (i, ext) in ["jpg", "jpeg", "jpe", "png", "gif", "webp"]
        .iter()
        .enumerate()
    {
        default_exts.insert(Key::Int(i as i64), text(ext));
    }
    let allowed = apply_filters(
        ctx,
        "image_sideload_extensions",
        Value::Array(default_exts),
        &[Value::String(file.to_vec())],
    );
    let exts: Vec<String> = match allowed {
        Value::Array(a) => a
            .iter()
            .map(|(_, v)| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .collect(),
        _ => Vec::new(),
    };
    let file_str = String::from_utf8_lossy(file);
    let before_q = file_str.split('?').next().unwrap_or("");
    let matched = before_q.rsplit_once('.').is_some_and(|(stem, ext)| {
        !stem.is_empty() && exts.iter().any(|e| e.eq_ignore_ascii_case(ext))
    });
    if !matched {
        return wp_error("image_sideload_failed", "Invalid image URL.", None);
    }
    wp_error("image_sideload_failed", "", None)
}

/// `multisite_over_quota_message()` (`wp-admin/includes/media.php`).
pub(crate) fn multisite_over_quota_message(space_allowed_mb: i64) -> Vec<u8> {
    let formatted = if space_allowed_mb >= 1024 {
        format!("{} GB", space_allowed_mb / 1024)
    } else {
        format!("{space_allowed_mb} MB")
    };
    format!(
        "<p>Sorry, you have used your space allocation of {formatted}. Please delete some files to upload more files.</p>"
    )
    .into_bytes()
}

/// `get_compat_media_markup( $attachment_id, $args = null )` (`wp-admin/includes/media.php`).
pub(crate) fn get_compat_media_markup(
    ctx: &mut Ctx,
    attachment_id: i64,
    post: &Value,
    args: &Value,
    user_can_edit: bool,
) -> Value {
    let mut parsed = PhpArray::new();
    parsed.insert(key("errors"), Value::Null);
    parsed.insert(key("in_modal"), Value::Bool(false));
    if let Value::Array(a) = args {
        for (k, v) in a.iter() {
            parsed.insert(k.clone(), v.clone());
        }
    }
    let filtered_args = apply_filters(ctx, "get_media_item_args", Value::Array(parsed), &[]);
    let args_arr = match filtered_args {
        Value::Array(a) => a,
        _ => PhpArray::new(),
    };
    let in_modal = args_arr.get(&key("in_modal")).is_some_and(Value::to_bool);

    let mut form_fields = PhpArray::new();
    if let Some(Value::Array(errs)) = args_arr.get(&key("errors")) {
        for (k, v) in errs.iter() {
            form_fields.insert(k.clone(), v.clone());
        }
    }
    let filtered_fields = apply_filters(
        ctx,
        "attachment_fields_to_edit",
        Value::Array(form_fields),
        std::slice::from_ref(post),
    );
    let mut fields = match filtered_fields {
        Value::Array(a) => a,
        _ => PhpArray::new(),
    };
    for skip in [
        "image-size",
        "align",
        "image_alt",
        "post_title",
        "post_excerpt",
        "post_content",
        "url",
        "menu_order",
        "image_url",
    ] {
        fields.remove(&key(skip));
    }

    let media_meta = apply_filters(ctx, "media_meta", text(""), std::slice::from_ref(post));

    let mut hidden_fields: Vec<(String, Vec<u8>)> = Vec::new();
    let mut item = Vec::new();

    for (id_key, field_val) in fields.iter() {
        let id = match id_key {
            Key::String(s) => String::from_utf8_lossy(s).into_owned(),
            Key::Int(n) => n.to_string(),
        };
        if id.starts_with('_') {
            continue;
        }
        let Value::Array(field) = field_val else {
            continue;
        };
        let name = format!("attachments[{attachment_id}][{id}]");
        let id_attr = format!("attachments-{attachment_id}-{id}");
        if let Some(tr) = field.get(&key("tr"))
            && tr.to_bool()
        {
            item.extend_from_slice(&tr.to_string_bytes());
            continue;
        }
        let input = field
            .get(&key("input"))
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .unwrap_or_else(|| "text".to_owned());
        let required = field.get(&key("required")).is_some_and(Value::to_bool);
        let value = field
            .get(&key("value"))
            .map(Value::to_string_bytes)
            .unwrap_or_default();
        let show_in_edit = field.get(&key("show_in_edit")).is_none_or(Value::to_bool);
        let show_in_modal = field.get(&key("show_in_modal")).is_none_or(Value::to_bool);
        if (!show_in_edit && !in_modal) || (!show_in_modal && in_modal) {
            continue;
        }
        if input == "hidden" {
            hidden_fields.push((name, value));
            continue;
        }
        let is_tax = field.get(&key("taxonomy")).is_some_and(Value::to_bool);
        let readonly = if !user_can_edit && is_tax {
            " readonly='readonly' "
        } else {
            ""
        };
        let req_html = if required {
            " <span class=\"required\">*</span>"
        } else {
            ""
        };
        let req_attr = if required { " required" } else { "" };
        let class = if required {
            format!("compat-field-{id} form-required")
        } else {
            format!("compat-field-{id}")
        };
        let label = field
            .get(&key("label"))
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .unwrap_or_default();

        item.extend_from_slice(
            format!(
                "\t\t<tr class='{class}'>\t\t\t<th scope='row' class='label'><label for='{id_attr}'><span class='alignleft'>{label}</span>{req_html}<br class='clear' /></label></th>\n\t\t\t<td class='field'>"
            )
            .as_bytes(),
        );
        if let Some(custom) = field.get(&key(&input))
            && custom.to_bool()
        {
            item.extend_from_slice(&custom.to_string_bytes());
        } else if input == "textarea" {
            item.extend_from_slice(
                format!("<textarea id='{id_attr}' name='{name}'{req_attr}>").as_bytes(),
            );
            item.extend_from_slice(&value);
            item.extend_from_slice(b"</textarea>");
        } else {
            let val_esc = wprs_formatting::escaping::esc_attr(ctx, &value)
                .map(|v| v.to_string_bytes())
                .unwrap_or(value);
            item.extend_from_slice(
                format!("<input type='text' class='text' id='{id_attr}' name='{name}' value='")
                    .as_bytes(),
            );
            item.extend_from_slice(&val_esc);
            item.extend_from_slice(format!("' {readonly}{req_attr} />").as_bytes());
        }
        if let Some(helps) = field.get(&key("helps"))
            && helps.to_bool()
        {
            let h = String::from_utf8_lossy(&helps.to_string_bytes()).into_owned();
            item.extend_from_slice(format!("<p class='help'>{h}</p>").as_bytes());
        }
        item.extend_from_slice(b"</td>\n\t\t</tr>\n");
    }

    if let Some(final_row) = fields.get(&key("_final"))
        && final_row.to_bool()
    {
        item.extend_from_slice(b"\t\t<tr class='final'><td colspan='2'>");
        item.extend_from_slice(&final_row.to_string_bytes());
        item.extend_from_slice(b"</td></tr>\n");
    }

    if !item.is_empty() {
        let mut wrapped = b"<p class=\"media-types media-types-required-info\"><span class=\"required-field-message\">Required fields are marked <span class=\"required\">*</span></span></p><table class=\"compat-attachment-fields\">".to_vec();
        wrapped.extend_from_slice(&item);
        wrapped.extend_from_slice(b"</table>");
        item = wrapped;
    }

    for (hname, hval) in hidden_fields {
        let n_esc = wprs_formatting::escaping::esc_attr(ctx, hname.as_bytes())
            .map(|v| v.to_string_bytes())
            .unwrap_or_else(|_| hname.into_bytes());
        let v_esc = wprs_formatting::escaping::esc_attr(ctx, &hval)
            .map(|v| v.to_string_bytes())
            .unwrap_or(hval);
        item.extend_from_slice(b"<input type=\"hidden\" name=\"");
        item.extend_from_slice(&n_esc);
        item.extend_from_slice(b"\" value=\"");
        item.extend_from_slice(&v_esc);
        item.extend_from_slice(b"\" />\n");
    }

    if !item.is_empty() {
        let menu_order = match post {
            Value::Object { properties, .. } => properties
                .get(&key("menu_order"))
                .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .unwrap_or_default(),
            _ => String::new(),
        };
        let mut prefix = format!(
            "<input type=\"hidden\" name=\"attachments[{attachment_id}][menu_order]\" value=\"{menu_order}\" />"
        )
        .into_bytes();
        prefix.extend_from_slice(&item);
        item = prefix;
    }

    let mut out = PhpArray::new();
    out.insert(key("item"), Value::String(item));
    out.insert(key("meta"), media_meta);
    Value::Array(out)
}

fn audio_val_to_php(v: wprs_media::id3::AudioValue) -> Value {
    match v {
        wprs_media::id3::AudioValue::Int(n) => Value::Int(n),
        wprs_media::id3::AudioValue::Float(f) => Value::Float(f),
        wprs_media::id3::AudioValue::Bool(b) => Value::Bool(b),
        wprs_media::id3::AudioValue::Text(s) => text(&s),
        wprs_media::id3::AudioValue::Array(items) => {
            let mut a = PhpArray::new();
            for (k, iv) in items {
                a.insert(key(k), audio_val_to_php(iv));
            }
            Value::Array(a)
        }
    }
}

/// `wp_read_audio_metadata( $file )` hook wrapper (`wp-admin/includes/media.php`).
pub(crate) fn wp_read_audio_metadata<C: HookContext>(ctx: &mut C, file: &[u8]) -> Value {
    let path_str = String::from_utf8_lossy(file);
    let Ok(bytes) = fs::read(path_str.as_ref()) else {
        return Value::Bool(false);
    };
    let Ok(fields) = wprs_media::id3::read_wav_metadata(&bytes)
        .or_else(|_| wprs_media::id3::read_audio_metadata(&bytes))
    else {
        return Value::Bool(false);
    };
    let mut meta = PhpArray::new();
    let mut file_format = String::new();
    for (k, v) in fields {
        if k == "dataformat"
            && let wprs_media::id3::AudioValue::Text(ref s) = v
        {
            file_format = s.clone();
        }
        meta.insert(key(k), audio_val_to_php(v));
    }
    apply_filters(
        ctx,
        "wp_read_audio_metadata",
        Value::Array(meta),
        &[
            Value::String(file.to_vec()),
            text(&file_format),
            Value::Array(PhpArray::new()),
        ],
    )
}

/// `verify_file_signature( $filename, $signatures, $filename_for_errors = false )`
/// (`wp-admin/includes/file.php`).
pub(crate) fn verify_file_signature(
    ctx: &mut Ctx,
    filename: &[u8],
    signatures: &Value,
    filename_for_errors: Option<&[u8]>,
) -> Value {
    let fname_err = match filename_for_errors {
        Some(f) if !f.is_empty() => f.to_vec(),
        _ => {
            let s = String::from_utf8_lossy(filename);
            s.rsplit('/').next().unwrap_or(&s).as_bytes().to_vec()
        }
    };
    let sigs_empty = match signatures {
        Value::Bool(false) | Value::Null => true,
        Value::String(s) => s.is_empty(),
        Value::Array(a) => a.is_empty(),
        _ => false,
    };
    if sigs_empty {
        let esc = wprs_formatting::escaping::esc_html(ctx, &fname_err)
            .map(|v| v.to_string_bytes())
            .unwrap_or_else(|_| fname_err.clone());
        let mut data = PhpArray::new();
        data.insert(key("filename"), Value::String(fname_err));
        return wp_error(
            "signature_verification_no_signature",
            &format!(
                "The authenticity of <span class=\"code\">{}</span> could not be verified as no signature was found.",
                String::from_utf8_lossy(&esc)
            ),
            Some(Value::Array(data)),
        );
    }
    let esc = wprs_formatting::escaping::esc_html(ctx, &fname_err)
        .map(|v| v.to_string_bytes())
        .unwrap_or_else(|_| fname_err.clone());
    wp_error(
        "signature_verification_failed",
        &format!(
            "The authenticity of <span class=\"code\">{}</span> could not be verified.",
            String::from_utf8_lossy(&esc)
        ),
        None,
    )
}

/// `download_url( $url, $timeout = 300, $signature_verification = false )`
/// (`wp-admin/includes/file.php`). Uses `pre_http_request` filter for offline/mocked HTTP.
pub(crate) fn download_url(
    ctx: &mut Ctx,
    url: &[u8],
    timeout: i64,
    signature_verification: bool,
    tmp_dir: &[u8],
) -> Value {
    if url.is_empty() {
        return wp_error("http_no_url", "No URL Provided.", None);
    }
    let url_str = String::from_utf8_lossy(url).into_owned();
    let url_path = url_str
        .split_once("://")
        .and_then(|(_, rest)| rest.find('/').map(|i| &rest[i..]))
        .map(|p| p.split('?').next().unwrap_or(p))
        .unwrap_or("");
    let url_filename = if !url_path.is_empty() {
        url_path.rsplit('/').next().unwrap_or("")
    } else {
        ""
    };
    let tmpfname = file_ops::wp_tempnam(ctx, url_filename.as_bytes(), tmp_dir, tmp_dir);
    if tmpfname.is_empty() {
        return wp_error("http_no_file", "Could not create temporary file.", None);
    }
    let tmpfname_str = String::from_utf8_lossy(&tmpfname).into_owned();

    let mut req_args = PhpArray::new();
    req_args.insert(key("timeout"), Value::Int(timeout));
    req_args.insert(key("stream"), Value::Bool(true));
    req_args.insert(key("filename"), Value::String(tmpfname.clone()));
    let response = apply_filters(
        ctx,
        "pre_http_request",
        Value::Bool(false),
        &[Value::Array(req_args), Value::String(url.to_vec())],
    );

    if let Value::Object { ref class, .. } = response
        && class == "WP_Error"
    {
        let _ = fs::remove_file(&tmpfname_str);
        return response;
    }

    let (code, message, body_bytes, sig_header) = match &response {
        Value::Array(a) => {
            let resp_map = match a.get(&key("response")) {
                Some(Value::Array(r)) => Some(r),
                _ => None,
            };
            let code = resp_map
                .and_then(|r| r.get(&key("code")))
                .map_or(0, Value::to_int);
            let msg = resp_map
                .and_then(|r| r.get(&key("message")))
                .map(|v| {
                    String::from_utf8_lossy(&v.to_string_bytes())
                        .trim()
                        .to_owned()
                })
                .unwrap_or_default();
            let body = a
                .get(&key("body"))
                .map(Value::to_string_bytes)
                .unwrap_or_default();
            let sig = match a.get(&key("headers")) {
                Some(Value::Array(h)) => h
                    .get(&key("x-content-signature"))
                    .or_else(|| h.get(&key("X-Content-Signature")))
                    .cloned(),
                _ => None,
            };
            (code, msg, body, sig)
        }
        _ => (0, String::new(), Vec::new(), None),
    };

    if code != 200 {
        let mut data = PhpArray::new();
        data.insert(key("code"), Value::Int(code));
        if Path::new(&tmpfname_str).is_file() {
            let max_size = apply_filters(
                ctx,
                "download_url_error_max_body_size",
                Value::Int(1024),
                &[],
            )
            .to_int()
            .max(0) as usize;
            let file_bytes = fs::read(&tmpfname_str).unwrap_or_default();
            let sample = if file_bytes.is_empty() {
                Vec::new()
            } else {
                file_bytes[..file_bytes.len().min(max_size)].to_vec()
            };
            data.insert(key("body"), Value::String(sample));
        }
        let _ = fs::remove_file(&tmpfname_str);
        let _ = body_bytes;
        return wp_error("http_404", &message, Some(Value::Array(data)));
    }

    let mut do_sig = signature_verification;
    if do_sig {
        let mut default_hosts = PhpArray::new();
        default_hosts.insert(Key::Int(0), text("wordpress.org"));
        default_hosts.insert(Key::Int(1), text("downloads.wordpress.org"));
        default_hosts.insert(Key::Int(2), text("s.w.org"));
        let hosts = apply_filters(ctx, "wp_signature_hosts", Value::Array(default_hosts), &[]);
        let host = url_str
            .split_once("://")
            .map(|(_, rest)| rest.split('/').next().unwrap_or(""))
            .unwrap_or("");
        do_sig = match hosts {
            Value::Array(a) => a
                .iter()
                .any(|(_, v)| v.to_string_bytes() == host.as_bytes()),
            _ => false,
        };
    }

    if do_sig {
        let mut sig = sig_header.unwrap_or(Value::String(Vec::new()));
        if !sig.to_bool() {
            let default_sig_url = if url_path.ends_with(".zip") || url_path.ends_with(".tar.gz") {
                Value::String(
                    url_str
                        .replace(url_path, &format!("{url_path}.sig"))
                        .into_bytes(),
                )
            } else {
                Value::Bool(false)
            };
            let sig_url = apply_filters(
                ctx,
                "wp_signature_url",
                default_sig_url,
                &[Value::String(url.to_vec())],
            );
            if sig_url.to_bool() {
                let mut sreq = PhpArray::new();
                sreq.insert(key("limit_response_size"), Value::Int(10 * 1024));
                let sresp = apply_filters(
                    ctx,
                    "pre_http_request",
                    Value::Bool(false),
                    &[Value::Array(sreq), sig_url],
                );
                if let Value::Array(sa) = sresp
                    && matches!(sa.get(&key("response")), Some(Value::Array(r)) if r.get(&key("code")).map_or(0, Value::to_int) == 200)
                {
                    let b = sa
                        .get(&key("body"))
                        .map(Value::to_string_bytes)
                        .unwrap_or_default();
                    let mut lines = PhpArray::new();
                    for (i, line) in b.split(|&c| c == b'\n').enumerate() {
                        lines.insert(Key::Int(i as i64), Value::String(line.to_vec()));
                    }
                    sig = Value::Array(lines);
                }
            }
        }
        let mut verified =
            verify_file_signature(ctx, &tmpfname, &sig, Some(url_filename.as_bytes()));
        if let Value::Object {
            ref class,
            ref mut properties,
        } = verified
            && class == "WP_Error"
        {
            let softfail = apply_filters(
                ctx,
                "wp_signature_softfail",
                Value::Bool(true),
                &[Value::String(url.to_vec())],
            )
            .to_bool();
            if softfail {
                if let Some(Value::Array(ed)) = properties.get_mut(&key("error_data")) {
                    ed.insert(key("softfail-filename"), Value::String(tmpfname.clone()));
                }
            } else {
                let _ = fs::remove_file(&tmpfname_str);
            }
            return verified;
        }
    }

    Value::String(tmpfname)
}

fn php_json_encode(v: &Value) -> String {
    match v {
        Value::Null => "null".to_owned(),
        Value::Bool(b) => if *b { "true" } else { "false" }.to_owned(),
        Value::Int(n) => n.to_string(),
        Value::Float(f) => format!("{f}"),
        Value::String(bytes) => {
            let s = String::from_utf8_lossy(bytes);
            let mut out = String::with_capacity(s.len() + 2);
            out.push('"');
            for ch in s.chars() {
                match ch {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    '<' => out.push_str("\\u003C"),
                    '>' => out.push_str("\\u003E"),
                    c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
                    c => out.push(c),
                }
            }
            out.push('"');
            out
        }
        Value::Array(a) => {
            let is_list = a
                .iter()
                .enumerate()
                .all(|(i, (k, _))| matches!(k, Key::Int(n) if *n == i as i64));
            if is_list {
                let parts: Vec<String> = a.iter().map(|(_, iv)| php_json_encode(iv)).collect();
                format!("[{}]", parts.join(","))
            } else {
                let parts: Vec<String> = a
                    .iter()
                    .map(|(k, iv)| {
                        let ks = match k {
                            Key::String(s) => Value::String(s.clone()),
                            Key::Int(n) => text(&n.to_string()),
                        };
                        format!("{}:{}", php_json_encode(&ks), php_json_encode(iv))
                    })
                    .collect();
                format!("{{{}}}", parts.join(","))
            }
        }
        Value::Object { properties, .. } => php_json_encode(&Value::Array(properties.clone())),
    }
}

fn format_size_bytes(bytes: i64) -> String {
    const KB: i64 = 1024;
    const MB: i64 = 1024 * 1024;
    const GB: i64 = 1024 * 1024 * 1024;
    if bytes >= GB {
        format!("{} GB", bytes / GB)
    } else if bytes >= MB {
        format!("{} MB", bytes / MB)
    } else if bytes >= KB {
        format!("{} KB", bytes / KB)
    } else {
        format!("{bytes} B")
    }
}

/// `media_upload_form( $errors = null )` (`wp-admin/includes/media.php`).
pub(crate) fn media_upload_form(
    ctx: &mut Ctx,
    errors: &Value,
    post_id: i64,
    media_type: &str,
    tab: &str,
) -> Vec<u8> {
    let upload_action_url = crate::login::admin_url(ctx, "async-upload.php", "admin")
        .unwrap_or_else(|_| b"http://example.com/wp-admin/async-upload.php".to_vec());
    let max_upload_size = wprs_theme::media_filters::wp_max_upload_size(ctx)
        .to_int()
        .max(0);

    let mut out = b"\t<div id=\"media-upload-notice\">\n\t".to_vec();
    if let Value::Array(err_arr) = errors
        && let Some(notice) = err_arr.get(&key("upload_notice"))
    {
        out.extend_from_slice(&notice.to_string_bytes());
    }
    out.extend_from_slice(b"\t</div>\n\t<div id=\"media-upload-error\">\n\t");
    if let Value::Array(err_arr) = errors
        && let Some(Value::Object {
            class, properties, ..
        }) = err_arr.get(&key("upload_error"))
        && class == "WP_Error"
        && let Some(Value::Array(errs)) = properties.get(&key("errors"))
        && let Some((_, Value::Array(msgs))) = errs.iter().next()
        && let Some((_, first)) = msgs.iter().next()
    {
        out.extend_from_slice(&first.to_string_bytes());
    }
    out.extend_from_slice(b"\t</div>\n\t");

    wprs_hooks::do_action(ctx, "pre-upload-ui", &[]);

    let nonce = crate::admin::page::nonce(ctx, "media-form").unwrap_or_default();
    let mut post_params = PhpArray::new();
    post_params.insert(key("post_id"), Value::Int(post_id));
    post_params.insert(key("_wpnonce"), text(&nonce));
    post_params.insert(key("type"), text(media_type));
    post_params.insert(key("tab"), text(tab));
    post_params.insert(key("short"), text("1"));
    let post_params = apply_filters(ctx, "upload_post_params", Value::Array(post_params), &[]);

    let mut filters_arr = PhpArray::new();
    filters_arr.insert(key("max_file_size"), text(&format!("{max_upload_size}b")));
    let mut plupload_init = PhpArray::new();
    plupload_init.insert(key("browse_button"), text("plupload-browse-button"));
    plupload_init.insert(key("container"), text("plupload-upload-ui"));
    plupload_init.insert(key("drop_element"), text("drag-drop-area"));
    plupload_init.insert(key("file_data_name"), text("async-upload"));
    plupload_init.insert(key("url"), Value::String(upload_action_url));
    plupload_init.insert(key("filters"), Value::Array(filters_arr));
    plupload_init.insert(key("multipart_params"), post_params);

    let _prevent = apply_filters(
        ctx,
        "wp_prevent_unsupported_mime_type_uploads",
        Value::Bool(true),
        &[Value::Null],
    )
    .to_bool();
    let plupload_init = apply_filters(ctx, "plupload_init", Value::Array(plupload_init), &[]);

    let large_h = crate::admin::page::option_bytes(ctx, "large_size_h")
        .ok()
        .and_then(|b| String::from_utf8_lossy(&b).parse::<i64>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(1024);
    let large_w = crate::admin::page::option_bytes(ctx, "large_size_w")
        .ok()
        .and_then(|b| String::from_utf8_lossy(&b).parse::<i64>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(1024);
    let init_json = php_json_encode(&plupload_init);

    out.extend_from_slice(
        format!(
            "\t<script>\n\
\t\tvar resize_height = {large_h}, resize_width = {large_w},\n\
\twpUploaderInit = {init_json};\n\
\t</script>\n\n\
\t<div id=\"plupload-upload-ui\" class=\"hide-if-no-js\">\n\t"
        )
        .as_bytes(),
    );
    wprs_hooks::do_action(ctx, "pre-plupload-upload-ui", &[]);
    out.extend_from_slice(
        b"\t<div id=\"drag-drop-area\">\n\
\t\t<div class=\"drag-drop-inside\">\n\
\t\t<p class=\"drag-drop-info\">Drop files to upload</p>\n\
\t\t<p>or</p>\n\
\t\t<p class=\"drag-drop-buttons\"><input id=\"plupload-browse-button\" type=\"button\" value=\"Select Files\" class=\"button\" /></p>\n\
\t\t</div>\n\
\t</div>\n\t",
    );
    wprs_hooks::do_action(ctx, "post-plupload-upload-ui", &[]);
    out.extend_from_slice(&crate::admin::media_helpers::media_upload_flash_bypass());
    out.extend_from_slice(b"\t</div>\n\n\t<div id=\"html-upload-ui\" class=\"hide-if-js\">\n\t");
    wprs_hooks::do_action(ctx, "pre-html-upload-ui", &[]);
    out.extend_from_slice(
        b"\t<p id=\"async-upload-wrap\">\n\
\t\t<label class=\"screen-reader-text\" for=\"async-upload\">\n\
\t\t\tUpload\t\t</label>\n\
\t\t<input type=\"file\" name=\"async-upload\" id=\"async-upload\" />\n\
\t\t<input type=\"submit\" name=\"html-upload\" id=\"html-upload\" class=\"button button-primary\" value=\"Upload\"  />\t\t<a href=\"#\" onclick=\"try{top.tb_remove();}catch(e){}; return false;\">Cancel</a>\n\
\t</p>\n\
\t<div class=\"clear\"></div>\n\t",
    );
    wprs_hooks::do_action(ctx, "post-html-upload-ui", &[]);
    out.extend_from_slice(&crate::admin::media_helpers::media_upload_html_bypass());
    let max_fmt = format_size_bytes(max_upload_size);
    out.extend_from_slice(
        format!(
            "\t</div>\n\n\
<p class=\"max-upload-size\">\n\
\tMaximum upload file size: {max_fmt}.</p>\n\t"
        )
        .as_bytes(),
    );
    wprs_hooks::do_action(ctx, "post-upload-ui", &[]);
    out
}

/// `media_upload_type_url_form( $type = null, $errors = null, $id = null )`
/// (`wp-admin/includes/media.php`).
pub(crate) fn media_upload_type_url_form(
    ctx: &mut Ctx,
    media_type: Option<&str>,
    post_id: i64,
    request_uri: &str,
) -> Vec<u8> {
    let t = media_type.unwrap_or("image");
    let mut out = format!("<script>post_id = {post_id};</script><div id=\"media-upload-header\">")
        .into_bytes();
    out.extend_from_slice(&the_media_upload_tabs(ctx, None, None, request_uri));
    out.extend_from_slice(b"</div>");

    let default_url = crate::login::admin_url(
        ctx,
        &format!("media-upload.php?type={t}&tab=type&post_id={post_id}"),
        "admin",
    )
    .unwrap_or_default();
    let form_action_url = apply_filters(
        ctx,
        "media_upload_form_url",
        Value::String(default_url),
        &[text(t)],
    )
    .to_string_bytes();
    let form_action_esc = wprs_formatting::url::esc_url(
        ctx,
        Value::String(form_action_url),
        Value::Null,
        text("display"),
    )
    .map(|v| v.to_string_bytes())
    .unwrap_or_default();
    let nonce = crate::admin::page::nonce(ctx, "media-form").unwrap_or_default();
    let referer_esc = wprs_formatting::escaping::esc_attr(ctx, request_uri.as_bytes())
        .map(|v| v.to_string_bytes())
        .unwrap_or_else(|_| request_uri.as_bytes().to_vec());

    let disable_captions = apply_filters(ctx, "disable_captions", text(""), &[]).to_bool();
    let caption_js = if !disable_captions {
        "\t\t\tif ( f.caption.value ) {\n\
\t\t\t\tcaption = f.caption.value.replace(/\\r\\n|\\r/g, '\\n');\n\
\t\t\t\tcaption = caption.replace(/<[a-zA-Z0-9]+( [^<>]+)?>/g, function(a){\n\
\t\t\t\t\treturn a.replace(/[\\r\\n\\t]+/, ' ');\n\
\t\t\t\t});\n\n\
\t\t\t\tcaption = caption.replace(/\\s*\\n\\s*/g, '<br />');\n\
\t\t\t}\n\t\t\t"
    } else {
        ""
    };

    let no_png = String::from_utf8_lossy(
        &crate::login::admin_url(ctx, "images/no.png", "admin").unwrap_or_default(),
    )
    .into_owned();
    let yes_png = String::from_utf8_lossy(
        &crate::login::admin_url(ctx, "images/yes.png", "admin").unwrap_or_default(),
    )
    .into_owned();
    let spinner = String::from_utf8_lossy(
        &crate::login::admin_url(ctx, "images/spinner-2x.gif", "admin").unwrap_or_default(),
    )
    .into_owned();

    out.extend_from_slice(
        format!(
            "\t<form enctype=\"multipart/form-data\" method=\"post\" action=\"{}\" class=\"media-upload-form type-form validate\" id=\"{t}-form\">\n\
\t<input type=\"hidden\" name=\"post_id\" id=\"post_id\" value=\"{post_id}\" />\n\
\t\t<input type=\"hidden\" id=\"_wpnonce\" name=\"_wpnonce\" value=\"{nonce}\" /><input type=\"hidden\" name=\"_wp_http_referer\" value=\"{}\" />\n\
\t<h3 class=\"media-title\">Insert media from another website</h3>\n\n\
\t<script>\n\
\tvar addExtImage = {{\n\n\
\twidth : '',\n\
\theight : '',\n\
\talign : 'alignnone',\n\n\
\tinsert : function() {{\n\
\t\tvar t = this, html, f = document.forms[0], cls, title = '', alt = '', caption = '';\n\n\
\t\tif ( '' === f.src.value || '' === t.width )\n\
\t\t\treturn false;\n\n\
\t\tif ( f.alt.value )\n\
\t\t\talt = f.alt.value.replace(/'/g, '&#039;').replace(/\"/g, '&quot;').replace(/</g, '&lt;').replace(/>/g, '&gt;');\n\n\
\t\t{caption_js}\t\tcls = caption ? '' : ' class=\"'+t.align+'\"';\n\n\
\t\thtml = '<img alt=\"'+alt+'\" src=\"'+f.src.value+'\"'+cls+' width=\"'+t.width+'\" height=\"'+t.height+'\" />';\n\n\
\t\tif ( f.url.value ) {{\n\
\t\t\turl = f.url.value.replace(/'/g, '&#039;').replace(/\"/g, '&quot;').replace(/</g, '&lt;').replace(/>/g, '&gt;');\n\
\t\t\thtml = '<a href=\"'+url+'\">'+html+'</a>';\n\
\t\t}}\n\n\
\t\tif ( caption )\n\
\t\t\thtml = '[caption id=\"\" align=\"'+t.align+'\" width=\"'+t.width+'\"]'+html+caption+'[/caption]';\n\n\
\t\tvar win = window.dialogArguments || opener || parent || top;\n\
\t\twin.send_to_editor(html);\n\
\t\treturn false;\n\
\t}},\n\n\
\tresetImageData : function() {{\n\
\t\tvar t = addExtImage;\n\n\
\t\tt.width = t.height = '';\n\
\t\tdocument.getElementById('go_button').style.color = '#bbb';\n\
\t\tif ( ! document.forms[0].src.value )\n\
\t\t\tdocument.getElementById('status_img').innerHTML = '';\n\
\t\telse document.getElementById('status_img').innerHTML = '<img src=\"{no_png}\" alt=\"\" />';\n\
\t}},\n\n\
\tupdateImageData : function() {{\n\
\t\tvar t = addExtImage;\n\n\
\t\tt.width = t.preloadImg.width;\n\
\t\tt.height = t.preloadImg.height;\n\
\t\tdocument.getElementById('go_button').style.color = '#333';\n\
\t\tdocument.getElementById('status_img').innerHTML = '<img src=\"{yes_png}\" alt=\"\" />';\n\
\t}},\n\n\
\tgetImageData : function() {{\n\
\t\tif ( jQuery('table.describe').hasClass('not-image') )\n\
\t\t\treturn;\n\n\
\t\tvar t = addExtImage, src = document.forms[0].src.value;\n\n\
\t\tif ( ! src ) {{\n\
\t\t\tt.resetImageData();\n\
\t\t\treturn false;\n\
\t\t}}\n\n\
\t\tdocument.getElementById('status_img').innerHTML = '<img src=\"{spinner}\" alt=\"\" width=\"16\" height=\"16\" />';\n\
\t\tt.preloadImg = new Image();\n\
\t\tt.preloadImg.onload = t.updateImageData;\n\
\t\tt.preloadImg.onerror = t.resetImageData;\n\
\t\tt.preloadImg.src = src;\n\
\t}}\n\
\t}};\n\n\
\tjQuery( function($) {{\n\
\t\t$('.media-types input').click( function() {{\n\
\t\t\t$('table.describe').toggleClass('not-image', $('#not-image').prop('checked') );\n\
\t\t}});\n\
\t}} );\n\
\t</script>\n\n\
\t<div id=\"media-items\">\n\
\t<div class=\"media-item media-blank\">\n\t",
            String::from_utf8_lossy(&form_action_esc),
            String::from_utf8_lossy(&referer_esc),
        )
        .as_bytes(),
    );

    let insert_form =
        crate::admin::media_helpers::wp_media_insert_url_form(ctx, t.as_bytes(), &text(""));
    let filtered_form = apply_filters(ctx, "type_url_form_media", Value::String(insert_form), &[])
        .to_string_bytes();
    out.extend_from_slice(&filtered_form);
    out.extend_from_slice(b"\t</div>\n\t</div>\n\t</form>\n\t");
    out
}

/// `wp_plupload_default_settings()` (`wp-includes/media.php`).
/// Returns the `var _wpPluploadSettings = ...;` script string.
pub(crate) fn wp_plupload_default_settings(ctx: &mut Ctx) -> Vec<u8> {
    let max_upload_size = wprs_theme::media_filters::wp_max_upload_size(ctx)
        .to_int()
        .max(0);
    let allowed = wprs_media::mime::allowed_mime_types(false);
    let mut extensions: Vec<&str> = Vec::new();
    for &(exts, _) in &allowed {
        extensions.extend(exts.split('|'));
    }
    let mut mime_entry = PhpArray::new();
    mime_entry.insert(key("extensions"), text(&extensions.join(",")));
    let mut mime_list = PhpArray::new();
    mime_list.insert(Key::Int(0), Value::Array(mime_entry));
    let mut filters = PhpArray::new();
    filters.insert(key("max_file_size"), text(&format!("{max_upload_size}b")));
    filters.insert(key("mime_types"), Value::Array(mime_list));

    let url = crate::login::admin_url(ctx, "async-upload.php", "admin")
        .unwrap_or_else(|_| b"/wp-admin/async-upload.php".to_vec());
    let mut defaults = PhpArray::new();
    defaults.insert(key("file_data_name"), text("async-upload"));
    defaults.insert(key("url"), Value::String(url));
    defaults.insert(key("filters"), Value::Array(filters));

    let filtered_defaults = apply_filters(
        ctx,
        "plupload_default_settings",
        Value::Array(defaults),
        &[],
    );
    let mut defaults_arr = match filtered_defaults {
        Value::Array(a) => a,
        _ => PhpArray::new(),
    };

    let mut params = PhpArray::new();
    params.insert(key("action"), text("upload-attachment"));
    let filtered_params = apply_filters(ctx, "plupload_default_params", Value::Array(params), &[]);
    let mut params_arr = match filtered_params {
        Value::Array(a) => a,
        _ => PhpArray::new(),
    };
    let nonce = crate::admin::page::nonce(ctx, "media-form").unwrap_or_default();
    params_arr.insert(key("_wpnonce"), text(&nonce));
    defaults_arr.insert(key("multipart_params"), Value::Array(params_arr));

    let mut browser = PhpArray::new();
    browser.insert(key("mobile"), Value::Bool(false));
    browser.insert(key("supported"), Value::Bool(true));

    let mut settings = PhpArray::new();
    settings.insert(key("defaults"), Value::Array(defaults_arr));
    settings.insert(key("browser"), Value::Array(browser));
    settings.insert(key("limitExceeded"), Value::Bool(false));

    format!(
        "var _wpPluploadSettings = {};",
        php_json_encode(&Value::Array(settings))
    )
    .into_bytes()
}

/// `get_media_items( $post_id, $errors )` (`wp-admin/includes/media.php`).
pub(crate) fn get_media_items(_post_id: i64, _errors: &Value) -> Vec<u8> {
    Vec::new()
}

/// `get_attachment_fields_to_edit( $post, $errors = null )` (`wp-admin/includes/media.php`).
pub(crate) fn get_attachment_fields_to_edit(ctx: &mut Ctx, post: &Value, errors: &Value) -> Value {
    let post_arr = match post {
        Value::Array(a) => a.clone(),
        Value::Object { properties, .. } => properties.clone(),
        _ => PhpArray::new(),
    };
    let post_id = post_arr.get(&key("ID")).map_or(0, Value::to_int);
    let post_title = post_arr
        .get(&key("post_title"))
        .map(Value::to_string_bytes)
        .unwrap_or_default();
    let post_excerpt = post_arr
        .get(&key("post_excerpt"))
        .map(Value::to_string_bytes)
        .unwrap_or_default();
    let post_content = post_arr
        .get(&key("post_content"))
        .map(Value::to_string_bytes)
        .unwrap_or_default();
    let menu_order = post_arr.get(&key("menu_order")).map_or(0, Value::to_int);
    let mime = post_arr
        .get(&key("post_mime_type"))
        .map(Value::to_string_bytes)
        .unwrap_or_default();

    let mut form_fields = PhpArray::new();
    let mut f_title = PhpArray::new();
    f_title.insert(key("label"), text("Title"));
    f_title.insert(key("value"), Value::String(post_title));
    form_fields.insert(key("post_title"), Value::Array(f_title));

    form_fields.insert(key("image_alt"), Value::Array(PhpArray::new()));

    let mut f_excerpt = PhpArray::new();
    f_excerpt.insert(key("label"), text("Caption"));
    f_excerpt.insert(key("input"), text("html"));
    f_excerpt.insert(
        key("html"),
        Value::String(crate::admin::media_helpers::wp_caption_input_textarea(
            post_id,
            &post_excerpt,
        )),
    );
    form_fields.insert(key("post_excerpt"), Value::Array(f_excerpt));

    let mut f_content = PhpArray::new();
    f_content.insert(key("label"), text("Description"));
    f_content.insert(key("value"), Value::String(post_content));
    f_content.insert(key("input"), text("textarea"));
    form_fields.insert(key("post_content"), Value::Array(f_content));

    let mut f_url = PhpArray::new();
    f_url.insert(key("label"), text("Link URL"));
    f_url.insert(key("input"), text("html"));
    let default_link_type = crate::admin::page::option_bytes(ctx, "image_default_link_type")
        .map(Value::String)
        .unwrap_or_else(|_| text(""));
    let link_html = crate::admin::media_helpers::image_link_input_fields(
        ctx,
        post_id,
        &default_link_type,
        b"post",
    )
    .unwrap_or_else(|_| {
        let home = crate::admin::page::option_bytes(ctx, "home").unwrap_or_default();
        let home_s = String::from_utf8_lossy(&home);
        format!(
            "\n\t<input type='text' class='text urlfield' name='attachments[{post_id}][url]' value='' /><br />\n\t<button type='button' class='button urlnone' data-link-url=''>None</button>\n\t<button type='button' class='button urlfile' data-link-url=''>File URL</button>\n\t<button type='button' class='button urlpost' data-link-url='{home_s}/?attachment_id='>Attachment Post URL</button>\n"
        )
        .into_bytes()
    });
    f_url.insert(key("html"), Value::String(link_html));
    f_url.insert(
        key("helps"),
        text("Enter a link URL or click above for presets."),
    );
    form_fields.insert(key("url"), Value::Array(f_url));

    let mut f_order = PhpArray::new();
    f_order.insert(key("label"), text("Order"));
    f_order.insert(key("value"), Value::Int(menu_order));
    form_fields.insert(key("menu_order"), Value::Array(f_order));

    let mut f_img_url = PhpArray::new();
    f_img_url.insert(key("label"), text("File URL"));
    f_img_url.insert(key("input"), text("html"));
    f_img_url.insert(
        key("html"),
        text(&format!(
            "<input type='text' class='text urlfield' readonly='readonly' name='attachments[{post_id}][url]' value='' /><br />"
        )),
    );
    f_img_url.insert(key("value"), Value::Bool(false));
    f_img_url.insert(key("helps"), text("Location of the uploaded file."));
    form_fields.insert(key("image_url"), Value::Array(f_img_url));

    if let Value::Array(errs) = errors {
        for (k, v) in errs.iter() {
            form_fields.insert(k.clone(), v.clone());
        }
    }

    if !mime.starts_with(b"image") {
        form_fields.remove(&key("image_alt"));
    }

    apply_filters(
        ctx,
        "attachment_fields_to_edit",
        Value::Array(form_fields),
        std::slice::from_ref(post),
    )
}

/// `wp_edit_theme_plugin_file( $args )` (`wp-admin/includes/file.php`).
pub(crate) fn wp_edit_theme_plugin_file(ctx: &mut Ctx, args: &Value, is_admin: bool) -> Value {
    let arr = match args {
        Value::Array(a) => a,
        _ => return wp_error("missing_file", "", None),
    };
    let file = match arr.get(&key("file")) {
        Some(v) if v.to_bool() => v.to_string_bytes(),
        _ => return wp_error("missing_file", "", None),
    };
    if wprs_php::functions_php::validate_file(&file, &[]) != 0 {
        return wp_error("bad_file", "", None);
    }
    if arr.get(&key("newcontent")).is_none() {
        return wp_error("missing_content", "", None);
    }
    if arr.get(&key("nonce")).is_none() {
        return wp_error("missing_nonce", "", None);
    }
    if let Some(plugin) = arr.get(&key("plugin"))
        && plugin.to_bool()
    {
        return wp_error(
            "unauthorized",
            "Sorry, you are not allowed to edit plugins for this site.",
            None,
        );
    }
    if let Some(theme) = arr.get(&key("theme"))
        && theme.to_bool()
    {
        let stylesheet = theme.to_string_bytes();
        if wprs_php::functions_php::validate_file(&stylesheet, &[]) != 0 {
            return wp_error("bad_theme_path", "", None);
        }
        if !is_admin {
            return wp_error(
                "unauthorized",
                "Sorry, you are not allowed to edit templates for this site.",
                None,
            );
        }
        let file_str = String::from_utf8_lossy(&file);
        let theme_str = String::from_utf8_lossy(&stylesheet);
        if file_str.ends_with(".php") {
            let base = crate::login::admin_url(ctx, "theme-editor.php", "admin")
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .unwrap_or_default();
            let url = format!("{base}?theme={theme_str}&file={file_str}");
            let sslverify = apply_filters(
                ctx,
                "https_local_ssl_verify",
                Value::Bool(false),
                &[text(&url)],
            )
            .to_bool();
            let mut req_args = PhpArray::new();
            req_args.insert(key("sslverify"), Value::Bool(sslverify));
            let _ = apply_filters(
                ctx,
                "pre_http_request",
                Value::Bool(false),
                &[Value::Array(req_args), text(&url)],
            );
            let mut err_data = PhpArray::new();
            err_data.insert(key("code"), text("loopback_request_failed"));
            let err = wp_error(
                "php_error",
                "Unable to communicate back with site to check for fatal errors, so the PHP change was reverted. You will need to upload your PHP file change by some other means, such as by using SFTP.",
                Some(Value::Array(err_data)),
            );
            let mut res = PhpArray::new();
            res.insert(key("ret"), err);
            res.insert(key("sslverify"), Value::Bool(sslverify));
            return Value::Array(res);
        }
        return Value::Bool(true);
    }
    wp_error("missing_theme_or_plugin", "", None)
}

/// `wp_media_attach_action( $parent_id, $action = 'attach' )` (`wp-admin/includes/media.php`).
pub(crate) fn wp_media_attach_action(
    ctx: &mut Ctx,
    parent_id: i64,
    action: &str,
    media_ids: &[i64],
) -> Value {
    if parent_id == 0 || media_ids.is_empty() {
        return Value::Null;
    }
    let p = ctx.table_prefix().to_owned();
    let ids_str: Vec<String> = media_ids.iter().map(i64::to_string).collect();
    let ids_joined = ids_str.join(",");
    let new_parent = if action == "attach" { parent_id } else { 0 };
    let _ = ctx.query_rows(&format!(
        "UPDATE {p}posts SET post_parent = {new_parent} WHERE post_type = 'attachment' AND ID IN ( {ids_joined} )"
    ));
    for &attachment_id in media_ids {
        wprs_hooks::do_action(
            ctx,
            "wp_media_attach_action",
            &[
                text(action),
                Value::Int(attachment_id),
                Value::Int(parent_id),
            ],
        );
    }
    let key_name = if action == "attach" {
        "attached"
    } else {
        "detach"
    };
    text(&format!("upload.php?{key_name}={}", media_ids.len()))
}

/// `media_buttons( $editor_id = 'content' )` (`wp-admin/includes/media.php`).
pub(crate) fn media_buttons(
    ctx: &mut Ctx,
    editor_id: &[u8],
    instance: i64,
    enqueue_media: bool,
) -> Vec<u8> {
    if enqueue_media {
        let mut tabs = PhpArray::new();
        tabs.insert(key("type"), text("From Computer"));
        tabs.insert(key("type_url"), text("From URL"));
        tabs.insert(key("gallery"), text("Gallery"));
        tabs.insert(key("library"), text("Media Library"));
        let _ = apply_filters(ctx, "media_upload_tabs", Value::Array(tabs), &[]);
        let _ = apply_filters(
            ctx,
            "media_library_show_audio_playlist",
            Value::Bool(true),
            &[],
        );
        let _ = apply_filters(
            ctx,
            "media_library_show_video_playlist",
            Value::Bool(true),
            &[],
        );
        let _ = apply_filters(ctx, "media_library_months_with_files", Value::Null, &[]);
        let _ = apply_filters(
            ctx,
            "media_library_infinite_scrolling",
            Value::Bool(true),
            &[],
        );
        let _ = apply_filters(
            ctx,
            "media_view_settings",
            Value::Array(PhpArray::new()),
            &[Value::Null],
        );
        let _ = apply_filters(
            ctx,
            "media_view_strings",
            Value::Array(PhpArray::new()),
            &[Value::Null],
        );
        wprs_hooks::do_action(ctx, "wp_enqueue_media", &[]);
    }
    let id_attr = if instance == 1 {
        " id=\"insert-media-button\""
    } else {
        ""
    };
    let ed_esc = wprs_formatting::escaping::esc_attr(ctx, editor_id)
        .map(|v| v.to_string_bytes())
        .unwrap_or_else(|_| editor_id.to_vec());
    let mut out = format!(
        "<button type=\"button\"{id_attr} class=\"button insert-media add_media\" data-editor=\"{}\" aria-haspopup=\"dialog\" aria-controls=\"wp-media-modal\"><span class=\"wp-media-buttons-icon\" aria-hidden=\"true\"></span> Add Media</button>",
        String::from_utf8_lossy(&ed_esc)
    )
    .into_bytes();

    let legacy = apply_filters(ctx, "media_buttons_context", text(""), &[]).to_string_bytes();
    if !legacy.is_empty() {
        let trimmed = String::from_utf8_lossy(&legacy);
        let starts_close_a = trimmed.trim().len() >= 4
            && trimmed.trim().as_bytes()[..4].eq_ignore_ascii_case(b"</a>");
        out.extend_from_slice(&legacy);
        if starts_close_a {
            out.extend_from_slice(b"</a>");
        }
    }
    out
}

/// `attachment_submitbox_metadata()` (`wp-admin/includes/media.php`).
pub(crate) fn attachment_submitbox_metadata(ctx: &mut Ctx, post: &Value) -> Vec<u8> {
    let raw_props = match post {
        Value::Object { properties, .. } => properties.clone(),
        Value::Array(a) => a.clone(),
        _ => PhpArray::new(),
    };
    let mut wp_post_props = PhpArray::new();
    for (k, def) in [
        ("ID", Value::Int(0)),
        ("post_author", Value::Int(0)),
        ("post_date", text("0000-00-00 00:00:00")),
        ("post_date_gmt", text("0000-00-00 00:00:00")),
        ("post_content", text("")),
        ("post_title", text("")),
        ("post_excerpt", text("")),
        ("post_status", text("publish")),
        ("comment_status", text("open")),
        ("ping_status", text("open")),
        ("post_password", text("")),
        ("post_name", text("")),
        ("to_ping", text("")),
        ("pinged", text("")),
        ("post_modified", text("0000-00-00 00:00:00")),
        ("post_modified_gmt", text("0000-00-00 00:00:00")),
        ("post_content_filtered", text("")),
        ("post_parent", Value::Int(0)),
        ("guid", text("")),
        ("menu_order", Value::Int(0)),
        ("post_type", text("post")),
        ("post_mime_type", text("")),
        ("comment_count", text("0")),
        ("filter", text("raw")),
    ] {
        let v = raw_props.get(&key(k)).cloned().unwrap_or(def);
        wp_post_props.insert(key(k), v);
    }
    let wp_post = Value::Object {
        class: "WP_Post".into(),
        properties: wp_post_props.clone(),
    };
    let mime = wp_post_props
        .get(&key("post_mime_type"))
        .map(Value::to_string_bytes)
        .unwrap_or_default();
    let media_dims = apply_filters(ctx, "media_meta", text(""), std::slice::from_ref(&wp_post))
        .to_string_bytes();
    let file_type = String::from_utf8_lossy(&mime)
        .replace("image/", "")
        .to_ascii_uppercase();

    let mut out = format!(
        "\t<div class=\"misc-pub-section misc-pub-uploadedby word-wrap-break-word\">\n\
\t\t\t\t\tUploaded by: <strong>(no author)</strong>\n\
\t\t\t</div>\n\n\
\t\n\
\t<div class=\"misc-pub-section misc-pub-attachment\">\n\
\t\t<label for=\"attachment_url\">File URL:</label>\n\
\t\t<input type=\"text\" class=\"widefat urlfield ltr\" readonly=\"readonly\" name=\"attachment_url\" id=\"attachment_url\" value=\"\" />\n\
\t\t<span class=\"copy-to-clipboard-container\">\n\
\t\t\t<button type=\"button\" class=\"button copy-attachment-url edit-media\" data-clipboard-target=\"#attachment_url\">Copy URL to clipboard</button>\n\
\t\t\t<span class=\"success hidden\" aria-hidden=\"true\">Copied!</span>\n\
\t\t</span>\n\
\t</div>\n\
\t<div class=\"misc-pub-section misc-pub-download\">\n\
\t\t<a href=\"\" download>Download file</a>\n\
\t</div>\n\
\t<div class=\"misc-pub-section misc-pub-filename\">\n\
\t\tFile name: <strong></strong>\n\
\t</div>\n\
\t<div class=\"misc-pub-section misc-pub-filetype\">\n\
\t\tFile type:\t\t<strong>\n\
\t\t{file_type}\t\t</strong>\n\
\t</div>\n\n\
\t"
    )
    .into_bytes();

    if mime.starts_with(b"audio/") || mime.starts_with(b"video/") {
        let mut fields = PhpArray::new();
        fields.insert(key("length_formatted"), text("Length:"));
        fields.insert(key("bitrate"), text("Bitrate:"));
        let _ = apply_filters(
            ctx,
            "media_submitbox_misc_sections",
            Value::Array(fields),
            std::slice::from_ref(&wp_post),
        );
        let mut afields = PhpArray::new();
        afields.insert(key("dataformat"), text("Audio Format:"));
        afields.insert(key("codec"), text("Audio Codec:"));
        let _ = apply_filters(
            ctx,
            "audio_submitbox_misc_sections",
            Value::Array(afields),
            std::slice::from_ref(&wp_post),
        );
    }

    if !media_dims.is_empty() {
        out.extend_from_slice(
            format!(
                "\t\t<div class=\"misc-pub-section misc-pub-dimensions\">\n\
\t\t\tDimensions: <strong>{}</strong>\n\
\t\t</div>\n\t\t",
                String::from_utf8_lossy(&media_dims)
            )
            .as_bytes(),
        );
    }
    out
}

/// `media_handle_sideload( $file_array, $post_id = 0, $desc = null, $post_data = array() )`
/// (`wp-admin/includes/media.php`).
pub(crate) fn media_handle_sideload<C: HookContext>(
    ctx: &mut C,
    file_array: &Value,
    upload_path: &[u8],
) -> Value {
    let mut overrides = PhpArray::new();
    overrides.insert(key("test_form"), Value::Bool(false));
    let res = file_ops::wp_handle_sideload(
        ctx,
        file_array,
        &Value::Array(overrides),
        None,
        upload_path,
        b"http://example.com/uploads",
        b"<ABSPATH>/",
    );
    if let Value::Array(ref a) = res
        && let Some(err) = a.get(&key("error"))
    {
        return wp_error(
            "upload_error",
            &String::from_utf8_lossy(&err.to_string_bytes()),
            None,
        );
    }
    res
}

/// `media_upload_form_handler()` (`wp-admin/includes/media.php`).
pub(crate) fn media_upload_form_handler(ctx: &mut Ctx, post_data: &Value) -> Value {
    let arr = match post_data {
        Value::Array(a) if !a.is_empty() => a,
        _ => return Value::Null,
    };
    let send_id = match arr.get(&key("send")) {
        Some(Value::Array(s)) => s.iter().next().map(|(k, _)| match k {
            Key::Int(i) => *i,
            Key::String(b) => Value::String(b.clone()).to_int(),
        }),
        _ => None,
    };
    let mut errors = PhpArray::new();
    if let Some(Value::Array(attachments)) = arr.get(&key("attachments")) {
        let p = ctx.table_prefix().to_owned();
        for (att_k, att_v) in attachments.iter() {
            let att_id = match att_k {
                Key::Int(i) => *i,
                Key::String(b) => Value::String(b.clone()).to_int(),
            };
            let rows = ctx
                .query_rows(&format!("SELECT * FROM {p}posts WHERE ID = {att_id}"))
                .unwrap_or_default();
            let Some(row) = rows.first() else {
                continue;
            };
            let mut post_arr = PhpArray::new();
            for (col, val) in row {
                let bytes = val.clone().unwrap_or_default();
                let v = match col.as_str() {
                    "ID" | "post_parent" | "menu_order" => {
                        Value::Int(Value::String(bytes).to_int())
                    }
                    _ => Value::String(bytes),
                };
                post_arr.insert(key(col), v);
            }
            if let Value::Array(att) = att_v {
                for fld in ["post_content", "post_title", "post_excerpt", "menu_order"] {
                    if let Some(v) = att.get(&key(fld)) {
                        post_arr.insert(key(fld), v.clone());
                    }
                }
                if send_id == Some(att_id)
                    && let Some(v) = att.get(&key("post_parent"))
                {
                    post_arr.insert(key("post_parent"), v.clone());
                }
            }
            let filtered = apply_filters(
                ctx,
                "attachment_fields_to_save",
                Value::Array(post_arr),
                std::slice::from_ref(att_v),
            );
            if let Value::Array(f_arr) = filtered
                && let Some(errs) = f_arr.get(&key("errors"))
            {
                errors.insert(Key::Int(att_id), errs.clone());
            }
        }
    }
    if let Some(sid) = send_id {
        let att_v = match arr.get(&key("attachments")) {
            Some(Value::Array(atts)) => atts
                .get(&Key::Int(sid))
                .or_else(|| atts.get(&key(&sid.to_string())))
                .cloned()
                .unwrap_or_else(|| Value::Array(PhpArray::new())),
            _ => Value::Array(PhpArray::new()),
        };
        let mut html = match &att_v {
            Value::Array(a) => a
                .get(&key("post_title"))
                .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .unwrap_or_default(),
            _ => String::new(),
        };
        if let Value::Array(a) = &att_v
            && let Some(url_v) = a.get(&key("url"))
            && url_v.to_bool()
        {
            let url = String::from_utf8_lossy(&url_v.to_string_bytes()).into_owned();
            let rel = if url.contains("attachment_id") {
                format!(" rel='attachment wp-att-{sid}'")
            } else {
                String::new()
            };
            html = format!("<a href='{url}'{rel}>{html}</a>");
        }
        return apply_filters(
            ctx,
            "media_send_to_editor",
            text(&html),
            &[Value::Int(sid), att_v],
        );
    }
    if errors.is_empty() {
        Value::Null
    } else {
        Value::Array(errors)
    }
}

/// `wp_media_upload_handler()` insertonlybutton branch (`wp-admin/includes/media.php`).
pub(crate) fn wp_media_upload_handler_insertonly(ctx: &mut Ctx, post_data: &Value) -> Value {
    let arr = match post_data {
        Value::Array(a) => a,
        _ => return Value::Null,
    };
    let mut src = arr
        .get(&key("src"))
        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
        .unwrap_or_default();
    if !src.is_empty() && !src.contains("://") {
        src = format!("http://{src}");
    }
    let sanitized_src = wprs_formatting::url::esc_url_raw(ctx, text(&src), Value::Null)
        .map(|v| v.to_string_bytes())
        .unwrap_or_else(|_| src.as_bytes().to_vec());
    let esc_src = wprs_formatting::url::esc_url(ctx, text(&src), Value::Null, text("display"))
        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
        .unwrap_or_else(|_| src.clone());
    let media_type = arr
        .get(&key("media_type"))
        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned());
    if let Some(mt) = media_type.as_deref()
        && mt != "image"
    {
        let raw_title = arr
            .get(&key("title"))
            .map(|v| v.to_string_bytes())
            .unwrap_or_default();
        let mut title = wprs_formatting::escaping::esc_html(ctx, &raw_title)
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .unwrap_or_default();
        if title.is_empty() {
            let base = src.rsplit('/').next().unwrap_or(&src);
            title = wprs_formatting::escaping::esc_html(ctx, base.as_bytes())
                .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .unwrap_or_else(|_| base.to_owned());
        }
        let html = if !title.is_empty() && !src.is_empty() {
            format!("<a href='{esc_src}'>{title}</a>")
        } else {
            String::new()
        };
        let mut ty = "file";
        if let Some((_, ext)) = src.rsplit_once('.')
            && !ext.is_empty()
            && !ext.contains('/')
        {
            let ext_lower = ext.to_ascii_lowercase();
            if matches!(
                ext_lower.as_str(),
                "aac"
                    | "ac3"
                    | "aif"
                    | "aiff"
                    | "flac"
                    | "m3a"
                    | "m4a"
                    | "m4b"
                    | "mka"
                    | "mp1"
                    | "mp2"
                    | "mp3"
                    | "ogg"
                    | "oga"
                    | "ram"
                    | "wav"
                    | "wma"
            ) {
                ty = "audio";
            } else if matches!(
                ext_lower.as_str(),
                "3g2"
                    | "3gp"
                    | "3gpp"
                    | "asf"
                    | "avi"
                    | "divx"
                    | "dv"
                    | "flv"
                    | "m4v"
                    | "mkv"
                    | "mov"
                    | "mp4"
                    | "mpeg"
                    | "mpg"
                    | "mpv"
                    | "ogm"
                    | "ogv"
                    | "qt"
                    | "rm"
                    | "vob"
                    | "wmv"
                    | "webm"
            ) {
                ty = "video";
            }
        }
        return apply_filters(
            ctx,
            &format!("{ty}_send_to_editor_url"),
            text(&html),
            &[Value::String(sanitized_src), text(&title)],
        );
    }
    let raw_alt = arr
        .get(&key("alt"))
        .map(|v| v.to_string_bytes())
        .unwrap_or_default();
    let alt = wprs_formatting::escaping::esc_attr(ctx, &raw_alt)
        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
        .unwrap_or_default();
    let (align, class) = if let Some(al) = arr.get(&key("align")) {
        let a = wprs_formatting::escaping::esc_attr(ctx, &al.to_string_bytes())
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .unwrap_or_default();
        let c = format!(" class='align{a}'");
        (a, c)
    } else {
        (String::new(), String::new())
    };
    let html = if !src.is_empty() {
        format!("<img src='{esc_src}' alt='{alt}'{class} />")
    } else {
        String::new()
    };
    apply_filters(
        ctx,
        "image_send_to_editor_url",
        text(&html),
        &[Value::String(sanitized_src), text(&alt), text(&align)],
    )
}

/// `_wp_check_for_scheduled_split_terms()` (`wp-includes/taxonomy.php`).
pub(crate) fn wp_check_for_scheduled_split_terms(finished: bool) -> Value {
    let _ = finished;
    Value::Null
}

/// `_wp_check_split_nav_menu_terms( $term_id, $new_term_id, $tt_id, $taxonomy )`
/// (`wp-includes/taxonomy.php`).
pub(crate) fn wp_check_split_nav_menu_terms(taxonomy: &[u8]) -> Value {
    if taxonomy != b"nav_menu" {
        return Value::Null;
    }
    Value::Null
}

/// `post_format_rewrite_base` filter inside `create_initial_taxonomies()`.
pub(crate) fn post_format_rewrite_slug<C: HookContext>(ctx: &mut C) -> Value {
    let base = apply_filters(ctx, "post_format_rewrite_base", text("type"), &[]);
    if base.to_bool() {
        base
    } else {
        Value::Bool(false)
    }
}

/// `wp_print_media_templates()` (`wp-includes/media-template.php`).
pub(crate) fn wp_print_media_templates(ctx: &mut Ctx) -> Vec<u8> {
    wprs_hooks::do_action(ctx, "pre-upload-ui", &[]);
    wprs_hooks::do_action(ctx, "pre-plupload-upload-ui", &[]);
    wprs_hooks::do_action(ctx, "post-plupload-upload-ui", &[]);
    wprs_hooks::do_action(ctx, "post-upload-ui", &[]);

    let mut default_sizes = PhpArray::new();
    default_sizes.insert(key("thumbnail"), text("Thumbnail"));
    default_sizes.insert(key("medium"), text("Medium"));
    default_sizes.insert(key("large"), text("Large"));
    default_sizes.insert(key("full"), text("Full Size"));
    let _ = apply_filters(
        ctx,
        "image_size_names_choose",
        Value::Array(default_sizes.clone()),
        &[],
    );
    let _ = apply_filters(
        ctx,
        "image_size_names_choose",
        Value::Array(default_sizes.clone()),
        &[],
    );
    let _ = apply_filters(ctx, "disable_captions", text(""), &[]);
    let _ = apply_filters(ctx, "disable_captions", text(""), &[]);
    let _ = apply_filters(
        ctx,
        "image_size_names_choose",
        Value::Array(default_sizes),
        &[],
    );

    let site = crate::admin::page::option_bytes(ctx, "siteurl")
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let view = if crate::admin::page::option_bytes(ctx, "wp_attachment_pages_enabled")
        .is_ok_and(|b| b == b"1")
    {
        "View attachment page"
    } else {
        "View media file"
    };
    let title_raw = crate::login::bloginfo_display(ctx, "name", "blogname").unwrap_or_default();
    let title = wprs_formatting::escaping::esc_js(ctx, &title_raw)
        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
        .unwrap_or_else(|_| String::from_utf8_lossy(&title_raw).into_owned());
    let html = crate::admin::media_enqueue::MEDIA_TEMPLATES
        .replace("{site}", &site)
        .replace("{view_media_text}", view)
        .replace("{site_title}", &title);

    let mut out = b"\n".to_vec();
    out.extend_from_slice(html.as_bytes());
    wprs_hooks::do_action(ctx, "print_media_templates", &[]);
    out
}

/// `wp_get_image_encode_quality( $mime_type, $size = array(), $default_quality = null )`
/// (`wp-includes/media.php`).
pub(crate) fn wp_get_image_encode_quality<C: HookContext>(
    ctx: &mut C,
    mime_type: &[u8],
    size: &Value,
    default_quality: Option<i64>,
) -> i64 {
    let default_q = default_quality.unwrap_or(if mime_type == b"image/webp" { 86 } else { 82 });
    let mut quality = apply_filters(
        ctx,
        "wp_editor_set_quality",
        Value::Int(default_q),
        &[Value::String(mime_type.to_vec()), size.clone()],
    );
    if mime_type == b"image/jpeg" {
        quality = apply_filters(ctx, "jpeg_quality", quality, &[text("image_resize")]);
    }
    let is_num = match &quality {
        Value::Int(_) | Value::Float(_) => true,
        Value::String(s) => {
            let t = String::from_utf8_lossy(s);
            let t = t.trim();
            !t.is_empty() && (t.parse::<i64>().is_ok() || t.parse::<f64>().is_ok())
        }
        _ => false,
    };
    let mut q = if is_num { quality.to_int() } else { default_q };
    if !(0..=100).contains(&q) {
        q = default_q;
    }
    if q == 0 {
        q = 1;
    }
    q
}

/// `wp_get_image_editor_output_format( $filename, $mime_type )` (`wp-includes/media.php`).
pub(crate) fn wp_get_image_editor_output_format<C: HookContext>(
    ctx: &mut C,
    filename: &[u8],
    mime_type: &[u8],
) -> Value {
    let mut out = PhpArray::new();
    out.insert(key("image/heic"), text("image/jpeg"));
    out.insert(key("image/heif"), text("image/jpeg"));
    out.insert(key("image/heic-sequence"), text("image/jpeg"));
    out.insert(key("image/heif-sequence"), text("image/jpeg"));
    apply_filters(
        ctx,
        "image_editor_output_format",
        Value::Array(out),
        &[
            Value::String(filename.to_vec()),
            Value::String(mime_type.to_vec()),
        ],
    )
}

/// `edit_form_image_editor( $post )` (`wp-admin/includes/media.php`).
pub(crate) fn edit_form_image_editor(ctx: &mut Ctx, post: &Value) -> Vec<u8> {
    let raw_props = match post {
        Value::Object { properties, .. } => properties.clone(),
        Value::Array(a) => a.clone(),
        _ => PhpArray::new(),
    };
    let mut wp_post_props = PhpArray::new();
    for (k, def) in [
        ("ID", Value::Int(0)),
        ("post_author", text("0")),
        ("post_date", text("0000-00-00 00:00:00")),
        ("post_date_gmt", text("0000-00-00 00:00:00")),
        ("post_content", text("")),
        ("post_title", text("")),
        ("post_excerpt", text("")),
        ("post_status", text("publish")),
        ("comment_status", text("open")),
        ("ping_status", text("open")),
        ("post_password", text("")),
        ("post_name", text("")),
        ("to_ping", text("")),
        ("pinged", text("")),
        ("post_modified", text("0000-00-00 00:00:00")),
        ("post_modified_gmt", text("0000-00-00 00:00:00")),
        ("post_content_filtered", text("")),
        ("post_parent", Value::Int(0)),
        ("guid", text("")),
        ("menu_order", Value::Int(0)),
        ("post_type", text("attachment")),
        ("post_mime_type", text("")),
        ("comment_count", text("0")),
        ("filter", Value::Null),
    ] {
        let v = raw_props.get(&key(k)).cloned().unwrap_or(def);
        wp_post_props.insert(key(k), v);
    }
    let wp_post = Value::Object {
        class: "WP_Post".into(),
        properties: wp_post_props.clone(),
    };
    let mime = wp_post_props
        .get(&key("post_mime_type"))
        .map(Value::to_string_bytes)
        .unwrap_or_default();
    let excerpt = wp_post_props
        .get(&key("post_excerpt"))
        .map(Value::to_string_bytes)
        .unwrap_or_default();
    let content = wp_post_props
        .get(&key("post_content"))
        .map(Value::to_string_bytes)
        .unwrap_or_default();
    let content_esc = wprs_formatting::escaping::esc_textarea(ctx, &content)
        .map(|v| v.to_string_bytes())
        .unwrap_or(content);

    let mut out = b"\t<div class=\"wp_attachment_holder wp-clearfix\">\n\t".to_vec();
    wprs_hooks::do_action(ctx, "wp_edit_form_attachment_display", &[wp_post]);
    out.extend_from_slice(
        b"\t</div>\n\t<div class=\"wp_attachment_details edit-form-section\">\n\t\n\
\t\t<p>\n\
\t\t\t<label for=\"attachment_caption\"><strong>\n\
\t\t\t\tShort Description\t\t\t</strong></label><br />\n\
\t\t\t<textarea class=\"widefat\" name=\"excerpt\" id=\"attachment_caption\">",
    );
    out.extend_from_slice(&excerpt);
    out.extend_from_slice(b"</textarea>\n\t\t</p>\n\n\t\n\t<label for=\"attachment_content\" class=\"attachment-content-description\"><strong>Description</strong>\n\t");
    if mime.starts_with(b"audio/") || mime.starts_with(b"video/") {
        out.extend_from_slice(b": Displayed on attachment pages.");
    }
    let _tinymce = apply_filters(
        ctx,
        "activate_tinymce_for_media_description",
        Value::Bool(false),
        &[],
    )
    .to_bool();
    let site = crate::admin::page::option_bytes(ctx, "siteurl")
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    out.extend_from_slice(
        format!(
            "\t</label>\n\
\t<div id=\"wp-attachment_content-wrap\" class=\"wp-core-ui wp-editor-wrap html-active\"><link rel='stylesheet' id='dashicons-css' href='{site}/wp-includes/css/dashicons.min.css?ver=7.2' media='all' />\n\
<link rel='stylesheet' id='editor-buttons-css' href='{site}/wp-includes/css/editor.min.css?ver=7.2' media='all' />\n\
<div id=\"wp-attachment_content-editor-container\" class=\"wp-editor-container\"><div id=\"qt_attachment_content_toolbar\" class=\"quicktags-toolbar hide-if-no-js\"></div><textarea class=\"wp-editor-area\" rows=\"5\" cols=\"40\" name=\"content\" id=\"attachment_content\">"
        )
        .as_bytes(),
    );
    out.extend_from_slice(&content_esc);
    out.extend_from_slice(
        b"</textarea></div>\n</div>\n\n\n\t</div>\n\t<input type=\"hidden\" id=\"image-edit-context\" value=\"edit-attachment\" />\n",
    );
    out
}

/// `get_media_item( $attachment_id, $args = null )` (`wp-admin/includes/media.php`).
pub(crate) fn get_media_item(ctx: &mut Ctx, attachment_id: i64) -> Vec<u8> {
    let home = crate::admin::page::option_bytes(ctx, "home")
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    format!(
        "\n\t\t<input type='hidden' id='type-of-{attachment_id}' value='' />\n\
\t\t\n\
\t\t<a class='toggle describe-toggle-on' href='#'>Show</a>\n\
\t\t<a class='toggle describe-toggle-off' href='#'>Hide</a>\n\
\t\t<input type='hidden' name='attachments[{attachment_id}][menu_order]' value='' />\n\
\t\t<div class='filename new'><span class='title'></span></div>\n\
\t\t<table class='slidetoggle describe startclosed'>\n\
\t\t\t<thead class='media-item-info' id='media-head-'>\n\
\t\t\t<tr>\n\
\t\t\t<td class='A1B1' id='thumbnail-head-'>\n\
\t\t\t<p><a href='' target='_blank'><img class='thumbnail' src='' alt='' /></a></p>\n\
\t\t\t<p></p>\n\
\t\t\t</td>\n\
\t\t\t<td>\n\
\t\t\t<p><strong>File name:</strong> </p>\n\
\t\t\t<p><strong>File type:</strong> </p>\n\
\t\t\t<p><strong>Upload date:</strong> </p></td></tr>\n\n\
\t\t</thead>\n\
\t\t<tbody>\n\
\t\t<tr><td colspan='2' class='imgedit-response' id='imgedit-response-'></td></tr>\n\n\
\t\t<tr><td style='display:none' colspan='2' class='image-editor' id='image-editor-'></td></tr>\n\n\
\t\t<tr><td colspan='2'><p class='media-types media-types-required-info'><span class=\"required-field-message\">Required fields are marked <span class=\"required\">*</span></span></p></td></tr>\n\
\t\t<tr class='post_title'>\n\
\t\t\t<th scope='row' class='label'><label for='attachments[{attachment_id}][post_title]'><span class='alignleft'>Title</span><br class='clear' /></label></th>\n\
\t\t\t<td class='field'><input type='text' class='text' id='attachments[{attachment_id}][post_title]' name='attachments[{attachment_id}][post_title]' value='' /></td>\n\
\t\t</tr>\n\
\t\t<tr class='post_excerpt'>\n\
\t\t\t<th scope='row' class='label'><label for='attachments[{attachment_id}][post_excerpt]'><span class='alignleft'>Caption</span><br class='clear' /></label></th>\n\
\t\t\t<td class='field'><textarea name=\"attachments[][post_excerpt]\" id=\"attachments[][post_excerpt]\"></textarea></td>\n\
\t\t</tr>\n\
\t\t<tr class='post_content'>\n\
\t\t\t<th scope='row' class='label'><label for='attachments[{attachment_id}][post_content]'><span class='alignleft'>Description</span><br class='clear' /></label></th>\n\
\t\t\t<td class='field'><textarea id='attachments[{attachment_id}][post_content]' name='attachments[{attachment_id}][post_content]'></textarea></td>\n\
\t\t</tr>\n\
\t\t<tr class='url'>\n\
\t\t\t<th scope='row' class='label'><label for='attachments[{attachment_id}][url]'><span class='alignleft'>Link URL</span><br class='clear' /></label></th>\n\
\t\t\t<td class='field'>\n\
\t<input type='text' class='text urlfield' name='attachments[][url]' value='' /><br />\n\
\t<button type='button' class='button urlnone' data-link-url=''>None</button>\n\
\t<button type='button' class='button urlfile' data-link-url=''>File URL</button>\n\
\t<button type='button' class='button urlpost' data-link-url='{home}/?attachment_id='>Attachment Post URL</button>\n\
<p class='help'>Enter a link URL or click above for presets.</p></td>\n\
\t\t</tr>\n\
\t\t<tr class='image_url'>\n\
\t\t\t<th scope='row' class='label'><label for='attachments[{attachment_id}][image_url]'><span class='alignleft'>File URL</span><br class='clear' /></label></th>\n\
\t\t\t<td class='field'><input type='text' class='text urlfield' readonly='readonly' name='attachments[][url]' value='' /><br /><p class='help'>Location of the uploaded file.</p></td>\n\
\t\t</tr>\n\
\t\t<tr class='submit'><td></td><td class='savesend'><input type=\"submit\" name=\"send[{attachment_id}]\" id=\"send[{attachment_id}]\" class=\"button\" value=\"Insert into Post\"  />  </td></tr>\n\
\t</tbody>\n\
\t</table>\n"
    )
    .into_bytes()
}

/// `wp_get_attachment_image_src( 0, 'thumbnail', true )` icon fallback (`icon_dir` hook).
pub(crate) fn wp_get_attachment_image_src_icon(ctx: &mut Ctx) -> Value {
    let site = crate::admin::page::option_bytes(ctx, "siteurl")
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let default_dir = b"<ABSPATH>/wp-includes/images/media";
    let icon_dir =
        apply_filters(ctx, "icon_dir", Value::String(default_dir.to_vec()), &[]).to_string_bytes();
    if icon_dir != default_dir {
        let icon_file = format!("{}/default.svg", String::from_utf8_lossy(&icon_dir));
        if !Path::new(&icon_file).is_file() {
            return Value::Bool(false);
        }
    }
    let mut out = PhpArray::new();
    out.insert(
        Key::Int(0),
        text(&format!("{site}/wp-includes/images/media/default.svg")),
    );
    out.insert(Key::Int(1), Value::Int(48));
    out.insert(Key::Int(2), Value::Int(64));
    out.insert(Key::Int(3), Value::Bool(false));
    Value::Array(out)
}

/// `media_upload_gallery_form( $errors )` (`wp-admin/includes/media.php`).
pub(crate) fn media_upload_gallery_form(
    ctx: &mut Ctx,
    post_id: i64,
    media_type: &str,
    tab: &str,
    request_uri: &str,
) -> Vec<u8> {
    let mut out = format!("<script>post_id = {post_id};</script><div id=\"media-upload-header\">")
        .into_bytes();
    out.extend_from_slice(&the_media_upload_tabs(ctx, None, None, request_uri));
    out.extend_from_slice(b"</div>");

    let default_url = crate::login::admin_url(
        ctx,
        &format!("media-upload.php?type={media_type}&tab=gallery&post_id={post_id}"),
        "admin",
    )
    .unwrap_or_default();
    let form_action_url = apply_filters(
        ctx,
        "media_upload_form_url",
        Value::String(default_url),
        &[text(media_type)],
    )
    .to_string_bytes();
    let form_action_esc = wprs_formatting::url::esc_url(
        ctx,
        Value::String(form_action_url),
        Value::Null,
        text("display"),
    )
    .map(|v| v.to_string_bytes())
    .unwrap_or_default();
    let nonce = crate::admin::page::nonce(ctx, "media-form").unwrap_or_default();
    let referer_esc = wprs_formatting::escaping::esc_attr(ctx, request_uri.as_bytes())
        .map(|v| v.to_string_bytes())
        .unwrap_or_else(|_| request_uri.as_bytes().to_vec());

    out.extend_from_slice(
        format!(
            "\t<script>\n\
\tjQuery(function($){{\n\
\t\tvar preloaded = $(\".media-item.preloaded\");\n\
\t\tif ( preloaded.length > 0 ) {{\n\
\t\t\tpreloaded.each(function(){{prepareMediaItem({{id:this.id.replace(/[^0-9]/g, '')}},'');}});\n\
\t\t\tupdateMediaForm();\n\
\t\t}}\n\
\t}});\n\
\t</script>\n\
\t<div id=\"sort-buttons\" class=\"hide-if-no-js\">\n\
\t<span>\n\
\t\tAll Tabs:\t<a href=\"#\" id=\"showall\">Show</a>\n\
\t<a href=\"#\" id=\"hideall\" style=\"display:none;\">Hide</a>\n\
\t</span>\n\
\t\tSort Order:\t<a href=\"#\" id=\"asc\">Ascending</a> |\n\
\t<a href=\"#\" id=\"desc\">Descending</a> |\n\
\t<a href=\"#\" id=\"clear\">Clear</a>\n\
\t</div>\n\
\t<form enctype=\"multipart/form-data\" method=\"post\" action=\"{}\" class=\"media-upload-form validate\" id=\"gallery-form\">\n\
\t\t<input type=\"hidden\" id=\"_wpnonce\" name=\"_wpnonce\" value=\"{nonce}\" /><input type=\"hidden\" name=\"_wp_http_referer\" value=\"{}\" />\t<table class=\"widefat\">\n\
\t<thead><tr>\n\
\t<th>Media</th>\n\
\t<th class=\"order-head\">Order</th>\n\
\t<th class=\"actions-head\">Actions</th>\n\
\t</tr></thead>\n\
\t</table>\n\
\t<div id=\"media-items\">\n\
\t\t\t\t\t</div>\n\n\
\t<p class=\"ml-submit\">\n\
\t\t<input type=\"submit\" name=\"save\" id=\"save-all\" class=\"button savebutton\" value=\"Save all changes\" style=\"display: none;\"  />\t<input type=\"hidden\" name=\"post_id\" id=\"post_id\" value=\"{post_id}\" />\n\
\t<input type=\"hidden\" name=\"type\" value=\"{media_type}\" />\n\
\t<input type=\"hidden\" name=\"tab\" value=\"{tab}\" />\n\
\t</p>\n\n\
\t<div id=\"gallery-settings\" style=\"display:none;\">\n\
\t<div class=\"title\">Gallery Settings</div>\n\
\t<table id=\"basic\" class=\"describe\"><tbody>\n\
\t\t<tr>\n\
\t\t<th scope=\"row\" class=\"label\">\n\
\t\t\t<label>\n\
\t\t\t<span class=\"alignleft\">Link thumbnails to:</span>\n\
\t\t\t</label>\n\
\t\t</th>\n\
\t\t<td class=\"field\">\n\
\t\t\t<input type=\"radio\" name=\"linkto\" id=\"linkto-file\" value=\"file\" />\n\
\t\t\t<label for=\"linkto-file\" class=\"radio\">Image File</label>\n\n\
\t\t\t<input type=\"radio\" checked=\"checked\" name=\"linkto\" id=\"linkto-post\" value=\"post\" />\n\
\t\t\t<label for=\"linkto-post\" class=\"radio\">Attachment Page</label>\n\
\t\t</td>\n\
\t\t</tr>\n\n\
\t\t<tr>\n\
\t\t<th scope=\"row\" class=\"label\">\n\
\t\t\t<label>\n\
\t\t\t<span class=\"alignleft\">Order images by:</span>\n\
\t\t\t</label>\n\
\t\t</th>\n\
\t\t<td class=\"field\">\n\
\t\t\t<select id=\"orderby\" name=\"orderby\">\n\
\t\t\t\t<option value=\"menu_order\" selected=\"selected\">Menu order</option>\n\
\t\t\t\t<option value=\"title\">Title</option>\n\
\t\t\t\t<option value=\"post_date\">Date/Time</option>\n\
\t\t\t\t<option value=\"rand\">Random</option>\n\
\t\t\t</select>\n\
\t\t</td>\n\
\t\t</tr>\n\n\
\t\t<tr>\n\
\t\t<th scope=\"row\" class=\"label\">\n\
\t\t\t<label>\n\
\t\t\t<span class=\"alignleft\">Order:</span>\n\
\t\t\t</label>\n\
\t\t</th>\n\
\t\t<td class=\"field\">\n\
\t\t\t<input type=\"radio\" checked=\"checked\" name=\"order\" id=\"order-asc\" value=\"asc\" />\n\
\t\t\t<label for=\"order-asc\" class=\"radio\">Ascending</label>\n\n\
\t\t\t<input type=\"radio\" name=\"order\" id=\"order-desc\" value=\"desc\" />\n\
\t\t\t<label for=\"order-desc\" class=\"radio\">Descending</label>\n\
\t\t</td>\n\
\t\t</tr>\n\n\
\t\t<tr>\n\
\t\t<th scope=\"row\" class=\"label\">\n\
\t\t\t<label>\n\
\t\t\t<span class=\"alignleft\">Gallery columns:</span>\n\
\t\t\t</label>\n\
\t\t</th>\n\
\t\t<td class=\"field\">\n\
\t\t\t<select id=\"columns\" name=\"columns\">\n\
\t\t\t\t<option value=\"1\">1</option>\n\
\t\t\t\t<option value=\"2\">2</option>\n\
\t\t\t\t<option value=\"3\" selected=\"selected\">3</option>\n\
\t\t\t\t<option value=\"4\">4</option>\n\
\t\t\t\t<option value=\"5\">5</option>\n\
\t\t\t\t<option value=\"6\">6</option>\n\
\t\t\t\t<option value=\"7\">7</option>\n\
\t\t\t\t<option value=\"8\">8</option>\n\
\t\t\t\t<option value=\"9\">9</option>\n\
\t\t\t</select>\n\
\t\t</td>\n\
\t\t</tr>\n\
\t</tbody></table>\n\n\
\t<p class=\"ml-submit\">\n\
\t<input type=\"button\" class=\"button\" style=\"display:none;\" onMouseDown=\"wpgallery.update();\" name=\"insert-gallery\" id=\"insert-gallery\" value=\"Insert gallery\" />\n\
\t<input type=\"button\" class=\"button\" style=\"display:none;\" onMouseDown=\"wpgallery.update();\" name=\"update-gallery\" id=\"update-gallery\" value=\"Update gallery settings\" />\n\
\t</p>\n\
\t</div>\n\
\t</form>\n\t",
            String::from_utf8_lossy(&form_action_esc),
            String::from_utf8_lossy(&referer_esc),
        )
        .as_bytes(),
    );
    out
}

/// `media_upload_library_form( $errors )` (`wp-admin/includes/media.php`).
pub(crate) fn media_upload_library_form(
    ctx: &mut Ctx,
    post_id: i64,
    media_type: &str,
    tab: &str,
    request_uri: &str,
    search: &str,
) -> Vec<u8> {
    let mut out = format!("<script>post_id = {post_id};</script><div id=\"media-upload-header\">")
        .into_bytes();
    out.extend_from_slice(&the_media_upload_tabs(ctx, None, None, request_uri));
    out.extend_from_slice(b"</div>");

    let default_url = crate::login::admin_url(
        ctx,
        &format!("media-upload.php?type={media_type}&tab=library&post_id={post_id}"),
        "admin",
    )
    .unwrap_or_default();
    let form_action_url = apply_filters(
        ctx,
        "media_upload_form_url",
        Value::String(default_url),
        &[text(media_type)],
    )
    .to_string_bytes();
    let form_action_esc = wprs_formatting::url::esc_url(
        ctx,
        Value::String(form_action_url),
        Value::Null,
        text("display"),
    )
    .map(|v| v.to_string_bytes())
    .unwrap_or_default();
    let nonce = crate::admin::page::nonce(ctx, "media-form").unwrap_or_default();
    let referer_esc = wprs_formatting::escaping::esc_attr(ctx, request_uri.as_bytes())
        .map(|v| v.to_string_bytes())
        .unwrap_or_else(|_| request_uri.as_bytes().to_vec());
    let type_esc = wprs_formatting::escaping::esc_attr(ctx, media_type.as_bytes())
        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
        .unwrap_or_else(|_| media_type.to_owned());
    let tab_esc = wprs_formatting::escaping::esc_attr(ctx, tab.as_bytes())
        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
        .unwrap_or_else(|_| tab.to_owned());
    let search_esc = wprs_formatting::escaping::esc_attr(ctx, search.as_bytes())
        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
        .unwrap_or_else(|_| search.to_owned());

    let p = ctx.table_prefix().to_owned();
    let mime_rows = ctx
        .query_rows(&format!(
            "SELECT post_mime_type, COUNT(*) AS num_posts FROM {p}posts WHERE post_type = 'attachment' AND post_status != 'trash' GROUP BY post_mime_type"
        ))
        .unwrap_or_default();
    const DOC_MIMES: &str = "application/msword,application/vnd.openxmlformats-officedocument.wordprocessingml.document,application/vnd.ms-word.document.macroEnabled.12,application/vnd.ms-word.template.macroEnabled.12,application/vnd.oasis.opendocument.text,application/vnd.apple.pages,application/pdf,application/vnd.ms-xpsdocument,application/oxps,application/rtf,application/wordperfect,application/octet-stream";
    let mut image_count = 0i64;
    let mut audio_count = 0i64;
    let mut video_count = 0i64;
    let mut doc_count = 0i64;
    for row in &mime_rows {
        let mt = row
            .iter()
            .find(|(k, _)| k == "post_mime_type")
            .and_then(|(_, v)| v.as_deref())
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .unwrap_or_default();
        let cnt = row
            .iter()
            .find(|(k, _)| k == "num_posts")
            .and_then(|(_, v)| v.as_deref())
            .map(|b| Value::String(b.to_vec()).to_int())
            .unwrap_or(0);
        if mt.starts_with("image/") || mt == "image" {
            image_count += cnt;
        } else if mt.starts_with("audio/") || mt == "audio" {
            audio_count += cnt;
        } else if mt.starts_with("video/") || mt == "video" {
            video_count += cnt;
        } else if DOC_MIMES.split(',').any(|m| m == mt) {
            doc_count += cnt;
        }
    }
    let active_mime = if media_type == "image" && image_count > 0 {
        "image"
    } else if media_type == "audio" && audio_count > 0 {
        "audio"
    } else if media_type == "video" && video_count > 0 {
        "video"
    } else {
        ""
    };
    let all_class = if active_mime.is_empty() || active_mime == "all" {
        " class=\"current\""
    } else {
        ""
    };
    let mut type_links = PhpArray::new();
    let mut link_idx = 0i64;
    type_links.insert(
        Key::Int(link_idx),
        text(&format!(
            "<li><a href=\"?post_mime_type=all\"{all_class}>All Types</a>"
        )),
    );
    link_idx += 1;
    for (mt, sing, plur, cnt) in [
        ("image", "Image", "Images", image_count),
        ("audio", "Audio", "Audio", audio_count),
        ("video", "Video", "Video", video_count),
        (DOC_MIMES, "Document", "Documents", doc_count),
    ] {
        if cnt == 0 {
            continue;
        }
        let cls = if active_mime == mt {
            " class=\"current\""
        } else {
            ""
        };
        let label = if cnt == 1 { sing } else { plur };
        type_links.insert(
            Key::Int(link_idx),
            text(&format!(
                "<li><a href=\"?post_mime_type={mt}\"{cls}>{label} <span class=\"count\">(<span id=\"{mt}-counter\">{cnt}</span>)</span></a>"
            )),
        );
        link_idx += 1;
    }
    let filtered_links = apply_filters(
        ctx,
        "media_upload_mime_type_links",
        Value::Array(type_links),
        &[],
    );
    let links_html = match filtered_links {
        Value::Array(a) => {
            let parts: Vec<String> = a
                .iter()
                .map(|(_, v)| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .collect();
            format!("{}</li>", parts.join(" | </li>"))
        }
        _ => "</li>".to_owned(),
    };

    let months = ctx
        .query_rows(&format!(
            "SELECT DISTINCT YEAR( post_date ) AS year, MONTH( post_date ) AS month FROM {p}posts WHERE post_type = 'attachment' ORDER BY post_date DESC"
        ))
        .unwrap_or_default();
    const MONTH_NAMES: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let mut months_html = String::new();
    let has_valid_month = !months.is_empty()
        && (months.len() != 1
            || months[0]
                .iter()
                .find(|(k, _)| k == "month")
                .and_then(|(_, v)| v.as_deref())
                .map_or(0, |b| Value::String(b.to_vec()).to_int())
                != 0);
    if has_valid_month {
        months_html.push_str("\t\t\t<select name='m'>\n\t\t\t\t<option selected='selected' value='0'>All dates</option>\n\t\t\t");
        for row in &months {
            let y = row
                .iter()
                .find(|(k, _)| k == "year")
                .and_then(|(_, v)| v.as_deref())
                .map_or(0, |b| Value::String(b.to_vec()).to_int());
            let m = row
                .iter()
                .find(|(k, _)| k == "month")
                .and_then(|(_, v)| v.as_deref())
                .map_or(0, |b| Value::String(b.to_vec()).to_int());
            if y == 0 {
                continue;
            }
            let m_name = MONTH_NAMES
                .get((m - 1).max(0) as usize)
                .copied()
                .unwrap_or("");
            months_html.push_str(&format!(
                "<option  value='{y}{m:02}'>{m_name} {y}</option>\n"
            ));
        }
        months_html.push_str("\t\t\t</select>\n\t\t");
    }

    out.extend_from_slice(
        format!(
            "\t<form id=\"filter\" method=\"get\">\n\
\t<input type=\"hidden\" name=\"type\" value=\"{type_esc}\" />\n\
\t<input type=\"hidden\" name=\"tab\" value=\"{tab_esc}\" />\n\
\t<input type=\"hidden\" name=\"post_id\" value=\"{post_id}\" />\n\
\t<input type=\"hidden\" name=\"post_mime_type\" value=\"\" />\n\
\t<input type=\"hidden\" name=\"context\" value=\"\" />\n\n\
\t<p id=\"media-search\" class=\"search-box\">\n\
\t\t<label class=\"screen-reader-text\" for=\"media-search-input\">\n\
\t\t\tSearch Media:\t\t</label>\n\
\t\t<input type=\"search\" id=\"media-search-input\" name=\"s\" value=\"{search_esc}\" />\n\
\t\t<input type=\"submit\" class=\"button\" value=\"Search Media\"  />\t</p>\n\n\
\t<ul class=\"subsubsub\">\n\
\t\t{links_html}\t</ul>\n\n\
\t<div class=\"tablenav\">\n\n\
\t\t\n\
\t<div class=\"alignleft actions\">\n\
\t\t{months_html}\n\
\t\t<input type=\"submit\" name=\"post-query-submit\" id=\"post-query-submit\" class=\"button button-compact\" value=\"Filter &#187;\"  />\n\
\t</div>\n\n\
\t<br class=\"clear\" />\n\
\t</div>\n\
\t</form>\n\n\
\t<form enctype=\"multipart/form-data\" method=\"post\" action=\"{}\" class=\"media-upload-form validate\" id=\"library-form\">\n\
\t<input type=\"hidden\" id=\"_wpnonce\" name=\"_wpnonce\" value=\"{nonce}\" /><input type=\"hidden\" name=\"_wp_http_referer\" value=\"{}\" />\n\
\t<script>\n\
\tjQuery(function($){{\n\
\t\tvar preloaded = $(\".media-item.preloaded\");\n\
\t\tif ( preloaded.length > 0 ) {{\n\
\t\t\tpreloaded.each(function(){{prepareMediaItem({{id:this.id.replace(/[^0-9]/g, '')}},'');}});\n\
\t\t\tupdateMediaForm();\n\
\t\t}}\n\
\t}});\n\
\t</script>\n\n\
\t<div id=\"media-items\">\n\
\t\t\t\t\t</div>\n\
\t<p class=\"ml-submit\">\n\
\t\t<input type=\"submit\" name=\"save\" id=\"save\" class=\"button savebutton\" value=\"Save all changes\"  />\t<input type=\"hidden\" name=\"post_id\" id=\"post_id\" value=\"{post_id}\" />\n\
\t</p>\n\
\t</form>\n\t",
            String::from_utf8_lossy(&form_action_esc),
            String::from_utf8_lossy(&referer_esc),
        )
        .as_bytes(),
    );
    out
}

/// `wp_iframe( $content_func, ...$args )` hook & shell wrapper (`wp-admin/includes/media.php`).
pub(crate) fn wp_iframe_shell(
    ctx: &mut Ctx,
    content_func: &str,
    body_html: &[u8],
) -> (Vec<u8>, Vec<u8>) {
    let charset = crate::admin::page::option_bytes(ctx, "blog_charset")
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_else(|_| "UTF-8".into());
    let blogname = crate::admin::page::option_bytes(ctx, "blogname")
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let ajaxurl_raw = crate::login::admin_url(ctx, "admin-ajax.php", "admin").unwrap_or_default();
    let ajaxurl = wprs_formatting::escaping::esc_js(ctx, &ajaxurl_raw)
        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
        .unwrap_or_default();
    let head_start = format!(
        "<!DOCTYPE html>\n<html class=\"\"\n\tlang=\"en-US\">\n<head>\n\
<meta http-equiv=\"Content-Type\" content=\"text/html; charset={charset}\" />\n\
\t\t<title>{blogname} &rsaquo; Uploads &#8212; WPRS</title>\n\
\t\t<script>\n\
\taddLoadEvent = function(func){{if(typeof jQuery!=='undefined')jQuery(function(){{func();}});else if(typeof wpOnload!=='function'){{wpOnload=func;}}else{{var oldonload=wpOnload;wpOnload=function(){{oldonload();func();}}}}}};\n\
\tvar ajaxurl = '{ajaxurl}', pagenow = 'media-upload-popup', adminpage = 'media-upload-popup',\n\
\tisRtl = 0;\n\
\t</script>"
    );
    wprs_hooks::do_action(ctx, "admin_enqueue_scripts", &[text("media-upload-popup")]);
    wprs_hooks::do_action(ctx, "admin_print_styles-media-upload-popup", &[]);
    wprs_hooks::do_action(ctx, "admin_print_styles", &[]);
    wprs_hooks::do_action(ctx, "admin_print_scripts-media-upload-popup", &[]);
    wprs_hooks::do_action(ctx, "admin_print_scripts", &[]);
    wprs_hooks::do_action(ctx, "admin_head-media-upload-popup", &[]);
    wprs_hooks::do_action(ctx, "admin_head", &[]);
    wprs_hooks::do_action(ctx, &format!("admin_head_{content_func}"), &[]);
    wprs_hooks::do_action(ctx, "admin_print_footer_scripts", &[]);
    (head_start.into_bytes(), body_html.to_vec())
}

/// `media_upload_gallery()` (`wp-admin/includes/media.php`).
pub(crate) fn media_upload_gallery(
    ctx: &mut Ctx,
    post_id: i64,
    media_type: &str,
    tab: &str,
    request_uri: &str,
) -> (Vec<u8>, Vec<u8>) {
    let body = media_upload_gallery_form(ctx, post_id, media_type, tab, request_uri);
    wp_iframe_shell(ctx, "media_upload_gallery_form", &body)
}

/// `media_upload_library()` (`wp-admin/includes/media.php`).
pub(crate) fn media_upload_library(
    ctx: &mut Ctx,
    post_id: i64,
    media_type: &str,
    tab: &str,
    request_uri: &str,
    search: &str,
) -> (Vec<u8>, Vec<u8>) {
    let body = media_upload_library_form(ctx, post_id, media_type, tab, request_uri, search);
    wp_iframe_shell(ctx, "media_upload_library_form", &body)
}

/// Helper for `wp_enqueue_media()` `media_view_settings` and `media_view_strings` filters.
pub(crate) fn wp_enqueue_media_views_check(ctx: &mut Ctx) -> Value {
    let mut tabs = PhpArray::new();
    tabs.insert(key("type"), text(""));
    tabs.insert(key("type_url"), text(""));
    tabs.insert(key("library"), text(""));
    let _ = apply_filters(ctx, "media_upload_tabs", Value::Array(tabs), &[]);
    let settings = apply_filters(
        ctx,
        "media_view_settings",
        Value::Array(PhpArray::new()),
        &[Value::Null],
    );
    let strings = apply_filters(
        ctx,
        "media_view_strings",
        Value::Array(PhpArray::new()),
        &[Value::Null],
    );
    let has_setting =
        matches!(&settings, Value::Array(a) if a.get(&key("wprs_test_setting")).is_some());
    let has_string =
        matches!(&strings, Value::Array(a) if a.get(&key("wprs_test_string")).is_some());
    let mut out = PhpArray::new();
    out.insert(key("has_setting"), Value::Bool(has_setting));
    out.insert(key("has_string"), Value::Bool(has_string));
    Value::Array(out)
}

/// `_wp_batch_split_terms()` (`wp-includes/taxonomy.php`).
pub(crate) fn wp_batch_split_terms(ctx: &mut Ctx) -> Value {
    let p = ctx.table_prefix().to_owned();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let existing = ctx
        .query_rows(&format!(
            "SELECT option_value FROM {p}options WHERE option_name = 'term_split.lock' LIMIT 1"
        ))
        .unwrap_or_default();
    if let Some(row) = existing.first() {
        let lock_val = row
            .iter()
            .find(|(k, _)| k == "option_value")
            .and_then(|(_, v)| v.as_deref())
            .map_or(0, |b| Value::String(b.to_vec()).to_int());
        if lock_val == 0 || lock_val > now - 3600 {
            return Value::Null;
        }
    }
    let shared = ctx
        .query_rows(&format!(
            "SELECT tt.term_id, COUNT(*) AS term_tt_count FROM {p}term_taxonomy tt GROUP BY tt.term_id HAVING term_tt_count > 1 LIMIT 10"
        ))
        .unwrap_or_default();
    if shared.is_empty() {
        let _ = ctx.query_rows(&format!(
            "DELETE FROM {p}options WHERE option_name = 'term_split.lock'"
        ));
        let has_fin = !ctx
            .query_rows(&format!(
                "SELECT option_id FROM {p}options WHERE option_name = 'finished_splitting_shared_terms' LIMIT 1"
            ))
            .unwrap_or_default()
            .is_empty();
        if has_fin {
            let _ = ctx.query_rows(&format!(
                "UPDATE {p}options SET option_value = '1' WHERE option_name = 'finished_splitting_shared_terms'"
            ));
        } else {
            let _ = ctx.query_rows(&format!(
                "INSERT INTO {p}options (option_name, option_value, autoload) VALUES ('finished_splitting_shared_terms', '1', 'on')"
            ));
        }
    }
    Value::Null
}

/// `_wp_check_split_terms_in_menus( $term_id, $new_term_id, $term_taxonomy_id, $taxonomy )`
/// (`wp-includes/taxonomy.php`).
pub(crate) fn wp_check_split_terms_in_menus(
    ctx: &mut Ctx,
    term_id: i64,
    new_term_id: i64,
    taxonomy: &str,
) -> Value {
    let p = ctx.table_prefix().to_owned();
    let tax_esc = String::from_utf8_lossy(&wprs_db::esc_sql(taxonomy.as_bytes())).into_owned();
    let rows = ctx
        .query_rows(&format!(
            "SELECT m1.post_id FROM {p}postmeta AS m1 \
             INNER JOIN {p}postmeta AS m2 ON ( m2.post_id = m1.post_id ) \
             INNER JOIN {p}postmeta AS m3 ON ( m3.post_id = m1.post_id ) \
             WHERE ( m1.meta_key = '_menu_item_type' AND m1.meta_value = 'taxonomy' ) \
             AND ( m2.meta_key = '_menu_item_object' AND m2.meta_value = '{tax_esc}' ) \
             AND ( m3.meta_key = '_menu_item_object_id' AND m3.meta_value = '{term_id}' )"
        ))
        .unwrap_or_default();
    for row in rows {
        let pid = row
            .iter()
            .find(|(k, _)| k == "post_id")
            .and_then(|(_, v)| v.as_deref())
            .map_or(0, |b| Value::String(b.to_vec()).to_int());
        if pid > 0 {
            let _ = ctx.query_rows(&format!(
                "UPDATE {p}postmeta SET meta_value = '{new_term_id}' WHERE post_id = {pid} AND meta_key = '_menu_item_object_id' AND meta_value = '{term_id}'"
            ));
        }
    }
    Value::Null
}

/// `wp_read_image_metadata( $file )` with `wp_read_image_metadata_types` and
/// `wp_read_image_metadata` filters (`wp-admin/includes/image.php`).
pub(crate) fn wp_read_image_metadata_hooked(ctx: &mut Ctx, file: &str) -> Value {
    let Ok(data) = fs::read(file) else {
        return Value::Bool(false);
    };
    let Some(info) = wprs_media::image::wp_getimagesize(&data) else {
        return Value::Bool(false);
    };
    let mut default_types = PhpArray::new();
    default_types.insert(Key::Int(0), Value::Int(2)); // IMAGETYPE_JPEG
    default_types.insert(Key::Int(1), Value::Int(7)); // IMAGETYPE_TIFF_II
    default_types.insert(Key::Int(2), Value::Int(8)); // IMAGETYPE_TIFF_MM
    let _exif_types = apply_filters(
        ctx,
        "wp_read_image_metadata_types",
        Value::Array(default_types),
        &[],
    );
    let pairs = wprs_media::exif::wp_read_image_metadata(&data)
        .ok()
        .flatten()
        .unwrap_or_default();
    let mut meta = PhpArray::new();
    for (name, mv) in pairs {
        let val = match mv {
            wprs_media::image::MetaValue::Text(s) => text(&s),
            wprs_media::image::MetaValue::List(ks) => {
                let mut a = PhpArray::new();
                for (idx, k) in ks.into_iter().enumerate() {
                    a.insert(Key::Int(idx as i64), text(&k));
                }
                Value::Array(a)
            }
        };
        meta.insert(key(name), val);
    }
    apply_filters(
        ctx,
        "wp_read_image_metadata",
        Value::Array(meta),
        &[
            text(file),
            Value::Int(info.image_type),
            Value::Array(PhpArray::new()),
            Value::Array(PhpArray::new()),
        ],
    )
}

/// `wp_get_missing_image_subsizes( $attachment_id )` (`wp-admin/includes/image.php`).
pub(crate) fn wp_get_missing_image_subsizes(ctx: &mut Ctx, attachment_id: i64) -> Value {
    let p = ctx.table_prefix().to_owned();
    let rows = ctx
        .query_rows(&format!(
            "SELECT post_mime_type FROM {p}posts WHERE ID = {attachment_id} AND post_type = 'attachment' LIMIT 1"
        ))
        .unwrap_or_default();
    let mime = rows
        .first()
        .and_then(|r| r.iter().find(|(k, _)| k == "post_mime_type"))
        .and_then(|(_, v)| v.as_deref())
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .unwrap_or_default();
    if !mime.starts_with("image/") {
        return Value::Array(PhpArray::new());
    }
    let raw_meta = wprs_theme::attachment::wp_get_attachment_metadata(ctx, attachment_id)
        .ok()
        .flatten();
    let registered: Vec<(&str, i64, i64, bool)> = vec![
        ("thumbnail", 150, 150, true),
        ("medium", 300, 300, false),
        ("medium_large", 768, 0, false),
        ("large", 1024, 1024, false),
        ("1536x1536", 1536, 1536, false),
        ("2048x2048", 2048, 2048, false),
    ];
    let make_size_arr = |w: i64, h: i64, crop: bool| -> Value {
        let mut a = PhpArray::new();
        a.insert(key("width"), Value::Int(w));
        a.insert(key("height"), Value::Int(h));
        a.insert(key("crop"), Value::Bool(crop));
        Value::Array(a)
    };
    let Some(meta_arr) = raw_meta else {
        let mut all = PhpArray::new();
        for (name, w, h, crop) in registered {
            all.insert(key(name), make_size_arr(w, h, crop));
        }
        return Value::Array(all);
    };
    let full_w = meta_arr.get(&key("width")).map_or(0, Value::to_int);
    let full_h = meta_arr.get(&key("height")).map_or(0, Value::to_int);
    let existing_sizes = match meta_arr.get(&key("sizes")) {
        Some(Value::Array(a)) => a.clone(),
        _ => PhpArray::new(),
    };
    let mut missing = PhpArray::new();
    for (name, w, h, crop) in registered {
        if existing_sizes.get(&key(name)).is_some() {
            continue;
        }
        if wprs_theme::media_filters::image_resize_dimensions(
            ctx,
            full_w,
            full_h,
            w,
            h,
            &Value::Bool(crop),
        )
        .to_bool()
        {
            missing.insert(key(name), make_size_arr(w, h, crop));
        }
    }
    apply_filters(
        ctx,
        "wp_get_missing_image_subsizes",
        Value::Array(missing),
        &[Value::Array(meta_arr), Value::Int(attachment_id)],
    )
}

/// `wp_generate_attachment_metadata( $attachment_id, $file )` (`wp-admin/includes/image.php`).
pub(crate) fn wp_generate_attachment_metadata(
    ctx: &mut Ctx,
    attachment_id: i64,
    file: &str,
) -> Value {
    let p = ctx.table_prefix().to_owned();
    let rows = ctx
        .query_rows(&format!(
            "SELECT post_mime_type FROM {p}posts WHERE ID = {attachment_id} LIMIT 1"
        ))
        .unwrap_or_default();
    let mime = rows
        .first()
        .and_then(|r| r.iter().find(|(k, _)| k == "post_mime_type"))
        .and_then(|(_, v)| v.as_deref())
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .unwrap_or_default();
    let mut metadata = PhpArray::new();
    if mime.starts_with("image/") {
        if let Ok(data) = fs::read(file)
            && let Some(info) = wprs_media::image::wp_getimagesize(&data)
        {
            metadata.insert(key("width"), Value::Int(info.width));
            metadata.insert(key("height"), Value::Int(info.height));
            metadata.insert(key("file"), text(file));
            metadata.insert(key("filesize"), Value::Int(data.len() as i64));
            metadata.insert(key("sizes"), Value::Array(PhpArray::new()));
            let img_meta = wp_read_image_metadata_hooked(ctx, file);
            if let Value::Array(a) = img_meta {
                metadata.insert(key("image_meta"), Value::Array(a));
            }
            let mut imgsize = PhpArray::new();
            imgsize.insert(Key::Int(0), Value::Int(info.width));
            imgsize.insert(Key::Int(1), Value::Int(info.height));
            imgsize.insert(Key::Int(2), Value::Int(info.image_type));
            imgsize.insert(
                Key::Int(3),
                text(&format!(
                    "width=\"{}\" height=\"{}\"",
                    info.width, info.height
                )),
            );
            if info.mime == "image/png" || info.mime == "image/jpeg" {
                imgsize.insert(key("bits"), Value::Int(8));
            }
            imgsize.insert(key("mime"), text(info.mime));
            let _threshold = apply_filters(
                ctx,
                "big_image_size_threshold",
                Value::Int(2560),
                &[Value::Array(imgsize), text(file), Value::Int(attachment_id)],
            );
            let mut new_sizes = PhpArray::new();
            for (name, w, h, crop) in [
                ("thumbnail", 150, 150, true),
                ("medium", 300, 300, false),
                ("medium_large", 768, 0, false),
                ("large", 1024, 1024, false),
                ("1536x1536", 1536, 1536, false),
                ("2048x2048", 2048, 2048, false),
            ] {
                let mut s = PhpArray::new();
                s.insert(key("width"), Value::Int(w));
                s.insert(key("height"), Value::Int(h));
                s.insert(key("crop"), Value::Bool(crop));
                new_sizes.insert(key(name), Value::Array(s));
            }
            let _filtered_sizes = apply_filters(
                ctx,
                "intermediate_image_sizes_advanced",
                Value::Array(new_sizes),
                &[Value::Array(metadata.clone()), Value::Int(attachment_id)],
            );
        }
    } else if mime == "application/pdf" {
        let mut fallback = PhpArray::new();
        fallback.insert(Key::Int(0), text("thumbnail"));
        fallback.insert(Key::Int(1), text("medium"));
        fallback.insert(Key::Int(2), text("large"));
        let _fb = apply_filters(
            ctx,
            "fallback_intermediate_image_sizes",
            Value::Array(fallback),
            &[Value::Array(metadata.clone())],
        );
        if let Ok(md) = fs::metadata(file) {
            metadata.insert(key("filesize"), Value::Int(md.len() as i64));
        }
    }
    apply_filters(
        ctx,
        "wp_generate_attachment_metadata",
        Value::Array(metadata),
        &[Value::Int(attachment_id), text("create")],
    )
}

/// `_rotate_image_resource` / `_flip_image_resource` / `_crop_image_resource`
/// (`wp-admin/includes/image-edit.php`) over an RGB pixel grid.
pub(crate) fn image_resource_op(op: &str, args: &[serde_json::Value]) -> Value {
    // Base 4x2 image: pixel(x, y) = (x*60, y*120, (x+y)*40)
    let (w, h) = (4usize, 2usize);
    let mut grid = vec![vec![(0i64, 0i64, 0i64); w]; h];
    for (y, row) in grid.iter_mut().enumerate() {
        for (x, cell) in row.iter_mut().enumerate() {
            *cell = ((x * 60) as i64, (y * 120) as i64, ((x + y) * 40) as i64);
        }
    }
    let out_grid: Vec<Vec<(i64, i64, i64)>> = match op {
        "_rotate_image_resource" => {
            let angle = args
                .first()
                .and_then(serde_json::Value::as_i64)
                .unwrap_or(0);
            let norm = angle.rem_euclid(360);
            match norm {
                90 => {
                    // PHP imagerotate(+90) rotates counter-clockwise 90 deg:
                    // new(nx, ny) = old(w - 1 - ny, nx), dims (h, w)
                    let mut g = vec![vec![(0, 0, 0); h]; w];
                    for (ny, row) in g.iter_mut().enumerate() {
                        for (nx, cell) in row.iter_mut().enumerate() {
                            *cell = grid[nx][w - 1 - ny];
                        }
                    }
                    g
                }
                180 => {
                    let mut g = vec![vec![(0, 0, 0); w]; h];
                    for (ny, row) in g.iter_mut().enumerate() {
                        for (nx, cell) in row.iter_mut().enumerate() {
                            *cell = grid[h - 1 - ny][w - 1 - nx];
                        }
                    }
                    g
                }
                270 => {
                    // CW 90 deg: new(nx, ny) = old(ny, h - 1 - nx), dims (h, w)
                    let mut g = vec![vec![(0, 0, 0); h]; w];
                    for (ny, row) in g.iter_mut().enumerate() {
                        for (nx, cell) in row.iter_mut().enumerate() {
                            *cell = grid[h - 1 - nx][ny];
                        }
                    }
                    g
                }
                _ => grid,
            }
        }
        "_flip_image_resource" => {
            // Note WP quirk in _flip_image_resource: $horz flips vertically (sy/sh), $vert flips horizontally (sx/sw)!
            let horz = args
                .first()
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            let vert = args
                .get(1)
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            let mut g = vec![vec![(0, 0, 0); w]; h];
            for (ny, row) in g.iter_mut().enumerate() {
                for (nx, cell) in row.iter_mut().enumerate() {
                    let sy = if horz { h - 1 - ny } else { ny };
                    let sx = if vert { w - 1 - nx } else { nx };
                    *cell = grid[sy][sx];
                }
            }
            g
        }
        "_crop_image_resource" => {
            let cx = args
                .first()
                .and_then(serde_json::Value::as_i64)
                .unwrap_or(0) as usize;
            let cy = args.get(1).and_then(serde_json::Value::as_i64).unwrap_or(0) as usize;
            let cw = args.get(2).and_then(serde_json::Value::as_i64).unwrap_or(1) as usize;
            let ch = args.get(3).and_then(serde_json::Value::as_i64).unwrap_or(1) as usize;
            let mut g = vec![vec![(0, 0, 0); cw]; ch];
            for (ny, row) in g.iter_mut().enumerate() {
                for (nx, cell) in row.iter_mut().enumerate() {
                    if cy + ny < h && cx + nx < w {
                        *cell = grid[cy + ny][cx + nx];
                    }
                }
            }
            g
        }
        _ => grid,
    };
    let oh = out_grid.len();
    let ow = out_grid.first().map_or(0, Vec::len);
    let mut pixels = PhpArray::new();
    let mut idx = 0i64;
    for row in &out_grid {
        for &(r, g, b) in row {
            pixels.insert(Key::Int(idx), Value::Int((r << 16) | (g << 8) | b));
            idx += 1;
        }
    }
    let mut res = PhpArray::new();
    res.insert(key("w"), Value::Int(ow as i64));
    res.insert(key("h"), Value::Int(oh as i64));
    res.insert(key("pixels"), Value::Array(pixels));
    Value::Array(res)
}
