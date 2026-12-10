//! `wp-admin/admin.php?import=wordpress`: built-in WordPress WXR importer
//! admin screens (steps 0, 1, 2), ported from `wp-admin/admin.php` and the
//! pinned `wordpress-importer` plugin (`class-wp-import.php`, 0.9.7) per
//! SPEC §6.19.
//!
//! - Step 0 (`greet`): intro + `wp_import_upload_form('admin.php?import=wordpress&amp;step=1')`.
//! - Step 1 (`handle_upload` + `import_options`): verifies `import-upload`
//!   nonce, saves the uploaded `.xml` as a private `.txt` attachment via
//!   `wp_import_handle_upload`, schedules `importer_scheduled_cleanup`, parses
//!   WXR, and renders the author mapping + import options form.
//! - Step 2 (`import`): verifies `import-wordpress` nonce, refuses remote
//!   attachment fetching (`fetch_attachments=1`) and unported URL rewriting
//!   (`rewrite_urls=1`) explicitly, imports via `crate::wxr::import`, cleans up
//!   the uploaded WXR attachment via `wp_delete_attachment`, prints notices +
//!   completion message, and flushes rewrite rules.
use super::cron;
use super::media::MAX_UPLOAD_SIZE;
use super::media_ajax::size_format;
use super::options::{Request, unslash};
use super::page::{self, Admin, esc_attr, esc_html, esc_url, lossy, nonce};
use super::profile::nonce_field;
use super::{Result, require_unhooked, unsupported};
use crate::Ctx;
use crate::wxr::import::{
    AuthorMappingInput, AuthorMode, ImportError, ImportOptions, extract_authors, import_wxr_file,
};
use crate::wxr::parser::{OrderMap, WxrAuthor, parse_wxr};
use wprs_feeds::Response;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::QueryContext as _;
use wprs_rest::media_writes;

const EMPTY_UPLOAD_ERROR: &str = "File is empty. Please upload something more substantial. This error could also be caused by uploads being disabled in your php.ini file or by post_max_size being defined as smaller than upload_max_filesize in php.ini.";

