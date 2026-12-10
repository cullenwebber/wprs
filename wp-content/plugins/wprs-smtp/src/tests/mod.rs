//! Plugin test suite: an in-memory request context backed by a real SQLite
//! database, the real `wprs_mail::wp_mail()` pipeline (log transport) and a
//! scripted HTTP transport.

mod admin;
mod api;
mod integration;
mod unit;

use crate::WprsSmtpPlugin;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use wprs_formatting::{
    entities::EntityTables,
    escaping::EscapeContext,
    kses::{KsesContext, KsesState},
    protocols::{ProtocolContext, ProtocolState},
    url::UrlContext,
    utf8::Utf8Context,
};
use wprs_hooks::{HookContext, Hooks};
use wprs_mail::{MailConfig, MailError};
use wprs_options::{Flags, OptionError, OptionsContext, OptionsWriteContext, Rows};
use wprs_php::{Key, PhpArray, Value};
use wprs_sdk::cache::ObjectCache;
use wprs_sdk::{
    AdminPageRequest, AdminPageResponse, ExtensionContext, ExtensionRegistry, HostDbField,
    HostDbRow, HostHttpRequest, HostHttpResponse, Plugin, PluginHost, RequestSurface,
    SharedStateMap,
};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

type HttpReply = Box<dyn FnMut(&HostHttpRequest) -> Result<HostHttpResponse, String>>;

pub(crate) struct TestCtx {
    hooks: Hooks<Self>,
    ext: ExtensionRegistry<Self>,
    cache: ObjectCache,
    entities: EntityTables,
    utf8_charset: Option<bool>,
    protocols: ProtocolState,
    kses: KsesState<OptionError>,
    options: HashMap<Vec<u8>, Vec<u8>>,
    pub caps: HashSet<String>,
    shared_state: SharedStateMap,
    db: wprs_db::Database,
    conn: wprs_db::Connection,
    pub dir: PathBuf,
    mail: Arc<MailConfig>,
    pub constants: HashMap<String, String>,
    pub now: i64,
    pub http_log: Vec<HostHttpRequest>,
    pub http_reply: HttpReply,
    pub failed_mail: Arc<AtomicUsize>,
    pub surface: RequestSurface,
}

