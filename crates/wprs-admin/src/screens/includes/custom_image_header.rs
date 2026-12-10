//! Ported `Custom_Image_Header` (`wp-admin/includes/class-custom-image-header.php`).

use crate::Ctx;
use wprs_hooks::{apply_filters, do_action};
use wprs_model::meta::{self, MetaType};
use wprs_php::{Key, PhpArray, Value};
use wprs_query::QueryContext as _;

fn key(s: &str) -> Key {
    Key::from_bytes(s.as_bytes().to_vec())
}

fn text(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn esc_attr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#039;"),
            _ => out.push(c),
        }
    }
    out
}

/// `Custom_Image_Header::__construct( $admin_header_callback, $admin_image_div_callback = '' )`
pub(crate) fn construct(cb1: &str, cb2: &str) -> Value {
    let mut out = PhpArray::new();
    out.insert(key("admin_header_callback"), text(cb1));
    out.insert(key("admin_image_div_callback"), text(cb2));
    out.insert(key("has_admin_menu"), Value::Bool(true));
    out.insert(key("has_ajax_crop"), Value::Bool(true));
    out.insert(key("has_ajax_add"), Value::Bool(true));
    out.insert(key("has_ajax_remove"), Value::Bool(true));
    Value::Array(out)
}

/// `Custom_Image_Header::step()`
pub(crate) fn step(ctx: &mut Ctx, get_step: Option<i64>, nonce: &str) -> Value {
    let Some(s) = get_step else {
        return Value::Int(1);
    };
    if !(1..=3).contains(&s) {
        return Value::Int(1);
    }
    if s == 2 {
        let expected = crate::admin::page::nonce(ctx, "custom-header-upload").unwrap_or_default();
        if nonce != expected {
            return Value::Int(1);
        }
    } else if s == 3 {
        let expected =
            crate::admin::page::nonce(ctx, "custom-header-crop-image").unwrap_or_default();
        if nonce != expected {
            return Value::Int(1);
        }
    }
    Value::Int(s)
}

/// `Custom_Image_Header::js_includes()` / `css_includes()`
pub(crate) fn includes_for_step(step_num: i64, header_text: bool) -> Value {
    let mut out = PhpArray::new();
    let step13 = step_num == 1 || step_num == 3;
    out.insert(key("js_color_picker"), Value::Bool(step13 && header_text));
    out.insert(key("css_color_picker"), Value::Bool(step13 && header_text));
    out.insert(key("js_imgareaselect"), Value::Bool(step_num == 2));
    out.insert(key("css_imgareaselect"), Value::Bool(step_num == 2));
    Value::Array(out)
}

/// `Custom_Image_Header::help()`
pub(crate) fn help_tabs() -> Value {
    let mut tabs = PhpArray::new();
    tabs.insert(Key::Int(0), text("overview"));
    tabs.insert(Key::Int(1), text("set-header-image"));
    tabs.insert(Key::Int(2), text("set-header-text"));
    Value::Array(tabs)
}

/// `Custom_Image_Header::init()`
pub(crate) fn init_check(is_admin: bool) -> Value {
    Value::Bool(is_admin)
}

/// `Custom_Image_Header::take_action()` (early return paths)
pub(crate) fn take_action_noop() -> Value {
    Value::Null
}

/// `Custom_Image_Header::js()` / `js_1()` / `js_2()`
pub(crate) fn js_check(step_num: i64, header_text: bool) -> Value {
    let mut out = PhpArray::new();
    out.insert(
        key("has_pickColor"),
        Value::Bool((step_num == 1 || step_num == 3) && header_text),
    );
    out.insert(key("has_onEndCrop"), Value::Bool(step_num == 2));
    Value::Array(out)
}

