//! WP_REST_Attachments_Controller::edit_media_item: POST
//! /wp/v2/media/{id}/edit applies flip, rotate and crop modifiers to an
//! image and saves the result as a new `-edited` attachment.
//!
//! Ported for originals without EXIF or IPTC data (Imagick keeps those
//! profiles in the saved file and rewrites its orientation) and for
//! right-angle rotations; anything else refuses.
use crate::media_writes::{
    self, AttachmentFields, generate_attachment_metadata, insert_attachment_post,
    relative_upload_path, update_attachment_metadata, update_meta,
};
use crate::posts;
use crate::{
    Matched, Outcome, RestContext, RestError, RestErrorResponse, RestResponse, assoc, list,
    require_unhooked, text, unsupported,
};
use wprs_php::{Key, PhpArray, Value};

pub(crate) const EDIT_ROUTE: &str = r"/wp/v2/media/(?P<id>[\d]+)/edit";

fn key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}

fn get<'a>(args: &'a PhpArray, name: &str) -> Option<&'a Value> {
    args.get(&key(name))
}

fn error(code: &'static str, message: &'static str, status: u16) -> Outcome {
    Ok(Err(RestErrorResponse {
        code,
        message,
        status,
    }))
}

/// A JSON number argument.
fn number(value: &Value) -> Result<f64, RestError> {
    match value {
        Value::Int(n) => Ok(*n as f64),
        Value::Float(f) => Ok(*f),
        _ => unsupported("non-numeric image edit arguments"),
    }
}

/// One modifier: ( type, its arguments ).
enum Modifier {
    Flip {
        vertical: bool,
        horizontal: bool,
    },
    Rotate(f64),
    Crop {
        left: f64,
        top: f64,
        width: f64,
        height: f64,
    },
}

/// Maximum number of sequential image edit modifiers accepted in one request.
const MAX_EDIT_MODIFIERS: usize = 32;

/// The `modifiers` argument, valid against the schema's oneOf; any other
/// shape refuses rather than reproduce rest_validate_value_from_schema's
/// oneOf messages.
fn modifiers(value: &Value) -> Result<Vec<Modifier>, RestError> {
    let Value::Array(items) = value else {
        return unsupported("non-array image edit modifiers");
    };
    if items.is_empty() {
        return unsupported("empty image edit modifiers");
    }
    if items.len() > MAX_EDIT_MODIFIERS {
        return unsupported("too many image edit modifiers");
    }
    let mut out = Vec::new();
    for (_, item) in items.iter() {
        let Value::Array(item) = item else {
            return unsupported("non-object image edit modifiers");
        };
        let (Some(Value::String(kind)), Some(Value::Array(args))) =
            (get(item, "type"), get(item, "args"))
        else {
            return unsupported("image edit modifiers without a type and args");
        };
        let modifier = match kind.as_slice() {
            b"flip" => {
                let Some(Value::Array(flip)) = get(args, "flip") else {
                    return unsupported("flip modifiers without flip");
                };
                match (get(flip, "vertical"), get(flip, "horizontal")) {
                    (Some(Value::Bool(vertical)), Some(Value::Bool(horizontal))) => {
                        Modifier::Flip {
                            vertical: *vertical,
                            horizontal: *horizontal,
                        }
                    }
                    _ => return unsupported("flip modifiers without boolean directions"),
                }
            }
            b"rotate" => match get(args, "angle") {
                Some(angle) => Modifier::Rotate(number(angle)?),
                None => return unsupported("rotate modifiers without an angle"),
            },
            b"crop" => {
                let mut values = [0.0; 4];
                for (slot, name) in values.iter_mut().zip(["left", "top", "width", "height"]) {
                    match get(args, name) {
                        Some(v) => *slot = number(v)?,
                        None => return unsupported("crop modifiers without all four sides"),
                    }
                }
                Modifier::Crop {
                    left: values[0],
                    top: values[1],
                    width: values[2],
                    height: values[3],
                }
            }
            _ => return unsupported("image edit modifiers of other types"),
        };
        out.push(modifier);
    }
    Ok(out)
}