/// `wp-admin/admin.php` for `?page=...` (active compiled-in plugins) and `?import=...` requests.
pub(crate) fn serve_admin(ctx: &mut Ctx, query: &str) -> Result<Response> {
    let get = wprs_php::functions::parse_str_arrays(query.as_bytes());
    if let Some(page_val) = get.get(&Key::from_bytes(b"page".to_vec())) {
        if !ctx.plugin_extensions.admin_pages.is_empty()
            && let Value::String(slug_bytes) = page_val
        {
            let slug = lossy(slug_bytes);
            if let Some(reg) = ctx.plugin_extensions.find_admin_page(&slug) {
                return super::screens::serve_plugin_admin_page(ctx, query, get, reg);
            }
        }
        return unsupported("admin.php plugin pages");
    }
    let importer_raw = match get.get(&Key::from_bytes(b"import".to_vec())) {
        None => return unsupported("admin.php without an import argument"),
        Some(Value::String(s)) => s.clone(),
        Some(_) => return unsupported("array import arguments"),
    };
    if get.get(&Key::from_bytes(b"noheader".to_vec())).is_some() {
        return unsupported("admin.php?import=...&noheader");
    }
    let mut admin = match super::screens::bootstrap(ctx, "admin.php", "")? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    if !admin.can(ctx, "import")? {
        return super::screens::die(
            ctx,
            &admin,
            "Sorry, you are not allowed to import content into this site.",
            None,
            500,
        );
    }
    // wp-admin/admin.php: wp_magic_quotes() slashes $_GET; validate_file() or
    // unknown importer redirects to admin_url( 'import.php?invalid=' . $importer ).
    let mut one = PhpArray::new();
    one.insert(
        Key::from_bytes(b"import".to_vec()),
        Value::String(importer_raw.clone()),
    );
    let importer_slashed =
        match crate::login::add_magic_quotes(one).get(&Key::from_bytes(b"import".to_vec())) {
            Some(Value::String(s)) => s.clone(),
            _ => importer_raw.clone(),
        };
    if importer_slashed != b"wordpress" {
        let location = crate::login::admin_url(
            ctx,
            &format!("import.php?invalid={}", lossy(&importer_slashed)),
            "admin",
        )?;
        let headers = page::response_headers(ctx, &admin)?;
        return crate::login::redirect(ctx, headers, location, 302);
    }

    for hook in [
        "load-importer-wordpress",
        "force_filtered_html_on_import",
        "import_allow_create_users",
        "import_allow_fetch_attachments",
        "import_upload_size_limit",
        "wp_import_options",
        "import_start",
        "import_end",
        "wp_import_post_data_processed",
        "import_post_meta_key",
        "wp_dropdown_users_args",
        "wp_dropdown_users",
        "check_admin_referer",
    ] {
        require_unhooked(ctx, hook)?;
    }
    super::permalink::require_flush_unhooked(ctx)?;

    // wp-admin/admin.php lines 343-349.
    admin.title = "Import".into();
    admin.parent_file = "tools.php".into();
    admin.submenu_file = Some("import.php".into());

    let step = match get.get(&Key::from_bytes(b"step".to_vec())) {
        Some(v) if !php_empty(v) => v.to_int(),
        _ => 0,
    };

    // Pre-validate nonces & unsupported modes before writing admin-header so
    // explicit 501 refusals and wp_nonce_ays() return clean HTTP responses.
    let multipart_opt = if step == 1 && ctx.method == "POST" {
        parse_import_multipart(ctx)?
    } else {
        None
    };
    let step2_post = if step == 2 {
        parse_step2_post(ctx)?
    } else {
        PhpArray::new()
    };

    if step == 1 {
        let nonce_val =
            request_field_step1(&get, multipart_opt.as_ref(), "_wpnonce").unwrap_or_default();
        if !super::media_ajax::verify_nonce(ctx, &nonce_val, "import-upload")? {
            let referer = referer_from_fields(
                ctx,
                request_field_step1(&get, multipart_opt.as_ref(), "_wp_http_referer"),
            );
            return super::options::nonce_ays(ctx, &admin, referer.as_deref());
        }
    } else if step == 2 {
        let nonce_val = request_field_step2(&get, &step2_post, "_wpnonce")
            .map(|v| unslash(&v))
            .unwrap_or_default();
        if !super::media_ajax::verify_nonce(ctx, &nonce_val, "import-wordpress")? {
            let referer = referer_from_fields(
                ctx,
                request_field_step2(&get, &step2_post, "_wp_http_referer").map(|v| unslash(&v)),
            );
            return super::options::nonce_ays(ctx, &admin, referer.as_deref());
        }
        // Check explicit refusals before running the import.
        let fetch_attachments = step2_post
            .get(&Key::from_bytes(b"fetch_attachments".to_vec()))
            .is_some_and(|v| !php_empty(v));
        if fetch_attachments {
            return unsupported("remote attachment fetching is not supported in wprs");
        }
        let rewrite_urls = matches!(
            step2_post.get(&Key::from_bytes(b"rewrite_urls".to_vec())),
            Some(Value::String(s)) if s == b"1"
        );
        if rewrite_urls {
            return unsupported("WXR URL rewriting (rewrite_urls=1)");
        }
    }

    let menu_html = super::menu::output(ctx, &mut admin)?;
    let mut body = page::header(ctx, &mut admin, &menu_html)?;
    let mut out = String::from("<div class=\"wrap\"><h2>Import WPRS</h2>");
    let mut died = false;

    match step {
        0 => {
            out.push_str(&render_greet(ctx)?);
        }
        1 => {
            out.push_str(&handle_step1(ctx, multipart_opt.as_ref())?);
        }
        2 => {
            let (step2_html, step2_died) = handle_step2(ctx, &admin, &step2_post)?;
            out.push_str(&step2_html);
            died = step2_died;
        }
        _ => {}
    }

    out.push_str("</div>");
    body.extend(out.into_bytes());
    if !died {
        body.extend(page::footer(ctx, &mut admin)?);
        super::permalink::flush_rewrite_rules(ctx)?;
    }
    let headers = page::response_headers(ctx, &admin)?;
    Ok(Response {
        status: 200,
        headers,
        body,
    })
}

fn php_empty(v: &Value) -> bool {
    match v {
        Value::Null | Value::Bool(false) | Value::Int(0) => true,
        Value::String(s) => s.is_empty() || s == b"0",
        Value::Array(a) => a.is_empty(),
        _ => false,
    }
}