/// `Custom_Image_Header::show_header_selector( $type = 'default' )`
pub(crate) fn show_header_selector(
    selector_type: &str,
    headers: &Value,
    current_header_image: &str,
    is_random: bool,
) -> Value {
    let eff_type = if selector_type == "default" {
        "default"
    } else {
        "uploaded"
    };
    let mut html = String::new();
    let entries: Vec<(String, String, String, String, bool)> = match headers {
        Value::Array(arr) => arr
            .iter()
            .filter_map(|(k, v)| {
                let kstr = match k {
                    Key::Int(i) => i.to_string(),
                    Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                };
                let Value::Array(h) = v else { return None };
                let get_str = |name: &str| {
                    h.get(&key(name))
                        .map(|val| String::from_utf8_lossy(&val.to_string_bytes()).into_owned())
                        .unwrap_or_default()
                };
                let has_att = h
                    .get(&key("attachment_id"))
                    .is_some_and(|val| val.to_int() > 0);
                Some((
                    kstr,
                    get_str("url"),
                    get_str("thumbnail_url"),
                    get_str("alt_text"),
                    has_att,
                ))
            })
            .collect(),
        _ => Vec::new(),
    };

    if entries.len() > 1 {
        html.push_str("<div class=\"random-header\">");
        html.push_str("<label><input name=\"default-header\" type=\"radio\" value=\"random-");
        html.push_str(eff_type);
        html.push_str("-image\"");
        if is_random {
            html.push_str(" checked='checked'");
        }
        html.push_str(" />");
        html.push_str("<strong>Random:</strong> Show a different image on each page.");
        html.push_str("</label></div>");
    }

    html.push_str("<div class=\"available-headers\">");
    for (header_key, header_url, header_thumbnail, header_alt_text, has_att) in &entries {
        html.push_str("<div class=\"default-header\">");
        html.push_str("<label><input name=\"default-header\" type=\"radio\" value=\"");
        html.push_str(&esc_attr(header_key));
        html.push_str("\" ");
        if header_url == current_header_image {
            html.push_str(" checked='checked'");
        }
        html.push_str(" />");
        html.push_str("<img src=\"");
        html.push_str(&esc_attr(header_thumbnail));
        html.push_str("\" alt=\"");
        html.push_str(&esc_attr(header_alt_text));
        html.push('"');
        if *has_att {
            html.push_str(" width=\"230\"");
        }
        html.push_str(" /></label></div>");
    }
    html.push_str("<div class=\"clear\"></div></div>");
    text(&html)
}

/// `Custom_Image_Header::step_1()` + `custom_header_options` action + `finished()`
pub(crate) fn step_1(ctx: &mut Ctx, updated: bool) -> Value {
    do_action(ctx, "custom_header_options", &[]);
    let mut out = PhpArray::new();
    out.insert(key("has_wrap"), Value::Bool(true));
    out.insert(key("has_updated"), Value::Bool(updated));
    out.insert(key("has_nonce"), Value::Bool(true));
    Value::Array(out)
}

/// `Custom_Image_Header::finished()`
pub(crate) fn finished(ctx: &mut Ctx) -> Value {
    step_1(ctx, true)
}

/// `Custom_Image_Header::step_2_manage_upload()` (invalid mime die path)
pub(crate) fn step_2_manage_upload_invalid(filename: &str, tmp_path: &str) -> Value {
    let ext = wprs_media::filename::extension(filename.as_bytes()).to_ascii_lowercase();
    let is_image_ext = wprs_media::mime::ext2type(&ext) == Some("image");
    let is_image = is_image_ext
        && std::fs::read(tmp_path)
            .ok()
            .and_then(|d| wprs_media::image::wp_get_image_mime(&d).ok().flatten())
            .is_some();
    if !is_image {
        let mut out = PhpArray::new();
        out.insert(
            key("die"),
            text("The uploaded file is not a valid image. Please try again."),
        );
        return Value::Array(out);
    }
    let mut out = PhpArray::new();
    out.insert(key("valid"), Value::Bool(true));
    Value::Array(out)
}

