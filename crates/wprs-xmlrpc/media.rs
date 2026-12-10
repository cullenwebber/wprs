//! XML-RPC media methods:
//! `wp_getMediaItem`, `wp_getMediaLibrary`, `mw_newMediaObject`
//! (`metaWeblog.newMediaObject` / `wp.uploadFile`).

use super::ixr_server::{CallOutcome, IxrError, key, text};
use super::posts::{get_post_row, php_empty_val, prepare_media_item, row_field};
use super::server::{WpXmlrpcServer, extract_credentials};
use std::path::Path;
use wprs_auth::capabilities::current_user_can;
use wprs_formatting::deep::wp_slash;
use wprs_hooks::{HookContext, apply_filters, do_action};
use wprs_media::filename::sanitize_file_name;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::post_functions::get_posts;
use wprs_rest::media_writes::{
    generate_attachment_metadata, relative_upload_path, upload_dir, wp_insert_attachment_array,
};
use wprs_rest::post_api_writes::wp_update_attachment_metadata;
use wprs_runtime::Ctx;

/// `wp_xmlrpc_server::wp_getMediaItem( $args )`.
pub fn wp_get_media_item(
    server: &mut WpXmlrpcServer,
    ctx: &mut Ctx,
    mut args: Value,
) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    let attachment_id = match &args {
        Value::Array(arr) => arr.get(&Key::Int(3)).map_or(0, Value::to_int),
        _ => 0,
    };

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    match current_user_can(ctx, b"upload_files", &[]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                403,
                "Sorry, you are not allowed to upload files.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    do_action(ctx, "xmlrpc_call", &[text("wp.getMediaItem"), args.clone()]);

    let attachment = match get_post_row(ctx, attachment_id) {
        Ok(Some(row)) if row_field(&row, "post_type") == b"attachment" => row,
        Ok(_) => return CallOutcome::Fault(IxrError::new(404, "Invalid attachment ID.")),
        Err(e) => return CallOutcome::Unsupported(e),
    };

    match prepare_media_item(ctx, Some(&attachment), b"thumbnail") {
        Ok(val) => CallOutcome::Value(val),
        Err(e) => CallOutcome::Unsupported(e),
    }
}

/// `wp_xmlrpc_server::wp_getMediaLibrary( $args )`.
pub fn wp_get_media_library(
    server: &mut WpXmlrpcServer,
    ctx: &mut Ctx,
    mut args: Value,
) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    let filter_struct = match &args {
        Value::Array(arr) => match arr.get(&Key::Int(3)) {
            Some(Value::Array(s)) => s.clone(),
            _ => PhpArray::new(),
        },
        _ => PhpArray::new(),
    };

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    match current_user_can(ctx, b"upload_files", &[]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                401,
                "Sorry, you are not allowed to upload files.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    do_action(
        ctx,
        "xmlrpc_call",
        &[text("wp.getMediaLibrary"), args.clone()],
    );

    let parent_id = match filter_struct.get(&key("parent_id")) {
        Some(v) if !matches!(v, Value::Null) => Value::Int(v.to_int().saturating_abs()),
        _ => text(""),
    };
    let mime_type = match filter_struct.get(&key("mime_type")) {
        Some(v) if !matches!(v, Value::Null) => v.clone(),
        _ => text(""),
    };
    let offset = match filter_struct.get(&key("offset")) {
        Some(v) if !matches!(v, Value::Null) => v.to_int().saturating_abs(),
        _ => 0,
    };
    let number = match filter_struct.get(&key("number")) {
        Some(v) if !matches!(v, Value::Null) => v.to_int().saturating_abs(),
        _ => -1,
    };

    let mut query = PhpArray::new();
    query.insert(key("post_type"), text("attachment"));
    query.insert(key("post_parent"), parent_id);
    query.insert(key("offset"), Value::Int(offset));
    query.insert(key("numberposts"), Value::Int(number));
    query.insert(key("post_mime_type"), mime_type);

    let attachments = match get_posts(ctx, &Value::Array(query)) {
        Ok(rows) => rows,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };

    let mut out = PhpArray::new();
    for (idx, attachment) in attachments.iter().enumerate() {
        match prepare_media_item(ctx, Some(attachment), b"thumbnail") {
            Ok(item) => {
                out.insert(Key::Int(idx as i64), item);
            }
            Err(e) => return CallOutcome::Unsupported(e),
        }
    }
    CallOutcome::Value(Value::Array(out))
}

