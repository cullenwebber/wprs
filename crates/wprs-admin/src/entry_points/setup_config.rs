//! wp-admin/setup-config.php and wp-load.php's missing-configuration
//! redirect, for `wprs serve` without a configuration file (SPEC §4.5).
//!
//! Every request except public assets and setup-config.php redirects to
//! setup-config.php, which shows the introduction (step -1 falls through to
//! step 0: the translations API is never called, SPEC §6.21), the database
//! form (step 1) and, on submission (step 2), validates the table prefix,
//! tests the connection, generates the eight keys and salts locally and
//! writes the configuration file. The site then boots from it in the same
//! process: wp-admin/install.php for an empty database.
//!
//! The written file is `wprs.toml` (the `--config` path), not wp-config.php;
//! the screens keep WordPress's wording. The textarea shown when the
//! directory is not writable holds that TOML.
use crate::Front;
use axum::body::Body;
use axum::extract::Request;
use axum::http::{HeaderValue, StatusCode};
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::Arc;
use wprs_php::{Key, PhpArray, Value};
use wprs_scripts::Dependencies;

type Result<T> = std::result::Result<T, String>;

fn unsupported<T>(part: &str) -> Result<T> {
    Err(format!(
        "setup-config.php behavior is not implemented: {part}"
    ))
}

/// Setup-config mode state.
pub(crate) struct SetupConfig {
    pub config_path: PathBuf,
    pub asset_root: PathBuf,
    pub workers: u16,
    pub runtime: tokio::runtime::Handle,
    /// Why the site could not boot from a configuration file this process
    /// wrote; every later request reports it.
    pub failed: std::sync::Mutex<Option<String>>,
}

/// A rendering context without a database: WP_SETUP_CONFIG makes
/// get_option() return false for every option.
struct SetupCtx {
    utf8_charset: Option<bool>,
    protocols: wprs_formatting::protocols::ProtocolState,
    entities: Arc<wprs_formatting::entities::EntityTables>,
    hooks: wprs_hooks::Hooks<SetupCtx>,
    cache: wprs_cache::ObjectCache,
}

impl SetupCtx {
    fn new() -> Self {
        Self {
            utf8_charset: None,
            protocols: Default::default(),
            entities: Arc::new(wprs_formatting::entities::EntityTables::default()),
            hooks: wprs_hooks::Hooks::new(Arc::new(wprs_hooks::Registry::default())),
            cache: wprs_cache::ObjectCache::default(),
        }
    }
}

impl wprs_hooks::HookContext for SetupCtx {
    fn hooks(&mut self) -> &mut wprs_hooks::Hooks<Self> {
        &mut self.hooks
    }
}
impl wprs_formatting::protocols::ProtocolContext for SetupCtx {
    fn protocol_state(&mut self) -> &mut wprs_formatting::protocols::ProtocolState {
        &mut self.protocols
    }
}
impl wprs_formatting::url::UrlContext for SetupCtx {
    fn url_entity_tables(&self) -> &wprs_formatting::entities::EntityTables {
        &self.entities
    }
}
impl wprs_formatting::escaping::EscapeContext for SetupCtx {
    fn entity_tables(&self) -> &wprs_formatting::entities::EntityTables {
        &self.entities
    }
}
impl wprs_formatting::utf8::Utf8Context for SetupCtx {
    type Error = wprs_options::OptionError;
    fn cached_utf8_charset(&mut self) -> &mut Option<bool> {
        &mut self.utf8_charset
    }
    fn blog_charset(&mut self) -> std::result::Result<Value, Self::Error> {
        wprs_options::get(self, "blog_charset", None)
    }
}
impl wprs_options::OptionsContext for SetupCtx {
    fn cache(&mut self) -> &mut wprs_cache::ObjectCache {
        &mut self.cache
    }
    fn option_flags(&self) -> wprs_options::Flags {
        wprs_options::Flags {
            installing: true,
            setup_config_defined: true,
            ..Default::default()
        }
    }
    fn option_rows(
        &mut self,
        _: Option<&[Vec<u8>]>,
    ) -> std::result::Result<wprs_options::Rows, wprs_options::OptionError> {
        Ok(Vec::new())
    }
    fn option_rows_named(
        &mut self,
        _: &[Vec<u8>],
    ) -> std::result::Result<wprs_options::Rows, wprs_options::OptionError> {
        Ok(Vec::new())
    }
    fn option_value(
        &mut self,
        _: &[u8],
    ) -> std::result::Result<Option<Vec<u8>>, wprs_options::OptionError> {
        Ok(None)
    }
}

fn esc_attr(ctx: &mut SetupCtx, value: &[u8]) -> Result<Vec<u8>> {
    match wprs_formatting::escaping::esc_attr(ctx, value) {
        Ok(Value::String(v)) => Ok(v),
        Ok(_) => unsupported("non-string esc_attr results"),
        Err(e) => Err(e.to_string()),
    }
}