/// The legacy rotation/x/y/width/height arguments (flip is not one of
/// them in the schema), validated against their ranges.
fn legacy_modifiers(args: &PhpArray) -> Result<Vec<Modifier>, RestError> {
    let mut out = Vec::new();
    if get(args, "flip").is_some() {
        return unsupported("the legacy flip argument");
    }
    if let Some(rotation) = get(args, "rotation") {
        let Value::Int(angle) = rotation else {
            return unsupported("non-integer rotations");
        };
        if *angle <= 0 || *angle >= 360 {
            return unsupported("rotations outside (0, 360)");
        }
        out.push(Modifier::Rotate(*angle as f64));
    }
    let crop: Vec<Option<&Value>> = ["x", "y", "width", "height"]
        .iter()
        .map(|name| get(args, name))
        .collect();
    if crop.iter().all(Option::is_some) {
        let mut values = [0.0; 4];
        for (slot, value) in values.iter_mut().zip(&crop) {
            let n = number(value.unwrap_or(&Value::Null))?;
            if !(0.0..=100.0).contains(&n) {
                return unsupported("crop percentages outside 0-100");
            }
            *slot = n;
        }
        out.push(Modifier::Crop {
            left: values[0],
            top: values[1],
            width: values[2],
            height: values[3],
        });
    } else if crop.iter().any(Option::is_some) {
        return unsupported("partial legacy crop arguments");
    }
    Ok(out)
}

/// wp_image_file_matches_image_meta( $src, $image_meta ).
fn file_matches(src: &[u8], meta: &PhpArray) -> bool {
    let Some(Value::String(file)) = get(meta, "file") else {
        return false;
    };
    if file.len() <= 4 {
        return false;
    }
    let location = src.split(|b| *b == b'?').next().unwrap_or_default();
    if location.ends_with(file) {
        return true;
    }
    let dirname = match file.iter().rposition(|b| *b == b'/') {
        Some(at) => [&file[..at], b"/".as_slice()].concat(),
        None => Vec::new(),
    };
    if let Some(Value::String(original)) = get(meta, "original_image")
        && !original.is_empty()
        && location.ends_with(&[dirname.as_slice(), original].concat())
    {
        return true;
    }
    if let Some(Value::Array(sizes)) = get(meta, "sizes") {
        for (_, size) in sizes.iter() {
            if let Value::Array(size) = size
                && let Some(Value::String(name)) = get(size, "file")
                && location.ends_with(&[dirname.as_slice(), name].concat())
            {
                return true;
            }
        }
    }
    false
}

/// Whether a JPEG carries EXIF (APP1 "Exif") or IPTC (APP13) segments.
fn has_profiles(data: &[u8]) -> bool {
    data.windows(6).any(|w| w == b"Exif\0\0") || data.windows(13).any(|w| w == b"Photoshop 3.0")
}

/// PHP round() of a non-negative value, as an integer.
fn round(value: f64) -> i64 {
    value.round() as i64
}