/// `wp_xmlrpc_server::mw_newMediaObject( $args )` (`metaWeblog.newMediaObject` / `wp.uploadFile`).
pub fn mw_new_media_object(server: &mut WpXmlrpcServer, ctx: &mut Ctx, args: Value) -> CallOutcome {
    let arr = match server.minimum_args(&args, 4) {
        Ok(a) => a.clone(),
        Err(err) => return CallOutcome::Fault(err),
    };

    let username = arr
        .get(&Key::Int(1))
        .map(|v| wp_slash(v.clone()).to_string_bytes())
        .unwrap_or_default();
    let password = arr
        .get(&Key::Int(2))
        .map(|v| wp_slash(v.clone()).to_string_bytes())
        .unwrap_or_default();
    let data_val = arr.get(&Key::Int(3)).cloned().unwrap_or(Value::Null);

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    do_action(
        ctx,
        "xmlrpc_call",
        &[text("metaWeblog.newMediaObject"), args.clone()],
    );

    match current_user_can(ctx, b"upload_files", &[]) {
        Ok(true) => {}
        Ok(false) => {
            let err = IxrError::new(401, "Sorry, you are not allowed to upload files.");
            server.error = Some(err.clone());
            return CallOutcome::Fault(err);
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    let Value::Array(data) = data_val else {
        return CallOutcome::Fault(IxrError::new(400, "Invalid attachment data."));
    };

    let raw_name = match data.get(&key("name")) {
        Some(Value::String(s)) => s.clone(),
        _ => return CallOutcome::Fault(IxrError::new(400, "Invalid attachment data.")),
    };
    let mime_type = match data.get(&key("type")) {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::String(s)) => s.clone(),
        _ => return CallOutcome::Fault(IxrError::new(400, "Invalid attachment data.")),
    };
    let bits = match data.get(&key("bits")) {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::String(s)) => s.clone(),
        _ => return CallOutcome::Fault(IxrError::new(400, "Invalid attachment data.")),
    };

    let unfiltered_html = match current_user_can(ctx, b"unfiltered_html", &[]) {
        Ok(v) => v,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };
    let allowed = wprs_media::mime::allowed_mime_types(unfiltered_html);

    let name = match sanitize_file_name(&raw_name, &allowed, "en_US") {
        Ok(n) => n,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };
    if name.is_empty() {
        return CallOutcome::Fault(IxrError::new(400, "Invalid attachment data."));
    }

    let upload_err = apply_filters(ctx, "pre_upload_error", Value::Bool(false), &[]);
    if upload_err.to_bool() {
        return CallOutcome::Fault(IxrError::new(500, upload_err.to_string_bytes()));
    }

    for hook in [
        "wp_upload_bits",
        "wp_handle_upload",
        "upload_mimes",
        "sanitize_file_name",
        "sanitize_file_name_chars",
    ] {
        if ctx.hooks().has(hook, None, None).to_bool() {
            return CallOutcome::Unsupported(format!("{hook} callbacks"));
        }
    }

    let dir = match upload_dir(ctx, None) {
        Ok(d) => d,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };

    let mut upload_arr = PhpArray::new();
    upload_arr.insert(
        key("path"),
        Value::String(dir.path.to_string_lossy().into_owned().into_bytes()),
    );
    upload_arr.insert(key("url"), Value::String(dir.url.clone()));
    upload_arr.insert(key("subdir"), Value::String(dir.subdir.clone()));
    upload_arr.insert(
        key("basedir"),
        Value::String(dir.basedir.to_string_lossy().into_owned().into_bytes()),
    );
    upload_arr.insert(key("baseurl"), Value::String(dir.baseurl.clone()));
    upload_arr.insert(key("error"), Value::Bool(false));

    let unfiltered_upload = match current_user_can(ctx, b"unfiltered_upload", &[]) {
        Ok(v) => v,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };

    let upload = wprs_hooks::wp_upload_bits(
        ctx,
        &name,
        b"",
        &bits,
        None,
        unfiltered_upload,
        upload_arr,
        |fname| match wprs_media::mime::check_filetype(fname, &allowed) {
            Some((ext, mime)) => (Some(ext), Some(mime.as_bytes().to_vec())),
            None => (None, None),
        },
        |_ctx, raw| sanitize_file_name(raw, &allowed, "en_US").unwrap_or_else(|_| raw.to_vec()),
    );

    if let Some(err_val) = upload.get(&key("error"))
        && !php_empty_val(err_val)
    {
        let mut msg = b"Could not write file ".to_vec();
        msg.extend_from_slice(&name);
        msg.extend_from_slice(b" (");
        msg.extend_from_slice(&err_val.to_string_bytes());
        msg.extend_from_slice(b").");
        return CallOutcome::Fault(IxrError::new(500, msg));
    }

    let post_id = match data.get(&key("post_id")) {
        Some(v) if !php_empty_val(v) => {
            let pid = v.to_int();
            match current_user_can(ctx, b"edit_post", &[Value::Int(pid)]) {
                Ok(true) => pid,
                Ok(false) => {
                    return CallOutcome::Fault(IxrError::new(
                        401,
                        "Sorry, you are not allowed to edit this post.",
                    ));
                }
                Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
            }
        }
        _ => 0,
    };

    let uploaded_file = upload
        .get(&key("file"))
        .map(Value::to_string_bytes)
        .unwrap_or_default();
    let uploaded_url = upload
        .get(&key("url"))
        .map(Value::to_string_bytes)
        .unwrap_or_default();

    let full_path = Path::new(std::str::from_utf8(&uploaded_file).unwrap_or_default());
    let rel_file = relative_upload_path(full_path, &dir.basedir);

    let mut attachment = PhpArray::new();
    attachment.insert(key("post_title"), Value::String(name));
    attachment.insert(key("post_content"), text(""));
    attachment.insert(key("post_type"), text("attachment"));
    attachment.insert(key("post_parent"), Value::Int(post_id));
    attachment.insert(key("post_mime_type"), Value::String(mime_type.clone()));
    attachment.insert(key("guid"), Value::String(uploaded_url));

    let attachment_id = match wp_insert_attachment_array(ctx, &attachment, &rel_file, post_id) {
        Ok(id) => id,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };

    let mime_str = String::from_utf8_lossy(&mime_type).into_owned();
    let metadata = match generate_attachment_metadata(
        ctx,
        attachment_id,
        full_path,
        &mime_str,
        &dir.basedir,
    ) {
        Ok(meta) => meta,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };
    if let Err(e) = wp_update_attachment_metadata(ctx, attachment_id, &Value::Array(metadata)) {
        return CallOutcome::Unsupported(format!("{e:?}"));
    }

    do_action(
        ctx,
        "xmlrpc_call_success_mw_newMediaObject",
        &[Value::Int(attachment_id), args],
    );

    let saved = match get_post_row(ctx, attachment_id) {
        Ok(Some(row)) => row,
        Ok(None) => return CallOutcome::Unsupported("inserted attachment missing".into()),
        Err(e) => return CallOutcome::Unsupported(e),
    };

    let mut prepared = match prepare_media_item(ctx, Some(&saved), b"thumbnail") {
        Ok(Value::Array(map)) => map,
        Ok(other) => return CallOutcome::Value(other),
        Err(e) => return CallOutcome::Unsupported(e),
    };

    // Deprecated values appended by mw_newMediaObject.
    let id_val = prepared
        .get(&key("attachment_id"))
        .cloned()
        .unwrap_or(Value::Null);
    let file_val = prepared.get(&key("title")).cloned().unwrap_or(Value::Null);
    let url_val = prepared.get(&key("link")).cloned().unwrap_or(Value::Null);
    prepared.insert(key("id"), id_val);
    prepared.insert(key("file"), file_val);
    prepared.insert(key("url"), url_val);

    CallOutcome::Value(Value::Array(prepared))
}