/// htmlspecialchars( $value, ENT_QUOTES ).
fn htmlspecialchars(value: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(value.len());
    for &byte in value {
        match byte {
            b'&' => out.extend_from_slice(b"&amp;"),
            b'"' => out.extend_from_slice(b"&quot;"),
            b'\'' => out.extend_from_slice(b"&#039;"),
            b'<' => out.extend_from_slice(b"&lt;"),
            b'>' => out.extend_from_slice(b"&gt;"),
            _ => out.push(byte),
        }
    }
    out
}

/// addslashes(), as wp_magic_quotes() leaves request values.
fn addslashes(value: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(value.len());
    for &byte in value {
        match byte {
            b'\'' | b'"' | b'\\' => {
                out.push(b'\\');
                out.push(byte);
            }
            0 => out.extend_from_slice(b"\\0"),
            _ => out.push(byte),
        }
    }
    out
}

/// The request as setup-config.php sees it.
struct Input {
    get: PhpArray,
    post: PhpArray,
    host: Vec<u8>,
    request_uri: Vec<u8>,
    mobile: bool,
}

impl Input {
    fn get(&self, name: &str) -> Option<&Value> {
        self.get.get(&Key::from_bytes(name.as_bytes().to_vec()))
    }

    /// `$_POST[$name]` unslashed; absent values are null (trim( null ) is '').
    fn post(&self, name: &str) -> Result<Vec<u8>> {
        match self.post.get(&Key::from_bytes(name.as_bytes().to_vec())) {
            None => Ok(Vec::new()),
            Some(Value::String(value)) => Ok(value.clone()),
            Some(_) => unsupported("array-valued configuration fields"),
        }
    }

    /// `$_REQUEST[$name]` (POST over GET), magic-quoted.
    fn request(&self, name: &str) -> Option<Result<Vec<u8>>> {
        let key = Key::from_bytes(name.as_bytes().to_vec());
        let value = self.post.get(&key).or_else(|| self.get.get(&key))?;
        Some(match value {
            Value::String(value) => Ok(addslashes(value)),
            _ => unsupported("array-valued request arguments"),
        })
    }

    /// $language: preg_replace( '/[^a-zA-Z0-9_]/', '', $_REQUEST['language'] ).
    fn language(&self) -> Result<Vec<u8>> {
        Ok(match self.request("language").transpose()? {
            Some(value) if !(value.is_empty() || value == b"0") => value
                .into_iter()
                .filter(|b| b.is_ascii_alphanumeric() || *b == b'_')
                .collect(),
            _ => Vec::new(),
        })
    }