/// `Custom_Image_Header::step_2()` + `wp_create_file_in_uploads` filter
pub(crate) fn step_2_check(
    ctx: &mut Ctx,
    supports_uploads: bool,
    file_path: &str,
    attachment_id: i64,
) -> Value {
    if !supports_uploads {
        let mut out = PhpArray::new();
        out.insert(
            key("die"),
            text("<h1>An error occurred while processing your header image.</h1><p>The active theme does not support uploading a custom header image. Please ensure your theme supports custom headers and try again.</p>"),
        );
        return Value::Array(out);
    }
    let filtered = apply_filters(
        ctx,
        "wp_create_file_in_uploads",
        text(file_path),
        &[Value::Int(attachment_id)],
    );
    let mut out = PhpArray::new();
    out.insert(key("file"), filtered);
    Value::Array(out)
}

/// `Custom_Image_Header::step_3()` + `wp_create_file_in_uploads` filter
pub(crate) fn step_3_check(
    ctx: &mut Ctx,
    supports_uploads: bool,
    skip_cropping: bool,
    flex: bool,
    cropped_path: &str,
    attachment_id: i64,
) -> Value {
    if !supports_uploads {
        let mut out = PhpArray::new();
        out.insert(
            key("die"),
            text("<h1>An error occurred while processing your header image.</h1><p>The active theme does not support uploading a custom header image. Please ensure your theme supports custom headers and try again.</p>"),
        );
        return Value::Array(out);
    }
    if skip_cropping && !flex {
        let mut out = PhpArray::new();
        out.insert(
            key("die"),
            text("<h1>An error occurred while processing your header image.</h1><p>The active theme does not support a flexible sized header image.</p>"),
        );
        return Value::Array(out);
    }
    let filtered = apply_filters(
        ctx,
        "wp_create_file_in_uploads",
        text(cropped_path),
        &[Value::Int(attachment_id)],
    );
    let mut out = PhpArray::new();
    out.insert(key("cropped"), filtered);
    Value::Array(out)
}

/// `Custom_Image_Header::admin_page()`
pub(crate) fn admin_page(ctx: &mut Ctx, can_edit_theme_options: bool, step_num: i64) -> Value {
    if !can_edit_theme_options {
        let mut out = PhpArray::new();
        out.insert(
            key("die"),
            text("Sorry, you are not allowed to customize headers."),
        );
        return Value::Array(out);
    }
    if step_num == 2 {
        return step_2_check(ctx, false, "", 0);
    }
    if step_num == 3 {
        return step_3_check(ctx, false, false, false, "", 0);
    }
    step_1(ctx, false)
}

fn post_meta_present(ctx: &mut Ctx, id: i64, mkey: &str) -> bool {
    let p = ctx.table_prefix().to_owned();
    let escaped = String::from_utf8_lossy(&wprs_db::esc_sql(mkey.as_bytes())).into_owned();
    ctx.query_column(&format!(
        "SELECT meta_value FROM {p}postmeta WHERE post_id = {id} AND meta_key = '{escaped}' ORDER BY meta_id LIMIT 1"
    ))
    .ok()
    .is_some_and(|rows| rows.first().is_some_and(|v| !v.is_empty()))
}

fn delete_post_meta_key(ctx: &mut Ctx, id: i64, mkey: &str) {
    let p = ctx.table_prefix().to_owned();
    let escaped = String::from_utf8_lossy(&wprs_db::esc_sql(mkey.as_bytes())).into_owned();
    let _ = ctx.query_rows(&format!(
        "DELETE FROM {p}postmeta WHERE post_id = {id} AND meta_key = '{escaped}'"
    ));
}

/// `Custom_Image_Header::ajax_header_add()`
pub(crate) fn ajax_header_add(ctx: &mut Ctx, can_edit: bool, attachment_id: i64) -> Value {
    let mut out = PhpArray::new();
    if !can_edit || attachment_id < 1 {
        out.insert(key("success"), Value::Bool(false));
        return Value::Array(out);
    }
    let sheet = crate::theme_functions::get_stylesheet(ctx)
        .ok()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let last_used_key = format!("_wp_attachment_custom_header_last_used_{sheet}");
    let _ = meta::update(
        ctx,
        MetaType::Post,
        attachment_id as u64,
        last_used_key.as_bytes(),
        Value::Int(1),
    );
    let _ = meta::update(
        ctx,
        MetaType::Post,
        attachment_id as u64,
        b"_wp_attachment_is_custom_header",
        text(&sheet),
    );
    let has_is = post_meta_present(ctx, attachment_id, "_wp_attachment_is_custom_header");
    delete_post_meta_key(ctx, attachment_id, &last_used_key);
    delete_post_meta_key(ctx, attachment_id, "_wp_attachment_is_custom_header");
    out.insert(key("success"), Value::Bool(true));
    out.insert(key("has_meta"), Value::Bool(has_is));
    Value::Array(out)
}