pub(crate) fn edit<C: RestContext + 'static>(
    ctx: &mut C,
    matched: &Matched,
    args: &PhpArray,
) -> Outcome {
    for name in [
        "status",
        "date",
        "date_gmt",
        "slug",
        "author",
        "comment_status",
        "ping_status",
        "meta",
    ] {
        if get(args, name).is_some() {
            return unsupported(format!("image edit post field {name}"));
        }
    }
    let req_title = media_writes::rich_text(args, "title", true)?;
    let req_caption = media_writes::rich_text(args, "caption", false)?;
    let req_description = media_writes::rich_text(args, "description", false)?;
    let req_post = media_writes::post_arg(args)?;
    let req_alt = match get(args, "alt_text") {
        None | Some(Value::Null) => None,
        Some(Value::String(alt)) => Some(media_writes::sanitize_alt_text(ctx, alt)?),
        Some(_) => return unsupported("non-string image edit alt_text"),
    };
    // src: required, a URI.
    let src = match get(args, "src") {
        Some(Value::String(src)) => src.clone(),
        Some(_) => return unsupported("non-string image edit sources"),
        None => {
            let mut response = RestResponse::new(assoc(vec![
                ("code", text(b"rest_missing_callback_param")),
                ("message", text(b"Missing parameter(s): src")),
                (
                    "data",
                    assoc(vec![
                        ("status", Value::Int(400)),
                        ("params", list(vec![text(b"src")])),
                    ]),
                ),
            ]));
            response.status = 400;
            return Ok(Ok(response));
        }
    };
    for hook in [
        "wp_get_original_image_path",
        "wp_image_file_matches_image_meta",
        "wp_image_maybe_exif_rotate",
        "wp_edited_image_metadata",
        "rest_pre_insert_attachment",
        "image_editor_save_pre",
        "image_save_pre",
        "wp_image_editors",
        "wp_unique_filename",
        "upload_dir",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let id = Value::String(matched.param("id").unwrap_or_default().to_vec()).to_int();
    let Some(original_post) = posts::get_post(ctx, id)? else {
        return error(
            "rest_unknown_attachment",
            "Unable to get meta information for file.",
            404,
        );
    };
    let mime = wprs_feeds::content::field(&original_post, "post_mime_type");
    // wp_get_original_image_path(): image attachments only.
    let meta = match crate::media_sideload::attachment_metadata_array(ctx, id)? {
        Some(meta) if mime.starts_with(b"image/") => meta,
        _ => {
            return error(
                "rest_unknown_attachment",
                "Unable to get meta information for file.",
                404,
            );
        }
    };
    let Some(attached) = crate::media_sideload::attached_file_path(ctx, id)? else {
        return error(
            "rest_unknown_attachment",
            "Unable to get meta information for file.",
            404,
        );
    };
    let image_file = match get(&meta, "original_image") {
        Some(Value::String(name)) if !name.is_empty() => {
            if name.contains(&b'/') {
                return unsupported("original images outside the attachment's directory");
            }
            attached.with_file_name(String::from_utf8_lossy(name).into_owned())
        }
        _ => attached,
    };
    if !file_matches(&src, &meta) {
        return error(
            "rest_unknown_attachment",
            "Unable to get meta information for file.",
            404,
        );
    }
    if !matches!(
        mime.as_slice(),
        b"image/jpeg" | b"image/png" | b"image/gif" | b"image/webp" | b"image/avif" | b"image/heic"
    ) {
        return error(
            "rest_cannot_edit_file_type",
            "This type of file cannot be edited.",
            400,
        );
    }
    let modifiers = match get(args, "modifiers") {
        Some(value) => modifiers(value)?,
        None => {
            let legacy = legacy_modifiers(args)?;
            if legacy.is_empty() {
                return error(
                    "rest_image_not_edited",
                    "The image was not edited. Edit the image before applying the changes.",
                    400,
                );
            }
            legacy
        }
    };
    if !matches!(
        mime.as_slice(),
        b"image/jpeg" | b"image/png" | b"image/gif" | b"image/webp"
    ) {
        return unsupported("editing AVIF and HEIC images");
    }
    let data = std::fs::read(&image_file)
        .map_err(|e| RestError::Unsupported(format!("reading the image to edit: {e}")))?;
    if has_profiles(&data) {
        return unsupported("editing images with EXIF or IPTC data");
    }
    let Some(size) = wprs_media::image::getimagesize(&data)? else {
        return unsupported("editing unreadable images");
    };
    // maybe_exif_rotate() finds no orientation without EXIF data.
    let mut editor = wprs_media::editor::Editor::load(&image_file, &data, size.mime)?;
    for modifier in modifiers {
        editor = match modifier {
            // flip( $vertical, $horizontal ).
            Modifier::Flip {
                vertical,
                horizontal,
            } => editor.flipped(vertical, horizontal),
            Modifier::Rotate(angle) => {
                if angle.fract() != 0.0 {
                    return unsupported("fractional rotations");
                }
                // rotate( 0 - $angle ): Imagick turns it clockwise.
                if angle == 0.0 {
                    editor
                } else {
                    editor.rotated_clockwise(angle as i64)?
                }
            }
            Modifier::Crop {
                left,
                top,
                width,
                height,
            } => {
                let (w, h) = (editor.width() as f64, editor.height() as f64);
                let crop_x = round(w * left / 100.0);
                let crop_y = round(h * top / 100.0);
                let crop_w = round(w * width / 100.0);
                let crop_h = round(h * height / 100.0);
                if editor.width() != crop_w || editor.height() != crop_h {
                    editor.cropped(crop_x, crop_y, crop_w, crop_h)?
                } else {
                    editor
                }
            }
        };
    }
    // The file name: `-edited`, without repeating it.
    let name = image_file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (stem, ext) = match name.rfind('.') {
        Some(dot) => (&name[..dot], &name[dot + 1..]),
        None => (name.as_str(), ""),
    };
    let edited_stem = match stem.rfind("-edited") {
        Some(at)
            if stem[at + 7..].is_empty()
                || (stem[at + 7..].starts_with('-')
                    && stem.len() > at + 8
                    && stem[at + 8..].bytes().all(|b| b.is_ascii_digit())) =>
        {
            format!("{}-edited", &stem[..at])
        }
        _ => format!("{stem}-edited"),
    };
    let filename = format!("{edited_stem}.{ext}");
    let dir = media_writes::upload_dir(ctx, None)?;
    std::fs::create_dir_all(&dir.path)
        .map_err(|e| RestError::Unsupported(format!("upload directory creation failed: {e}")))?;
    let unfiltered = crate::can(ctx, b"unfiltered_html", &[])?;
    let allowed = wprs_media::mime::allowed_mime_types(unfiltered);
    let filename = wprs_media::filename::unique_filename(
        &dir.path,
        filename.as_bytes(),
        &dir.basedir,
        &allowed,
        &crate::post_writes::site_locale(ctx)?,
    )?;
    let filename = String::from_utf8(filename)
        .map_err(|_| RestError::Unsupported("non-UTF-8 edited file names".into()))?;
    let path = dir.path.join(&filename);
    let saved = editor.save_as(&path)?;
    let guid = [dir.url.as_slice(), b"/", filename.as_bytes()].concat();
    let field = |name: &str| wprs_feeds::content::field(&original_post, name);
    let fields = AttachmentFields {
        title: Some(req_title.unwrap_or_else(|| field("post_title"))),
        excerpt: Some(req_caption.unwrap_or_else(|| field("post_excerpt"))),
        content: Some(req_description.unwrap_or_else(|| field("post_content"))),
        parent: Some(req_post.unwrap_or(0)),
    };
    let new_id = insert_attachment_post(ctx, &fields, saved.mime, &guid, &path, &dir.basedir)?;
    // Use the request's alt text when set (even if empty); otherwise copy the original's.
    let alt = match req_alt {
        Some(alt) => alt,
        None => crate::media_sideload::meta_value(ctx, id, "_wp_attachment_image_alt")?,
    };
    if !alt.is_empty() && alt != b"0" {
        update_meta(ctx, new_id, "_wp_attachment_image_alt", &Value::String(alt))?;
    }
    let mut new_meta = generate_attachment_metadata(ctx, new_id, &path, saved.mime, &dir.basedir)?;
    // Copy the original's non-empty EXIF fields the edited file lacks.
    if let (Some(Value::Array(old)), Some(Value::Array(new))) = (
        get(&meta, "image_meta").cloned(),
        new_meta.get_mut(&key("image_meta")),
    ) {
        for (name, value) in old.iter() {
            let empty = new
                .get(name)
                .is_none_or(|v| !v.to_bool() || is_empty_array(v));
            if empty && value.to_bool() && !is_empty_array(value) {
                new.insert(name.clone(), value.clone());
            }
        }
    }
    // Reset the orientation: the edited image is upright.
    if let Some(Value::Array(new)) = new_meta.get_mut(&key("image_meta"))
        && new.get(&key("orientation")).is_some_and(|v| v.to_bool())
    {
        new.insert(key("orientation"), Value::Int(1));
    }
    new_meta.insert(
        key("parent_image"),
        assoc(vec![
            // $request['id']: the route match, a string.
            ("attachment_id", Value::String(id.to_string().into_bytes())),
            (
                "file",
                Value::String(relative_upload_path(&image_file, &dir.basedir)),
            ),
        ]),
    );
    update_attachment_metadata(ctx, new_id, new_meta)?;
    let mut response = posts::view_response(ctx, &posts::ATTACHMENT, new_id)?;
    response.status = 201;
    response.header("X-WP-Upload-Attachment-ID", new_id.to_string(), true);
    response.header(
        "Location",
        String::from_utf8_lossy(&crate::url::rest_url(
            ctx,
            format!("wp/v2/media/{new_id}").as_bytes(),
        )?)
        .into_owned(),
        true,
    );
    Ok(Ok(response))
}

/// PHP empty() of an array value.
fn is_empty_array(value: &Value) -> bool {
    matches!(value, Value::Array(a) if a.is_empty())
}

/// This module's REST handlers (see `crate::handlers`).
pub(crate) fn handlers<C: RestContext + 'static>() -> Vec<crate::handlers::Handler<C>> {
    use crate::handlers::{CREATABLE, Handler};
    vec![Handler::new(EDIT_ROUTE, CREATABLE, |ctx, c| {
        edit(ctx, c.matched, c.args)
    })]
}