/// `WP_Import::greet()` + `wp_import_upload_form('admin.php?import=wordpress&amp;step=1')`.
fn render_greet(ctx: &mut Ctx) -> Result<String> {
    let nonce_val = nonce(ctx, "import-upload")?;
    let action_url = format!("admin.php?import=wordpress&step=1&_wpnonce={nonce_val}");
    let action_esc = esc_url(ctx, action_url.as_bytes())?;
    let size = size_format(MAX_UPLOAD_SIZE);
    Ok(format!(
        "<div class=\"narrow\"><p>Howdy! Upload your WPRS eXtended RSS (WXR) file and we&#8217;ll import the posts, pages, comments, custom fields, categories, and tags into this site.</p><p>Choose a WXR (.xml) file to upload, then click Upload file and import.</p><form enctype=\"multipart/form-data\" id=\"import-upload-form\" method=\"post\" class=\"wp-upload-form\" action=\"{action_esc}\">\n<p>\n<label for=\"upload\">Choose a file from your computer:</label> (Maximum size: {size})<input type=\"file\" id=\"upload\" name=\"import\" size=\"25\" />\n<input type=\"hidden\" name=\"action\" value=\"save\" />\n<input type=\"hidden\" name=\"max_file_size\" value=\"{MAX_UPLOAD_SIZE}\" />\n</p>\n<p class=\"submit\"><input type=\"submit\" name=\"submit\" id=\"submit\" class=\"button button-primary\" value=\"Upload file and import\"  /></p></form>\n</div>"
    ))
}

struct ImportMultipart {
    fields: Vec<(Vec<u8>, Vec<u8>)>,
    /// `None` if no `import` part was sent; `Some((filename, data))` if present.
    import_file: Option<(Vec<u8>, Vec<u8>)>,
}