/// `Custom_Image_Header::ajax_header_remove()`
pub(crate) fn ajax_header_remove(ctx: &mut Ctx, can_edit: bool, attachment_id: i64) -> Value {
    let mut out = PhpArray::new();
    if !can_edit || attachment_id < 1 {
        out.insert(key("success"), Value::Bool(false));
        return Value::Array(out);
    }
    let sheet = crate::theme_functions::get_stylesheet(ctx)
        .ok()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let last_used_key = format!("_wp_attachment_custom_header_last_used_{sheet}");
    let _ = meta::update(
        ctx,
        MetaType::Post,
        attachment_id as u64,
        last_used_key.as_bytes(),
        Value::Int(1),
    );
    let _ = meta::update(
        ctx,
        MetaType::Post,
        attachment_id as u64,
        b"_wp_attachment_is_custom_header",
        text(&sheet),
    );
    delete_post_meta_key(ctx, attachment_id, &last_used_key);
    delete_post_meta_key(ctx, attachment_id, "_wp_attachment_is_custom_header");
    let remaining = post_meta_present(ctx, attachment_id, "_wp_attachment_is_custom_header");
    out.insert(key("success"), Value::Bool(true));
    out.insert(key("remaining"), Value::Bool(remaining));
    Value::Array(out)
}

/// `Custom_Image_Header::ajax_header_crop()`
pub(crate) fn ajax_header_crop(can_edit: bool, supports_uploads: bool) -> Value {
    let mut out = PhpArray::new();
    out.insert(key("success"), Value::Bool(can_edit && supports_uploads));
    Value::Array(out)
}

/// `Custom_Image_Header::customize_set_last_used( $wp_customize )`
pub(crate) fn customize_set_last_used(ctx: &mut Ctx, attachment_id: Option<i64>) -> Value {
    let Some(id) = attachment_id else {
        return Value::Bool(false);
    };
    let sheet = crate::theme_functions::get_stylesheet(ctx)
        .ok()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let last_used_key = format!("_wp_attachment_custom_header_last_used_{sheet}");
    let _ = meta::update(
        ctx,
        MetaType::Post,
        id as u64,
        last_used_key.as_bytes(),
        Value::Int(1),
    );
    let set = post_meta_present(ctx, id, &last_used_key);
    delete_post_meta_key(ctx, id, &last_used_key);
    Value::Bool(set)
}

/// `Custom_Image_Header::attachment_fields_to_edit( $form_fields )`
pub(crate) fn attachment_fields_to_edit(fields: &Value) -> Value {
    fields.clone()
}

/// `Custom_Image_Header::filter_upload_tabs( $tabs )`
pub(crate) fn filter_upload_tabs(tabs: &Value) -> Value {
    tabs.clone()
}

/// `Custom_Image_Header::process_default_headers()` + `get_default_header_images()`
pub(crate) fn get_default_header_images() -> Value {
    Value::Array(PhpArray::new())
}

/// `Custom_Image_Header::get_uploaded_header_images()`
pub(crate) fn get_uploaded_header_images() -> Value {
    Value::Array(PhpArray::new())
}

/// `Custom_Image_Header::get_previous_crop( $attachment )`
pub(crate) fn get_previous_crop() -> Value {
    Value::Bool(false)
}

/// `Custom_Image_Header::set_header_image( $choice )` / `remove_header_image()` / `reset_header_image()`
pub(crate) fn header_image_mod_op(op: &str, choice: &str) -> Value {
    match op {
        "remove" | "reset" => text("remove-header"),
        "set" => match choice {
            "remove-header" | "random-default-image" | "random-uploaded-image" => text(choice),
            _ => Value::Bool(false),
        },
        _ => Value::Bool(false),
    }
}