impl TestCtx {
    pub fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "wprs-smtp-test-{}-{n}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let db_path = dir.join("site.sqlite");
        let config = wprs_db::DatabaseConfig::sqlite(db_path.to_string_lossy().into_owned());
        let db = wprs_db::Database::open_empty(&config)
            .expect("open sqlite")
            .expect("empty database");
        let conn = db.connection().expect("connection");
        let mail = Arc::new(
            MailConfig::default()
                .validate(&dir)
                .expect("log transport config"),
        );
        let mut caps = HashSet::new();
        caps.insert("manage_options".to_owned());
        let mut cx = Self {
            hooks: Hooks::default(),
            ext: ExtensionRegistry::new(),
            cache: ObjectCache::default(),
            entities: EntityTables::default(),
            utf8_charset: Some(true),
            protocols: ProtocolState::default(),
            kses: KsesState::default(),
            options: HashMap::new(),
            caps,
            shared_state: SharedStateMap::new(),
            db,
            conn,
            dir,
            mail,
            constants: HashMap::new(),
            now: 1_764_900_000, // 2025-12-05 02:00:00 UTC
            http_log: Vec::new(),
            http_reply: Box::new(|_| Err("no HTTP reply scripted".into())),
            failed_mail: Arc::new(AtomicUsize::new(0)),
            surface: RequestSurface::ALL,
        };
        cx.set_option("blogname", "Test Blog");
        cx.set_option("admin_email", "admin@example.com");
        cx.set_option("blog_charset", "UTF-8");
        cx.set_option("siteurl", "https://example.com");
        cx.set_option("home", "https://example.com");
        let counter = Arc::clone(&cx.failed_mail);
        wprs_sdk::hooks::add_action_dynamic(&mut cx, "wp_mail_failed", 10, 1, move |_cx, _| {
            counter.fetch_add(1, Ordering::SeqCst);
        });
        cx
    }

    /// Activated and loaded plugin.
    pub fn loaded() -> Self {
        let mut cx = Self::new();
        WprsSmtpPlugin.activate(&mut cx);
        WprsSmtpPlugin.load(&mut cx);
        cx
    }

    /// Fresh request: new hook/extension registries, plugin loaded again.
    pub fn reload(&mut self) {
        self.hooks = Hooks::default();
        self.ext = ExtensionRegistry::new();
        let counter = Arc::clone(&self.failed_mail);
        wprs_sdk::hooks::add_action_dynamic(self, "wp_mail_failed", 10, 1, move |_cx, _| {
            counter.fetch_add(1, Ordering::SeqCst);
        });
        WprsSmtpPlugin.load(self);
    }

    pub fn set_option(&mut self, name: &str, value: &str) {
        self.options
            .insert(name.as_bytes().to_vec(), value.as_bytes().to_vec());
    }

    /// Script every HTTP call to return `status` with `body` (and headers).
    pub fn reply_with(&mut self, status: u16, body: &str, headers: &[(&str, &str)]) {
        let body = body.as_bytes().to_vec();
        let headers: Vec<(String, String)> = headers
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        self.http_reply = Box::new(move |_| {
            Ok(HostHttpResponse {
                status,
                headers: headers.clone(),
                body: body.clone(),
            })
        });
    }

    /// Lines of the log transport file.
    pub fn mail_log(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.join("wprs-mail.log"))
            .map(|s| s.lines().map(str::to_owned).collect())
            .unwrap_or_default()
    }

    /// Update settings through the stored option.
    pub fn configure(&mut self, f: impl FnOnce(&mut crate::settings::Settings)) {
        let mut s = crate::settings::load_stored(self);
        f(&mut s);
        crate::settings::save(self, &s).expect("save settings");
    }

    /// Call a registered admin page handler.
    pub fn admin(&mut self, slug: &str, req: AdminPageRequest) -> AdminPageResponse {
        let page = self
            .extensions_ref()
            .find_admin_page(slug)
            .expect("admin page registered");
        (page.handler)(self, &req)
    }

    /// `wp_mail()` through the host.
    pub fn send(&mut self, to: &str, subject: &str, body: &str, headers: &[&str]) -> bool {
        let headers: Vec<String> = headers.iter().map(|h| (*h).to_owned()).collect();
        self.host_wp_mail(&[to.to_owned()], subject, body, &headers, &[])
            .expect("wp_mail ran")
    }
}