/// The permission_callback of each endpoint.
pub(crate) fn permissions<C: RestContext>() -> Vec<crate::handlers::Permission<C>> {
    use crate::handlers::{CREATABLE, Permission};
    vec![Permission::new(EDIT_ROUTE, CREATABLE, |ctx, c| {
        crate::media_sideload::permission(ctx, c.matched)
    })]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rotate_modifier() -> Value {
        let mut args = PhpArray::new();
        args.insert(key("angle"), Value::Int(90));
        let mut item = PhpArray::new();
        item.insert(key("type"), Value::String(b"rotate".to_vec()));
        item.insert(key("args"), Value::Array(args));
        Value::Array(item)
    }

    #[test]
    fn modifiers_cap_enforced_at_max_edit_modifiers() {
        let mut ok_list = PhpArray::new();
        for i in 0..MAX_EDIT_MODIFIERS {
            ok_list.insert(Key::Int(i as i64), rotate_modifier());
        }
        assert_eq!(
            modifiers(&Value::Array(ok_list)).unwrap().len(),
            MAX_EDIT_MODIFIERS
        );

        let mut too_many = PhpArray::new();
        for i in 0..=MAX_EDIT_MODIFIERS {
            too_many.insert(Key::Int(i as i64), rotate_modifier());
        }
        assert!(modifiers(&Value::Array(too_many)).is_err());
    }
}