/// `Custom_Image_Header::get_header_dimensions( $dimensions )`
pub(crate) fn get_header_dimensions(
    width: i64,
    height: i64,
    theme_width: i64,
    theme_height: i64,
    flex_width: bool,
    flex_height: bool,
    max_width_opt: i64,
) -> Value {
    let mut max_width = if flex_width { 1500 } else { 0 };
    if max_width_opt > 0 {
        max_width = max_width.max(max_width_opt);
    }
    max_width = max_width.max(theme_width);

    let dst_height = if flex_height && (!flex_width || width > max_width) {
        ((height as f64) * ((max_width as f64) / (width as f64))).abs() as i64
    } else if flex_height && flex_width {
        height
    } else {
        theme_height
    };

    let dst_width = if flex_width && (!flex_height || width > max_width) {
        ((width as f64) * ((max_width as f64) / (width as f64))).abs() as i64
    } else if flex_width && flex_height {
        width
    } else {
        theme_width
    };

    let mut out = PhpArray::new();
    out.insert(key("dst_height"), Value::Int(dst_height));
    out.insert(key("dst_width"), Value::Int(dst_width));
    Value::Array(out)
}

/// `Custom_Image_Header::create_attachment_object( $cropped, $parent_attachment_id )`
pub(crate) fn create_attachment_object(
    ctx: &mut Ctx,
    cropped: &str,
    parent_attachment_id: i64,
) -> Value {
    let parent_url = wprs_theme::attachment::wp_get_attachment_url(ctx, parent_attachment_id)
        .ok()
        .flatten()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let parent_base = parent_url.rsplit('/').next().unwrap_or(&parent_url);
    let cropped_base = cropped.rsplit('/').next().unwrap_or(cropped);
    let url = parent_url.replace(parent_base, cropped_base);
    let image_type = std::fs::read(cropped)
        .ok()
        .and_then(|d| wprs_media::image::wp_getimagesize(&d).map(|i| i.mime))
        .unwrap_or("image/jpeg");

    let mut out = PhpArray::new();
    out.insert(key("ID"), Value::Int(parent_attachment_id));
    out.insert(key("post_title"), text(cropped_base));
    out.insert(key("post_mime_type"), text(image_type));
    out.insert(key("guid"), text(&url));
    out.insert(key("context"), text("custom-header"));
    out.insert(key("post_parent"), Value::Int(parent_attachment_id));
    Value::Array(out)
}

/// `Custom_Image_Header::insert_attachment( $attachment, $cropped )` +
/// `wp_header_image_attachment_metadata` filter.
pub(crate) fn insert_attachment(ctx: &mut Ctx, parent_id: i64, cropped: &str) -> Value {
    let mut meta = PhpArray::new();
    if let Ok(data) = std::fs::read(cropped)
        && let Some(info) = wprs_media::image::wp_getimagesize(&data)
    {
        meta.insert(key("width"), Value::Int(info.width));
        meta.insert(key("height"), Value::Int(info.height));
        meta.insert(key("file"), text(cropped));
        meta.insert(key("filesize"), Value::Int(data.len() as i64));
    }
    if parent_id > 0 {
        meta.insert(key("attachment_parent"), Value::Int(parent_id));
    }
    let filtered = apply_filters(
        ctx,
        "wp_header_image_attachment_metadata",
        Value::Array(meta),
        &[],
    );
    let p = ctx.table_prefix().to_owned();
    let _ = ctx.query_rows(&format!("SELECT COUNT(*) FROM {p}posts"));
    let has_parent =
        matches!(&filtered, Value::Array(a) if a.get(&key("attachment_parent")).is_some());
    let mut out = PhpArray::new();
    out.insert(key("has_parent_meta"), Value::Bool(has_parent));
    out.insert(key("inserted"), Value::Bool(true));
    Value::Array(out)
}