impl Drop for TestCtx {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Build a PHP array from `(key, value)` string pairs (keys like `a[b][c]` nest).
pub(crate) fn form(pairs: &[(&str, &str)]) -> PhpArray {
    let encoded = pairs
        .iter()
        .map(|(k, v)| {
            format!(
                "{}={}",
                crate::mailers::api::urlencode(k),
                crate::mailers::api::urlencode(v)
            )
        })
        .collect::<Vec<_>>()
        .join("&");
    wprs_php::functions::parse_str_arrays(encoded.as_bytes())
}

pub(crate) fn get(pairs: &[(&str, &str)]) -> AdminPageRequest {
    AdminPageRequest {
        method: "GET".into(),
        query: form(pairs),
        ..Default::default()
    }
}

pub(crate) fn post(query: &[(&str, &str)], body: &[(&str, &str)]) -> AdminPageRequest {
    AdminPageRequest {
        method: "POST".into(),
        query: form(query),
        post: form(body),
        ..Default::default()
    }
}

pub(crate) fn html(resp: AdminPageResponse) -> String {
    match resp {
        AdminPageResponse::Html(h) => h,
        other => panic!("expected HTML, got {other:?}"),
    }
}

impl Utf8Context for TestCtx {
    type Error = OptionError;
    fn blog_charset(&mut self) -> Result<Value, Self::Error> {
        Ok(Value::String(b"UTF-8".to_vec()))
    }
    fn cached_utf8_charset(&mut self) -> &mut Option<bool> {
        &mut self.utf8_charset
    }
}

impl EscapeContext for TestCtx {
    fn entity_tables(&self) -> &EntityTables {
        &self.entities
    }
}

impl ProtocolContext for TestCtx {
    fn protocol_state(&mut self) -> &mut ProtocolState {
        &mut self.protocols
    }
}

impl UrlContext for TestCtx {
    fn url_entity_tables(&self) -> &EntityTables {
        &self.entities
    }
}

impl KsesContext for TestCtx {
    fn kses_state(&mut self) -> &mut KsesState<Self::Error> {
        &mut self.kses
    }
}

impl wprs_formatting::OptionSanitizeContext for TestCtx {}

impl ExtensionContext for TestCtx {
    fn extensions(&mut self) -> &mut ExtensionRegistry<Self> {
        &mut self.ext
    }
    fn extensions_ref(&self) -> &ExtensionRegistry<Self> {
        &self.ext
    }
}

impl HookContext for TestCtx {
    fn hooks(&mut self) -> &mut Hooks<Self> {
        &mut self.hooks
    }
}

impl OptionsContext for TestCtx {
    fn cache(&mut self) -> &mut ObjectCache {
        &mut self.cache
    }
    fn option_flags(&self) -> Flags {
        Flags::default()
    }
    fn option_rows(&mut self, _: Option<&[Vec<u8>]>) -> Result<Rows, OptionError> {
        Ok(self
            .options
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect())
    }
    fn option_rows_named(&mut self, names: &[Vec<u8>]) -> Result<Rows, OptionError> {
        Ok(names
            .iter()
            .filter_map(|n| self.options.get(n).map(|v| (n.clone(), v.clone())))
            .collect())
    }
    fn option_value(&mut self, name: &[u8]) -> Result<Option<Vec<u8>>, OptionError> {
        Ok(self.options.get(name).cloned())
    }
}

impl OptionsWriteContext for TestCtx {
    fn insert_option_row(
        &mut self,
        name: &[u8],
        value: &[u8],
        _: &[u8],
    ) -> Result<bool, OptionError> {
        if self.options.contains_key(name) {
            return Ok(false);
        }
        self.options.insert(name.to_vec(), value.to_vec());
        Ok(true)
    }
    fn update_option_row(
        &mut self,
        name: &[u8],
        value: &[u8],
        _: Option<&[u8]>,
    ) -> Result<bool, OptionError> {
        let changed = self.options.get(name).map(Vec::as_slice) != Some(value);
        self.options.insert(name.to_vec(), value.to_vec());
        Ok(changed)
    }
    fn delete_option_row(&mut self, name: &[u8]) -> Result<bool, OptionError> {
        Ok(self.options.remove(name).is_some())
    }
    fn option_autoload(&mut self, name: &[u8]) -> Result<Option<Vec<u8>>, OptionError> {
        Ok(self.options.contains_key(name).then(|| b"auto".to_vec()))
    }
    fn autoload_candidates(
        &mut self,
        names: &[Vec<u8>],
        _: &[Vec<u8>],
    ) -> Result<Vec<Vec<u8>>, OptionError> {
        Ok(names
            .iter()
            .filter(|n| self.options.contains_key(*n))
            .cloned()
            .collect())
    }
    fn set_autoload_rows(&mut self, _: &[Vec<u8>], _: &[u8]) -> Result<bool, OptionError> {
        Ok(true)
    }
}

impl wprs_mail::MailContext for TestCtx {
    fn mail_config(&self) -> Arc<MailConfig> {
        Arc::clone(&self.mail)
    }
    fn network_home_url(&mut self) -> Result<Vec<u8>, MailError> {
        Ok(b"https://example.com".to_vec())
    }
    fn blog_charset(&mut self) -> Result<Vec<u8>, MailError> {
        Ok(b"UTF-8".to_vec())
    }
    fn mail_time(&mut self) -> i64 {
        self.now
    }
    fn server_name(&self) -> Vec<u8> {
        b"example.com".to_vec()
    }
    fn mail_delivery_override(
        &mut self,
        mail: &wprs_mail::OutgoingMail,
    ) -> Option<wprs_mail::DeliveryResult> {
        let handler = self.ext.mail_handler.clone()?;
        Some(handler(self, mail))
    }
}

impl PluginHost for TestCtx {
    fn host_site_url(&mut self) -> String {
        "https://example.com".into()
    }
    fn host_admin_url(&mut self, path: &str) -> String {
        format!("https://example.com/wp-admin/{path}")
    }
    fn host_current_user_can(&mut self, cap: &str) -> bool {
        self.caps.contains(cap)
    }
    fn host_create_nonce(&mut self, action: &str) -> String {
        format!("nonce-{action}")
    }
    fn host_verify_nonce(&mut self, nonce: &str, action: &str) -> bool {
        nonce == format!("nonce-{action}")
    }
    fn host_shared_state(&self) -> &SharedStateMap {
        &self.shared_state
    }
    fn host_request_surface(&self) -> RequestSurface {
        self.surface
    }
    fn host_table_prefix(&self) -> String {
        self.db.prefix().to_owned()
    }
    fn host_db_driver(&self) -> &'static str {
        "sqlite"
    }
    fn host_db_query_raw(&mut self, sql: &str) -> Result<Vec<HostDbRow>, String> {
        self.db
            .query_rows(&mut self.conn, sql)
            .map_err(|e| format!("{e} ({sql})"))
    }
    fn host_db_execute(&mut self, sql: &str) -> Result<u64, String> {
        self.db
            .execute(&mut self.conn, sql)
            .map_err(|e| format!("{e} ({sql})"))
    }
    fn host_db_insert(
        &mut self,
        table: &str,
        fields: &[(&str, HostDbField)],
    ) -> Result<u64, String> {
        let bound: Vec<(&str, wprs_db::Field)> = fields
            .iter()
            .map(|(k, v)| {
                (
                    *k,
                    match v {
                        HostDbField::Text(t) => wprs_db::Field::text(t.as_bytes()),
                        HostDbField::Int(n) => wprs_db::Field::Int(*n),
                    },
                )
            })
            .collect();
        self.db
            .insert_row(&mut self.conn, table, &bound)
            .map_err(|e| e.to_string())
    }
    fn host_http_request(&mut self, request: &HostHttpRequest) -> Result<HostHttpResponse, String> {
        self.http_log.push(request.clone());
        (self.http_reply)(request)
    }
    fn host_wp_mail(
        &mut self,
        to: &[String],
        subject: &str,
        message: &str,
        headers: &[String],
        attachments: &[String],
    ) -> Result<bool, String> {
        let list = |items: &[String]| {
            let mut a = PhpArray::new();
            for (i, item) in items.iter().enumerate() {
                a.insert(Key::Int(i as i64), Value::String(item.as_bytes().to_vec()));
            }
            Value::Array(a)
        };
        wprs_mail::wp_mail(
            self,
            list(to),
            Value::String(subject.as_bytes().to_vec()),
            Value::String(message.as_bytes().to_vec()),
            list(headers),
            list(attachments),
        )
        .map(|v| v.to_bool())
        .map_err(|e| e.to_string())
    }
    fn host_constant(&mut self, name: &str) -> Option<String> {
        self.constants.get(name).cloned()
    }
    fn host_salt(&mut self, scheme: &str) -> String {
        format!("test-salt-{scheme}")
    }
    fn host_now(&mut self) -> i64 {
        self.now
    }
    fn host_current_user_id(&self) -> u64 {
        1
    }
}