fn header_param(header: &[u8], name: &str) -> Option<Vec<u8>> {
    for part in header.split(|b| *b == b';').skip(1) {
        let part = part.trim_ascii();
        let Some(eq) = part.iter().position(|b| *b == b'=') else {
            continue;
        };
        if part[..eq]
            .trim_ascii()
            .eq_ignore_ascii_case(name.as_bytes())
        {
            let value = part[eq + 1..].trim_ascii();
            let value = value
                .strip_prefix(b"\"")
                .and_then(|v| v.strip_suffix(b"\""))
                .unwrap_or(value);
            return Some(value.to_vec());
        }
    }
    None
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn parse_import_multipart(ctx: &Ctx) -> Result<Option<ImportMultipart>> {
    let Some(content_type) = ctx.rest_body.1.as_ref() else {
        return Ok(None);
    };
    let is_multipart = content_type
        .split(|b| *b == b';')
        .next()
        .is_some_and(|t| t.trim_ascii().eq_ignore_ascii_case(b"multipart/form-data"));
    if !is_multipart {
        return Ok(None);
    }
    let Some(boundary) = header_param(content_type, "boundary") else {
        return unsupported("multipart bodies without a boundary");
    };
    let body = &ctx.rest_body.0;
    let delimiter = [b"--".as_slice(), &boundary].concat();
    let Some(start) = find_bytes(body, &delimiter) else {
        return unsupported("malformed multipart bodies");
    };
    let mut rest = &body[start + delimiter.len()..];
    let mut out = ImportMultipart {
        fields: Vec::new(),
        import_file: None,
    };
    loop {
        if rest.starts_with(b"--") {
            break;
        }
        let rest_after = rest.strip_prefix(b"\r\n").unwrap_or(rest);
        let Some(head_end) = find_bytes(rest_after, b"\r\n\r\n") else {
            return unsupported("malformed multipart part headers");
        };
        let headers = &rest_after[..head_end];
        let content = &rest_after[head_end + 4..];
        let end_marker = [b"\r\n".as_slice(), &delimiter].concat();
        let Some(end) = find_bytes(content, &end_marker) else {
            return unsupported("unterminated multipart parts");
        };
        let value = &content[..end];
        rest = &content[end + end_marker.len()..];

        let mut disposition = None;
        for line in headers.split(|b| *b == b'\n') {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            let Some(colon) = line.iter().position(|b| *b == b':') else {
                continue;
            };
            if line[..colon]
                .trim_ascii()
                .eq_ignore_ascii_case(b"content-disposition")
            {
                disposition = Some(line[colon + 1..].trim_ascii().to_vec());
            }
        }
        let Some(disposition) = disposition else {
            continue;
        };
        let Some(name) = header_param(&disposition, "name") else {
            continue;
        };
        if let Some(filename) = header_param(&disposition, "filename") {
            if name == b"import" {
                out.import_file = Some((filename, value.to_vec()));
            }
        } else {
            out.fields.push((name, value.to_vec()));
        }
    }
    Ok(Some(out))
}

fn parse_step2_post(ctx: &Ctx) -> Result<PhpArray> {
    if ctx.method != "POST" || ctx.rest_body.0.is_empty() {
        return Ok(PhpArray::new());
    }
    let is_form = ctx.rest_body.1.as_ref().is_some_and(|v| {
        v.split(|b| *b == b';').next().is_some_and(|t| {
            t.trim_ascii()
                .eq_ignore_ascii_case(b"application/x-www-form-urlencoded")
        })
    });
    if !is_form {
        return unsupported("non-form step=2 import POST requests");
    }
    let post = wprs_php::functions::parse_str_arrays(&ctx.rest_body.0);
    Ok(crate::login::add_magic_quotes(post))
}

fn request_field_step1(
    get: &PhpArray,
    multipart: Option<&ImportMultipart>,
    name: &str,
) -> Option<Vec<u8>> {
    if let Some(mp) = multipart
        && let Some((_, val)) = mp.fields.iter().rev().find(|(k, _)| k == name.as_bytes())
    {
        return Some(val.clone());
    }
    match get.get(&Key::from_bytes(name.as_bytes().to_vec())) {
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    }
}

fn request_field_step2(get: &PhpArray, post: &PhpArray, name: &str) -> Option<Vec<u8>> {
    if let Some(Value::String(s)) = post.get(&Key::from_bytes(name.as_bytes().to_vec())) {
        return Some(s.clone());
    }
    match get.get(&Key::from_bytes(name.as_bytes().to_vec())) {
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    }
}

fn referer_from_fields(ctx: &Ctx, field: Option<Vec<u8>>) -> Option<Vec<u8>> {
    let dummy = Request {
        get: PhpArray::new(),
        post: {
            let mut p = PhpArray::new();
            if let Some(v) = field {
                p.insert(
                    Key::from_bytes(b"_wp_http_referer".to_vec()),
                    Value::String(v),
                );
            }
            p
        },
    };
    super::options::nonce_ays_referer(ctx, &dummy)
}

/// `WP_Import::handle_upload()` + `WP_Import::import_options()`.
fn handle_step1(ctx: &mut Ctx, multipart: Option<&ImportMultipart>) -> Result<String> {
    let Some(mp) = multipart else {
        return render_upload_error(ctx, EMPTY_UPLOAD_ERROR);
    };
    let Some((filename, data)) = &mp.import_file else {
        return render_upload_error(ctx, EMPTY_UPLOAD_ERROR);
    };
    if filename.is_empty() {
        return render_upload_error(ctx, "No file was uploaded.");
    }
    if data.len() > MAX_UPLOAD_SIZE as usize {
        return render_upload_error(
            ctx,
            "The uploaded file exceeds the upload_max_filesize directive in php.ini.",
        );
    }
    if filename.iter().any(|b| matches!(b, b'/' | b'\\')) {
        return unsupported("import upload names containing directory separators");
    }
    let (import_id, _saved_path) =
        match media_writes::handle_import_upload(ctx, filename, data).map_err(|e| e.to_string())? {
            Ok(ok) => ok,
            Err(msg) => return render_upload_error(ctx, msg),
        };
    // wp_schedule_single_event( time() + DAY_IN_SECONDS, 'importer_scheduled_cleanup', array( $id ) );
    cron::schedule_single_event_int_arg(ctx, 86_400, "importer_scheduled_cleanup", import_id)?;

    let doc = match parse_wxr(data) {
        Ok(doc) => doc,
        Err(err) => return render_upload_error(ctx, err.message()),
    };

    let mut out = String::new();
    let (authors, author_notices) = extract_authors(ctx, &doc).map_err(|e| e.to_string())?;
    for notice in author_notices {
        out.push_str(&notice);
        out.push_str("<br />");
    }
    out.push_str(&render_import_options(
        ctx,
        import_id,
        &doc.version,
        &authors,
    )?);
    Ok(out)
}

fn render_upload_error(ctx: &mut Ctx, msg: &str) -> Result<String> {
    let escaped = esc_html(ctx, msg.as_bytes())?;
    Ok(format!(
        "<p><strong>Sorry, there has been an error.</strong><br />{escaped}</p>"
    ))
}

/// `WP_Import::import_options()` and `WP_Import::author_select()`.
fn render_import_options(
    ctx: &mut Ctx,
    import_id: i64,
    version: &str,
    authors: &OrderMap<WxrAuthor>,
) -> Result<String> {
    let action = lossy(&crate::login::admin_url(
        ctx,
        "admin.php?import=wordpress&amp;step=2",
        "admin",
    )?);
    let nonce_fields = nonce_field(ctx, "import-wordpress", "_wpnonce")?;
    let mut out = format!(
        "<form action=\"{action}\" method=\"post\">\n\t{nonce_fields}\t<input type=\"hidden\" name=\"import_id\" value=\"{import_id}\" />\n\n"
    );

    if !authors.is_empty() {
        let default_role = match page::option(ctx, "default_role")? {
            Value::String(s) => esc_html(ctx, &s)?,
            _ => String::from("subscriber"),
        };
        out.push_str("\t<h3>Assign Authors</h3>\n\t<p>To make it simpler for you to edit and save the imported content, you may want to reassign the author of the imported item to an existing user of this site, such as your primary administrator account.</p>\n\t\t<p>");
        out.push_str(&format!(
            "If a new user is created by WPRS, a new password will be randomly generated and the new user&#8217;s role will be set as {default_role}. Manually changing the new user&#8217;s details will be necessary."
        ));
        out.push_str("</p>\n\t\t<ol id=\"authors\">\n\t\t");
        let users = load_users_for_dropdown(ctx)?;
        for (j, (_, author)) in authors.iter().enumerate() {
            out.push_str("\t\t<li>");
            out.push_str(&render_author_select(ctx, j, author, version, &users)?);
            out.push_str("</li>\n\t");
        }
        out.push_str("\t</ol>\n\t\t");
    }

    out.push_str("\n\t<h3>Import Attachments</h3>\n\t<p>\n\t\t<input type=\"checkbox\" value=\"1\" name=\"fetch_attachments\" id=\"import-attachments\" />\n\t\t<label for=\"import-attachments\">Download and import file attachments</label>\n\t</p>\n\t\t\n\t<h3>Content Options</h3>\n\t<p>\n\t\t<input type=\"checkbox\" value=\"1\" name=\"rewrite_urls\" id=\"rewrite-urls\" checked=\"checked\" />\n\t\t<label for=\"rewrite-urls\">Change all imported URLs that currently link to the previous site so that they now link to this site</label>\n\t</p>\n\n\t<p class=\"submit\"><input type=\"submit\" class=\"button\" value=\"Submit\" /></p>\n</form>\n\t\t");
    Ok(out)
}

struct DropdownUser {
    id: i64,
    display_with_login: String,
}

fn load_users_for_dropdown(ctx: &mut Ctx) -> Result<Vec<DropdownUser>> {
    let p = ctx.table_prefix();
    let sql =
        format!("SELECT ID, user_login, display_name FROM {p}users ORDER BY display_name ASC");
    let rows = ctx.query_rows(&sql).map_err(|e| e.to_string())?;
    let mut users = Vec::with_capacity(rows.len());
    for row in rows {
        let field = |name: &str| {
            row.iter()
                .find(|(col, _)| col == name)
                .and_then(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        let id = Value::String(field("ID")).to_int();
        let display = [
            field("display_name"),
            b" (".to_vec(),
            field("user_login"),
            b")".to_vec(),
        ]
        .concat();
        users.push(DropdownUser {
            id,
            display_with_login: esc_html(ctx, &display)?,
        });
    }
    Ok(users)
}

fn render_author_select(
    ctx: &mut Ctx,
    n: usize,
    author: &WxrAuthor,
    version: &str,
    users: &[DropdownUser],
) -> Result<String> {
    let mut out = String::from("Import author: <strong>");
    out.push_str(&esc_html(ctx, author.author_display_name.as_bytes())?);
    let is_10 = version == "1.0";
    if !is_10 {
        out.push_str(" (");
        out.push_str(&esc_html(ctx, author.author_login.as_bytes())?);
        out.push(')');
    }
    out.push_str("</strong><br />");
    if !is_10 {
        out.push_str("<div style=\"margin-left:18px\">");
    }
    out.push_str(&format!("<label for=\"user_new_{n}\">"));
    let new_value = if !is_10 {
        out.push_str("or create new user with login name:");
        String::new()
    } else {
        out.push_str("as a new user:");
        let sanitized = wprs_formatting::slug::sanitize_user::<_, std::convert::Infallible>(
            ctx,
            author.author_login.as_bytes(),
            true,
        )
        .map_err(|e| e.to_string())?;
        esc_attr(ctx, &sanitized)?
    };
    out.push_str("</label>");
    out.push_str(&format!(
        " <input type=\"text\" id=\"user_new_{n}\" name=\"user_new[{n}]\" value=\"{new_value}\" /><br />"
    ));
    out.push_str(&format!(
        "<label for=\"imported_authors_{n}\">or assign posts to an existing user:</label> "
    ));
    if !users.is_empty() {
        out.push_str(&format!(
            "<select name='user_map[{n}]' id='imported_authors_{n}' class=''>\n\t<option value='0'>- Select -</option>\n"
        ));
        for u in users {
            out.push_str(&format!(
                "\t<option value='{}'>{}</option>\n",
                u.id, u.display_with_login
            ));
        }
        out.push_str("</select>");
    }
    let login_attr = esc_attr(ctx, author.author_login.as_bytes())?;
    out.push_str(&format!(
        "<input type=\"hidden\" name=\"imported_authors[{n}]\" value=\"{login_attr}\" />"
    ));
    if !is_10 {
        out.push_str("</div>");
    }
    Ok(out)
}

/// `WP_Import::dispatch()` step 2: `WP_Import::import()`.
/// Returns `(html_body_fragment, died_early)`.
fn handle_step2(ctx: &mut Ctx, admin: &Admin, post: &PhpArray) -> Result<(String, bool)> {
    let import_id = match post.get(&Key::from_bytes(b"import_id".to_vec())) {
        Some(v) => v.to_int(),
        None => 0,
    };
    let file_path = media_writes::get_attached_file(ctx, import_id).map_err(|e| e.to_string())?;
    let Some(file_path) = file_path.filter(|p| p.is_file()) else {
        return Ok((
            "<p><strong>Sorry, there has been an error.</strong><br />The file does not exist, please try again.</p>".into(),
            true,
        ));
    };

    let authors = build_author_mode(post);
    let options = ImportOptions {
        current_user_id: admin.user_id,
        authors,
        allow_create_users: true,
        fetch_attachments: false,
        import_attachment_metadata: false,
        debug: false,
    };

    let report = match import_wxr_file(ctx, &file_path, &options) {
        Ok(r) => r,
        Err(ImportError::Parse(err)) => {
            return Ok((render_upload_error(ctx, err.message())?, true));
        }
        Err(ImportError::Io(_)) => {
            return Ok((
                "<p><strong>Sorry, there has been an error.</strong><br />The file does not exist, please try again.</p>".into(),
                true,
            ));
        }
        Err(ImportError::Unsupported(msg)) => return unsupported(&msg),
        Err(ImportError::Database(msg)) => return Err(msg),
    };

    let mut out = String::new();
    for notice in &report.html_notices {
        out.push_str(notice);
        out.push_str("<br />");
    }

    // wp_import_cleanup( $this->id ) -> wp_delete_attachment( $this->id ).
    if import_id > 0 {
        media_writes::wp_delete_attachment(ctx, import_id).map_err(|e| e.to_string())?;
    }

    let admin_home = lossy(&crate::login::admin_url(ctx, "", "admin")?);
    out.push_str(&format!(
        "<p>All done. <a href=\"{admin_home}\">Have fun!</a></p><p>Remember to update the passwords and roles of imported users.</p>"
    ));
    Ok((out, false))
}

fn build_author_mode(post: &PhpArray) -> AuthorMode {
    let Some(imported) = post.get(&Key::from_bytes(b"imported_authors".to_vec())) else {
        return AuthorMode::Skip;
    };
    let user_map = match post.get(&Key::from_bytes(b"user_map".to_vec())) {
        Some(Value::Array(a)) => Some(a),
        _ => None,
    };
    let user_new = match post.get(&Key::from_bytes(b"user_new".to_vec())) {
        Some(Value::Array(a)) => Some(a),
        _ => None,
    };

    let mut entries = Vec::new();
    match imported {
        Value::Array(arr) => {
            for (key, val) in arr.iter() {
                let old_login = match val {
                    Value::String(s) => lossy(&unslash(s)),
                    _ => String::new(),
                };
                let map_user_id = user_map
                    .and_then(|m| m.get(key))
                    .map(|v| v.to_int().max(0) as u64)
                    .unwrap_or(0);
                let new_user_login = user_new
                    .and_then(|m| m.get(key))
                    .map(|v| match v {
                        Value::String(s) => lossy(&unslash(s)),
                        _ => String::new(),
                    })
                    .unwrap_or_default();
                entries.push(AuthorMappingInput {
                    old_login,
                    map_user_id,
                    new_user_login,
                });
            }
        }
        Value::String(s) => {
            let old_login = lossy(&unslash(s));
            let key = Key::Int(0);
            let map_user_id = user_map
                .and_then(|m| m.get(&key))
                .map(|v| v.to_int().max(0) as u64)
                .unwrap_or(0);
            let new_user_login = user_new
                .and_then(|m| m.get(&key))
                .map(|v| match v {
                    Value::String(s) => lossy(&unslash(s)),
                    _ => String::new(),
                })
                .unwrap_or_default();
            entries.push(AuthorMappingInput {
                old_login,
                map_user_id,
                new_user_login,
            });
        }
        _ => {}
    }
    AuthorMode::Map { entries }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_author_mode_maps_existing_and_new_users() {
        let mut post = PhpArray::new();
        let mut imported = PhpArray::new();
        imported.insert(Key::Int(0), Value::String(b"alice".to_vec()));
        imported.insert(Key::Int(1), Value::String(b"bob".to_vec()));
        post.insert(
            Key::from_bytes(b"imported_authors".to_vec()),
            Value::Array(imported),
        );
        let mut user_map = PhpArray::new();
        user_map.insert(Key::Int(0), Value::String(b"1".to_vec()));
        user_map.insert(Key::Int(1), Value::String(b"0".to_vec()));
        post.insert(
            Key::from_bytes(b"user_map".to_vec()),
            Value::Array(user_map),
        );
        let mut user_new = PhpArray::new();
        user_new.insert(Key::Int(0), Value::String(Vec::new()));
        user_new.insert(Key::Int(1), Value::String(b"bob_imported".to_vec()));
        post.insert(
            Key::from_bytes(b"user_new".to_vec()),
            Value::Array(user_new),
        );

        let mode = build_author_mode(&post);
        match mode {
            AuthorMode::Map { entries } => {
                assert_eq!(entries.len(), 2);
                assert_eq!(entries[0].old_login, "alice");
                assert_eq!(entries[0].map_user_id, 1);
                assert_eq!(entries[0].new_user_login, "");
                assert_eq!(entries[1].old_login, "bob");
                assert_eq!(entries[1].map_user_id, 0);
                assert_eq!(entries[1].new_user_login, "bob_imported");
            }
            other => panic!("expected AuthorMode::Map, got {other:?}"),
        }
    }

    #[test]
    fn header_param_extracts_quoted_and_unquoted_values() {
        let hdr = b"form-data; name=\"import\"; filename=\"export.xml\"";
        assert_eq!(
            header_param(hdr, "name").as_deref(),
            Some(b"import".as_slice())
        );
        assert_eq!(
            header_param(hdr, "filename").as_deref(),
            Some(b"export.xml".as_slice())
        );
        let ct = b"multipart/form-data; boundary=----WprsBoundary123";
        assert_eq!(
            header_param(ct, "boundary").as_deref(),
            Some(b"----WprsBoundary123".as_slice())
        );
    }

    #[test]
    fn request_field_step1_prefers_multipart_over_get() {
        let mut get = PhpArray::new();
        get.insert(
            Key::from_bytes(b"_wpnonce".to_vec()),
            Value::String(b"from_get".to_vec()),
        );
        let mp = ImportMultipart {
            fields: vec![(b"_wpnonce".to_vec(), b"from_mp".to_vec())],
            import_file: None,
        };
        assert_eq!(
            request_field_step1(&get, Some(&mp), "_wpnonce").as_deref(),
            Some(b"from_mp".as_slice())
        );
        assert_eq!(
            request_field_step1(&get, None, "_wpnonce").as_deref(),
            Some(b"from_get".as_slice())
        );
    }
}