    /// language_attributes(): determine_locale() while installing is
    /// sanitize_locale_name( $_REQUEST['language'] ), else en_US.
    fn lang(&self) -> Result<Vec<u8>> {
        let locale: Vec<u8> = match self.request("language").transpose()? {
            Some(value) if !(value.is_empty() || value == b"0") => value
                .into_iter()
                .filter(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                .collect(),
            _ => Vec::new(),
        };
        let locale = if locale.is_empty() {
            b"en_US".to_vec()
        } else {
            locale
        };
        Ok(locale
            .into_iter()
            .map(|b| if b == b'_' { b'-' } else { b })
            .collect())
    }

    /// wp_guess_url() for a site at the document root over plain HTTP.
    fn guess_url(&self) -> Result<String> {
        let uri = &self.request_uri;
        let lower = uri.to_ascii_lowercase();
        let contains = |needle: &[u8]| lower.windows(needle.len()).any(|w| w == needle);
        let path: &[u8] = if contains(b"wp-admin") || contains(b"wp-login.php") {
            let at = (0..lower.len()).find(|&i| {
                lower[i..].starts_with(b"/wp-admin") || lower[i..].starts_with(b"/wp-login.php")
            });
            at.map_or(uri.as_slice(), |at| &uri[..at])
        } else {
            b""
        };
        if self.host.is_empty() {
            return unsupported("wp_guess_url without a Host header");
        }
        let mut url = String::from_utf8([b"http://".as_slice(), &self.host, path].concat())
            .map_err(|_| {
                "setup-config.php behavior is not implemented: non-UTF-8 site address".to_string()
            })?;
        while url.ends_with('/') {
            url.pop();
        }
        if url.contains(['\'', '"', '<', '>', '\\', ' ', '\r', '\n']) {
            return unsupported("site addresses with quotes, brackets or spaces");
        }
        Ok(url)
    }
}

fn nocache(headers: &mut Vec<(&'static str, String)>) {
    headers.push(("Expires", "Wed, 11 Jan 1984 05:00:00 GMT".into()));
    headers.push((
        "Cache-Control",
        "no-cache, must-revalidate, max-age=0, no-store, private".into(),
    ));
}

struct Reply {
    status: u16,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
}

impl Reply {
    fn into_response(self) -> axum::response::Response {
        let mut response = axum::response::Response::new(Body::from(self.body));
        *response.status_mut() = StatusCode::from_u16(self.status).unwrap_or(StatusCode::OK);
        for (name, value) in self.headers {
            if let Ok(value) = HeaderValue::from_str(&value) {
                response.headers_mut().append(name, value);
            }
        }
        response
    }
}

/// wp_die( $message, '', $status ) through _default_wp_die_handler, with
/// nocache_headers() already sent.
fn wp_die(lang: &[u8], message: &[u8], status: u16) -> Reply {
    let mut body = Vec::new();
    body.extend_from_slice(b"<!DOCTYPE html>\n<html lang=\"");
    body.extend_from_slice(&htmlspecialchars(lang));
    body.extend_from_slice(b"\">\n<head>\n\t<meta http-equiv=\"Content-Type\" content=\"text/html; charset=UTF-8\" />\n\t<meta name=\"viewport\" content=\"width=device-width, initial-scale=1.0\">\n\t\t<meta name='robots' content='noindex, nofollow' />\n\t<title>WPRS &rsaquo; Error</title>\n");
    body.extend_from_slice(include_str!("../../../wprs-runtime/src/wp_die_style.html").as_bytes());
    body.extend_from_slice(b"</head>\n<body id=\"error-page\">\n\t<div class=\"wp-die-message\">");
    body.extend_from_slice(message);
    body.extend_from_slice(b"</div></body>\n</html>\n\t");
    let mut headers = vec![("Content-Type", "text/html; charset=UTF-8".to_string())];
    nocache(&mut headers);
    Reply {
        status,
        headers,
        body,
    }
}

/// setup-config.php on a configured site: the configuration file exists.
pub(crate) fn config_exists(
    query: &str,
    body: &[u8],
    content_type: Option<&[u8]>,
) -> Result<wprs_feeds::Response> {
    let input = read_input(query, body, content_type, Vec::new(), Vec::new(), false)?;
    let reply = wp_die(
        &input.lang()?,
        b"<p>The file <code>wp-config.php</code> already exists. If you need to reset any of the configuration items in this file, please delete it first. You may try <a href=\"install.php\">installing now</a>.</p>",
        409,
    );
    Ok(wprs_feeds::Response {
        status: reply.status,
        headers: reply
            .headers
            .into_iter()
            .map(|(n, v)| (n.to_string(), v))
            .collect(),
        body: reply.body,
    })
}

fn read_input(
    query: &str,
    body: &[u8],
    content_type: Option<&[u8]>,
    host: Vec<u8>,
    request_uri: Vec<u8>,
    mobile: bool,
) -> Result<Input> {
    let Some(get) = wprs_php::functions::parse_str(query.as_bytes()) else {
        return unsupported("array query arguments");
    };
    let form = content_type.is_some_and(|v| {
        v.split(|b| *b == b';').next().is_some_and(|v| {
            v.trim_ascii()
                .eq_ignore_ascii_case(b"application/x-www-form-urlencoded")
        })
    });
    let post = if form {
        match wprs_php::functions::parse_str(body) {
            Some(post) => post,
            None => return unsupported("array-valued form fields"),
        }
    } else if !body.is_empty() {
        return unsupported("non-form POST bodies");
    } else {
        PhpArray::new()
    };
    Ok(Input {
        get,
        post,
        host,
        request_uri,
        mobile,
    })
}

/// Requests in setup-config mode.
pub(crate) async fn entry(front: Arc<Front>, request: Request) -> axum::response::Response {
    let Some(setup) = front.setup_config.as_ref() else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    if let Some(error) = setup.failed.lock().expect("setup lock").clone() {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("wprs: {error}\n"),
        )
            .into_response();
    }
    let method = request.method().to_string();
    let path = request.uri().path().to_string();
    let query = request.uri().query().unwrap_or("").to_string();
    let headers = request.headers();
    let header = |name: &str| headers.get(name).map(|v| v.as_bytes().to_vec());
    let host = header("host").unwrap_or_default();
    let etag = header("if-none-match");
    let content_type = header("content-type");
    let user_agent = header("user-agent").unwrap_or_default();
    let mobile = header("sec-ch-ua-mobile").map_or_else(
        || {
            [
                "Mobile",
                "Android",
                "Silk/",
                "Kindle",
                "BlackBerry",
                "Opera Mini",
                "Opera Mobi",
            ]
            .iter()
            .any(|s| user_agent.windows(s.len()).any(|w| w == s.as_bytes()))
        },
        |hint| hint == b"?1",
    );
    let request_uri = request
        .uri()
        .path_and_query()
        .map_or_else(|| path.clone(), |p| p.as_str().to_string())
        .into_bytes();
    if let Some(response) =
        crate::assets::serve_assets_only(&setup.asset_root, &method, &path, &query, etag.as_deref())
    {
        return response;
    }
    let body = match axum::body::to_bytes(request.into_body(), 1024 * 1024).await {
        Ok(body) => body.to_vec(),
        Err(_) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
    };
    let front_for_task = Arc::clone(&front);
    let outcome = tokio::task::spawn_blocking(move || {
        let setup = front_for_task
            .setup_config
            .as_ref()
            .expect("setup-config mode");
        let input = read_input(
            &query,
            &body,
            content_type.as_deref(),
            host,
            request_uri,
            mobile,
        )?;
        respond(&front_for_task, setup, &path, &input)
    })
    .await;
    match outcome {
        Ok(Ok(reply)) => reply.into_response(),
        Ok(Err(error)) => {
            tracing::warn!(%error, "WPRS behavior is not implemented");
            (
                StatusCode::NOT_IMPLEMENTED,
                axum::Json(
                    serde_json::json!({"code": "wprs_not_implemented", "function": "setup_config"}),
                ),
            )
                .into_response()
        }
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

use axum::response::IntoResponse as _;

fn respond(front: &Front, setup: &SetupConfig, path: &str, input: &Input) -> Result<Reply> {
    if path != "/wp-admin/setup-config.php" {
        // wp-load.php without a configuration file.
        let location = format!("{}/wp-admin/setup-config.php", input.guess_url()?);
        if !input.request_uri.windows(12).any(|w| w == b"setup-config") {
            return Ok(Reply {
                status: 302,
                headers: vec![("Location", location)],
                body: Vec::new(),
            });
        }
        return unsupported("the missing configuration file error page");
    }
    let mut ctx = SetupCtx::new();
    let base_url = input.guess_url()?;
    let version = "7.2".to_string();
    let scripts = wprs_scripts::defaults::scripts(&wprs_scripts::defaults::ScriptData {
        base_url: base_url.clone(),
        version: version.clone(),
        zxcvbn_src: format!("{base_url}/wp-includes/js/zxcvbn.min.js"),
        ajax_url: "/wp-admin/admin-ajax.php".into(),
        user_id: 0,
        reset_password_nonce: String::new(),
        site_cookie_path: "/".into(),
        current_user: 0,
        time: 0,
        secure: false,
    })
    .map_err(|e| e.to_string())?;
    let styles = wprs_scripts::defaults::styles(&base_url, &version, false);
    let mut page = Page {
        out: Vec::new(),
        scripts,
        styles,
        lang: input.lang()?,
        headed: false,
    };
    let step = input.get("step").map_or(-1, Value::to_int);
    let language = input.language()?;
    // Installed language packs would load here; non-English setup is not ported.
    if !language.is_empty() {
        let installed = installed_languages(&setup.asset_root)?;
        if installed.contains(&language) {
            return unsupported("setup in an installed non-English locale");
        }
    }
    let mut headers: Vec<(&'static str, String)> = Vec::new();
    nocache(&mut headers);
    match step {
        -1 | 0 => {
            if step == -1
                && language.is_empty()
                && !installed_languages(&setup.asset_root)?.is_empty()
            {
                return unsupported("the setup language chooser");
            }
            page.header(&mut ctx)?;
            let mut step_1 = String::from("setup-config.php?step=1");
            if input.request("noapi").is_some() {
                step_1.push_str("&amp;noapi");
            }
            page.w("<h1 class=\"screen-reader-text\">\n\t\tBefore getting started</h1>\n<p>Welcome to WPRS. Before getting started, you will need to know the following items.</p>\n<ol>\n\t<li>Database name</li>\n\t<li>Database username</li>\n\t<li>Database password</li>\n\t<li>Database host</li>\n\t<li>Table prefix (if you want to run more than one WPRS in a single database)</li>\n</ol>\n<p>\n\t\tThis information is being used to create a <code>wp-config.php</code> file.\t<strong>\n\t\tIf for any reason this automatic file creation does not work, do not worry. All this does is fill in the database information to a configuration file. You may also simply open <code>wp-config-sample.php</code> in a text editor, fill in your information, and save it as <code>wp-config.php</code>.\t</strong>\n\t\tNeed more help? <a href=\"https://wprs.dev/\">Read the support article on <code>wp-config.php</code></a>.</p>\n<p>In all likelihood, these items were supplied to you by your web host. If you do not have this information, then you will need to contact them before you can continue. If you are ready&hellip;</p>\n\n<p class=\"step\"><a href=\"");
            page.w(&step_1);
            page.w("\" class=\"button button-large\">Let&#8217;s go!</a></p>\n\t\t");
        }
        1 => {
            page.header(&mut ctx)?;
            let autofocus = if input.mobile { "" } else { " autofocus" };
            page.w("<h1 class=\"screen-reader-text\">\n\t\tSet up your database connection</h1>\n<form method=\"post\" action=\"setup-config.php?step=2\">\n\t<p>Below you should enter your database connection details. If you are not sure about these, contact your host.</p>\n\t<table class=\"form-table\" role=\"presentation\">\n\t\t<tr>\n\t\t\t<th scope=\"row\"><label for=\"dbname\">Database Name</label></th>\n\t\t\t<td><input name=\"dbname\" id=\"dbname\" type=\"text\" aria-describedby=\"dbname-desc\" size=\"25\" placeholder=\"wordpress\"");
            page.w(autofocus);
            page.w(" />\n\t\t\t<p id=\"dbname-desc\">The name of the database you want to use with WPRS.</p></td>\n\t\t</tr>\n\t\t<tr>\n\t\t\t<th scope=\"row\"><label for=\"uname\">Username</label></th>\n\t\t\t<td><input name=\"uname\" id=\"uname\" type=\"text\" aria-describedby=\"uname-desc\" size=\"25\" placeholder=\"username\" />\n\t\t\t<p id=\"uname-desc\">Your database username.</p></td>\n\t\t</tr>\n\t\t<tr>\n\t\t\t<th scope=\"row\"><label for=\"pwd\">Password</label></th>\n\t\t\t<td>\n\t\t\t\t<div class=\"wp-pwd\">\n\t\t\t\t\t<input name=\"pwd\" id=\"pwd\" type=\"password\" class=\"regular-text\" data-reveal=\"1\" aria-describedby=\"pwd-desc\" size=\"25\" placeholder=\"password\" autocomplete=\"off\" spellcheck=\"false\" />\n\t\t\t\t\t<button type=\"button\" class=\"button wp-hide-pw user-new-password-toggle pwd-toggle hide-if-no-js\" data-toggle=\"0\" data-start-masked=\"1\" aria-label=\"Show password\">\n\t\t\t\t\t\t<span class=\"dashicons dashicons-visibility\"></span>\n\t\t\t\t\t\t<span class=\"text\">Show</span>\n\t\t\t\t\t</button>\n\t\t\t\t</div>\n\t\t\t\t<p id=\"pwd-desc\">Your database password.</p>\n\t\t\t</td>\n\t\t</tr>\n\t\t<tr>\n\t\t\t<th scope=\"row\"><label for=\"dbhost\">Database Host</label></th>\n\t\t\t<td><input name=\"dbhost\" id=\"dbhost\" type=\"text\" aria-describedby=\"dbhost-desc\" size=\"25\" value=\"localhost\" />\n\t\t\t<p id=\"dbhost-desc\">\n\t\t\tYou should be able to get this info from your web host, if <code>localhost</code> does not work.\t\t\t</p></td>\n\t\t</tr>\n\t\t<tr>\n\t\t\t<th scope=\"row\"><label for=\"prefix\">Table Prefix</label></th>\n\t\t\t<td><input name=\"prefix\" id=\"prefix\" type=\"text\" aria-describedby=\"prefix-desc\" value=\"wp_\" size=\"25\" />\n\t\t\t<p id=\"prefix-desc\">If you want to run multiple WPRS installations in a single database, change this.</p></td>\n\t\t</tr>\n\t</table>\n\t\t");
            if input.get("noapi").is_some() {
                page.w("<input name=\"noapi\" type=\"hidden\" value=\"1\" />");
            }
            page.w("\t<input type=\"hidden\" name=\"language\" value=\"");
            let value = esc_attr(&mut ctx, &language)?;
            page.wb(&value);
            page.w("\" />\n\t<p class=\"step\"><input name=\"submit\" type=\"submit\" value=\"Submit\" class=\"button button-large\" /></p>\n</form>\n\t\t");
            page.print_scripts(&mut ctx, &["password-toggle"])?;
        }
        2 => {
            let trim = |value: Vec<u8>| wprs_auth::pluggable::php_trim(&value).to_vec();
            let dbname = trim(input.post("dbname")?);
            let uname = trim(input.post("uname")?);
            let pwd = trim(input.post("pwd")?);
            let dbhost = trim(input.post("dbhost")?);
            let prefix = trim(input.post("prefix")?);
            let mut step_1 = String::from("setup-config.php?step=1");
            let mut install = String::from("install.php");
            if input.request("noapi").is_some() {
                step_1.push_str("&amp;noapi");
            }
            let language_text = String::from_utf8_lossy(&language).into_owned();
            if !language.is_empty() {
                step_1.push_str("&amp;language=");
                step_1.push_str(&language_text);
                install.push_str("?language=");
                install.push_str(&language_text);
            } else {
                install.push_str("?language=en_US");
            }
            let try_again = format!(
                "</p><p class=\"step\"><a href=\"{step_1}\" onclick=\"javascript:history.go(-1);return false;\" class=\"button button-large\">Try Again</a>"
            );
            let die = |message: &[u8], try_again: Option<&str>| -> Result<Reply> {
                let mut message = message.to_vec();
                if let Some(link) = try_again {
                    message.extend_from_slice(link.as_bytes());
                }
                Ok(wp_die(&input.lang()?, &message, 500))
            };
            if prefix.is_empty() || prefix == b"0" {
                return die(
                    b"<strong>Error:</strong> \"Table Prefix\" must not be empty.",
                    Some(&try_again),
                );
            }
            if !prefix
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
            {
                return die(
                    b"<strong>Error:</strong> \"Table Prefix\" can only contain numbers, letters, and underscores.",
                    Some(&try_again),
                );
            }
            let text = |value: &[u8], what: &str| -> Result<String> {
                String::from_utf8(value.to_vec()).map_err(|_| {
                    format!("setup-config.php behavior is not implemented: non-UTF-8 {what}")
                })
            };
            let (host, port, socket) =
                parse_db_host(&text(&dbhost, "database host")?).ok_or_else(|| {
                    "setup-config.php behavior is not implemented: unparsable database hosts"
                        .to_string()
                })?;
            let database = wprs_db::DatabaseConfig {
                driver: None,
                url: None,
                path: None,
                ssl_mode: None,
                host: if host.is_empty() {
                    "localhost".into()
                } else {
                    host
                },
                port: port.unwrap_or(3306),
                socket,
                name: text(&dbname, "database name")?,
                user: text(&uname, "database user")?,
                password: text(&pwd, "database password")?,
                charset: "utf8mb4".into(),
                collate: String::new(),
                prefix: text(&prefix, "table prefix")?,
                pool_max: 16,
                timeout_seconds: 10,
            };
            match wprs_db::Database::setup_probe(&database) {
                wprs_db::SetupProbe::ConnectFailed => {
                    let mut message = b"<h1>Error establishing a database connection</h1>\n<p>This either means that the username and password information in your <code>wp-config.php</code> file is incorrect or that contact with the database server at <code>".to_vec();
                    message.extend_from_slice(&htmlspecialchars(&dbhost));
                    message.extend_from_slice(b"</code> could not be established. This could mean your host&#8217;s database server is down.</p>\n<ul>\n<li>Are you sure you have the correct username and password?</li>\n<li>Are you sure you have typed the correct hostname?</li>\n<li>Are you sure the database server is running?</li>\n</ul>\n<p>If you are unsure what these terms mean you should probably contact your host. If you still need help you can always visit the <a href=\"https://wprs.dev/\">WPRS support forums</a>.</p>\n");
                    return die(&message, Some(&try_again));
                }
                wprs_db::SetupProbe::SelectFailed => {
                    let name = htmlspecialchars(&dbname);
                    let mut message = b"<h1>Cannot select database</h1>\n<p>The database server could be connected to (which means your username and password is okay) but the <code>".to_vec();
                    message.extend_from_slice(&name);
                    message.extend_from_slice(b"</code> database could not be selected.</p>\n<ul>\n<li>Are you sure it exists?</li>\n<li>Does the user <code>");
                    message.extend_from_slice(&htmlspecialchars(&uname));
                    message.extend_from_slice(b"</code> have permission to use the <code>");
                    message.extend_from_slice(&name);
                    message.extend_from_slice(b"</code> database?</li>\n<li>On some systems the name of your database is prefixed with your username, so it would be like <code>username_");
                    message.extend_from_slice(&name);
                    message.extend_from_slice(b"</code>. Could that be the problem?</li>\n</ul>\n<p>If you do not know how to set up a database you should <strong>contact your host</strong>. If all else fails you may find help at the <a href=\"https://wprs.dev/\">WPRS support forums</a>.</p>\n");
                    return die(&message, Some(&try_again));
                }
                wprs_db::SetupProbe::PrefixParses => {
                    // MySQL parsed `SELECT $prefix` as a value.
                    return die(
                        b"<strong>Error:</strong> \"Table Prefix\" is invalid.",
                        None,
                    );
                }
                wprs_db::SetupProbe::Ready => {}
            }
            let config = config_text(&database)?;
            match write_config(&setup.config_path, &config) {
                Ok(()) => {
                    // The site boots from the new file in this process.
                    let started = {
                        let _guard = setup.runtime.enter();
                        crate::start(&setup.config_path, &setup.asset_root, setup.workers)
                    };
                    match started {
                        Ok(boot) => *front.boot.write().expect("front lock") = Some(boot),
                        Err(error) => {
                            tracing::error!(%error, "Could not boot from the new configuration file");
                            *setup.failed.lock().expect("setup lock") = Some(error.to_string());
                        }
                    }
                    page.header(&mut ctx)?;
                    page.w("<h1 class=\"screen-reader-text\">\n\t\t\t\tSuccessful database connection</h1>\n<p>All right, sparky! You&#8217;ve made it through this part of the installation. WPRS can now communicate with your database. If you are ready, time now to&hellip;</p>\n\n<p class=\"step\"><a href=\"");
                    page.w(&install);
                    page.w(
                        "\" class=\"button button-large\">Run the installation</a></p>\n\t\t\t\t",
                    );
                }
                Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                    // The directory is not writable: show the file to create.
                    page.header(&mut ctx)?;
                    page.w("<p>\n\t\t\tUnable to write to <code>wp-config.php</code> file.</p>\n<p id=\"wp-config-description\">\n\t\t\tYou can create the <code>wp-config.php</code> file manually and paste the following text into it.</p>\n<p class=\"configuration-rules-label\"><label for=\"wp-config\">\n\t\t\tConfiguration rules for <code>wp-config.php</code>:\t</label></p>\n<textarea id=\"wp-config\" cols=\"98\" rows=\"15\" class=\"code\" readonly=\"readonly\" aria-describedby=\"wp-config-description\">");
                    page.wb(&htmlspecialchars(config.as_bytes()));
                    page.w("</textarea>\n<p>After you&#8217;ve done that, click &#8220;Run the installation&#8221;.</p>\n<p class=\"step\"><a href=\"");
                    page.w(&install);
                    page.w("\" class=\"button button-large\">Run the installation</a></p>\n<script>\n(function(){\nif ( ! /iPad|iPod|iPhone/.test( navigator.userAgent ) ) {\n\tvar el = document.getElementById('wp-config');\n\tel.focus();\n\tel.select();\n}\n})();\n</script>\n\t\t\t");
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    return unsupported("a configuration file created during setup");
                }
                Err(_) => {
                    page.header(&mut ctx)?;
                    page.w("<p>Unable to write to <code>wp-config.php</code> file.</p>");
                }
            }
        }
        _ => {}
    }
    page.print_scripts(&mut ctx, &["language-chooser"])?;
    page.w("</body>\n</html>\n");
    // setup_config_display_header() sends the HTML content type; without it
    // PHP's default applies.
    headers.push((
        "Content-Type",
        if page.headed {
            "text/html; charset=utf-8".into()
        } else {
            "text/html; charset=UTF-8".into()
        },
    ));
    Ok(Reply {
        status: 200,
        headers,
        body: page.out,
    })
}

struct Page {
    out: Vec<u8>,
    scripts: Dependencies,
    styles: Dependencies,
    lang: Vec<u8>,
    /// setup_config_display_header() ran.
    headed: bool,
}

impl Page {
    fn w(&mut self, text: &str) {
        self.out.extend_from_slice(text.as_bytes());
    }
    fn wb(&mut self, bytes: &[u8]) {
        self.out.extend_from_slice(bytes);
    }

    /// setup_config_display_header().
    fn header(&mut self, ctx: &mut SetupCtx) -> Result<()> {
        self.headed = true;
        self.w("<!DOCTYPE html>\n<html lang=\"");
        let lang = esc_attr(ctx, &self.lang.clone())?;
        self.wb(&lang);
        self.w("\">\n<head>\n\t<meta name=\"viewport\" content=\"width=device-width, initial-scale=1.0\" />\n\t<meta http-equiv=\"Content-Type\" content=\"text/html; charset=utf-8\" />\n\t<meta name=\"robots\" content=\"noindex,nofollow\" />\n\t<title>WPRS &rsaquo; Setup Configuration File</title>\n\t");
        let mut out = Vec::new();
        wprs_scripts::print_handles(ctx, &mut self.styles, &["install"], &mut out)
            .map_err(|e| e.to_string())?;
        self.wb(&out);
        self.w(
            "</head>\n<body class=\"wp-core-ui admin-color-modern\">\n<p id=\"logo\">WPRS</p>\n\t",
        );
        Ok(())
    }

    fn print_scripts(&mut self, ctx: &mut SetupCtx, handles: &[&str]) -> Result<()> {
        let mut out = Vec::new();
        wprs_scripts::print_handles(ctx, &mut self.scripts, handles, &mut out)
            .map_err(|e| e.to_string())?;
        self.wb(&out);
        Ok(())
    }
}

/// get_available_languages(): wp-content/languages/*.mo and *.l10n.php.
fn installed_languages(root: &std::path::Path) -> Result<Vec<Vec<u8>>> {
    let dir = root.join("wp-content").join("languages");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Ok(Vec::new());
    };
    let mut languages = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.as_encoded_bytes();
        let stem = name
            .strip_suffix(b".mo")
            .or_else(|| name.strip_suffix(b".l10n.php"));
        if let Some(stem) = stem
            && !stem.starts_with(b"continents-cities")
            && !stem.starts_with(b"ms-")
            && !stem.starts_with(b"admin-")
            && !languages.iter().any(|l: &Vec<u8>| l == stem)
        {
            languages.push(stem.to_vec());
        }
    }
    Ok(languages)
}

/// wpdb::parse_db_host(): (host, port, socket).
fn parse_db_host(value: &str) -> Option<(String, Option<u16>, Option<String>)> {
    let (host, socket) = match value.find(":/") {
        Some(at) => (&value[..at], Some(value[at + 1..].to_string())),
        None => (value, None),
    };
    let (host, port) = if host.matches(':').count() > 1 {
        // '#^(?:\[)?(?P<host>[0-9a-fA-F:]+)(?:\]:(?P<port>[\d]+))?#'
        let rest = host.strip_prefix('[').unwrap_or(host);
        let end = rest
            .find(|c: char| !(c.is_ascii_hexdigit() || c == ':'))
            .unwrap_or(rest.len());
        if end == 0 {
            return None;
        }
        let port = rest[end..].strip_prefix("]:").map(|p| {
            p.chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
        });
        (rest[..end].to_string(), port)
    } else {
        // '#^(?P<host>[^:/]*)(?::(?P<port>[\d]+))?#'
        let end = host.find([':', '/']).unwrap_or(host.len());
        let port = host[end..].strip_prefix(':').map(|p| {
            p.chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
        });
        (host[..end].to_string(), port)
    };
    let port = match port.filter(|p| !p.is_empty()) {
        // ! empty( $matches['port'] ) ? abs( (int) $matches['port'] ) : null.
        Some(port) if port.trim_start_matches('0').is_empty() => None,
        Some(port) => Some(port.parse::<u16>().ok()?),
        None => None,
    };
    Some((host, port, socket))
}

/// A TOML basic string.
fn toml_string(value: &str) -> String {
    let mut out = String::from("\"");
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The configuration file: the database settings and eight keys and salts,
/// each 64 characters drawn with a CSPRNG from setup-config.php's alphabet.
fn config_text(database: &wprs_db::DatabaseConfig) -> Result<String> {
    const CHARS: &[u8] =
        b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789!@#$%^&*()-_ []{}<>~`+=,.;:/?|";
    let mut text = String::from("# Written by wp-admin/setup-config.php.\n[database]\n");
    text.push_str(&format!("host = {}\n", toml_string(&database.host)));
    text.push_str(&format!("port = {}\n", database.port));
    if let Some(socket) = &database.socket {
        text.push_str(&format!("socket = {}\n", toml_string(socket)));
    }
    text.push_str(&format!("name = {}\n", toml_string(&database.name)));
    text.push_str(&format!("user = {}\n", toml_string(&database.user)));
    text.push_str(&format!("password = {}\n", toml_string(&database.password)));
    text.push_str("charset = \"utf8mb4\"\ncollate = \"\"\n");
    text.push_str(&format!(
        "prefix = {}\n\n[wordpress]\n",
        toml_string(&database.prefix)
    ));
    for name in [
        "AUTH_KEY",
        "SECURE_AUTH_KEY",
        "LOGGED_IN_KEY",
        "NONCE_KEY",
        "AUTH_SALT",
        "SECURE_AUTH_SALT",
        "LOGGED_IN_SALT",
        "NONCE_SALT",
    ] {
        let mut key = String::with_capacity(64);
        while key.len() < 64 {
            let mut byte = [0u8; 1];
            getrandom::fill(&mut byte).map_err(|_| {
                "setup-config.php behavior is not implemented: no secure random source".to_string()
            })?;
            // Rejection sampling keeps random_int( 0, $max )'s uniform draw.
            let limit = 256 - 256 % CHARS.len();
            if usize::from(byte[0]) < limit {
                key.push(char::from(CHARS[usize::from(byte[0]) % CHARS.len()]));
            }
        }
        text.push_str(&format!("{name} = {}\n", toml_string(&key)));
    }
    Ok(text)
}

/// Create the configuration file (never replacing one), readable only by
/// its owner since it holds the database password and the salts.
fn write_config(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn db_hosts_parse_as_wpdb_does() {
        assert_eq!(
            parse_db_host("localhost"),
            Some(("localhost".into(), None, None))
        );
        assert_eq!(
            parse_db_host("127.0.0.1:3307"),
            Some(("127.0.0.1".into(), Some(3307), None))
        );
        assert_eq!(
            parse_db_host("localhost:/tmp/mysql.sock"),
            Some(("localhost".into(), None, Some("/tmp/mysql.sock".into())))
        );
        assert_eq!(
            parse_db_host("[::1]:3306"),
            Some(("::1".into(), Some(3306), None))
        );
        assert_eq!(parse_db_host("db:0"), Some(("db".into(), None, None)));
    }

    #[test]
    fn written_configuration_parses() {
        let database = wprs_db::DatabaseConfig {
            driver: None,
            url: None,
            path: None,
            ssl_mode: None,
            host: "127.0.0.1".into(),
            port: 3307,
            socket: None,
            name: "wp".into(),
            user: "u\"ser".into(),
            password: "p\\a'ss".into(),
            charset: "utf8mb4".into(),
            collate: String::new(),
            prefix: "wp_".into(),
            pool_max: 16,
            timeout_seconds: 10,
        };
        let text = config_text(&database).unwrap();
        let config = crate::config::Config::parse(&text).unwrap();
        assert_eq!(config.database.user, "u\"ser");
        assert_eq!(config.database.password, "p\\a'ss");
        for name in ["AUTH_KEY", "NONCE_SALT"] {
            match config.constant(name) {
                Some(crate::config::Constant::String(key)) => assert_eq!(key.len(), 64),
                _ => panic!("missing {name}"),
            }
        }
    }
}
