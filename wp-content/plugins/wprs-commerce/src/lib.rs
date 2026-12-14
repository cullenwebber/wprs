#![forbid(unsafe_code)]
#![recursion_limit = "256"]
//! **WPRS Commerce** (`wprs-plugin-commerce`) — Native Rust e-commerce engine for WPRS.
//!
//! Zero PHP. Single binary. Full WooCommerce-compatible REST API (`/wp-json/wc/v3/*`)
//! and Headless Store API (`/wp-json/wc/store/v1/*`), HPOS-style normalized tables
//! across SQLite, PostgreSQL, and MySQL, plus built-in storefront routes, shortcodes,
//! payment gateways (BACS, Check, COD, Stripe + webhooks), coupons, destination taxes,
//! shipping zones, inventory tracking, refunds, transactional emails, and wp-admin suite.

pub mod admin_ajax;
pub mod admin_classic_orders;
pub mod admin_classic_products;
pub mod admin_classic_settings;
pub mod admin_spa;
pub mod admin_ssr;
pub mod admin_ui;
pub mod analytics;
pub mod automation;
pub mod blocks;
pub mod cart;
pub mod catalog;
pub mod cli;
pub mod coupons;
pub mod crypto;
pub mod csv_io;
pub mod currencies;
pub mod customers;
pub mod downloads;
pub mod emails;
pub mod hooks;
pub mod locale;
pub mod migrate;
pub mod money;
pub mod my_account;
pub mod orders;
pub mod payments;
pub mod rest_api;
pub mod rest_extended;
pub mod rest_wc_admin;
pub mod roles;
pub mod scheduler;
pub mod schema;
pub mod seo;
pub mod settings;
pub mod sitemap;
pub mod storefront;
pub mod storefront_blocks;
pub mod storefront_templates;
pub mod storefront_theme;
pub mod tags_attrs;
pub mod tax_shipping;
pub mod wc_settings_js;
pub mod webhooks;

use std::any::{Any, TypeId};
use std::sync::{Arc, OnceLock};
use wprs_sdk::{
    FrontendRouteHandler, Plugin, PluginHost, PluginMeta, SharedDynamicBlockGroup,
    SharedShortcodeGroup, register_frontend_route_matching, register_shared_dynamic_blocks,
    register_shared_shortcodes,
};

pub(crate) struct CachedCommerceRegistrations<C: 'static> {
    pub(crate) blocks: Arc<SharedDynamicBlockGroup<C>>,
    pub(crate) shortcodes: Arc<SharedShortcodeGroup<C>>,
    pub(crate) frontend_route: FrontendRouteHandler<C>,
}

static PRIMARY_COMMERCE_REGS: OnceLock<(TypeId, Arc<dyn Any + Send + Sync>)> = OnceLock::new();

/// Process-wide cache of stateless commerce block, shortcode, and storefront route
/// registrations, avoiding 3 separate `SharedStateMap` `RwLock::read`s on every request.
pub(crate) fn cached_commerce_registrations<C: PluginHost + 'static>(
    cx: &C,
) -> Arc<CachedCommerceRegistrations<C>> {
    let type_id = TypeId::of::<C>();
    let (primary_id, primary_any) = PRIMARY_COMMERCE_REGS.get_or_init(|| {
        let regs: Arc<CachedCommerceRegistrations<C>> = Arc::new(CachedCommerceRegistrations {
            blocks: Arc::new(blocks::build_commerce_blocks::<C>()),
            shortcodes: Arc::new(storefront::build_commerce_shortcodes::<C>()),
            frontend_route: storefront::build_frontend_route_handler::<C>(),
        });
        (type_id, regs)
    });
    if *primary_id == type_id
        && let Ok(regs) = Arc::clone(primary_any).downcast::<CachedCommerceRegistrations<C>>()
    {
        return regs;
    }
    cx.host_shared_state()
        .get_or_init(|| CachedCommerceRegistrations {
            blocks: Arc::new(blocks::build_commerce_blocks::<C>()),
            shortcodes: Arc::new(storefront::build_commerce_shortcodes::<C>()),
            frontend_route: storefront::build_frontend_route_handler::<C>(),
        })
}

/// Compiled-in WPRS Commerce plugin (`wprs-commerce/wprs-commerce.php`).
#[derive(Debug, Default, Clone, Copy)]
pub struct WprsCommercePlugin;

impl WprsCommercePlugin {
    pub const SLUG: &'static str = "wprs-commerce";
    pub const FILE: &'static str = "wprs-commerce/wprs-commerce.php";
    pub const VERSION: &'static str = "1.0.0";

    pub fn plugin_meta() -> PluginMeta {
        let mut meta = PluginMeta::new(Self::SLUG, "WPRS Commerce", Self::VERSION)
            .with_file(Self::FILE)
            .with_author("WPRS Contributors")
            .with_description(
                "Native Rust e-commerce engine for WPRS with REST and Store APIs, products, variations, cart, coupons, taxes, shipping, orders, refunds, payments, storefront, and wp-admin suite.",
            )
            .with_text_domain(Self::SLUG);
        meta.author_uri = "https://wprs.dev/".into();
        meta.plugin_uri = "https://wprs.dev/".into();
        meta
    }
}

const SEARCH_RESULTS_FILTER: wprs_sdk::hooks::FilterHook<String> =
    wprs_sdk::hooks::FilterHook::new("wprs_search_results_html");

impl<C: PluginHost + 'static> Plugin<C> for WprsCommercePlugin {
    fn meta(&self) -> PluginMeta {
        Self::plugin_meta()
    }

    fn activate(&self, cx: &mut C) {
        let _ = schema::ensure_schema(cx);
        roles::ensure_commerce_roles(cx);
        let current = settings::load_settings(cx);
        let _ = settings::save_settings(cx, &current);
    }

    fn load(&self, cx: &mut C) {
        let surface = cx.host_request_surface();
        if surface.admin {
            admin_ui::register_commerce_admin_pages(cx);
        }
        if surface.ajax || surface.admin {
            admin_ajax::register_commerce_ajax_actions(cx);
        }
        if surface.cron || surface.cli || surface.admin {
            automation::register_commerce_cron(cx);
        }
        if surface.cli {
            cli::register_commerce_cli(cx);
        }
        if surface.rest {
            rest_api::register_commerce_rest_routes(cx);
            rest_wc_admin::register_wc_admin_rest_routes(cx);
        }
        if surface.frontend || surface.rest || surface.admin {
            let regs = cached_commerce_registrations(cx);
            register_shared_dynamic_blocks(cx, Arc::clone(&regs.blocks));
            register_shared_shortcodes(cx, Arc::clone(&regs.shortcodes));
            if surface.frontend {
                register_frontend_route_matching(
                    cx,
                    "wprs-commerce-storefront",
                    storefront::matches_commerce_frontend,
                    Arc::clone(&regs.frontend_route),
                );
            }
        }
        if surface.frontend && surface.search {
            wprs_sdk::hooks::add_filter_with_args(
                cx,
                SEARCH_RESULTS_FILTER,
                10,
                2,
                |cx: &mut C, mut html: String, args: &[wprs_php::Value]| {
                    if let Some(wprs_php::Value::String(b)) = args.first()
                        && !b.is_empty()
                    {
                        let query = String::from_utf8_lossy(b);
                        let section = sitemap::search_products_html_section(cx, &query, 8);
                        html.push_str(&section);
                    }
                    html
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;
    use serde_json::{Value as JsonValue, json};
    use std::collections::{BTreeMap, HashMap, HashSet};
    use wprs_formatting::{
        entities::EntityTables,
        escaping::EscapeContext,
        kses::{KsesContext, KsesState},
        protocols::{ProtocolContext, ProtocolState},
        url::UrlContext,
        utf8::Utf8Context,
    };
    use wprs_hooks::{HookContext, Hooks};
    use wprs_options::{Flags, OptionError, OptionsContext, OptionsWriteContext, Rows};
    use wprs_php::{Key, PhpArray, Value as PhpValue};
    use wprs_sdk::cache::ObjectCache;
    use wprs_sdk::{
        AdminPageRequest, AdminPageResponse, ExtensionContext, ExtensionRegistry,
        PluginFrontendRequest, PluginHost, PluginRestRequest, SharedStateMap,
    };

    type CapturedWebhook = (String, Vec<(String, String)>, Vec<u8>);

    struct SqliteTestCtx {
        conn: rusqlite::Connection,
        hooks: Hooks<Self>,
        ext: ExtensionRegistry<Self>,
        cache: ObjectCache,
        entities: EntityTables,
        utf8_charset: Option<bool>,
        protocols: ProtocolState,
        kses: KsesState<OptionError>,
        options: HashMap<Vec<u8>, Vec<u8>>,
        shared_state: SharedStateMap,
        current_user: u64,
        caps: HashSet<String>,
        users: HashMap<u64, wprs_sdk::HostUserInfo>,
        user_meta: HashMap<(u64, String), PhpValue>,
        user_passwords: HashMap<u64, String>,
        site_url: String,
        http_get_responses: HashMap<String, (u16, Vec<u8>)>,
        sent_emails: Vec<(String, String, String)>,
        webhook_posts: Vec<CapturedWebhook>,
        now: i64,
        db_queries: usize,
        db_executes: usize,
        option_reads: usize,
    }

    impl SqliteTestCtx {
        fn new() -> Self {
            let mut caps = HashSet::new();
            caps.insert("manage_options".into());
            let mut users = HashMap::new();
            users.insert(
                1,
                wprs_sdk::HostUserInfo {
                    id: 1,
                    login: "admin".into(),
                    email: "admin@wprs.dev".into(),
                    display_name: "Admin".into(),
                },
            );
            let mut admin_caps = PhpArray::new();
            admin_caps.insert(
                Key::from_bytes(b"administrator".to_vec()),
                PhpValue::Bool(true),
            );
            let mut user_meta = HashMap::new();
            user_meta.insert((1, "wp_capabilities".into()), PhpValue::Array(admin_caps));
            Self {
                conn: rusqlite::Connection::open_in_memory().expect("in-memory sqlite"),
                hooks: Hooks::default(),
                ext: ExtensionRegistry::new(),
                cache: ObjectCache::default(),
                entities: EntityTables::default(),
                utf8_charset: Some(true),
                protocols: ProtocolState::default(),
                kses: KsesState::default(),
                options: HashMap::new(),
                shared_state: SharedStateMap::new(),
                current_user: 1,
                caps,
                users,
                user_meta,
                user_passwords: HashMap::new(),
                site_url: "https://shop.wprs.dev".into(),
                http_get_responses: HashMap::new(),
                sent_emails: Vec::new(),
                webhook_posts: Vec::new(),
                now: 1_760_000_000,
                db_queries: 0,
                db_executes: 0,
                option_reads: 0,
            }
        }

        fn reset_db_counters(&mut self) {
            self.db_queries = 0;
            self.db_executes = 0;
            self.option_reads = 0;
        }

        fn total_db_statements(&self) -> usize {
            self.db_queries + self.db_executes
        }
    }

    impl ExtensionContext for SqliteTestCtx {
        fn extensions(&mut self) -> &mut ExtensionRegistry<Self> {
            &mut self.ext
        }
        fn extensions_ref(&self) -> &ExtensionRegistry<Self> {
            &self.ext
        }
    }

    impl HookContext for SqliteTestCtx {
        fn hooks(&mut self) -> &mut Hooks<Self> {
            &mut self.hooks
        }
    }

    impl Utf8Context for SqliteTestCtx {
        type Error = OptionError;
        fn blog_charset(&mut self) -> Result<PhpValue, Self::Error> {
            Ok(PhpValue::String(b"UTF-8".to_vec()))
        }
        fn cached_utf8_charset(&mut self) -> &mut Option<bool> {
            &mut self.utf8_charset
        }
    }
    impl EscapeContext for SqliteTestCtx {
        fn entity_tables(&self) -> &EntityTables {
            &self.entities
        }
    }
    impl ProtocolContext for SqliteTestCtx {
        fn protocol_state(&mut self) -> &mut ProtocolState {
            &mut self.protocols
        }
    }
    impl UrlContext for SqliteTestCtx {
        fn url_entity_tables(&self) -> &EntityTables {
            &self.entities
        }
    }
    impl KsesContext for SqliteTestCtx {
        fn kses_state(&mut self) -> &mut KsesState<Self::Error> {
            &mut self.kses
        }
    }
    impl wprs_formatting::OptionSanitizeContext for SqliteTestCtx {}

    impl OptionsContext for SqliteTestCtx {
        fn cache(&mut self) -> &mut ObjectCache {
            &mut self.cache
        }
        fn option_flags(&self) -> Flags {
            Flags::default()
        }
        fn option_rows(&mut self, _autoload: Option<&[Vec<u8>]>) -> Result<Rows, OptionError> {
            self.option_reads += 1;
            Ok(self
                .options
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect())
        }
        fn option_rows_named(&mut self, names: &[Vec<u8>]) -> Result<Rows, OptionError> {
            self.option_reads += 1;
            Ok(names
                .iter()
                .filter_map(|n| self.options.get(n).map(|v| (n.clone(), v.clone())))
                .collect())
        }
        fn option_value(&mut self, name: &[u8]) -> Result<Option<Vec<u8>>, OptionError> {
            self.option_reads += 1;
            Ok(self.options.get(name).cloned())
        }
    }

    impl OptionsWriteContext for SqliteTestCtx {
        fn insert_option_row(
            &mut self,
            name: &[u8],
            value: &[u8],
            _autoload: &[u8],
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
            _autoload: Option<&[u8]>,
        ) -> Result<bool, OptionError> {
            self.options.insert(name.to_vec(), value.to_vec());
            Ok(true)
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
            _values: &[Vec<u8>],
        ) -> Result<Vec<Vec<u8>>, OptionError> {
            Ok(names
                .iter()
                .filter(|n| self.options.contains_key(*n))
                .cloned()
                .collect())
        }
        fn set_autoload_rows(
            &mut self,
            _names: &[Vec<u8>],
            _autoload: &[u8],
        ) -> Result<bool, OptionError> {
            Ok(true)
        }
    }

    impl PluginHost for SqliteTestCtx {
        fn host_site_url(&mut self) -> String {
            self.site_url.clone()
        }
        fn host_admin_url(&mut self, path: &str) -> String {
            format!("{}/wp-admin/{path}", self.site_url.trim_end_matches('/'))
        }
        fn host_current_user_can(&mut self, cap: &str) -> bool {
            self.caps.contains(cap)
        }
        fn host_create_nonce(&mut self, action: &str) -> String {
            format!("nonce:{action}")
        }
        fn host_verify_nonce(&mut self, nonce: &str, action: &str) -> bool {
            nonce == format!("nonce:{action}")
        }
        fn host_shared_state(&self) -> &SharedStateMap {
            &self.shared_state
        }
        fn host_db_driver(&self) -> &'static str {
            "sqlite"
        }
        fn host_table_prefix(&self) -> String {
            "wp_".into()
        }
        fn host_esc_sql(&self, value: &str) -> String {
            value.replace('\'', "''")
        }
        fn host_db_query(
            &mut self,
            sql: &str,
        ) -> Result<Vec<HashMap<String, Option<String>>>, String> {
            self.db_queries += 1;
            let mut stmt = self.conn.prepare(sql).map_err(|e| format!("{e}: {sql}"))?;
            let col_names: Vec<String> = stmt
                .column_names()
                .iter()
                .map(|s| (*s).to_owned())
                .collect();
            let rows = stmt
                .query_map([], |row| {
                    let mut map = HashMap::new();
                    for (idx, name) in col_names.iter().enumerate() {
                        let val = match row.get_ref(idx)? {
                            rusqlite::types::ValueRef::Null => None,
                            rusqlite::types::ValueRef::Integer(i) => Some(i.to_string()),
                            rusqlite::types::ValueRef::Real(f) => Some(f.to_string()),
                            rusqlite::types::ValueRef::Text(t) => {
                                Some(String::from_utf8_lossy(t).into_owned())
                            }
                            rusqlite::types::ValueRef::Blob(b) => {
                                Some(String::from_utf8_lossy(b).into_owned())
                            }
                        };
                        map.insert(name.clone(), val);
                    }
                    Ok(map)
                })
                .map_err(|e| format!("{e}: {sql}"))?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r.map_err(|e| e.to_string())?);
            }
            Ok(out)
        }
        fn host_db_execute(&mut self, sql: &str) -> Result<u64, String> {
            self.db_executes += 1;
            self.conn
                .execute(sql, [])
                .map(|n| n as u64)
                .map_err(|e| format!("{e}: {sql}"))
        }
        fn host_current_user_id(&self) -> u64 {
            self.current_user
        }
        fn host_user_info(&mut self, user_id: u64) -> Option<wprs_sdk::HostUserInfo> {
            self.users.get(&user_id).cloned()
        }
        fn host_list_users(&mut self, limit: usize) -> Vec<wprs_sdk::HostUserInfo> {
            self.users.values().take(limit).cloned().collect()
        }
        fn host_create_user(
            &mut self,
            login: &str,
            email: &str,
            password: &str,
            role: &str,
        ) -> Result<u64, String> {
            let next_id = self.users.keys().copied().max().unwrap_or(0) + 1;
            self.users.insert(
                next_id,
                wprs_sdk::HostUserInfo {
                    id: next_id,
                    login: login.to_owned(),
                    email: email.to_owned(),
                    display_name: login.to_owned(),
                },
            );
            self.user_passwords.insert(next_id, password.to_owned());
            let mut role_caps = PhpArray::new();
            role_caps.insert(
                Key::from_bytes(role.as_bytes().to_vec()),
                PhpValue::Bool(true),
            );
            self.user_meta.insert(
                (next_id, "wp_capabilities".into()),
                PhpValue::Array(role_caps),
            );
            Ok(next_id)
        }
        fn host_get_metadata(
            &mut self,
            meta_type: &str,
            object_id: i64,
            meta_key: &str,
            _single: bool,
        ) -> PhpValue {
            if meta_type == "user" && object_id > 0 {
                return self
                    .user_meta
                    .get(&(object_id as u64, meta_key.to_owned()))
                    .cloned()
                    .unwrap_or(PhpValue::Null);
            }
            PhpValue::Null
        }
        fn host_verify_user_password(&mut self, user_id: u64, password: &str) -> bool {
            self.user_passwords
                .get(&user_id)
                .is_some_and(|expected| expected == password)
        }
        fn host_http_get(
            &mut self,
            url: &str,
            _headers: &[(String, String)],
        ) -> Result<(u16, Vec<u8>), String> {
            if let Some(resp) = self.http_get_responses.get(url) {
                return Ok(resp.clone());
            }
            Err(format!("mock HTTP GET not configured for {url}"))
        }
        fn host_unix_time(&self) -> i64 {
            self.now
        }
        fn host_blogname(&mut self) -> String {
            "WPRS Demo Store".into()
        }
        fn host_admin_email(&mut self) -> String {
            "merchant@wprs.dev".into()
        }
        fn host_send_mail(
            &mut self,
            to: &str,
            subject: &str,
            body: &str,
            _headers: &[String],
        ) -> Result<bool, String> {
            self.sent_emails
                .push((to.to_owned(), subject.to_owned(), body.to_owned()));
            Ok(true)
        }
        fn host_http_post(
            &mut self,
            url: &str,
            headers: &[(String, String)],
            body: &[u8],
        ) -> Result<(u16, Vec<u8>), String> {
            self.webhook_posts
                .push((url.to_owned(), headers.to_vec(), body.to_vec()));
            if url.contains("api.stripe.com/v1/refunds") {
                return Ok((
                    200,
                    br#"{"id":"re_test_999","status":"succeeded"}"#.to_vec(),
                ));
            }
            if url.contains("api.stripe.com/v1/payment_intents") {
                return Ok((
                    200,
                    br#"{"id":"pi_offsession_888","client_secret":"pi_offsession_888_secret_xyz","status":"succeeded"}"#.to_vec(),
                ));
            }
            if url.contains("paypal.com/v1/oauth2/token") {
                return Ok((200, br#"{"access_token":"pp_tok_mock"}"#.to_vec()));
            }
            if url.contains("paypal.com/v2/checkout/orders/") && url.ends_with("/capture") {
                return Ok((
                    200,
                    br#"{"id":"PP-ORDER-1","status":"COMPLETED","purchase_units":[{"payments":{"captures":[{"id":"PP-CAP-777","status":"COMPLETED","amount":{"currency_code":"USD","value":"500.00"}}]}}]}"#.to_vec(),
                ));
            }
            if url.contains("paypal.com/v2/checkout/orders") {
                return Ok((
                    201,
                    br#"{"id":"PP-ORDER-1","status":"CREATED","links":[{"rel":"approve","href":"https://www.sandbox.paypal.com/checkoutnow?token=PP-ORDER-1"}]}"#.to_vec(),
                ));
            }
            if url.contains("paypal.com/v2/payments/captures/") && url.ends_with("/refund") {
                return Ok((
                    201,
                    br#"{"id":"PP-REFUND-555","status":"COMPLETED"}"#.to_vec(),
                ));
            }
            Ok((200, br#"{"ok":true}"#.to_vec()))
        }
    }

    #[test]
    fn money_formatting_parsing_and_tax_math() {
        assert_eq!(money::parse_decimal_to_cents("19.99", "USD"), Some(1999));
        assert_eq!(
            money::parse_decimal_to_cents("$1,234.50", "USD"),
            Some(123_450)
        );
        assert_eq!(money::parse_decimal_to_cents("1200", "JPY"), Some(1200));
        assert_eq!(money::cents_to_decimal_str(1999, "USD"), "19.99");
        assert_eq!(money::cents_to_decimal_str(1200, "JPY"), "1200");
        assert_eq!(
            money::format_money(123_450, "USD", money::CurrencyPosition::Left, ",", "."),
            "$1,234.50"
        );
        assert_eq!(
            money::format_money(1200, "JPY", money::CurrencyPosition::Left, ",", "."),
            "¥1,200"
        );
        assert_eq!(money::apply_bps(10_000, 825), 825);
        assert_eq!(money::extract_inclusive_tax_bps(11_000, 1000), 1000);
    }

    #[test]
    fn end_to_end_catalog_cart_coupon_tax_shipping_checkout_refund_and_webhooks() {
        let mut cx = SqliteTestCtx::new();
        WprsCommercePlugin.activate(&mut cx);
        WprsCommercePlugin.load(&mut cx);

        // Register outbound webhook for order.created
        webhooks::create_webhook(
            &mut cx,
            webhooks::WebhookRecord {
                name: "Fulfillment".into(),
                topic: "order.created".into(),
                delivery_url: "https://hooks.example.com/orders".into(),
                secret: "topsecret".into(),
                status: "active".into(),
                ..Default::default()
            },
        )
        .unwrap();

        // Add California 8.25% tax rate
        tax_shipping::create_tax_rate(
            &mut cx,
            tax_shipping::TaxRate {
                country: "US".into(),
                state: "CA".into(),
                rate_bps: 825,
                name: "CA Sales Tax".into(),
                priority: 1,
                shipping_taxable: false,
                ..Default::default()
            },
        )
        .unwrap();

        // Create product with stock = 5
        let prod = catalog::create_product(
            &mut cx,
            catalog::Product {
                name: "Titanium Mug".into(),
                sku: "MUG-TI".into(),
                regular_price_cents: 4000,
                manage_stock: true,
                stock_quantity: 5,
                ..Default::default()
            },
        )
        .unwrap();

        // Create 15% coupon
        coupons::create_coupon(
            &mut cx,
            coupons::Coupon {
                code: "RUST15".into(),
                discount_type: coupons::DiscountType::Percent,
                amount: 1500,
                minimum_amount_cents: 3000,
                ..Default::default()
            },
        )
        .unwrap();

        // Add 2 mugs to cart ($80.00), apply RUST15 (-$12.00 -> $68.00 -> qualifies for free shipping >= $50!)
        let mut session = cart::load_session(&mut cx, "wcs_testsession001").unwrap();
        cart::add_to_cart(&mut cx, &mut session, prod.id, 0, 2).unwrap();
        cart::apply_coupon_to_cart(&mut cx, &mut session, "rust15").unwrap();
        session.customer.billing.country = "US".into();
        session.customer.billing.state = "CA".into();
        session.chosen_shipping_method = "free_shipping:2".into();
        cart::save_session(&mut cx, &mut session).unwrap();

        let settings = settings::load_settings(&mut cx);
        let totals = cart::compute_cart_totals(&mut cx, &session, &settings).unwrap();
        assert_eq!(totals.subtotal_cents, 8000);
        assert_eq!(totals.discount_total_cents, 1200);
        assert_eq!(totals.shipping_total_cents, 0);
        assert_eq!(totals.tax_total_cents, 561); // 8.25% of $68.00 = $5.61
        assert_eq!(totals.total_cents, 7361);

        // Place order via COD
        let mut st = settings::load_settings(&mut cx);
        st.cod_enabled = true;
        settings::save_settings(&mut cx, &st).unwrap();

        let checkout = orders::place_order_from_cart(
            &mut cx,
            &mut session,
            orders::CheckoutInput {
                billing: cart::Address {
                    first_name: "Ada".into(),
                    last_name: "Lovelace".into(),
                    email: "ada@example.com".into(),
                    address_1: "1 Analytical Engine Way".into(),
                    city: "San Francisco".into(),
                    state: "CA".into(),
                    postcode: "94107".into(),
                    country: "US".into(),
                    ..Default::default()
                },
                payment_method: "cod".into(),
                shipping_method: Some("free_shipping:2".into()),
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(checkout.order.status, "on-hold");
        assert_eq!(checkout.order.total_cents, 7361);
        assert_eq!(session.items.len(), 0); // cart cleared!

        // Stock decremented from 5 -> 3
        let reloaded = catalog::get_product(&mut cx, prod.id).unwrap().unwrap();
        assert_eq!(reloaded.stock_quantity, 3);
        assert_eq!(reloaded.total_sales, 2);

        // Admin + customer emails sent
        assert_eq!(cx.sent_emails.len(), 2);
        assert_eq!(cx.sent_emails[0].0, "merchant@wprs.dev");
        assert_eq!(cx.sent_emails[1].0, "ada@example.com");

        // Signed outbound webhook fired
        assert_eq!(cx.webhook_posts.len(), 1);
        assert_eq!(cx.webhook_posts[0].0, "https://hooks.example.com/orders");
        assert!(
            cx.webhook_posts[0]
                .1
                .iter()
                .any(|(k, _)| k == "X-WC-Webhook-Signature")
        );

        // Full refund with restock restores stock 3 -> 5 and flips order status to refunded
        orders::create_refund(
            &mut cx,
            checkout.order.id,
            7361,
            "Customer changed mind",
            true,
        )
        .unwrap();
        let after_refund = orders::get_order(&mut cx, checkout.order.id)
            .unwrap()
            .unwrap();
        assert_eq!(after_refund.status, "refunded");
        assert_eq!(after_refund.refunded_total_cents, 7361);
        let restocked = catalog::get_product(&mut cx, prod.id).unwrap().unwrap();
        assert_eq!(restocked.stock_quantity, 5);
    }

    #[test]
    fn wc_v3_and_store_v1_rest_apis_and_stripe_webhook() {
        let mut cx = SqliteTestCtx::new();
        WprsCommercePlugin.activate(&mut cx);
        WprsCommercePlugin.load(&mut cx);

        // Create read-only and read-write API keys
        let ro = webhooks::create_api_key(&mut cx, 1, "Read Only", "read").unwrap();
        let rw = webhooks::create_api_key(&mut cx, 1, "Read Write", "read_write").unwrap();
        let rw_auth = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD
                .encode(format!("{}:{}", rw.consumer_key, rw.consumer_secret))
        );
        let ro_auth = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD
                .encode(format!("{}:{}", ro.consumer_key, ro.consumer_secret))
        );

        // Anonymous request to /wc/v3/products fails with 401
        cx.current_user = 0;
        let v3 = cx
            .extensions_ref()
            .find_rest_route("/wc/v3/products")
            .unwrap();
        let unauth = (v3.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "GET".into(),
                route: "/wc/v3/products".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(unauth.status, 401);

        // Read-only key cannot POST product (403)
        let forbidden = (v3.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "POST".into(),
                route: "/wc/v3/products".into(),
                headers: vec![("authorization".into(), ro_auth)],
                body: br#"{"name":"Blocked","regular_price":"10.00"}"#.to_vec(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(forbidden.status, 403);

        // Read/Write key creates a product via /wc/v3/products
        let created = (v3.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "POST".into(),
                route: "/wc/v3/products".into(),
                headers: vec![("authorization".into(), rw_auth.clone())],
                body: br#"{"name":"REST Widget","sku":"RW-1","regular_price":"25.00","manage_stock":true,"stock_quantity":10}"#.to_vec(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(created.status, 201);
        let created_json: JsonValue = serde_json::from_slice(&created.body).unwrap();
        let pid = created_json["id"].as_i64().unwrap();
        assert_eq!(created_json["price"], "25.00");

        // Store API: guest adds item to cart & checks out via Stripe test mode
        let mut st = settings::load_settings(&mut cx);
        st.stripe_enabled = true;
        st.stripe_webhook_secret = "whsec_test_secret_123".into();
        settings::save_settings(&mut cx, &st).unwrap();

        let store_api = cx
            .extensions_ref()
            .find_rest_route("/wc/store/v1/cart/add-item")
            .unwrap();
        let store_nonce = cx.host_create_nonce("wc_store_api");
        let add_resp = (store_api.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "POST".into(),
                route: "/wc/store/v1/cart/add-item".into(),
                headers: vec![("nonce".into(), store_nonce.clone())],
                body: json!({"id": pid, "quantity": 2}).to_string().into_bytes(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(add_resp.status, 201);
        let cart_token = add_resp
            .headers
            .iter()
            .find(|(k, _)| k == "Cart-Token")
            .map(|(_, v)| v.clone())
            .unwrap();

        let checkout_resp = (store_api.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "POST".into(),
                route: "/wc/store/v1/checkout".into(),
                headers: vec![
                    ("cart-token".into(), cart_token),
                    ("nonce".into(), store_nonce),
                ],
                body: json!({
                    "billing_address": {
                        "first_name": "Grace",
                        "last_name": "Hopper",
                        "email": "grace@navy.mil",
                        "address_1": "100 Harbor Blvd",
                        "city": "Arlington",
                        "state": "VA",
                        "postcode": "22201",
                        "country": "US"
                    },
                    "payment_method": "bacs"
                })
                .to_string()
                .into_bytes(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(checkout_resp.status, 200);
        let co_json: JsonValue = serde_json::from_slice(&checkout_resp.body).unwrap();
        let order_id = co_json["order_id"].as_i64().unwrap();
        assert_eq!(co_json["status"], "on-hold");

        // Now deliver a signed Stripe webhook confirming payment for this order!
        let pre_order = orders::get_order(&mut cx, order_id).unwrap().unwrap();
        let payload = json!({
            "id": "evt_test_stripe_001",
            "type": "checkout.session.completed",
            "data": {
                "object": {
                    "id": "cs_test_999",
                    "payment_intent": "pi_live_confirmed_123",
                    "payment_status": "paid",
                    "amount_total": pre_order.total_cents,
                    "currency": "usd",
                    "metadata": { "order_id": order_id.to_string() }
                }
            }
        })
        .to_string();
        let ts = cx.now;
        let signed = format!("{ts}.{payload}");
        let sig_hex = crypto::hmac_sha256_hex("whsec_test_secret_123", signed.as_bytes());
        let stripe_hdr = format!("t={ts},v1={sig_hex}");

        let fe = cx.extensions_ref().frontend_routes[0].clone();
        // Invalid signature rejected with 400
        let bad_wh = (fe.handler)(
            &mut cx,
            &PluginFrontendRequest {
                method: "POST".into(),
                path: "/wprs-commerce/webhook/stripe".into(),
                headers: vec![("stripe-signature".into(), format!("t={ts},v1=deadbeef"))],
                body: payload.as_bytes().to_vec(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(bad_wh.status, 400);

        // Valid signature transitions order to processing
        let ok_wh = (fe.handler)(
            &mut cx,
            &PluginFrontendRequest {
                method: "POST".into(),
                path: "/wprs-commerce/webhook/stripe".into(),
                headers: vec![("stripe-signature".into(), stripe_hdr)],
                body: payload.as_bytes().to_vec(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(ok_wh.status, 200);
        let paid_order = orders::get_order(&mut cx, order_id).unwrap().unwrap();
        assert_eq!(paid_order.status, "processing");
        assert_eq!(paid_order.transaction_id, "pi_live_confirmed_123");
    }

    #[test]
    fn admin_ui_seed_and_storefront_ssr_pages_work() {
        let mut cx = SqliteTestCtx::new();
        WprsCommercePlugin.activate(&mut cx);
        WprsCommercePlugin.load(&mut cx);

        // Verify canonical WooCommerce 11.3.1 admin pages + backwards-compat aliases registered.
        assert!(cx.extensions_ref().admin_pages.len() >= 26);
        assert!(cx.extensions_ref().find_admin_page("wc-admin").is_some());
        assert!(cx.extensions_ref().find_admin_page("wc-orders").is_some());

        // Seed sample catalog via Overview POST
        let overview = cx
            .extensions_ref()
            .find_admin_page(admin_ui::SLUG_OVERVIEW)
            .unwrap();
        let mut post = PhpArray::new();
        post.insert(
            Key::from_bytes(b"wprs_commerce_nonce".to_vec()),
            PhpValue::String(b"nonce:wprs_commerce_admin".to_vec()),
        );
        post.insert(
            Key::from_bytes(b"action".to_vec()),
            PhpValue::String(b"seed_sample".to_vec()),
        );
        let resp = (overview.handler)(
            &mut cx,
            &AdminPageRequest {
                method: "POST".into(),
                post,
                ..Default::default()
            },
        );
        match resp {
            AdminPageResponse::Html(html) | AdminPageResponse::Page { content: html, .. } => {
                assert!(html.contains("Seeded 5 sample products"));
            }
            other => panic!("expected HTML/Page response, got {other:?}"),
        }

        // Visit storefront /shop and /product/wprs-heavyweight-tee
        let fe = cx.extensions_ref().frontend_routes[0].clone();
        let shop = (fe.handler)(
            &mut cx,
            &PluginFrontendRequest {
                method: "GET".into(),
                path: "/shop".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(shop.status, 200);
        let shop_html = String::from_utf8_lossy(&shop.body);
        assert!(shop_html.contains("WPRS Heavyweight Tee"));
        assert!(shop_html.contains("Mechanical Keycap Set"));

        let single = (fe.handler)(
            &mut cx,
            &PluginFrontendRequest {
                method: "GET".into(),
                path: "/product/wprs-heavyweight-tee".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(single.status, 200);
        let single_html = String::from_utf8_lossy(&single.body);
        assert!(single_html.contains("Jet Black"));
        assert!(single_html.contains("Add to cart") || single_html.contains("Add to Cart"));

        // Verify variable product variations exist
        let tee = catalog::get_product_by_slug(&mut cx, "wprs-heavyweight-tee")
            .unwrap()
            .unwrap();
        let vars = catalog::list_variations(&mut cx, tee.id).unwrap();
        assert_eq!(vars.len(), 4);
        assert_eq!(
            vars[0].attributes,
            BTreeMap::from([
                ("Color".into(), "Jet Black".into()),
                ("Size".into(), "M".into())
            ])
        );
    }

    #[test]
    fn csv_import_export_digital_downloads_and_gutenberg_blocks() {
        let mut cx = SqliteTestCtx::new();
        WprsCommercePlugin.activate(&mut cx);
        WprsCommercePlugin.load(&mut cx);

        // 1. WooCommerce CSV Import -> Export round-trip
        let csv_in = "Name,Type,SKU,Regular price,Sale price,Categories,Stock,Short description\n\
            \"Espresso Grinder, Matte\",simple,GRIND-01,149.99,129.99,\"Coffee > Gear\",15,\"Precision burr grinder, 40 settings\"\n\
            Brewing Guide,digital,GUIDE-01,29.00,,Guides,,Digital handbook\n";
        let rep = csv_io::import_products_csv(&mut cx, csv_in, true).unwrap();
        assert_eq!(rep.created, 2);
        assert_eq!(rep.updated, 0);

        let csv_upd = "Name,SKU,Regular price\n\"Espresso Grinder, Matte\",GRIND-01,159.00\n";
        let rep2 = csv_io::import_products_csv(&mut cx, csv_upd, true).unwrap();
        assert_eq!(rep2.updated, 1);
        assert_eq!(rep2.created, 0);

        let exported = String::from_utf8(csv_io::export_products_csv(&mut cx).unwrap()).unwrap();
        assert!(exported.contains("\"Espresso Grinder, Matte\""));
        assert!(exported.contains("159.00"));
        assert!(exported.contains("GUIDE-01"));

        // 2. Tokenized digital download permissions (limit + expiry + wrong key enforcement)
        let ebook = catalog::create_product(
            &mut cx,
            catalog::Product {
                name: "Rust Handbook".into(),
                product_type: catalog::ProductType::Digital,
                regular_price_cents: 2500,
                virtual_product: true,
                downloadable: true,
                downloads: vec![catalog::DownloadFile {
                    id: "pdf1".into(),
                    name: "Rust Handbook PDF".into(),
                    file: "https://cdn.wprs.dev/rust-handbook.pdf".into(),
                }],
                ..Default::default()
            },
        )
        .unwrap();
        let mut st = settings::load_settings(&mut cx);
        st.download_limit_default = 2;
        st.download_expiry_days = 7;
        settings::save_settings(&mut cx, &st).unwrap();

        let dl_order = orders::create_order_direct(
            &mut cx,
            cart::Address {
                first_name: "Ken".into(),
                last_name: "Thompson".into(),
                email: "ken@bell.test".into(),
                ..Default::default()
            },
            cart::Address::default(),
            "bacs",
            "processing",
            vec![(ebook.id, 0, 1)],
            "",
        )
        .unwrap();
        let perms = downloads::list_downloads_for_order(&mut cx, dl_order.id).unwrap();
        assert_eq!(perms.len(), 1);
        let tok = perms[0].download_token.clone();

        // Wrong order key -> 403
        assert_eq!(
            downloads::serve_tokenized_download(&mut cx, &tok, "wc_order_wrong").status,
            403
        );
        // Valid downloads 1 & 2 succeed (302 to HTTPS URL), 3rd hits download limit (403)
        assert_eq!(
            downloads::serve_tokenized_download(&mut cx, &tok, &dl_order.order_key).status,
            302
        );
        assert_eq!(
            downloads::serve_tokenized_download(&mut cx, &tok, &dl_order.order_key).status,
            302
        );
        assert_eq!(
            downloads::serve_tokenized_download(&mut cx, &tok, &dl_order.order_key).status,
            403
        );

        // Expired token -> 410
        assert!(
            downloads::grant_downloads_for_order(&mut cx, &dl_order)
                .unwrap()
                .is_empty()
        );
        cx.host_db_execute(&format!(
            "UPDATE wp_wc_download_permissions SET downloads_remaining = 5, expires_at = {} WHERE id = {}",
            cx.now - 10,
            perms[0].id
        ))
        .unwrap();
        assert_eq!(
            downloads::serve_tokenized_download(&mut cx, &tok, &dl_order.order_key).status,
            410
        );

        // 3. Gutenberg Dynamic Blocks for Block Themes
        assert!(
            cx.extensions_ref()
                .find_dynamic_block("woocommerce/product-grid")
                .is_some()
        );
        assert!(
            cx.extensions_ref()
                .find_dynamic_block("woocommerce/mini-cart")
                .is_some()
        );
        assert!(
            cx.extensions_ref()
                .find_dynamic_block("woocommerce/checkout")
                .is_some()
        );

        let grid_blk = cx
            .extensions_ref()
            .find_dynamic_block("woocommerce/product-grid")
            .unwrap();
        let mut attrs = PhpArray::new();
        attrs.insert(Key::from_bytes(b"columns".to_vec()), PhpValue::Int(2));
        attrs.insert(Key::from_bytes(b"limit".to_vec()), PhpValue::Int(4));
        let grid_html = (grid_blk.render)(&mut cx, &attrs, b"");
        assert!(grid_html.contains("wp-block-woocommerce-product-grid"));
        assert!(grid_html.contains("Espresso Grinder, Matte"));
        assert!(grid_html.contains("Brewing Guide"));

        let mc_blk = cx
            .extensions_ref()
            .find_dynamic_block("woocommerce/mini-cart")
            .unwrap();
        let mc_html = (mc_blk.render)(&mut cx, &PhpArray::new(), b"");
        assert!(mc_html.contains("wp-block-woocommerce-mini-cart"));
        assert!(mc_html.contains("wc-block-mini-cart__drawer"));
    }

    #[test]
    fn csv_round_trip_preserves_private_and_backordered_products_and_variations() {
        let mut source = SqliteTestCtx::new();
        WprsCommercePlugin.activate(&mut source);
        WprsCommercePlugin.load(&mut source);
        let csv = "Type,SKU,Name,Parent,Published,In stock?\n\
            variable,BAG,Bag,,-1,backorder\n\
            variation,BAG-S,Small bag,BAG,-1,backorder\n";
        let report = csv_io::import_products_csv(&mut source, csv, true).unwrap();
        assert_eq!(report.created, 2);
        let exported =
            String::from_utf8(csv_io::export_products_csv(&mut source).unwrap()).unwrap();

        let mut target = SqliteTestCtx::new();
        WprsCommercePlugin.activate(&mut target);
        WprsCommercePlugin.load(&mut target);
        let report = csv_io::import_products_csv(&mut target, &exported, true).unwrap();
        assert_eq!(report.created, 2);
        let products =
            catalog::list_products(&mut target, &catalog::ProductFilter::default()).unwrap();
        let bag = products.products.iter().find(|p| p.sku == "BAG").unwrap();
        assert_eq!(bag.status, "private");
        assert_eq!(bag.stock_status, "onbackorder");
        let variations = catalog::list_variations(&mut target, bag.id).unwrap();
        assert_eq!(variations[0].status, "private");
        assert_eq!(variations[0].stock_status, "onbackorder");
    }

    #[test]
    fn full_parity_tags_attrs_shipping_classes_multi_class_tax_variation_csv_and_relations() {
        let mut cx = SqliteTestCtx::new();
        let plugin = WprsCommercePlugin;
        plugin.activate(&mut cx);
        plugin.load(&mut cx);

        // 1. Tags, Global Attributes + Terms, and Shipping Classes
        let tag = tags_attrs::create_tag(
            &mut cx,
            tags_attrs::ProductTag {
                name: "Organic".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let attr = tags_attrs::create_attribute(
            &mut cx,
            tags_attrs::GlobalAttribute {
                name: "Color".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let term = tags_attrs::create_attribute_term(
            &mut cx,
            tags_attrs::AttributeTerm {
                attribute_id: attr.id,
                name: "Cobalt".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(term.slug, "cobalt");
        assert_eq!(
            tags_attrs::list_attribute_terms(&mut cx, attr.id)
                .unwrap()
                .len(),
            1
        );

        let heavy = tags_attrs::create_shipping_class(
            &mut cx,
            tags_attrs::ShippingClass {
                name: "Heavy Freight".into(),
                slug: "heavy".into(),
                extra_cost_cents: 1500,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(heavy.extra_cost_cents, 1500);

        // 2. Multi-class tax rates: standard 10%, reduced-rate 5%
        tax_shipping::create_tax_rate(
            &mut cx,
            tax_shipping::TaxRate {
                country: "US".into(),
                rate_bps: 1000,
                name: "Standard 10%".into(),
                tax_class: "standard".into(),
                shipping_taxable: false,
                ..Default::default()
            },
        )
        .unwrap();
        tax_shipping::create_tax_rate(
            &mut cx,
            tax_shipping::TaxRate {
                country: "US".into(),
                rate_bps: 500,
                name: "Reduced 5%".into(),
                tax_class: "reduced-rate".into(),
                shipping_taxable: false,
                ..Default::default()
            },
        )
        .unwrap();

        let p_std = catalog::create_product(
            &mut cx,
            catalog::Product {
                name: "Cast Iron Skillet".into(),
                sku: "SKILLET-1".into(),
                regular_price_cents: 10_000,
                tax_class: "standard".into(),
                shipping_class: "heavy".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let p_red = catalog::create_product(
            &mut cx,
            catalog::Product {
                name: "Recipe Booklet".into(),
                sku: "BOOK-1".into(),
                regular_price_cents: 2_000,
                tax_class: "reduced-rate".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let p_cross = catalog::create_product(
            &mut cx,
            catalog::Product {
                name: "Seasoning Oil".into(),
                sku: "OIL-1".into(),
                regular_price_cents: 1_500,
                ..Default::default()
            },
        )
        .unwrap();

        tags_attrs::set_product_tags(&mut cx, p_std.id, &[tag.id]).unwrap();
        tags_attrs::set_product_relations(&mut cx, p_std.id, "upsell", &[p_red.id]).unwrap();
        tags_attrs::set_product_relations(&mut cx, p_std.id, "cross_sell", &[p_cross.id]).unwrap();

        let mut settings = settings::load_settings(&mut cx);
        settings.taxes_enabled = true;
        settings::save_settings(&mut cx, &settings).unwrap();

        let mut session = cart::load_session(&mut cx, "multi_tax_sess").unwrap();
        session.customer.shipping.country = "US".into();
        cart::add_to_cart(&mut cx, &mut session, p_std.id, 0, 1).unwrap();
        cart::add_to_cart(&mut cx, &mut session, p_red.id, 0, 1).unwrap();
        let totals = cart::compute_cart_totals(&mut cx, &session, &settings).unwrap();
        // Tax: 10% of $100 ($10.00 = 1000) + 5% of $20 ($1.00 = 100) = 1100 cents!
        assert_eq!(totals.tax_total_cents, 1100);
        // Shipping flat rate ($5.00 default) + heavy surcharge ($15.00) = $20.00 (2000 cents)!
        assert_eq!(totals.shipping_total_cents, 2000);
        // Cross-sell surfaced in CartTotals!
        assert_eq!(totals.cross_sell_ids, vec![p_cross.id]);

        // 3. Variation CSV export & round-trip import
        let var_csv = "\
Type,SKU,Name,Published,Is featured?,Short description,Description,Sale price,Regular price,Categories,Stock,In stock?,Virtual,Downloadable,Download 1 name,Download 1 URL,Parent,Tags,Tax class,Shipping class,Upsells,Cross-sells,Attribute 1 name,Attribute 1 value(s),Attribute 2 name,Attribute 2 value(s)
variable,TEE-VAR,Studio Tee,1,0,Soft cotton,, ,30.00,Apparel,10,1,0,0,,, ,Organic,standard,,SKILLET-1,OIL-1,Size,\"S, L\",Color,Black
variation,TEE-VAR-S,Studio Tee - S,1,0,,,,28.00,,5,1,0,0,,,TEE-VAR,,,,,,Size,S,Color,Black
variation,TEE-VAR-L,Studio Tee - L,1,0,,,,32.00,,8,1,0,0,,,TEE-VAR,,,,,,Size,L,Color,Black
";
        let rep = csv_io::import_products_csv(&mut cx, var_csv, true).unwrap();
        assert_eq!(rep.created, 3);
        let parent = catalog::list_products(
            &mut cx,
            &catalog::ProductFilter {
                sku: Some("TEE-VAR".into()),
                ..Default::default()
            },
        )
        .unwrap()
        .products
        .into_iter()
        .next()
        .unwrap();
        assert_eq!(
            catalog::list_variations(&mut cx, parent.id).unwrap().len(),
            2
        );
        assert_eq!(
            tags_attrs::get_product_relations(&mut cx, parent.id, "upsell").unwrap(),
            vec![p_std.id]
        );
        let exported = String::from_utf8(csv_io::export_products_csv(&mut cx).unwrap()).unwrap();
        assert!(exported.contains("variation,TEE-VAR-S"));
        assert!(exported.contains("TEE-VAR"));
    }

    #[test]
    fn full_parity_rest_v3_extended_stripe_refunds_off_session_emails_cron_roles_cli_and_sitemap() {
        let mut cx = SqliteTestCtx::new();
        let plugin = WprsCommercePlugin;
        plugin.activate(&mut cx);
        plugin.load(&mut cx);

        let wc_route = cx.extensions_ref().find_rest_route("/wc/v3").unwrap();
        let front = cx.extensions_ref().frontend_routes[0].clone();
        let cli_cmd = cx.extensions_ref().find_cli_command("wc").unwrap();
        assert!(!cx.extensions_ref().cron_tasks.is_empty());

        // 1. /wc/v3/products/batch create
        let batch_resp = (wc_route.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "POST".into(),
                route: "/wc/v3/products/batch".into(),
                body: json!({
                    "create": [
                        {"name": "Batch Widget A", "sku": "B-A", "regular_price": "25.00", "manage_stock": true, "stock_quantity": 2},
                        {"name": "Batch Widget B", "sku": "B-B", "regular_price": "40.00"}
                    ]
                })
                .to_string()
                .into_bytes(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(batch_resp.status, 200);
        let batch_json: JsonValue = serde_json::from_slice(&batch_resp.body).unwrap();
        assert_eq!(batch_json["create"].as_array().unwrap().len(), 2);

        // 2. /wc/v3/customers CRUD + /data/countries + /data/currencies + /settings/general/<id>
        let cust_resp = (wc_route.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "POST".into(),
                route: "/wc/v3/customers".into(),
                body: json!({
                    "email": "ada@example.com",
                    "first_name": "Ada",
                    "last_name": "Lovelace",
                    "billing": {"city": "London", "country": "GB"}
                })
                .to_string()
                .into_bytes(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(cust_resp.status, 201);
        let cust_json: JsonValue = serde_json::from_slice(&cust_resp.body).unwrap();
        assert_eq!(cust_json["email"], "ada@example.com");

        let us_resp = (wc_route.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "GET".into(),
                route: "/wc/v3/data/countries/US".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(us_resp.status, 200);
        let us_json: JsonValue = serde_json::from_slice(&us_resp.body).unwrap();
        assert!(us_json["states"].as_array().unwrap().len() >= 50);

        let cur_resp = (wc_route.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "PUT".into(),
                route: "/wc/v3/settings/general/woocommerce_currency".into(),
                body: json!({"value": "EUR"}).to_string().into_bytes(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(cur_resp.status, 200);
        assert_eq!(settings::load_settings(&mut cx).currency, "EUR");

        // 3. Stripe refund API + HTML refund email + scheduled maintenance tasks
        let mut s = settings::load_settings(&mut cx);
        s.currency = "USD".into();
        s.stripe_enabled = true;
        s.stripe_secret_key = "sk_test_mock_key".into();
        s.stripe_webhook_secret = "whsec_mock".into();
        settings::save_settings(&mut cx, &s).unwrap();

        let p_id = batch_json["create"][0]["id"].as_i64().unwrap();
        let stripe_ord = orders::create_order_direct(
            &mut cx,
            cart::Address {
                first_name: "Ada".into(),
                last_name: "Lovelace".into(),
                email: "ada@example.com".into(),
                ..Default::default()
            },
            cart::Address::default(),
            "stripe",
            "processing",
            vec![(p_id, 0, 1)],
            "",
        )
        .unwrap();
        cx.host_db_execute(&format!(
            "UPDATE wp_wc_orders SET transaction_id = 'pi_orig_123' WHERE id = {}",
            stripe_ord.id
        ))
        .unwrap();
        let refund =
            orders::create_refund(&mut cx, stripe_ord.id, 1000, "Customer request", false).unwrap();
        assert_eq!(refund.transaction_id, "re_test_999");
        assert!(
            cx.webhook_posts
                .iter()
                .any(|(u, _, _)| u.contains("api.stripe.com/v1/refunds"))
        );
        // Verify HTML transactional emails sent
        assert!(
            cx.sent_emails
                .iter()
                .any(|(_, _, body)| body.contains("<!DOCTYPE html>"))
        );

        // Save Stripe customer & payment method and run scheduled maintenance tasks
        payments::upsert_customer_stripe_ids(
            &mut cx,
            &stripe_ord,
            Some("cus_ada_1"),
            Some("pm_card_visa"),
        )
        .unwrap();
        let cron_report = automation::run_scheduled_tasks(&mut cx).unwrap();
        assert!(cron_report.errors.is_empty());

        // 4. /wc/v3/reports/top_sellers & /system_status/tools/run_cron
        let top_resp = (wc_route.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "GET".into(),
                route: "/wc/v3/reports/top_sellers".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(top_resp.status, 200);
        let top_json: JsonValue = serde_json::from_slice(&top_resp.body).unwrap();
        assert!(!top_json.as_array().unwrap().is_empty());

        // 5. `wprs wp wc` CLI
        let status_out = (cli_cmd.handler)(&mut cx, &["status".into()], &HashMap::new()).unwrap();
        assert!(status_out.contains("store_name") && status_out.contains("sqlite"));
        let mut flags = HashMap::new();
        flags.insert("format".into(), "json".into());
        let prod_json_out =
            (cli_cmd.handler)(&mut cx, &["product".into(), "list".into()], &flags).unwrap();
        let parsed_prods: JsonValue = serde_json::from_str(&prod_json_out).unwrap();
        assert!(parsed_prods.as_array().unwrap().len() >= 2);

        // 6. XML Product Sitemap & blocks-editor.js
        let sm_resp = (front.handler)(
            &mut cx,
            &PluginFrontendRequest {
                method: "GET".into(),
                path: "/wp-sitemap-products-1.xml".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(sm_resp.status, 200);
        let sm_xml = String::from_utf8(sm_resp.body).unwrap();
        assert!(sm_xml.contains("<urlset"));
        assert!(sm_xml.contains("/product/batch-widget-a/"));

        let js_resp = (front.handler)(
            &mut cx,
            &PluginFrontendRequest {
                method: "GET".into(),
                path: "/wp-content/plugins/wprs-commerce/assets/blocks-editor.js".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(js_resp.status, 200);
        assert!(String::from_utf8_lossy(&js_resp.body).contains("woocommerce/product-grid"));

        // 7. Roles: shop_manager capability check
        cx.caps.clear();
        assert!(!roles::can_manage_commerce(&mut cx));
        cx.caps.insert(roles::CAP_MANAGE_WOOCOMMERCE.into());
        assert!(roles::can_manage_commerce(&mut cx));
    }

    #[test]
    fn complete_parity_galleries_sales_coupons_compound_tax_currencies_paypal_refunds_analytics_migrate_seo_account()
     {
        let mut cx = SqliteTestCtx::new();
        let plugin = WprsCommercePlugin;
        plugin.activate(&mut cx);
        plugin.load(&mut cx);

        // 1. Product Gallery + Scheduled Sale Dates
        let prod = catalog::create_product(
            &mut cx,
            catalog::Product {
                name: "Titanium Pour-Over".into(),
                sku: "TITAN-1".into(),
                regular_price_cents: 10_000,
                sale_price_cents: Some(8_000),
                date_on_sale_from: "2026-01-01 00:00:00".into(),
                date_on_sale_to: "2026-06-30 23:59:59".into(),
                image_url: "https://shop.wprs.dev/img/main.jpg".into(),
                gallery_urls: vec![
                    "https://shop.wprs.dev/img/side.jpg".into(),
                    "https://shop.wprs.dev/img/top.jpg".into(),
                ],
                manage_stock: true,
                stock_quantity: 20,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(prod.gallery_urls.len(), 2);
        assert!(prod.is_on_sale_at("2026-03-15 12:00:00"));
        assert_eq!(prod.active_price_cents_at("2026-03-15 12:00:00"), 8_000);
        assert!(!prod.is_on_sale_at("2026-08-01 12:00:00"));
        assert_eq!(prod.active_price_cents_at("2026-08-01 12:00:00"), 10_000);

        // 2. Advanced Coupon Restrictions (email wildcard, exclude_sale_items, per-user limit)
        let vip = coupons::create_coupon(
            &mut cx,
            coupons::Coupon {
                code: "VIPACME".into(),
                discount_type: coupons::DiscountType::Percent,
                amount: 2000, // 20%
                usage_limit_per_user: 1,
                email_restrictions: vec!["*@acme.com".into()],
                exclude_sale_items: true,
                ..Default::default()
            },
        )
        .unwrap();
        let line_full = coupons::CouponLineItem {
            product_id: prod.id,
            category_ids: Vec::new(),
            on_sale: false,
            line_subtotal_cents: 10_000,
            quantity: 1,
        };
        let line_sale = coupons::CouponLineItem {
            product_id: prod.id,
            category_ids: Vec::new(),
            on_sale: true,
            line_subtotal_cents: 8_000,
            quantity: 1,
        };
        // Non-matching email rejected
        assert!(
            coupons::validate_coupon_detailed(
                &mut cx,
                &vip,
                "stranger@other.com",
                std::slice::from_ref(&line_full),
                10_000,
                "2026-08-01 00:00:00"
            )
            .is_err()
        );
        // Sale-only item rejected when exclude_sale_items=true
        assert!(
            coupons::validate_coupon_detailed(
                &mut cx,
                &vip,
                "jane@acme.com",
                std::slice::from_ref(&line_sale),
                8_000,
                "2026-03-15 00:00:00"
            )
            .is_err()
        );
        // Eligible email & non-sale item -> 20% of 10_000 = 2_000
        assert_eq!(
            coupons::validate_coupon_detailed(
                &mut cx,
                &vip,
                "jane@acme.com",
                std::slice::from_ref(&line_full),
                10_000,
                "2026-08-01 00:00:00"
            )
            .unwrap(),
            2_000
        );
        // Record 1 use -> per-user limit now blocks 2nd use!
        coupons::record_coupon_usage_for_email(&mut cx, "VIPACME", "jane@acme.com", 1).unwrap();
        assert!(
            coupons::validate_coupon_detailed(
                &mut cx,
                &vip,
                "jane@acme.com",
                std::slice::from_ref(&line_full),
                10_000,
                "2026-08-01 00:00:00"
            )
            .is_err()
        );

        // 3. Compound Tax Math: 10% base tax + 5% compound tax on $100 = $10 + 5% of $110 ($5.50) = $15.50 (1550 cents)
        let r1 = tax_shipping::TaxRate {
            id: 1,
            country: "CA".into(),
            rate_bps: 1000,
            name: "GST".into(),
            priority: 1,
            compound: false,
            shipping_taxable: false,
            ..Default::default()
        };
        let r2 = tax_shipping::TaxRate {
            id: 2,
            country: "CA".into(),
            rate_bps: 500,
            name: "QST".into(),
            priority: 2,
            compound: true,
            shipping_taxable: false,
            ..Default::default()
        };
        let (total_tax, _) = tax_shipping::calculate_taxes(&[r1, r2], 10_000, 0, false);
        assert_eq!(total_tax, 1550);

        // 4. Multi-Currency Switcher & Conversion
        let mut settings = settings::load_settings(&mut cx);
        settings.multi_currency_enabled = true;
        settings.paypal_enabled = true;
        settings.paypal_client_id = "pp_cid".into();
        settings.paypal_client_secret = "pp_sec".into();
        settings.stripe_enabled = true;
        settings.stripe_embedded_checkout = true;
        settings.stripe_publishable_key = "pk_test_123".into();
        settings.stripe_secret_key = "sk_test_123".into();
        settings::save_settings(&mut cx, &settings).unwrap();

        let eur = currencies::resolve_active_currency(
            &mut cx,
            &[(currencies::CURRENCY_COOKIE.into(), "EUR".into())],
            None,
            &settings,
        );
        assert_eq!(eur.code, "EUR");
        assert_eq!(currencies::convert_cents(10_000, eur.rate_x10000), 9_200);
        assert!(currencies::format_in_currency(10_000, &eur, &settings).contains('€'));

        // 5. PayPal Orders v2 checkout + capture + refund AND Embedded Stripe PaymentIntent
        let pi = payments::create_stripe_payment_intent(
            &mut cx,
            10_000,
            "USD",
            "buyer@example.com",
            None,
            &settings,
        )
        .unwrap();
        assert_eq!(pi.client_secret, "pi_offsession_888_secret_xyz");

        let mut pp_sess = cart::load_session(&mut cx, "pp_sess").unwrap();
        cart::add_to_cart(&mut cx, &mut pp_sess, prod.id, 0, 2).unwrap();
        let pp_checkout = orders::place_order_from_cart(
            &mut cx,
            &mut pp_sess,
            orders::CheckoutInput {
                billing: cart::Address {
                    first_name: "Alan".into(),
                    last_name: "Turing".into(),
                    email: "alan@bletchley.test".into(),
                    ..Default::default()
                },
                shipping: None,
                payment_method: "paypal".into(),
                shipping_method: None,
                customer_note: String::new(),
                created_via: "checkout".into(),
                stripe_payment_intent_id: None,
            },
        )
        .unwrap();
        assert!(pp_checkout.redirect_url.contains("paypal.com/checkoutnow"));
        let captured =
            payments::capture_paypal_order(&mut cx, pp_checkout.order.id, "PP-ORDER-1", &settings)
                .unwrap();
        assert_eq!(captured.status, "processing");
        assert_eq!(captured.transaction_id, "PP-CAP-777");

        // 6. Per-Line Itemized Refund (refund 1 of 2 qty -> restocks exactly 1 unit + calls PayPal refund!)
        let stock_before_refund = catalog::get_product(&mut cx, prod.id)
            .unwrap()
            .unwrap()
            .stock_quantity;
        let item = &captured.items[0];
        let itemized = orders::create_itemized_refund(
            &mut cx,
            captured.id,
            vec![orders::RefundLineItem {
                order_item_id: item.id,
                product_id: item.product_id,
                variation_id: item.variation_id,
                quantity: 1,
                refund_total_cents: item.unit_price_cents,
                refund_tax_cents: 0,
            }],
            None,
            "Partial return",
            true,
        )
        .unwrap();
        assert_eq!(itemized.transaction_id, "PP-REFUND-555");
        assert_eq!(itemized.line_items.len(), 1);
        assert_eq!(
            catalog::get_product(&mut cx, prod.id)
                .unwrap()
                .unwrap()
                .stock_quantity,
            stock_before_refund + 1
        );

        // Admin manual order line item add + remove + details edit
        let after_add =
            orders::add_order_line_item(&mut cx, captured.id, prod.id, 0, 1, Some(5_000)).unwrap();
        assert_eq!(after_add.items.len(), 2);
        let added_item_id = after_add.items[1].id;
        let after_rem =
            orders::remove_order_line_item(&mut cx, captured.id, added_item_id).unwrap();
        assert_eq!(after_rem.items.len(), 1);

        // 7. Analytics Dashboard, SVG Chart & CSV Exports
        let dash = analytics::compute_analytics(&mut cx, None, None).unwrap();
        assert!(dash.total_orders >= 1);
        assert!(!dash.top_products.is_empty());
        let svg = analytics::render_revenue_chart_svg(&dash.daily, &settings);
        assert!(svg.contains("<svg"));
        let csv_orders =
            String::from_utf8(analytics::export_orders_report_csv(&mut cx, None, None).unwrap())
                .unwrap();
        assert!(csv_orders.contains("alan@bletchley.test"));

        // 8. One-Click PHP WooCommerce Migrator (synthetic legacy wp_posts/wp_postmeta)
        cx.host_db_execute(
            "CREATE TABLE IF NOT EXISTS wp_posts (ID INTEGER PRIMARY KEY, post_title TEXT, post_name TEXT, post_content TEXT, post_excerpt TEXT, post_status TEXT, post_type TEXT, post_parent INTEGER DEFAULT 0, menu_order INTEGER DEFAULT 0, post_date TEXT DEFAULT '', post_date_gmt TEXT DEFAULT '', post_modified TEXT DEFAULT '', guid TEXT DEFAULT '')",
        ).unwrap();
        cx.host_db_execute(
            "CREATE TABLE IF NOT EXISTS wp_postmeta (meta_id INTEGER PRIMARY KEY, post_id INTEGER, meta_key TEXT, meta_value TEXT)",
        ).unwrap();
        cx.host_db_execute(
            "CREATE TABLE IF NOT EXISTS wp_terms (term_id INTEGER PRIMARY KEY, name TEXT, slug TEXT)",
        ).unwrap();
        cx.host_db_execute(
            "CREATE TABLE IF NOT EXISTS wp_term_taxonomy (term_taxonomy_id INTEGER PRIMARY KEY, term_id INTEGER, taxonomy TEXT, description TEXT DEFAULT '', parent INTEGER DEFAULT 0)",
        ).unwrap();
        cx.host_db_execute(
            "CREATE TABLE IF NOT EXISTS wp_term_relationships (object_id INTEGER, term_taxonomy_id INTEGER)",
        ).unwrap();
        cx.host_db_execute(
            "INSERT INTO wp_posts (ID, post_title, post_name, post_content, post_excerpt, post_status, post_type) VALUES (501, 'Legacy French Press', 'legacy-french-press', 'Classic glass press', 'Brew rich coffee', 'publish', 'product')",
        ).unwrap();
        cx.host_db_execute(
            "INSERT INTO wp_postmeta (post_id, meta_key, meta_value) VALUES (501, '_sku', 'LEG-FP-1'), (501, '_regular_price', '42.50'), (501, '_stock', '7'), (501, '_manage_stock', 'yes')",
        ).unwrap();
        let dry = migrate::migrate_from_php_woocommerce(&mut cx, true).unwrap();
        assert!(dry.dry_run);
        assert_eq!(dry.products_imported, 1);
        let live = migrate::migrate_from_php_woocommerce(&mut cx, false).unwrap();
        assert_eq!(live.products_imported, 1);
        // Re-running is idempotent (skips already-imported SKU)
        let rerun = migrate::migrate_from_php_woocommerce(&mut cx, false).unwrap();
        assert_eq!(rerun.products_imported, 0);

        // 9. SEO JSON-LD & My Account Self-Service Portal
        let json_ld =
            seo::render_product_json_ld(&prod, &[], &[], &settings, "https://shop.wprs.dev");
        assert!(json_ld.contains("application/ld+json"));
        assert!(json_ld.contains("Titanium Pour-Over"));
        assert!(json_ld.contains("BreadcrumbList"));

        let acct_html = my_account::render_my_account_portal(&mut cx, None, None, &settings);
        assert!(acct_html.contains("Addresses"));
        assert!(acct_html.contains("Payment Methods"));
        assert!(acct_html.contains("Account Details"));
    }

    #[test]
    fn full_parity_hooks_custom_gateway_scheduler_and_product_types() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Arc, Mutex};

        struct CustomVaultGateway {
            refund_calls: Arc<AtomicUsize>,
        }

        impl hooks::PaymentGatewayProvider for CustomVaultGateway {
            fn id(&self) -> &str {
                "vault_pay"
            }
            fn title(&self, _settings: &settings::CommerceSettings) -> String {
                "VaultPay Direct".into()
            }
            fn description(&self, _settings: &settings::CommerceSettings) -> String {
                "Instant custom Rust gateway".into()
            }
            fn is_enabled(&self, _settings: &settings::CommerceSettings) -> bool {
                true
            }
            fn supports(&self) -> Vec<String> {
                vec!["products".into(), "refunds".into()]
            }
            fn process_payment(
                &self,
                order: &orders::Order,
                _settings: &settings::CommerceSettings,
            ) -> Result<hooks::CustomPaymentResult, String> {
                Ok(hooks::CustomPaymentResult {
                    next_status: "processing".into(),
                    transaction_id: format!("vault_tx_{}", order.id),
                    redirect_url: None,
                    note: "Captured via VaultPay Direct".into(),
                    paid: true,
                })
            }
            fn process_refund(
                &self,
                order: &orders::Order,
                amount_cents: i64,
                _reason: &str,
                _settings: &settings::CommerceSettings,
            ) -> Result<String, String> {
                self.refund_calls.fetch_add(1, Ordering::SeqCst);
                Ok(format!("vault_rf_{}_{}", order.id, amount_cents))
            }
        }

        let mut cx = SqliteTestCtx::new();
        WprsCommercePlugin.activate(&mut cx);
        WprsCommercePlugin.load(&mut cx);

        // 1. Custom PaymentGatewayProvider + woocommerce_* order/status/refund hooks
        let refund_calls = Arc::new(AtomicUsize::new(0));
        hooks::register_payment_gateway(
            &cx,
            Arc::new(CustomVaultGateway {
                refund_calls: Arc::clone(&refund_calls),
            }),
        );
        assert!(hooks::find_custom_payment_gateway(&cx, "vault_pay").is_some());

        let new_orders: Arc<Mutex<Vec<i64>>> = Arc::new(Mutex::new(Vec::new()));
        let status_changes: Arc<Mutex<Vec<(i64, String, String)>>> =
            Arc::new(Mutex::new(Vec::new()));
        let refunded_events: Arc<Mutex<Vec<(i64, i64, i64)>>> = Arc::new(Mutex::new(Vec::new()));

        {
            let log = Arc::clone(&new_orders);
            wprs_sdk::hooks::add_action_with_args(
                &mut cx,
                hooks::ACTION_NEW_ORDER,
                10,
                1,
                move |_cx: &mut SqliteTestCtx, args: &[PhpValue]| {
                    if let Some(PhpValue::Int(oid)) = args.first() {
                        log.lock().unwrap().push(*oid);
                    }
                },
            );
        }
        {
            let log = Arc::clone(&status_changes);
            wprs_sdk::hooks::add_action_with_args(
                &mut cx,
                hooks::ACTION_ORDER_STATUS_CHANGED,
                10,
                3,
                move |_cx: &mut SqliteTestCtx, args: &[PhpValue]| {
                    let oid = match args.first() {
                        Some(PhpValue::Int(n)) => *n,
                        _ => 0,
                    };
                    let old_s = match args.get(1) {
                        Some(PhpValue::String(b)) => String::from_utf8_lossy(b).into_owned(),
                        _ => String::new(),
                    };
                    let new_s = match args.get(2) {
                        Some(PhpValue::String(b)) => String::from_utf8_lossy(b).into_owned(),
                        _ => String::new(),
                    };
                    log.lock().unwrap().push((oid, old_s, new_s));
                },
            );
        }
        {
            let log = Arc::clone(&refunded_events);
            wprs_sdk::hooks::add_action_with_args(
                &mut cx,
                hooks::ACTION_ORDER_REFUNDED,
                10,
                3,
                move |_cx: &mut SqliteTestCtx, args: &[PhpValue]| {
                    let oid = match args.first() {
                        Some(PhpValue::Int(n)) => *n,
                        _ => 0,
                    };
                    let rid = match args.get(1) {
                        Some(PhpValue::Int(n)) => *n,
                        _ => 0,
                    };
                    let amt = match args.get(2) {
                        Some(PhpValue::Int(n)) => *n,
                        _ => 0,
                    };
                    log.lock().unwrap().push((oid, rid, amt));
                },
            );
        }

        let base_prod = catalog::create_product(
            &mut cx,
            catalog::Product {
                name: "Vault Core Widget".into(),
                sku: "VAULT-1".into(),
                regular_price_cents: 5_000,
                manage_stock: true,
                stock_quantity: 10,
                ..Default::default()
            },
        )
        .unwrap();

        let mut sess = cart::load_session(&mut cx, "vault_checkout_sess").unwrap();
        cart::add_to_cart(&mut cx, &mut sess, base_prod.id, 0, 2).unwrap();
        let placed = orders::place_order_from_cart(
            &mut cx,
            &mut sess,
            orders::CheckoutInput {
                billing: cart::Address {
                    first_name: "Katherine".into(),
                    last_name: "Johnson".into(),
                    email: "katherine@nasa.test".into(),
                    country: "US".into(),
                    ..Default::default()
                },
                shipping: None,
                payment_method: "vault_pay".into(),
                shipping_method: None,
                customer_note: String::new(),
                created_via: "checkout".into(),
                stripe_payment_intent_id: None,
            },
        )
        .unwrap();
        assert_eq!(placed.order.status, "processing");
        assert_eq!(
            placed.order.transaction_id,
            format!("vault_tx_{}", placed.order.id)
        );
        assert!(new_orders.lock().unwrap().contains(&placed.order.id));

        let completed = orders::update_order_status(
            &mut cx,
            placed.order.id,
            "completed",
            Some("Dispatched"),
            "admin",
        )
        .unwrap();
        assert_eq!(completed.status, "completed");
        assert!(
            status_changes
                .lock()
                .unwrap()
                .iter()
                .any(|(id, old_s, new_s)| {
                    *id == placed.order.id && old_s == "processing" && new_s == "completed"
                })
        );

        let refund =
            orders::create_refund(&mut cx, placed.order.id, 2_500, "Partial credit", false)
                .unwrap();
        assert_eq!(refund_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            refund.transaction_id,
            format!("vault_rf_{}_2500", placed.order.id)
        );
        assert!(
            refunded_events
                .lock()
                .unwrap()
                .iter()
                .any(|(oid, rid, amt)| *oid == placed.order.id
                    && *rid == refund.id
                    && *amt == 2_500)
        );

        // 2. Action Scheduler: enqueue, recurring, run_due_actions, backoff on failure, retry, cancel, counts
        let custom_job_runs = Arc::new(AtomicUsize::new(0));
        {
            let ctr = Arc::clone(&custom_job_runs);
            wprs_sdk::hooks::add_action_dynamic(
                &mut cx,
                "wprs_custom_sync_hook",
                10,
                1,
                move |_cx: &mut SqliteTestCtx, _args: &[PhpValue]| {
                    ctr.fetch_add(1, Ordering::SeqCst);
                },
            );
        }

        let now = cx.now;
        let one_off_id = scheduler::enqueue_action(
            &mut cx,
            "wprs_custom_sync_hook",
            &json!({"batch": 1}),
            "sync",
            now,
            3,
            0,
        )
        .unwrap();
        let rec_id = scheduler::schedule_recurring_action(
            &mut cx,
            "wprs_custom_sync_hook",
            &json!({"recurring": true}),
            "sync",
            60,
        )
        .unwrap();
        let fail_id = scheduler::enqueue_action(
            &mut cx,
            scheduler::HOOK_DELIVER_WEBHOOK_ASYNC,
            &json!({}), // Missing webhook_id -> deterministic failure
            "webhooks",
            now,
            2,
            0,
        )
        .unwrap();
        let cancel_id = scheduler::enqueue_action(
            &mut cx,
            "wprs_custom_sync_hook",
            &json!({"cancel_me": true}),
            "sync",
            now + 3600,
            3,
            0,
        )
        .unwrap();

        // First tick: one-off completes, failing action backs off (rescheduled to pending in future)
        let rep1 = scheduler::run_due_actions(&mut cx, 20).unwrap();
        assert_eq!(rep1.completed, 1);
        assert_eq!(rep1.rescheduled, 1);
        assert_eq!(rep1.failed, 0);
        assert_eq!(custom_job_runs.load(Ordering::SeqCst), 1);
        assert_eq!(
            scheduler::get_action(&mut cx, one_off_id)
                .unwrap()
                .unwrap()
                .status,
            scheduler::STATUS_COMPLETE
        );
        let after_fail1 = scheduler::get_action(&mut cx, fail_id).unwrap().unwrap();
        assert_eq!(after_fail1.status, scheduler::STATUS_PENDING);
        assert_eq!(after_fail1.attempts, 1);
        assert!(after_fail1.scheduled_at > cx.now);
        assert!(!after_fail1.last_error.is_empty());

        // Advance time past both recurring (60s) and backoff retry -> recurring completes+reschedules, fail_id exhausts max_attempts -> failed
        cx.now = after_fail1.scheduled_at + 10;
        let rep2 = scheduler::run_due_actions(&mut cx, 20).unwrap();
        assert_eq!(rep2.completed, 1);
        assert_eq!(rep2.rescheduled, 1);
        assert_eq!(rep2.failed, 1);
        assert_eq!(custom_job_runs.load(Ordering::SeqCst), 2);
        assert_eq!(
            scheduler::get_action(&mut cx, rec_id)
                .unwrap()
                .unwrap()
                .status,
            scheduler::STATUS_COMPLETE
        );
        let after_fail2 = scheduler::get_action(&mut cx, fail_id).unwrap().unwrap();
        assert_eq!(after_fail2.status, scheduler::STATUS_FAILED);
        assert_eq!(after_fail2.attempts, 2);

        // Retry failed action and cancel future action
        assert!(scheduler::retry_action(&mut cx, fail_id).unwrap());
        let retried = scheduler::get_action(&mut cx, fail_id).unwrap().unwrap();
        assert_eq!(retried.status, scheduler::STATUS_PENDING);
        assert_eq!(retried.attempts, 0);

        assert!(scheduler::cancel_action(&mut cx, cancel_id).unwrap());
        assert_eq!(
            scheduler::get_action(&mut cx, cancel_id)
                .unwrap()
                .unwrap()
                .status,
            scheduler::STATUS_CANCELED
        );

        let counts = scheduler::count_actions_by_status(&mut cx).unwrap();
        assert!(counts.complete >= 2);
        assert!(counts.pending >= 2); // retried fail_id + next recurring occurrence
        assert!(counts.canceled >= 1);
        assert_eq!(
            counts.total,
            counts.pending + counts.in_progress + counts.complete + counts.failed + counts.canceled
        );

        // 3. Grouped Product, External/Affiliate Product, Variation Matrix, Duplicate, Quick Edit
        let child_a = catalog::create_product(
            &mut cx,
            catalog::Product {
                name: "Bundle Lamp".into(),
                sku: "GRP-A".into(),
                regular_price_cents: 3_000,
                ..Default::default()
            },
        )
        .unwrap();
        let child_b = catalog::create_product(
            &mut cx,
            catalog::Product {
                name: "Bundle Bulb".into(),
                sku: "GRP-B".into(),
                regular_price_cents: 1_200,
                ..Default::default()
            },
        )
        .unwrap();
        let grouped = catalog::create_product(
            &mut cx,
            catalog::Product {
                name: "Desk Lighting Set".into(),
                product_type: catalog::ProductType::Grouped,
                grouped_ids: vec![child_a.id, child_b.id],
                ..Default::default()
            },
        )
        .unwrap();
        let children = catalog::list_grouped_children(&mut cx, &grouped).unwrap();
        assert_eq!(children.len(), 2);
        assert_eq!(children[0].id, child_a.id);
        assert_eq!(children[1].id, child_b.id);

        let fe = cx.extensions_ref().frontend_routes[0].clone();
        let grp_get = (fe.handler)(
            &mut cx,
            &PluginFrontendRequest {
                method: "GET".into(),
                path: format!("/product/{}/", grouped.slug),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(grp_get.status, 200);
        let grp_html = String::from_utf8_lossy(&grp_get.body);
        assert!(grp_html.contains("Bundle Lamp"));
        assert!(grp_html.contains("Bundle Bulb"));
        assert!(grp_html.contains("quantity[") || grp_html.contains("grouped_qty["));

        let mut grp_post_data = PhpArray::new();
        grp_post_data.insert(
            Key::from_bytes(b"wpc_action".to_vec()),
            PhpValue::String(b"add_to_cart".to_vec()),
        );
        grp_post_data.insert(
            Key::from_bytes(format!("grouped_qty[{}]", child_a.id).into_bytes()),
            PhpValue::String(b"2".to_vec()),
        );
        grp_post_data.insert(
            Key::from_bytes(format!("grouped_qty[{}]", child_b.id).into_bytes()),
            PhpValue::String(b"1".to_vec()),
        );
        let grp_sess_key = cart::generate_signed_session_key(&mut cx);
        let grp_post = (fe.handler)(
            &mut cx,
            &PluginFrontendRequest {
                method: "POST".into(),
                path: format!("/product/{}/", grouped.slug),
                cookies: vec![("wprs_commerce_session".into(), grp_sess_key.clone())],
                post: grp_post_data,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(matches!(grp_post.status, 200 | 302 | 303));
        let grp_sess = cart::load_session(&mut cx, &grp_sess_key).unwrap();
        assert_eq!(grp_sess.items.len(), 2);
        assert!(
            grp_sess
                .items
                .iter()
                .any(|i| i.product_id == child_a.id && i.quantity == 2)
        );
        assert!(
            grp_sess
                .items
                .iter()
                .any(|i| i.product_id == child_b.id && i.quantity == 1)
        );

        let ext_prod = catalog::create_product(
            &mut cx,
            catalog::Product {
                name: "Partner Studio Mic".into(),
                product_type: catalog::ProductType::External,
                regular_price_cents: 19_900,
                external_url: "https://partner.example.com/studio-mic".into(),
                button_text: "Buy on Partner".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let shop_resp = (fe.handler)(
            &mut cx,
            &PluginFrontendRequest {
                method: "GET".into(),
                path: "/shop/".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(shop_resp.status, 200);
        let shop_html = String::from_utf8_lossy(&shop_resp.body);
        assert!(shop_html.contains("Buy on Partner"));
        assert!(shop_html.contains("https://partner.example.com/studio-mic"));

        let ext_single = (fe.handler)(
            &mut cx,
            &PluginFrontendRequest {
                method: "GET".into(),
                path: format!("/product/{}/", ext_prod.slug),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(ext_single.status, 200);
        let ext_html = String::from_utf8_lossy(&ext_single.body);
        assert!(ext_html.contains("Buy on Partner"));
        assert!(ext_html.contains("https://partner.example.com/studio-mic"));

        // Cartesian variation matrix generation, duplication, and quick edit
        let var_parent = catalog::create_product(
            &mut cx,
            catalog::Product {
                name: "Matrix Hoodie".into(),
                sku: "HOODIE".into(),
                product_type: catalog::ProductType::Variable,
                regular_price_cents: 6_500,
                attributes: vec![
                    catalog::ProductAttribute {
                        name: "Color".into(),
                        options: vec!["Red".into(), "Blue".into()],
                        visible: true,
                        variation: true,
                    },
                    catalog::ProductAttribute {
                        name: "Size".into(),
                        options: vec!["S".into(), "M".into(), "L".into()],
                        visible: true,
                        variation: true,
                    },
                ],
                ..Default::default()
            },
        )
        .unwrap();
        let generated =
            catalog::generate_variations_from_attributes(&mut cx, var_parent.id, 6_500).unwrap();
        assert_eq!(generated.len(), 6);
        assert!(generated.iter().any(|v| v.sku == "HOODIE-RED-S"));
        // Re-running skips already-generated combinations
        let generated_again =
            catalog::generate_variations_from_attributes(&mut cx, var_parent.id, 6_500).unwrap();
        assert!(generated_again.is_empty());

        let dup = catalog::duplicate_product(&mut cx, var_parent.id).unwrap();
        assert_eq!(dup.status, "draft");
        assert!(dup.name.contains("(Copy)"));
        assert!(dup.sku.is_empty());
        assert_eq!(catalog::list_variations(&mut cx, dup.id).unwrap().len(), 6);

        let patched = catalog::quick_update_product(
            &mut cx,
            dup.id,
            &catalog::ProductQuickPatch {
                status: Some("publish".into()),
                regular_price_cents: Some(7_200),
                featured: Some(true),
                shipping_class: Some("heavy".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(patched.status, "publish");
        assert_eq!(patched.regular_price_cents, 7_200);
        assert!(patched.featured);
        assert_eq!(patched.shipping_class, "heavy");

        // 4. Shipping Formulas + Per-Shipping-Class Cost + tax_based_on="billing" + prices_include_tax=true
        assert_eq!(
            tax_shipping::evaluate_shipping_formula("10 + [qty] * 2", 3, 10_000, "USD").unwrap(),
            1_600
        );
        assert_eq!(
            tax_shipping::evaluate_shipping_formula(
                r#"[fee percent="10" min_fee="5"]"#,
                1,
                2_000,
                "USD"
            )
            .unwrap(),
            500
        );
        assert_eq!(
            tax_shipping::evaluate_shipping_formula(
                r#"[fee percent="10" min_fee="5"]"#,
                1,
                10_000,
                "USD"
            )
            .unwrap(),
            1_000
        );

        let mut st = settings::load_settings(&mut cx);
        st.taxes_enabled = true;
        st.shipping_enabled = true;
        st.tax_based_on = "billing".into();
        st.prices_include_tax = true;
        settings::save_settings(&mut cx, &st).unwrap();

        // 10% tax in CA (billing) vs 0% in TX (shipping)
        tax_shipping::create_tax_rate(
            &mut cx,
            tax_shipping::TaxRate {
                country: "US".into(),
                state: "CA".into(),
                rate_bps: 1000,
                name: "CA VAT".into(),
                priority: 1,
                shipping_taxable: false,
                ..Default::default()
            },
        )
        .unwrap();

        let tx_zone = tax_shipping::create_shipping_zone(
            &mut cx,
            tax_shipping::ShippingZone {
                name: "Texas Freight".into(),
                countries: vec!["US".into()],
                states: vec!["TX".into()],
                sort_order: 0,
                ..Default::default()
            },
        )
        .unwrap();
        let flat_formula = tax_shipping::create_shipping_method(
            &mut cx,
            tax_shipping::ShippingMethod {
                zone_id: tx_zone.id,
                method_type: "flat_rate".into(),
                title: "Formula Freight".into(),
                cost_cents: 0,
                cost_formula: "10 + [qty] * 2".into(),
                class_costs: HashMap::from([("heavy".into(), "5 * [qty]".into())]),
                taxable: false,
                enabled: true,
                ..Default::default()
            },
        )
        .unwrap();
        let fee_method = tax_shipping::create_shipping_method(
            &mut cx,
            tax_shipping::ShippingMethod {
                zone_id: tx_zone.id,
                method_type: "flat_rate".into(),
                title: "Percent Handling".into(),
                cost_cents: 0,
                cost_formula: r#"[fee percent="10" min_fee="5"]"#.into(),
                taxable: false,
                enabled: true,
                ..Default::default()
            },
        )
        .unwrap();

        let heavy_prod = catalog::create_product(
            &mut cx,
            catalog::Product {
                name: "Cast Iron Anvil".into(),
                sku: "ANVIL-1".into(),
                regular_price_cents: 11_000, // $110.00 tax-inclusive
                shipping_class: "heavy".into(),
                ..Default::default()
            },
        )
        .unwrap();

        let mut ship_sess = cart::load_session(&mut cx, "formula_tax_sess").unwrap();
        cart::add_to_cart(&mut cx, &mut ship_sess, heavy_prod.id, 0, 2).unwrap();
        ship_sess.customer.billing.country = "US".into();
        ship_sess.customer.billing.state = "CA".into();
        ship_sess.customer.shipping.country = "US".into();
        ship_sess.customer.shipping.state = "TX".into();
        ship_sess.chosen_shipping_method = format!("flat_rate:{}", flat_formula.id);
        cart::save_session(&mut cx, &mut ship_sess).unwrap();

        let totals = cart::compute_cart_totals(&mut cx, &ship_sess, &st).unwrap();
        // Base formula: 10 + 2*2 = $14.00 (1400) + heavy class: 5*2 = $10.00 (1000) => $24.00 (2400)
        assert_eq!(totals.shipping_total_cents, 2_400);
        // Second shipping option uses [fee percent="10" min_fee="5"] on $220.00 => $22.00 (2200)
        let fee_opt = totals
            .shipping_rates
            .iter()
            .find(|r| r.id == format!("flat_rate:{}", fee_method.id))
            .unwrap();
        assert_eq!(fee_opt.cost_cents, 2_200);
        // Tax based on billing CA (10%) extracted inclusively from $220.00 => $20.00 (2000)
        assert!(totals.prices_include_tax);
        assert_eq!(totals.tax_total_cents, 2_000);
        // Prices include tax -> total is subtotal (22_000) + shipping (2_400) = 24_400
        assert_eq!(totals.total_cents, 24_400);
    }

    #[test]
    fn full_parity_wc_v3_and_store_v1_complete_endpoint_matrix() {
        let mut cx = SqliteTestCtx::new();
        WprsCommercePlugin.activate(&mut cx);
        WprsCommercePlugin.load(&mut cx);

        let rw = webhooks::create_api_key(&mut cx, 1, "Matrix RW", "read_write").unwrap();
        let rw_auth = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD
                .encode(format!("{}:{}", rw.consumer_key, rw.consumer_secret))
        );
        let auth_hdr = vec![("authorization".into(), rw_auth)];

        // Configure webhook secrets for Square & BTCPay
        let mut st = settings::load_settings(&mut cx);
        st.square_enabled = true;
        st.square_webhook_signature_key = "sq_sig_key_test".into();
        st.btcpay_enabled = true;
        st.btcpay_webhook_secret = "btc_wh_secret_test".into();
        settings::save_settings(&mut cx, &st).unwrap();

        // Seed baseline data for reports, refunds, reviews, store endpoints
        let cat = catalog::create_category(
            &mut cx,
            catalog::ProductCategory {
                name: "Coffee Gear".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let tag = tags_attrs::create_tag(
            &mut cx,
            tags_attrs::ProductTag {
                name: "Espresso".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let attr = tags_attrs::create_attribute(
            &mut cx,
            tags_attrs::GlobalAttribute {
                name: "Finish".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let _term = tags_attrs::create_attribute_term(
            &mut cx,
            tags_attrs::AttributeTerm {
                attribute_id: attr.id,
                name: "Matte Black".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let prod = catalog::create_product(
            &mut cx,
            catalog::Product {
                name: "Precision Grinder".into(),
                sku: "GRIND-1".into(),
                product_type: catalog::ProductType::Variable,
                regular_price_cents: 15_000,
                category_ids: vec![cat.id],
                attributes: vec![
                    catalog::ProductAttribute {
                        name: "Voltage".into(),
                        options: vec!["110V".into(), "220V".into()],
                        visible: true,
                        variation: true,
                    },
                    catalog::ProductAttribute {
                        name: "Finish".into(),
                        options: vec!["Matte Black".into(), "Silver".into()],
                        visible: true,
                        variation: true,
                    },
                ],
                ..Default::default()
            },
        )
        .unwrap();
        tags_attrs::set_product_tags(&mut cx, prod.id, &[tag.id]).unwrap();
        catalog::create_review(
            &mut cx,
            catalog::ProductReview {
                product_id: prod.id,
                reviewer_name: "Barista".into(),
                reviewer_email: "barista@example.com".into(),
                rating: 5,
                review_text: "Uniform grind size.".into(),
                status: "approved".into(),
                ..Default::default()
            },
        )
        .unwrap();

        let mut ord_sess = cart::load_session(&mut cx, "matrix_order_sess").unwrap();
        cart::add_to_cart(&mut cx, &mut ord_sess, prod.id, 0, 1).unwrap();
        let placed = orders::place_order_from_cart(
            &mut cx,
            &mut ord_sess,
            orders::CheckoutInput {
                billing: cart::Address {
                    first_name: "Linus".into(),
                    last_name: "Torvalds".into(),
                    email: "linus@kernel.test".into(),
                    country: "US".into(),
                    ..Default::default()
                },
                shipping: None,
                payment_method: "bacs".into(),
                shipping_method: None,
                customer_note: String::new(),
                created_via: "checkout".into(),
                stripe_payment_intent_id: None,
            },
        )
        .unwrap();
        orders::create_refund(&mut cx, placed.order.id, 1_500, "Goodwill credit", false).unwrap();

        // Separate orders for Square and BTCPay webhook confirmation
        let mut sq_sess = cart::load_session(&mut cx, "sq_wh_sess").unwrap();
        cart::add_to_cart(&mut cx, &mut sq_sess, prod.id, 0, 1).unwrap();
        let sq_order = orders::place_order_from_cart(
            &mut cx,
            &mut sq_sess,
            orders::CheckoutInput {
                billing: cart::Address {
                    first_name: "Sq".into(),
                    last_name: "Buyer".into(),
                    email: "sq@example.com".into(),
                    country: "US".into(),
                    ..Default::default()
                },
                payment_method: "bacs".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .order;

        let mut btc_sess = cart::load_session(&mut cx, "btc_wh_sess").unwrap();
        cart::add_to_cart(&mut cx, &mut btc_sess, prod.id, 0, 1).unwrap();
        let btc_order = orders::place_order_from_cart(
            &mut cx,
            &mut btc_sess,
            orders::CheckoutInput {
                billing: cart::Address {
                    first_name: "Satoshi".into(),
                    last_name: "N".into(),
                    email: "btc@example.com".into(),
                    country: "US".into(),
                    ..Default::default()
                },
                payment_method: "bacs".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .order;

        let v3 = cx.extensions_ref().find_rest_route("/wc/v3/data").unwrap();
        let store = cx
            .extensions_ref()
            .find_rest_route("/wc/store/v1/products")
            .unwrap();

        let v3_req = |cx: &mut SqliteTestCtx,
                      method: &str,
                      route: &str,
                      body: Option<JsonValue>,
                      extra_headers: Vec<(String, String)>| {
            let mut headers = auth_hdr.clone();
            headers.extend(extra_headers);
            (v3.handler)(
                cx,
                &PluginRestRequest {
                    method: method.into(),
                    route: route.into(),
                    headers,
                    body: body.map(|v| v.to_string().into_bytes()).unwrap_or_default(),
                    ..Default::default()
                },
            )
            .unwrap()
        };

        // --- /wc/v3/data* ---
        let r = v3_req(&mut cx, "GET", "/wc/v3/data", None, vec![]);
        assert_eq!(r.status, 200);
        let data_idx: JsonValue = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(data_idx.as_array().unwrap().len(), 3);

        let r = v3_req(&mut cx, "GET", "/wc/v3/data/countries", None, vec![]);
        assert_eq!(r.status, 200);
        let countries: JsonValue = serde_json::from_slice(&r.body).unwrap();
        assert!(countries.as_array().unwrap().len() >= 245);

        let r = v3_req(&mut cx, "GET", "/wc/v3/data/countries/AU", None, vec![]);
        assert_eq!(r.status, 200);
        let au: JsonValue = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(au["code"], "AU");
        assert_eq!(au["states"].as_array().unwrap().len(), 8);

        let r = v3_req(&mut cx, "GET", "/wc/v3/data/continents", None, vec![]);
        assert_eq!(r.status, 200);
        let continents: JsonValue = serde_json::from_slice(&r.body).unwrap();
        assert!(continents.as_array().unwrap().len() >= 7);

        // --- /wc/v3/reports & all 5 reports/*/totals ---
        let r = v3_req(&mut cx, "GET", "/wc/v3/reports", None, vec![]);
        assert_eq!(r.status, 200);
        assert!(
            !serde_json::from_slice::<JsonValue>(&r.body)
                .unwrap()
                .as_array()
                .unwrap()
                .is_empty()
        );

        for sub in ["orders", "products", "customers", "coupons", "reviews"] {
            let route = format!("/wc/v3/reports/{sub}/totals");
            let r = v3_req(&mut cx, "GET", &route, None, vec![]);
            assert_eq!(r.status, 200, "failed {route}");
            let arr: JsonValue = serde_json::from_slice(&r.body).unwrap();
            assert!(!arr.as_array().unwrap().is_empty(), "empty {route}");
        }

        // --- /wc/v3/refunds & /wc/v3/shipping_methods ---
        let r = v3_req(&mut cx, "GET", "/wc/v3/refunds", None, vec![]);
        assert_eq!(r.status, 200);
        assert!(
            !serde_json::from_slice::<JsonValue>(&r.body)
                .unwrap()
                .as_array()
                .unwrap()
                .is_empty()
        );

        let r = v3_req(&mut cx, "GET", "/wc/v3/shipping_methods", None, vec![]);
        assert_eq!(r.status, 200);
        let sm_types: JsonValue = serde_json::from_slice(&r.body).unwrap();
        assert!(sm_types.as_array().unwrap().len() >= 3);

        // --- /wc/v3/settings/groups & /wc/v3/settings/tax/woocommerce_tax_based_on ---
        let r = v3_req(&mut cx, "GET", "/wc/v3/settings/groups", None, vec![]);
        assert_eq!(r.status, 200);
        assert!(
            serde_json::from_slice::<JsonValue>(&r.body)
                .unwrap()
                .as_array()
                .unwrap()
                .len()
                >= 5
        );

        let r = v3_req(
            &mut cx,
            "GET",
            "/wc/v3/settings/tax/woocommerce_tax_based_on",
            None,
            vec![],
        );
        assert_eq!(r.status, 200);
        let r = v3_req(
            &mut cx,
            "PUT",
            "/wc/v3/settings/tax/woocommerce_tax_based_on",
            Some(json!({"value": "billing"})),
            vec![],
        );
        assert_eq!(r.status, 200);
        let updated_setting: JsonValue = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(updated_setting["value"], "billing");

        // --- /wc/v3/taxes/classes GET/POST/DELETE ---
        let r = v3_req(&mut cx, "GET", "/wc/v3/taxes/classes", None, vec![]);
        assert_eq!(r.status, 200);
        let r = v3_req(
            &mut cx,
            "POST",
            "/wc/v3/taxes/classes",
            Some(json!({"name": "Luxury Goods"})),
            vec![],
        );
        assert_eq!(r.status, 201);
        let created_tc: JsonValue = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(created_tc["slug"], "luxury-goods");
        let r = v3_req(
            &mut cx,
            "DELETE",
            "/wc/v3/taxes/classes/luxury-goods",
            None,
            vec![],
        );
        assert_eq!(r.status, 200);

        // --- /wc/v3/shipping/zones/{id}/locations & methods CRUD with cost_formula ---
        let zone = tax_shipping::create_shipping_zone(
            &mut cx,
            tax_shipping::ShippingZone {
                name: "APAC Zone".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let loc_route = format!("/wc/v3/shipping/zones/{}/locations", zone.id);
        let r = v3_req(
            &mut cx,
            "PUT",
            &loc_route,
            Some(json!([
                {"code": "AU", "type": "country"},
                {"code": "AU:NSW", "type": "state"}
            ])),
            vec![],
        );
        assert_eq!(r.status, 200);
        let r = v3_req(&mut cx, "GET", &loc_route, None, vec![]);
        assert_eq!(r.status, 200);
        assert!(
            serde_json::from_slice::<JsonValue>(&r.body)
                .unwrap()
                .as_array()
                .unwrap()
                .len()
                >= 2
        );

        let methods_route = format!("/wc/v3/shipping/zones/{}/methods", zone.id);
        let r = v3_req(
            &mut cx,
            "POST",
            &methods_route,
            Some(json!({
                "method_id": "flat_rate",
                "title": "Express Formula",
                "settings": {"cost": "10 + [qty] * 2"}
            })),
            vec![],
        );
        assert_eq!(r.status, 201);
        let created_m: JsonValue = serde_json::from_slice(&r.body).unwrap();
        let mid = created_m["id"].as_i64().unwrap();
        assert_eq!(created_m["settings"]["cost"]["value"], "10 + [qty] * 2");

        let r = v3_req(&mut cx, "GET", &methods_route, None, vec![]);
        assert_eq!(r.status, 200);
        assert_eq!(
            serde_json::from_slice::<JsonValue>(&r.body)
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1
        );

        let method_item_route = format!("{methods_route}/{mid}");
        let r = v3_req(
            &mut cx,
            "PUT",
            &method_item_route,
            Some(json!({
                "title": "Updated Formula",
                "settings": {"cost": "15 + [qty] * 3"}
            })),
            vec![],
        );
        assert_eq!(r.status, 200);
        let upd_m: JsonValue = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(upd_m["title"], "Updated Formula");
        assert_eq!(upd_m["settings"]["cost"]["value"], "15 + [qty] * 3");

        let r = v3_req(&mut cx, "DELETE", &method_item_route, None, vec![]);
        assert_eq!(r.status, 200);

        // --- /wc/v3/payment_gateways (10 built-in gateways) ---
        let r = v3_req(&mut cx, "GET", "/wc/v3/payment_gateways", None, vec![]);
        assert_eq!(r.status, 200);
        let gws: JsonValue = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(gws.as_array().unwrap().len(), 10);

        // --- POST /wc/v3/webhooks/square & /wc/v3/webhooks/btcpay (valid + invalid HMAC) ---
        let sq_payload = json!({
            "event_id": "sq_evt_777",
            "type": "payment.completed",
            "data": {
                "object": {
                    "payment": {
                        "id": "sq_pay_777",
                        "status": "COMPLETED",
                        "reference_id": sq_order.order_number,
                        "amount_money": {
                            "amount": sq_order.total_cents,
                            "currency": sq_order.currency
                        }
                    }
                }
            }
        })
        .to_string();
        let bad_sq = (v3.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "POST".into(),
                route: "/wc/v3/webhooks/square".into(),
                headers: vec![("x-square-hmacsha256-signature".into(), "bad_sig".into())],
                body: sq_payload.as_bytes().to_vec(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(bad_sq.status, 401);

        let sq_notif_url = "https://shop.wprs.dev/wp-json/wc/v3/webhooks/square";
        let mut sq_signed_bytes = sq_notif_url.as_bytes().to_vec();
        sq_signed_bytes.extend_from_slice(sq_payload.as_bytes());
        let sq_sig = crypto::sign_webhook_base64("sq_sig_key_test", &sq_signed_bytes);
        let ok_sq = (v3.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "POST".into(),
                route: "/wc/v3/webhooks/square".into(),
                headers: vec![("x-square-hmacsha256-signature".into(), sq_sig)],
                body: sq_payload.as_bytes().to_vec(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(ok_sq.status, 200);
        assert_eq!(
            orders::get_order(&mut cx, sq_order.id)
                .unwrap()
                .unwrap()
                .status,
            "processing"
        );

        let btc_payload = json!({
            "deliveryId": "btc_deliv_888",
            "type": "InvoiceSettled",
            "invoiceId": "btc_inv_888",
            "amount": money::cents_to_decimal_str(btc_order.total_cents, &btc_order.currency),
            "currency": btc_order.currency,
            "metadata": {
                "wprsOrderId": btc_order.id
            }
        })
        .to_string();
        let bad_btc = (v3.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "POST".into(),
                route: "/wc/v3/webhooks/btcpay".into(),
                headers: vec![("btcpay-sig".into(), "sha256=deadbeef".into())],
                body: btc_payload.as_bytes().to_vec(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(bad_btc.status, 401);

        let btc_sig = format!(
            "sha256={}",
            crypto::hmac_sha256_hex("btc_wh_secret_test", btc_payload.as_bytes())
        );
        let ok_btc = (v3.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "POST".into(),
                route: "/wc/v3/webhooks/btcpay".into(),
                headers: vec![("btcpay-sig".into(), btc_sig)],
                body: btc_payload.as_bytes().to_vec(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(ok_btc.status, 200);
        assert_eq!(
            orders::get_order(&mut cx, btc_order.id)
                .unwrap()
                .unwrap()
                .status,
            "processing"
        );

        // --- /wc/v3/system_status, tools, and /wc/v3/scheduled-actions ---
        let r = v3_req(&mut cx, "GET", "/wc/v3/system_status", None, vec![]);
        assert_eq!(r.status, 200);
        let sys_status: JsonValue = serde_json::from_slice(&r.body).unwrap();
        assert!(sys_status.get("environment").is_some());

        let r = v3_req(&mut cx, "GET", "/wc/v3/system_status/tools", None, vec![]);
        assert_eq!(r.status, 200);
        let tools_json: JsonValue = serde_json::from_slice(&r.body).unwrap();
        assert!(
            tools_json
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["id"] == "run_scheduled_actions")
        );

        let r = v3_req(
            &mut cx,
            "POST",
            "/wc/v3/scheduled-actions",
            Some(json!({
                "hook": "wprs_rest_matrix_hook",
                "args": {"hello": "world"},
                "group": "matrix",
                "delay_seconds": 0
            })),
            vec![],
        );
        assert_eq!(r.status, 201);
        let created_act: JsonValue = serde_json::from_slice(&r.body).unwrap();
        let act_id = created_act["id"].as_i64().unwrap();

        let r = v3_req(&mut cx, "GET", "/wc/v3/scheduled-actions", None, vec![]);
        assert_eq!(r.status, 200);
        assert!(
            !serde_json::from_slice::<JsonValue>(&r.body)
                .unwrap()
                .as_array()
                .unwrap()
                .is_empty()
        );

        let r = v3_req(
            &mut cx,
            "PUT",
            "/wc/v3/system_status/tools/run_scheduled_actions",
            Some(json!({})),
            vec![],
        );
        assert_eq!(r.status, 200);
        let run_tool: JsonValue = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(run_tool["success"], true);
        assert!(run_tool["completed"].as_u64().unwrap() >= 1);

        let r = v3_req(
            &mut cx,
            "DELETE",
            &format!("/wc/v3/scheduled-actions/{act_id}"),
            None,
            vec![],
        );
        assert_eq!(r.status, 200);

        // --- Product helpers: variations/generate & duplicate ---
        let r = v3_req(
            &mut cx,
            "POST",
            &format!("/wc/v3/products/{}/variations/generate", prod.id),
            Some(json!({"default_price": "159.00"})),
            vec![],
        );
        assert_eq!(r.status, 200);
        let gen_res: JsonValue = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(gen_res["created"].as_u64().unwrap(), 4);

        let r = v3_req(
            &mut cx,
            "POST",
            &format!("/wc/v3/products/{}/duplicate", prod.id),
            Some(json!({})),
            vec![],
        );
        assert_eq!(r.status, 201);
        let dup_res: JsonValue = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(dup_res["status"], "draft");

        // --- Batch endpoints: customers, categories, tags ---
        let r = v3_req(
            &mut cx,
            "POST",
            "/wc/v3/customers/batch",
            Some(json!({
                "create": [
                    {"email": "batch1@example.com", "first_name": "Batch", "last_name": "One"}
                ]
            })),
            vec![],
        );
        assert_eq!(r.status, 200);
        assert_eq!(
            serde_json::from_slice::<JsonValue>(&r.body).unwrap()["create"]
                .as_array()
                .unwrap()
                .len(),
            1
        );

        let r = v3_req(
            &mut cx,
            "POST",
            "/wc/v3/products/categories/batch",
            Some(json!({"create": [{"name": "Batch Cat"}]})),
            vec![],
        );
        assert_eq!(r.status, 200);
        assert_eq!(
            serde_json::from_slice::<JsonValue>(&r.body).unwrap()["create"]
                .as_array()
                .unwrap()
                .len(),
            1
        );

        let r = v3_req(
            &mut cx,
            "POST",
            "/wc/v3/products/tags/batch",
            Some(json!({"create": [{"name": "Batch Tag"}]})),
            vec![],
        );
        assert_eq!(r.status, 200);
        assert_eq!(
            serde_json::from_slice::<JsonValue>(&r.body).unwrap()["create"]
                .as_array()
                .unwrap()
                .len(),
            1
        );

        // --- Store API v1 complete endpoint matrix ---
        let store_req = |cx: &mut SqliteTestCtx,
                         method: &str,
                         route: &str,
                         query_pairs: &[(&str, &str)],
                         body: Option<JsonValue>,
                         headers: Vec<(String, String)>| {
            let mut query = PhpArray::new();
            for (k, v) in query_pairs {
                query.insert(
                    Key::from_bytes(k.as_bytes().to_vec()),
                    PhpValue::String(v.as_bytes().to_vec()),
                );
            }
            let mut headers = headers;
            if matches!(method, "POST" | "PUT" | "PATCH" | "DELETE")
                && !headers.iter().any(|(k, _)| {
                    k.eq_ignore_ascii_case("nonce") || k.eq_ignore_ascii_case("x-wp-nonce")
                })
            {
                headers.push(("nonce".into(), cx.host_create_nonce("wc_store_api")));
            }
            (store.handler)(
                cx,
                &PluginRestRequest {
                    method: method.into(),
                    route: route.into(),
                    query,
                    headers,
                    body: body.map(|v| v.to_string().into_bytes()).unwrap_or_default(),
                    ..Default::default()
                },
            )
            .unwrap()
        };

        for route in [
            "/wc/store/v1/products/categories",
            "/wc/store/v1/products/tags",
            "/wc/store/v1/products/attributes",
            "/wc/store/v1/products/reviews",
        ] {
            let r = store_req(&mut cx, "GET", route, &[], None, vec![]);
            assert_eq!(r.status, 200, "store GET {route} failed");
            assert!(
                !serde_json::from_slice::<JsonValue>(&r.body)
                    .unwrap()
                    .as_array()
                    .unwrap()
                    .is_empty(),
                "store GET {route} empty"
            );
        }

        let r = store_req(
            &mut cx,
            "GET",
            "/wc/store/v1/products/collection-data",
            &[],
            None,
            vec![],
        );
        assert_eq!(r.status, 200);
        let coll: JsonValue = serde_json::from_slice(&r.body).unwrap();
        assert!(coll.get("price_range").is_some());

        let r = store_req(
            &mut cx,
            "GET",
            &format!("/wc/store/v1/products/{}", prod.slug),
            &[],
            None,
            vec![],
        );
        assert_eq!(r.status, 200);
        assert_eq!(
            serde_json::from_slice::<JsonValue>(&r.body).unwrap()["slug"],
            prod.slug
        );

        // Cart update-customer & cart extensions
        let r = store_req(
            &mut cx,
            "POST",
            "/wc/store/v1/cart/update-customer",
            &[],
            Some(json!({
                "billing_address": {
                    "first_name": "Ada",
                    "city": "London",
                    "country": "GB",
                    "postcode": "SW1A 1AA"
                }
            })),
            vec![],
        );
        assert_eq!(r.status, 200);
        let token = r
            .headers
            .iter()
            .find(|(k, _)| k == "Cart-Token")
            .map(|(_, v)| v.clone())
            .unwrap();
        let upd_cart: JsonValue = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(upd_cart["billing_address"]["city"], "London");

        let r = store_req(
            &mut cx,
            "POST",
            "/wc/store/v1/cart/extensions",
            &[],
            Some(json!({
                "namespace": "gift_wrap",
                "data": {"message": "Happy Birthday"}
            })),
            vec![("cart-token".into(), token.clone())],
        );
        assert_eq!(r.status, 200);
        let ext_cart: JsonValue = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(
            ext_cart["extensions"]["gift_wrap"]["message"],
            "Happy Birthday"
        );

        // GET /wc/store/v1/order/{id}?key=... (401 missing, 403 wrong, 200 valid)
        let ord_route = format!("/wc/store/v1/order/{}", placed.order.id);
        let r_missing = store_req(&mut cx, "GET", &ord_route, &[], None, vec![]);
        assert_eq!(r_missing.status, 401);

        let r_wrong = store_req(
            &mut cx,
            "GET",
            &ord_route,
            &[("key", "wrong_key")],
            None,
            vec![],
        );
        assert_eq!(r_wrong.status, 403);

        let r_ok = store_req(
            &mut cx,
            "GET",
            &ord_route,
            &[("key", placed.order.order_key.as_str())],
            None,
            vec![],
        );
        assert_eq!(r_ok.status, 200);
        assert_eq!(
            serde_json::from_slice::<JsonValue>(&r_ok.body).unwrap()["id"],
            placed.order.id
        );

        // POST /wc/store/v1/batch
        let r_batch = store_req(
            &mut cx,
            "POST",
            "/wc/store/v1/batch",
            &[],
            Some(json!({
                "requests": [
                    {"path": "/wc/store/v1/cart/add-item", "method": "POST", "body": {"id": prod.id, "quantity": 1}},
                    {"path": "/wc/store/v1/cart", "method": "GET"}
                ]
            })),
            vec![("cart-token".into(), token)],
        );
        assert_eq!(r_batch.status, 207);
        let batch_json: JsonValue = serde_json::from_slice(&r_batch.body).unwrap();
        let resps = batch_json["responses"].as_array().unwrap();
        assert_eq!(resps.len(), 2);
        assert_eq!(resps[0]["status"], 201);
        assert_eq!(resps[1]["status"], 200);
    }

    #[test]
    fn full_parity_all_19_shortcodes_templates_and_new_admin_panels() {
        let mut cx = SqliteTestCtx::new();
        WprsCommercePlugin.activate(&mut cx);
        WprsCommercePlugin.load(&mut cx);

        // Seed sample catalog + create tag, review, customer, and orders for storefront templates
        let seeded = catalog::seed_sample_catalog(&mut cx).unwrap();
        assert!(seeded >= 5);
        let tee = catalog::get_product_by_slug(&mut cx, "wprs-heavyweight-tee")
            .unwrap()
            .unwrap();
        let cats = catalog::list_categories(&mut cx).unwrap();
        let cat_slug = cats[0].slug.clone();

        let tag = tags_attrs::create_tag(
            &mut cx,
            tags_attrs::ProductTag {
                name: "Limited Drop".into(),
                ..Default::default()
            },
        )
        .unwrap();
        tags_attrs::set_product_tags(&mut cx, tee.id, &[tag.id]).unwrap();
        catalog::create_review(
            &mut cx,
            catalog::ProductReview {
                product_id: tee.id,
                reviewer_name: "Reviewer".into(),
                reviewer_email: "rev@example.com".into(),
                rating: 5,
                review_text: "Super comfortable!".into(),
                status: "approved".into(),
                ..Default::default()
            },
        )
        .unwrap();

        // 1. Verify all 19 official WooCommerce shortcodes are registered and render non-empty HTML
        let official_shortcodes: &[(&str, Vec<(&str, String)>)] = &[
            ("products", vec![]),
            ("woocommerce_cart", vec![]),
            ("woocommerce_checkout", vec![]),
            ("woocommerce_my_account", vec![]),
            ("product", vec![("id", tee.id.to_string())]),
            ("product_page", vec![("id", tee.id.to_string())]),
            ("product_category", vec![("category", cat_slug)]),
            ("product_categories", vec![("hide_empty", "0".into())]),
            ("add_to_cart", vec![("id", tee.id.to_string())]),
            ("add_to_cart_url", vec![("id", tee.id.to_string())]),
            ("recent_products", vec![]),
            ("sale_products", vec![]),
            ("best_selling_products", vec![]),
            ("top_rated_products", vec![]),
            ("featured_products", vec![]),
            (
                "product_attribute",
                vec![
                    ("attribute", "Color".into()),
                    ("filter", "Jet Black".into()),
                ],
            ),
            ("related_products", vec![("id", tee.id.to_string())]),
            ("shop_messages", vec![]),
            ("woocommerce_order_tracking", vec![]),
        ];
        assert_eq!(official_shortcodes.len(), 19);
        for (tag_name, pairs) in official_shortcodes {
            let sc = cx
                .extensions_ref()
                .find_shortcode(tag_name)
                .unwrap_or_else(|| panic!("missing shortcode [{tag_name}]"));
            let mut atts = PhpArray::new();
            for (k, v) in pairs {
                atts.insert(
                    Key::from_bytes(k.as_bytes().to_vec()),
                    PhpValue::String(v.as_bytes().to_vec()),
                );
            }
            let rendered = (sc.callback)(&mut cx, &atts, None, tag_name);
            assert!(
                !rendered.trim().is_empty(),
                "shortcode [{tag_name}] rendered empty HTML"
            );
        }

        // Prepare a pending/on-hold order (for order-pay & order-tracking) and a completed order (for order-again)
        let mut s1 = cart::load_session(&mut cx, "tpl_sess_1").unwrap();
        cart::add_to_cart(&mut cx, &mut s1, tee.id, 0, 1).unwrap();
        let pay_order = orders::place_order_from_cart(
            &mut cx,
            &mut s1,
            orders::CheckoutInput {
                billing: cart::Address {
                    first_name: "Grace".into(),
                    last_name: "Hopper".into(),
                    email: "grace@example.com".into(),
                    country: "US".into(),
                    ..Default::default()
                },
                payment_method: "bacs".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .order;
        assert_eq!(pay_order.status, "on-hold");

        let mut s2 = cart::load_session(&mut cx, "tpl_sess_2").unwrap();
        let mut st_cod = settings::load_settings(&mut cx);
        st_cod.cod_enabled = true;
        settings::save_settings(&mut cx, &st_cod).unwrap();

        cart::add_to_cart(&mut cx, &mut s2, tee.id, 0, 2).unwrap();
        let comp_order = orders::place_order_from_cart(
            &mut cx,
            &mut s2,
            orders::CheckoutInput {
                billing: cart::Address {
                    first_name: "Grace".into(),
                    last_name: "Hopper".into(),
                    email: "grace@example.com".into(),
                    country: "US".into(),
                    ..Default::default()
                },
                payment_method: "cod".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .order;
        orders::update_order_status(&mut cx, comp_order.id, "completed", None, "admin").unwrap();

        let fe = cx.extensions_ref().frontend_routes[0].clone();

        // 2a. /order-tracking/ GET + POST lookup
        let track_get = (fe.handler)(
            &mut cx,
            &PluginFrontendRequest {
                method: "GET".into(),
                path: "/order-tracking/".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(track_get.status, 200);
        assert!(String::from_utf8_lossy(&track_get.body).contains("Order tracking"));

        let mut track_post_data = PhpArray::new();
        track_post_data.insert(
            Key::from_bytes(b"orderid".to_vec()),
            PhpValue::String(pay_order.order_number.as_bytes().to_vec()),
        );
        track_post_data.insert(
            Key::from_bytes(b"order_email".to_vec()),
            PhpValue::String(b"grace@example.com".to_vec()),
        );
        track_post_data.insert(
            Key::from_bytes(b"woocommerce-order-tracking-nonce".to_vec()),
            PhpValue::String(b"nonce:wprs_commerce_order_tracking".to_vec()),
        );
        let track_post = (fe.handler)(
            &mut cx,
            &PluginFrontendRequest {
                method: "POST".into(),
                path: "/order-tracking/".into(),
                post: track_post_data,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(track_post.status, 200);
        let track_html = String::from_utf8_lossy(&track_post.body);
        assert!(track_html.contains(&pay_order.order_number));
        assert!(track_html.contains("WPRS Heavyweight Tee"));

        // 2b. /checkout/order-pay/<id>/?key=... GET + POST payment
        let mut pay_query = PhpArray::new();
        pay_query.insert(
            Key::from_bytes(b"key".to_vec()),
            PhpValue::String(pay_order.order_key.as_bytes().to_vec()),
        );
        let pay_get = (fe.handler)(
            &mut cx,
            &PluginFrontendRequest {
                method: "GET".into(),
                path: format!("/checkout/order-pay/{}/", pay_order.id),
                query: pay_query.clone(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(pay_get.status, 200);
        assert!(String::from_utf8_lossy(&pay_get.body).contains("Pay for order"));

        let mut pay_post_data = PhpArray::new();
        pay_post_data.insert(
            Key::from_bytes(b"woocommerce-pay-nonce".to_vec()),
            PhpValue::String(b"nonce:wprs_commerce_order_pay".to_vec()),
        );
        pay_post_data.insert(
            Key::from_bytes(b"payment_method".to_vec()),
            PhpValue::String(b"cod".to_vec()),
        );
        let pay_post = (fe.handler)(
            &mut cx,
            &PluginFrontendRequest {
                method: "POST".into(),
                path: format!("/checkout/order-pay/{}/", pay_order.id),
                query: pay_query,
                post: pay_post_data,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(matches!(pay_post.status, 302 | 303));
        let paid = orders::get_order(&mut cx, pay_order.id).unwrap().unwrap();
        assert_eq!(paid.payment_method, "cod");
        assert_eq!(paid.status, "on-hold");

        // 2c. /product-tag/<slug>/
        let tag_resp = (fe.handler)(
            &mut cx,
            &PluginFrontendRequest {
                method: "GET".into(),
                path: format!("/product-tag/{}/", tag.slug),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(tag_resp.status, 200);
        let tag_html = String::from_utf8_lossy(&tag_resp.body);
        assert!(tag_html.contains("Limited Drop"));
        assert!(tag_html.contains("WPRS Heavyweight Tee"));

        // 2d. /my-account/lost-password/ GET + POST sending reset email (for an actual registered user)
        cx.host_create_user("grace", "grace@example.com", "StrongPass123!", "customer")
            .unwrap();
        let lp_get = (fe.handler)(
            &mut cx,
            &PluginFrontendRequest {
                method: "GET".into(),
                path: "/my-account/lost-password/".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(lp_get.status, 200);
        assert!(String::from_utf8_lossy(&lp_get.body).contains("lost_reset_password"));

        let emails_before = cx.sent_emails.len();
        let mut lp_post_data = PhpArray::new();
        lp_post_data.insert(
            Key::from_bytes(b"user_login".to_vec()),
            PhpValue::String(b"grace@example.com".to_vec()),
        );
        lp_post_data.insert(
            Key::from_bytes(b"woocommerce-lost-password-nonce".to_vec()),
            PhpValue::String(b"nonce:wprs_commerce_lost_password".to_vec()),
        );
        let lp_post = (fe.handler)(
            &mut cx,
            &PluginFrontendRequest {
                method: "POST".into(),
                path: "/my-account/lost-password/".into(),
                post: lp_post_data,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(lp_post.status, 200);
        assert!(
            String::from_utf8_lossy(&lp_post.body).contains("Password reset email has been sent")
        );
        assert!(cx.sent_emails.len() > emails_before);
        assert!(
            cx.sent_emails[emails_before..]
                .iter()
                .any(|(to, _, body)| to == "grace@example.com" && body.contains("lost-password"))
        );

        // 2e. My Account `Order again` POST on completed order
        let mut again_post_data = PhpArray::new();
        again_post_data.insert(
            Key::from_bytes(b"action".to_vec()),
            PhpValue::String(b"order_again".to_vec()),
        );
        again_post_data.insert(
            Key::from_bytes(b"order_id".to_vec()),
            PhpValue::String(comp_order.id.to_string().into_bytes()),
        );
        again_post_data.insert(
            Key::from_bytes(b"wpc_account_nonce".to_vec()),
            PhpValue::String(b"nonce:wprs_commerce_my_account".to_vec()),
        );
        let order_again_key = cart::generate_signed_session_key(&mut cx);
        let again_resp = (fe.handler)(
            &mut cx,
            &PluginFrontendRequest {
                method: "POST".into(),
                path: format!("/my-account/view-order/{}/", comp_order.id),
                cookies: vec![("wprs_commerce_session".into(), order_again_key.clone())],
                post: again_post_data,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(matches!(again_resp.status, 302 | 303));
        let again_sess = cart::load_session(&mut cx, &order_again_key).unwrap();
        assert!(
            again_sess
                .items
                .iter()
                .any(|i| i.product_id == tee.id && i.quantity == 2)
        );

        // 3. New Admin UI panels
        let render_admin =
            |cx: &mut SqliteTestCtx, slug: &str, params: &[(&str, &str)]| -> String {
                let page = cx.extensions_ref().find_admin_page(slug).unwrap();
                let mut query = PhpArray::new();
                for (k, v) in params {
                    query.insert(
                        Key::from_bytes(k.as_bytes().to_vec()),
                        PhpValue::String(v.as_bytes().to_vec()),
                    );
                }
                match (page.handler)(
                    cx,
                    &AdminPageRequest {
                        method: "GET".into(),
                        query,
                        ..Default::default()
                    },
                ) {
                    AdminPageResponse::Html(html)
                    | AdminPageResponse::Page { content: html, .. } => html,
                    other => panic!("expected HTML for {slug}, got {other:?}"),
                }
            };

        // Scheduled Actions tab
        let future_ts = cx.now + 600;
        let _ = scheduler::enqueue_action(
            &mut cx,
            "wprs_admin_panel_probe",
            &json!({"ok": true}),
            "woocommerce",
            future_ts,
            3,
            0,
        )
        .unwrap();
        let sched_html = render_admin(
            &mut cx,
            admin_ui::SLUG_STATUS,
            &[("tab", "scheduled-actions")],
        );
        assert!(sched_html.contains("Scheduled Actions"));
        assert!(sched_html.contains("wprs_admin_panel_probe"));

        // Tax settings tab
        let tax_html = render_admin(&mut cx, admin_ui::SLUG_SETTINGS, &[("tab", "tax")]);
        assert!(tax_html.contains("Tax options"));
        assert!(tax_html.contains("woocommerce_tax_based_on") || tax_html.contains("tax_based_on"));

        // Shipping classes section
        let ship_cls_html = render_admin(
            &mut cx,
            admin_ui::SLUG_SETTINGS,
            &[("tab", "shipping"), ("section", "classes")],
        );
        assert!(ship_cls_html.contains("Shipping classes"));

        // Payments tab: all 10 built-in gateways present
        let pay_html = render_admin(&mut cx, admin_ui::SLUG_SETTINGS, &[("tab", "payments")]);
        for gw_id in [
            "bacs", "cheque", "cod", "stripe", "paypal", "square", "afterpay", "klarna", "mollie",
            "btcpay",
        ] {
            assert!(
                pay_html.to_ascii_lowercase().contains(gw_id),
                "payments tab missing gateway '{gw_id}'"
            );
        }

        // Emails tab with preview=new_order: all 11 emails + HTML iframe preview
        let emails_html = render_admin(
            &mut cx,
            admin_ui::SLUG_SETTINGS,
            &[("tab", "emails"), ("preview", "new_order")],
        );
        assert!(emails_html.contains("<iframe"));
        assert!(emails_html.contains("srcdoc="));
        for email_id in [
            "new_order",
            "cancelled_order",
            "failed_order",
            "customer_on_hold_order",
            "customer_processing_order",
            "customer_completed_order",
            "customer_refunded_order",
            "customer_invoice",
            "customer_note",
            "customer_reset_password",
            "customer_new_account",
        ] {
            assert!(
                emails_html.contains(&format!("preview={email_id}")),
                "emails tab missing notification '{email_id}'"
            );
        }
    }

    #[test]
    fn zero_query_warm_store_api_and_cache_invalidation() {
        let mut cx = SqliteTestCtx::new();
        WprsCommercePlugin.activate(&mut cx);

        // 1. Plugin::load MUST execute 0 DB queries, 0 DB executes, and 0 option reads!
        cx.reset_db_counters();
        WprsCommercePlugin.load(&mut cx);
        assert_eq!(
            cx.db_queries, 0,
            "Plugin::load must run 0 DB queries, got {}",
            cx.db_queries
        );
        assert_eq!(
            cx.db_executes, 0,
            "Plugin::load must run 0 DB executes, got {}",
            cx.db_executes
        );
        assert_eq!(
            cx.option_reads, 0,
            "Plugin::load must run 0 option reads, got {}",
            cx.option_reads
        );

        // Setup catalog: category, shipping class, tax rate, variable + simple products, tags, cross-sell.
        let cat = catalog::create_category(
            &mut cx,
            catalog::ProductCategory {
                name: "Coffee Gear".into(),
                slug: "coffee-gear".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let sc = tags_attrs::create_shipping_class(
            &mut cx,
            tags_attrs::ShippingClass {
                name: "Heavy".into(),
                slug: "heavy".into(),
                extra_cost_cents: 250,
                ..Default::default()
            },
        )
        .unwrap();
        tax_shipping::create_tax_rate(
            &mut cx,
            tax_shipping::TaxRate {
                country: "US".into(),
                rate_bps: 800,
                name: "US Sales Tax".into(),
                priority: 1,
                shipping_taxable: false,
                ..Default::default()
            },
        )
        .unwrap();
        let prod = catalog::create_product(
            &mut cx,
            catalog::Product {
                name: "Titanium Grinder".into(),
                slug: "titanium-grinder".into(),
                sku: "GRIND-TI".into(),
                regular_price_cents: 5000,
                manage_stock: true,
                stock_quantity: 10,
                shipping_class: sc.slug.clone(),
                category_ids: vec![cat.id],
                ..Default::default()
            },
        )
        .unwrap();
        let prod2 = catalog::create_product(
            &mut cx,
            catalog::Product {
                name: "Filter Papers".into(),
                slug: "filter-papers".into(),
                sku: "FILT-100".into(),
                regular_price_cents: 1200,
                manage_stock: true,
                stock_quantity: 20,
                ..Default::default()
            },
        )
        .unwrap();
        let tag = tags_attrs::create_tag(
            &mut cx,
            tags_attrs::ProductTag {
                name: "Barista".into(),
                ..Default::default()
            },
        )
        .unwrap();
        tags_attrs::set_product_tags(&mut cx, prod.id, &[tag.id]).unwrap();
        tags_attrs::set_product_relations(&mut cx, prod.id, "cross_sell", &[prod2.id]).unwrap();

        let store_api = cx
            .extensions_ref()
            .find_rest_route("/wc/store/v1/cart")
            .unwrap();

        let store_nonce = cx.host_create_nonce("wc_store_api");
        // Warm up caches with an initial add-item + single product read.
        let init_add = (store_api.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "POST".into(),
                route: "/wc/store/v1/cart/add-item".into(),
                headers: vec![("nonce".into(), store_nonce.clone())],
                body: json!({"id": prod.id, "quantity": 1})
                    .to_string()
                    .into_bytes(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(init_add.status, 201);
        let cart_token = init_add
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("cart-token"))
            .map(|(_, v)| v.clone())
            .expect("Cart-Token header");
        assert!(
            init_add
                .headers
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("cache-control") && v == "no-store"),
            "Cart responses must include Cache-Control: no-store"
        );
        let init_cart: JsonValue = serde_json::from_slice(&init_add.body).unwrap();
        let item_key = init_cart["items"][0]["key"].as_str().unwrap().to_owned();

        // 2. Warm GET /wc/store/v1/cart -> MUST execute 0 DB queries & 0 DB executes!
        cx.reset_db_counters();
        let get_cart = (store_api.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "GET".into(),
                route: "/wc/store/v1/cart".into(),
                headers: vec![("cart-token".into(), cart_token.clone())],
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(get_cart.status, 200);
        assert_eq!(
            cx.db_queries, 0,
            "Warm GET /wc/store/v1/cart must run 0 DB queries, got {}",
            cx.db_queries
        );
        assert_eq!(
            cx.db_executes, 0,
            "Warm GET /wc/store/v1/cart must run 0 DB executes, got {}",
            cx.db_executes
        );
        assert!(
            get_cart
                .headers
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("cache-control") && v == "no-store")
        );

        // 3. Warm POST /wc/store/v1/cart/add-item -> MUST execute <= 1 DB statement (session UPSERT only)!
        cx.reset_db_counters();
        let warm_add = (store_api.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "POST".into(),
                route: "/wc/store/v1/cart/add-item".into(),
                headers: vec![
                    ("cart-token".into(), cart_token.clone()),
                    ("nonce".into(), store_nonce.clone()),
                ],
                body: json!({"id": prod.id, "quantity": 1})
                    .to_string()
                    .into_bytes(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(warm_add.status, 201);
        assert_eq!(
            cx.db_queries, 0,
            "Warm POST /wc/store/v1/cart/add-item must run 0 DB queries, got {}",
            cx.db_queries
        );
        assert!(
            cx.total_db_statements() <= 1,
            "Warm POST /wc/store/v1/cart/add-item must run <= 1 DB statement, got {} (queries={}, executes={})",
            cx.total_db_statements(),
            cx.db_queries,
            cx.db_executes
        );
        let after_add: JsonValue = serde_json::from_slice(&warm_add.body).unwrap();
        assert_eq!(after_add["items_count"], 2);

        // 4. Warm POST /wc/store/v1/batch with 1 update-item -> MUST execute <= 1 DB statement!
        cx.reset_db_counters();
        let batch_resp = (store_api.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "POST".into(),
                route: "/wc/store/v1/batch".into(),
                headers: vec![
                    ("cart-token".into(), cart_token.clone()),
                    ("nonce".into(), store_nonce.clone()),
                ],
                body: json!({
                    "requests": [{
                        "path": "/wc/store/v1/cart/update-item",
                        "method": "POST",
                        "body": { "key": item_key, "quantity": 3 }
                    }]
                })
                .to_string()
                .into_bytes(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(batch_resp.status, 207);
        assert!(
            batch_resp
                .headers
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("cache-control") && v == "no-store")
        );
        assert_eq!(
            cx.db_queries, 0,
            "Warm POST /wc/store/v1/batch (update-item) must run 0 DB queries, got {}",
            cx.db_queries
        );
        assert!(
            cx.total_db_statements() <= 1,
            "Warm POST /wc/store/v1/batch (update-item) must run <= 1 DB statement, got {} (queries={}, executes={})",
            cx.total_db_statements(),
            cx.db_queries,
            cx.db_executes
        );
        let batch_json: JsonValue = serde_json::from_slice(&batch_resp.body).unwrap();
        assert_eq!(batch_json["responses"][0]["status"], 200);
        assert_eq!(batch_json["responses"][0]["body"]["items_count"], 3);

        // 4b. Warm POST /wc/store/v1/cart/update-item and remove-item -> <= 1 DB statement each!
        cx.reset_db_counters();
        let warm_update = (store_api.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "POST".into(),
                route: "/wc/store/v1/cart/update-item".into(),
                headers: vec![
                    ("cart-token".into(), cart_token.clone()),
                    ("nonce".into(), store_nonce.clone()),
                ],
                body: json!({"key": item_key, "quantity": 2})
                    .to_string()
                    .into_bytes(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(warm_update.status, 200);
        assert_eq!(cx.db_queries, 0);
        assert!(cx.total_db_statements() <= 1);

        cx.reset_db_counters();
        let warm_remove = (store_api.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "POST".into(),
                route: "/wc/store/v1/cart/remove-item".into(),
                headers: vec![
                    ("cart-token".into(), cart_token.clone()),
                    ("nonce".into(), store_nonce.clone()),
                ],
                body: json!({"key": item_key}).to_string().into_bytes(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(warm_remove.status, 200);
        assert_eq!(cx.db_queries, 0);
        assert!(cx.total_db_statements() <= 1);

        // Re-add 3 via warm /batch add-item -> <= 1 DB statement!
        cx.reset_db_counters();
        let batch_add = (store_api.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "POST".into(),
                route: "/wc/store/v1/batch".into(),
                headers: vec![
                    ("cart-token".into(), cart_token.clone()),
                    ("nonce".into(), store_nonce.clone()),
                ],
                body: json!({
                    "requests": [{
                        "path": "/wc/store/v1/cart/add-item",
                        "method": "POST",
                        "body": { "id": prod.id, "quantity": 3 }
                    }]
                })
                .to_string()
                .into_bytes(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(batch_add.status, 207);
        assert_eq!(cx.db_queries, 0);
        assert!(cx.total_db_statements() <= 1);

        // 5. Warm single product Store API read -> 0 DB queries after warmup!
        let _ = (store_api.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "GET".into(),
                route: format!("/wc/store/v1/products/{}", prod.slug),
                ..Default::default()
            },
        )
        .unwrap();
        cx.reset_db_counters();
        let warm_prod = (store_api.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "GET".into(),
                route: format!("/wc/store/v1/products/{}", prod.slug),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(warm_prod.status, 200);
        assert_eq!(cx.total_db_statements(), 0);

        // 6. Warm currency & shipping class cache hits -> 0 DB queries!
        let _ = currencies::list_currencies(&mut cx).unwrap();
        cx.reset_db_counters();
        assert!(currencies::get_currency(&mut cx, "EUR").unwrap().is_some());
        assert_eq!(cx.total_db_statements(), 0);

        let _ = tags_attrs::list_shipping_classes(&mut cx).unwrap();
        cx.reset_db_counters();
        assert_eq!(tags_attrs::list_shipping_classes(&mut cx).unwrap().len(), 1);
        assert_eq!(cx.total_db_statements(), 0);

        // 7. Cache invalidation verification:
        //    a) Updating product price immediately reflects in next GET /wc/store/v1/cart & catalog reads!
        let mut updated_prod = catalog::get_product(&mut cx, prod.id).unwrap().unwrap();
        updated_prod.regular_price_cents = 7500;
        catalog::update_product(&mut cx, updated_prod).unwrap();

        let cart_after_price = (store_api.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "GET".into(),
                route: "/wc/store/v1/cart".into(),
                headers: vec![("cart-token".into(), cart_token.clone())],
                ..Default::default()
            },
        )
        .unwrap();
        let cart_after_price_json: JsonValue =
            serde_json::from_slice(&cart_after_price.body).unwrap();
        assert_eq!(
            cart_after_price_json["totals"]["total_items"], "22500",
            "Updated product price (3 x 7500 = 22500) must immediately reflect in cart"
        );
        assert_eq!(
            catalog::get_product_by_slug(&mut cx, "titanium-grinder")
                .unwrap()
                .unwrap()
                .regular_price_cents,
            7500
        );

        //    b) Adjusting stock down immediately rejects over-stock add-item!
        catalog::adjust_stock(&mut cx, prod.id, 0, -7).unwrap(); // 10 -> 3 left (3 already in cart)
        let over_stock = (store_api.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "POST".into(),
                route: "/wc/store/v1/cart/add-item".into(),
                headers: vec![
                    ("cart-token".into(), cart_token.clone()),
                    ("nonce".into(), store_nonce.clone()),
                ],
                body: json!({"id": prod.id, "quantity": 1})
                    .to_string()
                    .into_bytes(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            over_stock.status, 400,
            "Stock deduction must immediately invalidate product cache and reject 4th item"
        );

        //    c) Shipping class delete & currency upsert immediately invalidate caches!
        assert!(tags_attrs::delete_shipping_class(&mut cx, sc.id).unwrap());
        assert!(
            tags_attrs::list_shipping_classes(&mut cx)
                .unwrap()
                .is_empty()
        );

        currencies::upsert_currency(
            &mut cx,
            currencies::CurrencyRate {
                code: "CHF".into(),
                name: "Swiss Franc".into(),
                symbol: "CHF".into(),
                rate_x10000: 8800,
                enabled: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            currencies::get_currency(&mut cx, "CHF")
                .unwrap()
                .unwrap()
                .rate_x10000,
            8800
        );

        //    d) Throttled scheduler check runs at most once per 60 seconds!
        cx.reset_db_counters();
        let first_sched = scheduler::maybe_run_due_actions_throttled(&mut cx, 60, 10).unwrap();
        assert!(first_sched.is_some());
        cx.reset_db_counters();
        let second_sched = scheduler::maybe_run_due_actions_throttled(&mut cx, 60, 10).unwrap();
        assert!(second_sched.is_none());
        assert_eq!(
            cx.total_db_statements(),
            0,
            "Throttled scheduler check within 60s must run 0 DB statements"
        );
    }

    #[test]
    fn security_store_api_import_export_and_csrf_nonce_enforced() {
        let mut cx = SqliteTestCtx::new();
        WprsCommercePlugin.activate(&mut cx);
        WprsCommercePlugin.load(&mut cx);
        let store = cx
            .extensions_ref()
            .find_rest_route("/wc/store/v1/products")
            .unwrap();

        // Anonymous caller cannot export or import catalog via Store API.
        cx.current_user = 0;
        cx.caps.clear();
        let store_nonce = cx.host_create_nonce("wc_store_api");

        let exp_unauth = (store.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "GET".into(),
                route: "/wc/store/v1/products/export".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(exp_unauth.status, 401);

        let imp_unauth = (store.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "POST".into(),
                route: "/wc/store/v1/products/import".into(),
                headers: vec![("nonce".into(), store_nonce.clone())],
                body: b"Name,Regular price\nHacked,1.00\n".to_vec(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(imp_unauth.status, 401);

        // Smuggling export/import inside /wc/store/v1/batch is also blocked.
        let batch_unauth = (store.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "POST".into(),
                route: "/wc/store/v1/batch".into(),
                headers: vec![("nonce".into(), store_nonce.clone())],
                body: json!({
                    "requests": [
                        {"path": "/wc/store/v1/products/export", "method": "GET"}
                    ]
                })
                .to_string()
                .into_bytes(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(batch_unauth.status, 207);
        let batch_json: JsonValue = serde_json::from_slice(&batch_unauth.body).unwrap();
        assert_eq!(batch_json["responses"][0]["status"], 401);

        // Mutating Store API route without Nonce header returns 403 for logged-in user.
        cx.current_user = 1;
        cx.caps.insert("manage_options".into());
        let no_nonce = (store.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "POST".into(),
                route: "/wc/store/v1/cart/add-item".into(),
                body: json!({"id": 1, "quantity": 1}).to_string().into_bytes(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(no_nonce.status, 403);

        // Authenticated admin with valid Nonce succeeds on export.
        let exp_admin = (store.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "GET".into(),
                route: "/wc/store/v1/products/export".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(exp_admin.status, 200);
    }

    #[test]
    fn security_download_file_confinement_and_validation() {
        let mut cx = SqliteTestCtx::new();
        WprsCommercePlugin.activate(&mut cx);
        WprsCommercePlugin.load(&mut cx);

        // Create temporary site root with wp-content/uploads + sensitive root files.
        let tmp_root =
            std::env::temp_dir().join(format!("wprs_commerce_dl_sec_{}", crypto::random_hex(6)));
        let uploads = tmp_root.join("wp-content").join("uploads");
        let downloads_dir = uploads.join("downloads");
        std::fs::create_dir_all(&downloads_dir).unwrap();
        std::fs::write(tmp_root.join("wprs.toml"), b"secret_key = 'abc'").unwrap();
        std::fs::write(tmp_root.join("site.sqlite"), b"SQLite format 3").unwrap();
        std::fs::write(tmp_root.join(".env"), b"DB_PASS=secret").unwrap();
        std::fs::write(uploads.join(".env"), b"UPLOAD_ENV=secret").unwrap();
        std::fs::write(uploads.join("dump.sqlite"), b"db").unwrap();
        std::fs::write(uploads.join("shell.php"), b"<?php").unwrap();
        std::fs::write(uploads.join("private.pem"), b"KEY").unwrap();
        std::fs::write(downloads_dir.join("guide.pdf"), b"%PDF-1.4 ok").unwrap();

        #[cfg(unix)]
        let _ =
            std::os::unix::fs::symlink(tmp_root.join("wprs.toml"), uploads.join("escape-link.pdf"));

        // Must reject root files, traversal, dotfiles, sensitive extensions, and escaping symlinks.
        assert!(downloads::safe_resolve_local_file(&tmp_root, "wprs.toml").is_none());
        assert!(downloads::safe_resolve_local_file(&tmp_root, "/wprs.toml").is_none());
        assert!(downloads::safe_resolve_local_file(&tmp_root, "site.sqlite").is_none());
        assert!(downloads::safe_resolve_local_file(&tmp_root, "../../wprs.toml").is_none());
        assert!(downloads::safe_resolve_local_file(&tmp_root, ".env").is_none());
        assert!(downloads::safe_resolve_local_file(&tmp_root, "dump.sqlite").is_none());
        assert!(downloads::safe_resolve_local_file(&tmp_root, "shell.php").is_none());
        assert!(downloads::safe_resolve_local_file(&tmp_root, "private.pem").is_none());
        #[cfg(unix)]
        assert!(downloads::safe_resolve_local_file(&tmp_root, "escape-link.pdf").is_none());

        // Must allow legitimate PDF inside wp-content/uploads.
        assert!(downloads::safe_resolve_local_file(&tmp_root, "/downloads/guide.pdf").is_some());
        assert!(
            downloads::safe_resolve_local_file(
                &tmp_root,
                "/wp-content/uploads/downloads/guide.pdf"
            )
            .is_some()
        );

        // Product save & CSV import reject traversal/sensitive download paths early.
        let bad_prod = catalog::create_product(
            &mut cx,
            catalog::Product {
                name: "Bad Download".into(),
                regular_price_cents: 1000,
                downloadable: true,
                downloads: vec![catalog::DownloadFile {
                    id: "d1".into(),
                    name: "Config".into(),
                    file: "../../wprs.toml".into(),
                }],
                ..Default::default()
            },
        );
        assert!(bad_prod.is_err());

        let csv_bad =
            "Name,Regular price,Download 1 name,Download 1 URL\nEvil,10.00,DB,site.sqlite\n";
        let rep = csv_io::import_products_csv(&mut cx, csv_bad, true).unwrap();
        assert_eq!(rep.created, 0);
        assert_eq!(rep.skipped, 1);
        assert!(!rep.errors.is_empty());

        let _ = std::fs::remove_dir_all(&tmp_root);
    }

    #[test]
    fn security_stripe_payment_intent_verification_and_replay_protection() {
        let mut cx = SqliteTestCtx::new();
        WprsCommercePlugin.activate(&mut cx);
        WprsCommercePlugin.load(&mut cx);

        let prod = catalog::create_product(
            &mut cx,
            catalog::Product {
                name: "Verified Widget".into(),
                regular_price_cents: 2500,
                ..Default::default()
            },
        )
        .unwrap();

        let mut st = settings::load_settings(&mut cx);
        st.stripe_enabled = true;
        st.stripe_test_mode = false;
        st.stripe_secret_key = "sk_live_testkey".into();
        st.currency = "USD".into();
        settings::save_settings(&mut cx, &st).unwrap();

        let place_with_pi = |cx: &mut SqliteTestCtx, sess_id: &str, pi: &str| {
            let mut sess = cart::load_session(cx, sess_id).unwrap();
            cart::add_to_cart(cx, &mut sess, prod.id, 0, 1).unwrap();
            orders::place_order_from_cart(
                cx,
                &mut sess,
                orders::CheckoutInput {
                    billing: cart::Address {
                        first_name: "Ada".into(),
                        email: "ada@example.com".into(),
                        ..Default::default()
                    },
                    payment_method: "stripe".into(),
                    stripe_payment_intent_id: Some(pi.into()),
                    ..Default::default()
                },
            )
        };

        // 1. Unverified / forged pi_fake fails because Stripe GET fails.
        assert!(place_with_pi(&mut cx, "s1", "pi_fake_123").is_err());
        // 2. Path traversal chars in pi_ rejected before HTTP call.
        assert!(place_with_pi(&mut cx, "s2", "pi_abc/../xyz").is_err());

        // 3. Underpaid PaymentIntent rejected.
        cx.http_get_responses.insert(
            "https://api.stripe.com/v1/payment_intents/pi_underpaid_1".into(),
            (
                200,
                json!({
                    "id": "pi_underpaid_1",
                    "status": "succeeded",
                    "amount_received": 100,
                    "currency": "usd"
                })
                .to_string()
                .into_bytes(),
            ),
        );
        assert!(place_with_pi(&mut cx, "s3", "pi_underpaid_1").is_err());

        // 4. Valid verified PaymentIntent succeeds.
        cx.http_get_responses.insert(
            "https://api.stripe.com/v1/payment_intents/pi_verified_999".into(),
            (
                200,
                json!({
                    "id": "pi_verified_999",
                    "status": "succeeded",
                    "amount_received": 3000,
                    "currency": "usd"
                })
                .to_string()
                .into_bytes(),
            ),
        );
        let ok_res = place_with_pi(&mut cx, "s4", "pi_verified_999").unwrap();
        assert_eq!(ok_res.order.status, "processing");
        assert_eq!(ok_res.order.transaction_id, "pi_verified_999");

        // 5. Replaying the same PaymentIntent on a second order is rejected!
        assert!(place_with_pi(&mut cx, "s5", "pi_verified_999").is_err());

        // 6. Live mode without secret key refuses arbitrary pi_test_ strings.
        st.stripe_secret_key.clear();
        st.stripe_test_mode = false;
        settings::save_settings(&mut cx, &st).unwrap();
        assert!(place_with_pi(&mut cx, "s6", "pi_test_forged").is_err());
    }

    #[test]
    fn security_paypal_return_key_and_token_binding() {
        let mut cx = SqliteTestCtx::new();
        WprsCommercePlugin.activate(&mut cx);
        WprsCommercePlugin.load(&mut cx);

        let mut st = settings::load_settings(&mut cx);
        st.paypal_enabled = true;
        st.paypal_client_id = "pp_id".into();
        st.paypal_client_secret = "pp_sec".into();
        settings::save_settings(&mut cx, &st).unwrap();

        let prod = catalog::create_product(
            &mut cx,
            catalog::Product {
                name: "PP Item".into(),
                regular_price_cents: 4000,
                ..Default::default()
            },
        )
        .unwrap();
        let mut sess = cart::load_session(&mut cx, "pp_sec_sess").unwrap();
        cart::add_to_cart(&mut cx, &mut sess, prod.id, 0, 1).unwrap();
        let placed = orders::place_order_from_cart(
            &mut cx,
            &mut sess,
            orders::CheckoutInput {
                billing: cart::Address {
                    first_name: "Grace".into(),
                    email: "grace@example.com".into(),
                    ..Default::default()
                },
                payment_method: "paypal".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(placed.order.status, "pending");
        assert_eq!(placed.order.transaction_id, "PP-ORDER-1");

        // Wrong token rejected by capture_paypal_order.
        assert!(
            payments::capture_paypal_order(&mut cx, placed.order.id, "PP-WRONG-TOKEN", &st)
                .is_err()
        );

        // /wprs-commerce/paypal/return with missing or wrong key must NOT capture the order.
        let fe = cx.extensions_ref().frontend_routes.first().unwrap().clone();
        let mut q_bad = PhpArray::new();
        q_bad.insert(
            Key::from_bytes(b"order_id".to_vec()),
            PhpValue::String(placed.order.id.to_string().into_bytes()),
        );
        q_bad.insert(
            Key::from_bytes(b"token".to_vec()),
            PhpValue::String(b"PP-ORDER-1".to_vec()),
        );
        q_bad.insert(
            Key::from_bytes(b"key".to_vec()),
            PhpValue::String(b"wrong_key".to_vec()),
        );
        let resp_bad = (fe.handler)(
            &mut cx,
            &PluginFrontendRequest {
                method: "GET".into(),
                path: "/wprs-commerce/paypal/return".into(),
                query: q_bad,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(resp_bad.status, 302);
        assert_eq!(
            orders::get_order(&mut cx, placed.order.id)
                .unwrap()
                .unwrap()
                .status,
            "pending"
        );
    }

    #[test]
    fn security_empty_key_order_idor_and_my_account_isolation() {
        let mut cx = SqliteTestCtx::new();
        WprsCommercePlugin.activate(&mut cx);
        WprsCommercePlugin.load(&mut cx);

        // User 10 places an order with PII and a digital download.
        cx.current_user = 10;
        cx.caps.clear();
        cx.users.insert(
            10,
            wprs_sdk::HostUserInfo {
                id: 10,
                login: "alice".into(),
                email: "alice@example.com".into(),
                display_name: "Alice".into(),
            },
        );
        cx.user_passwords.insert(10, "AliceRealPass1!".into());

        let prod = catalog::create_product(
            &mut cx,
            catalog::Product {
                name: "Secret eBook".into(),
                regular_price_cents: 1500,
                downloadable: true,
                downloads: vec![catalog::DownloadFile {
                    id: "ebook1".into(),
                    name: "Secret Book PDF".into(),
                    file: "/downloads/secret-book.pdf".into(),
                }],
                ..Default::default()
            },
        )
        .unwrap();
        let mut sess = cart::load_session(&mut cx, "alice_sess").unwrap();
        cart::add_to_cart(&mut cx, &mut sess, prod.id, 0, 1).unwrap();
        let placed = orders::place_order_from_cart(
            &mut cx,
            &mut sess,
            orders::CheckoutInput {
                billing: cart::Address {
                    first_name: "AlicePrivateName".into(),
                    email: "alice@example.com".into(),
                    ..Default::default()
                },
                payment_method: "bacs".into(),
                ..Default::default()
            },
        )
        .unwrap();
        orders::update_order_status(&mut cx, placed.order.id, "completed", None, "System").unwrap();
        let ord = orders::get_order(&mut cx, placed.order.id)
            .unwrap()
            .unwrap();
        let _ = downloads::grant_downloads_for_order(&mut cx, &ord).unwrap();

        // Anonymous request to /checkout/order-received/{id}/ with EMPTY key MUST NOT leak PII or downloads.
        cx.current_user = 0;
        let fe = cx.extensions_ref().frontend_routes.first().unwrap().clone();
        let r_empty = (fe.handler)(
            &mut cx,
            &PluginFrontendRequest {
                method: "GET".into(),
                path: format!("/checkout/order-received/{}/", ord.id),
                ..Default::default()
            },
        )
        .unwrap();
        let empty_html = String::from_utf8_lossy(&r_empty.body);
        assert!(!empty_html.contains("AlicePrivateName"));
        assert!(!empty_html.contains("Secret Book PDF"));

        // Anonymous request to /checkout/order-pay/{id}/ with EMPTY key MUST NOT render order.
        let r_pay_empty = (fe.handler)(
            &mut cx,
            &PluginFrontendRequest {
                method: "GET".into(),
                path: format!("/checkout/order-pay/{}/", ord.id),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(String::from_utf8_lossy(&r_pay_empty.body).contains("Invalid order"));

        // Valid key DOES render the receipt.
        let mut q_ok = PhpArray::new();
        q_ok.insert(
            Key::from_bytes(b"key".to_vec()),
            PhpValue::String(ord.order_key.as_bytes().to_vec()),
        );
        let r_valid = (fe.handler)(
            &mut cx,
            &PluginFrontendRequest {
                method: "GET".into(),
                path: format!("/checkout/order-received/{}/", ord.id),
                query: q_ok,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(String::from_utf8_lossy(&r_valid.body).contains("AlicePrivateName"));

        // User 20 (attacker) has same email string as Alice, different user ID -> cannot see Alice's downloads or order!
        cx.current_user = 20;
        cx.users.insert(
            20,
            wprs_sdk::HostUserInfo {
                id: 20,
                login: "attacker".into(),
                email: "alice@example.com".into(),
                display_name: "Attacker".into(),
            },
        );
        let dls =
            downloads::list_downloads_for_customer(&mut cx, 20, Some("alice@example.com")).unwrap();
        assert!(dls.is_empty());

        let view_resp = (fe.handler)(
            &mut cx,
            &PluginFrontendRequest {
                method: "GET".into(),
                path: format!("/my-account/view-order/{}/", ord.id),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!String::from_utf8_lossy(&view_resp.body).contains("AlicePrivateName"));

        // User 10 attempting password change with wrong current password is rejected!
        cx.current_user = 10;
        let acct_nonce = cx.host_create_nonce("save_account_details");
        let mut post_bad_pw = PhpArray::new();
        for (k, v) in [
            ("action", "save_account_details"),
            ("save-account-details-nonce", acct_nonce.as_str()),
            ("account_first_name", "Alice"),
            ("account_last_name", "Smith"),
            ("account_display_name", "Alice"),
            ("account_email", "alice@example.com"),
            ("password_current", "WrongPassword"),
            ("password_1", "NewPass999!"),
            ("password_2", "NewPass999!"),
        ] {
            post_bad_pw.insert(
                Key::from_bytes(k.as_bytes().to_vec()),
                PhpValue::String(v.as_bytes().to_vec()),
            );
        }
        let st = settings::load_settings(&mut cx);
        let outcome = storefront_templates::handle_my_account_post_v11(
            &mut cx,
            &PluginFrontendRequest {
                method: "POST".into(),
                path: "/my-account/edit-account/".into(),
                post: post_bad_pw,
                ..Default::default()
            },
            Some("edit-account"),
            &st,
        );
        match outcome {
            Some(storefront_templates::MyAccountPostOutcome::Errors(html)) => {
                assert!(html.contains("current password is incorrect"));
            }
            other => panic!(
                "Expected wrong current password error, got {:?}",
                other.is_some()
            ),
        }
    }

    #[test]
    fn security_xss_csrf_coupons_csv_crypto_and_api_keys() {
        let mut cx = SqliteTestCtx::new();
        WprsCommercePlugin.activate(&mut cx);
        WprsCommercePlugin.load(&mut cx);

        // 1. Order preview address XSS escaping & admin AJAX CSRF nonce check.
        let prod = catalog::create_product(
            &mut cx,
            catalog::Product {
                name: "SafeProd".into(),
                regular_price_cents: 2000,
                product_type: catalog::ProductType::External,
                external_url: "javascript:alert(1)".into(),
                image_url: "https://cdn.example.com/a.jpg".into(),
                gallery_urls: vec!["https://cdn.example.com/b'onclick=alert(1).jpg".into()],
                ..Default::default()
            },
        )
        .unwrap();

        // safe_http_url blocks dangerous schemes.
        assert!(storefront::safe_http_url("javascript:alert(1)").is_none());
        assert!(storefront::safe_http_url("data:text/html,<script>").is_none());
        assert!(storefront::safe_http_url("//evil.example/x").is_none());
        assert!(storefront::safe_http_url("https://example.com/ok").is_some());
        assert!(storefront::safe_http_url("/uploads/img.png").is_some());

        // Storefront single product & card must NOT emit javascript: href or unescaped JS string literal.
        let st = settings::load_settings(&mut cx);
        let (single_html, _, _) =
            storefront_templates::render_single_product_html(&mut cx, &prod, &st, "");
        assert!(!single_html.contains("javascript:alert(1)"));
        let btn_html = storefront_templates::render_wc_product_button_html(
            &prod,
            "https://shop.wprs.dev",
            "https://shop.wprs.dev/product/safeprod/",
        );
        assert!(!btn_html.contains("javascript:alert(1)"));

        // Order preview modal escapes XSS in billing/shipping address.
        let order = orders::create_order_direct(
            &mut cx,
            cart::Address {
                first_name: "<img src=x onerror=alert(1)>".into(),
                address_1: "123 <script>evil()</script> St".into(),
                city: "Austin".into(),
                country: "US".into(),
                email: "xss@example.com".into(),
                ..Default::default()
            },
            cart::Address::default(),
            "bacs",
            "pending",
            vec![(prod.id, 0, 1)],
            "",
        )
        .unwrap();
        let preview_ajax = cx
            .extensions_ref()
            .find_ajax_action("woocommerce_get_order_details", true)
            .unwrap();
        let mut q = PhpArray::new();
        q.insert(
            Key::from_bytes(b"order_id".to_vec()),
            PhpValue::String(order.id.to_string().into_bytes()),
        );
        let prev_resp = (preview_ajax.handler)(
            &mut cx,
            &wprs_sdk::PluginAjaxRequest {
                action: "woocommerce_get_order_details".into(),
                method: "GET".into(),
                query: q,
                user_id: 1,
                ..Default::default()
            },
        );
        let prev_json: JsonValue = serde_json::from_slice(&prev_resp.body).unwrap();
        let addr_html = prev_json["data"]["formatted_billing_address"]
            .as_str()
            .unwrap();
        assert!(!addr_html.contains("<img"));
        assert!(!addr_html.contains("<script>"));
        assert!(addr_html.contains("&lt;img"));
        assert!(addr_html.contains("<br/>"));

        // Admin AJAX mutating action without nonce returns 403.
        let mark_ajax = cx
            .extensions_ref()
            .find_ajax_action("woocommerce_mark_order_status", true)
            .unwrap();
        let mut q_mark = PhpArray::new();
        q_mark.insert(
            Key::from_bytes(b"order_id".to_vec()),
            PhpValue::String(order.id.to_string().into_bytes()),
        );
        q_mark.insert(
            Key::from_bytes(b"status".to_vec()),
            PhpValue::String(b"completed".to_vec()),
        );
        let no_nonce_mark = (mark_ajax.handler)(
            &mut cx,
            &wprs_sdk::PluginAjaxRequest {
                action: "woocommerce_mark_order_status".into(),
                method: "GET".into(),
                query: q_mark.clone(),
                user_id: 1,
                ..Default::default()
            },
        );
        assert_eq!(no_nonce_mark.status, 403);
        // With valid nonce it succeeds (302 redirect).
        let valid_mark_nonce = cx.host_create_nonce("woocommerce-mark-order-status");
        q_mark.insert(
            Key::from_bytes(b"_wpnonce".to_vec()),
            PhpValue::String(valid_mark_nonce.into_bytes()),
        );
        let ok_mark = (mark_ajax.handler)(
            &mut cx,
            &wprs_sdk::PluginAjaxRequest {
                action: "woocommerce_mark_order_status".into(),
                method: "GET".into(),
                query: q_mark,
                user_id: 1,
                ..Default::default()
            },
        );
        assert_eq!(ok_mark.status, 302);

        // Classic admin GET trash mutation without nonce returns 403.
        let mut q_trash = PhpArray::new();
        q_trash.insert(
            Key::from_bytes(b"action".to_vec()),
            PhpValue::String(b"trash".to_vec()),
        );
        q_trash.insert(
            Key::from_bytes(b"id".to_vec()),
            PhpValue::String(order.id.to_string().into_bytes()),
        );
        let trash_resp = admin_classic_orders::handle_wc_orders(
            &mut cx,
            &AdminPageRequest {
                method: "GET".into(),
                query: q_trash,
                ..Default::default()
            },
        );
        assert!(matches!(
            trash_resp,
            AdminPageResponse::Error { status: 403, .. }
        ));

        // 2. Coupon individual_use stacking blocked in both directions.
        let p_simple = catalog::create_product(
            &mut cx,
            catalog::Product {
                name: "CouponTestItem".into(),
                regular_price_cents: 10_000,
                ..Default::default()
            },
        )
        .unwrap();
        let _ = coupons::create_coupon(
            &mut cx,
            coupons::Coupon {
                code: "SOLO10".into(),
                discount_type: coupons::DiscountType::Percent,
                amount: 1000,
                individual_use: true,
                ..Default::default()
            },
        )
        .unwrap();
        let _ = coupons::create_coupon(
            &mut cx,
            coupons::Coupon {
                code: "STACK5".into(),
                discount_type: coupons::DiscountType::Percent,
                amount: 500,
                individual_use: false,
                ..Default::default()
            },
        )
        .unwrap();
        let mut csess = cart::load_session(&mut cx, "coupon_sec_sess").unwrap();
        cart::add_to_cart(&mut cx, &mut csess, p_simple.id, 0, 1).unwrap();
        cart::apply_coupon_to_cart(&mut cx, &mut csess, "SOLO10").unwrap();
        assert!(
            cart::apply_coupon_to_cart(&mut cx, &mut csess, "STACK5").is_err(),
            "Must reject stacking a regular coupon on top of an individual_use coupon"
        );
        // Even if forced into session, compute_cart_totals must only apply SOLO10 (10%, not 15%).
        csess.applied_coupons.push("STACK5".into());
        let totals = cart::compute_cart_totals(&mut cx, &csess, &st).unwrap();
        assert_eq!(totals.coupons.len(), 1);
        assert_eq!(totals.discount_total_cents, 1000);

        // 3. CSV formula injection neutralized while preserving negative numbers.
        let csv_line = csv_io::format_csv_row(&[
            "=CMD|' /C calc'!A0",
            "+SUM(1,2)",
            "-2+3",
            "-12.50",
            "@A1",
            "Normal",
        ]);
        assert_eq!(
            csv_line,
            "'=CMD|' /C calc'!A0,\"'+SUM(1,2)\",'-2+3,-12.50,'@A1,Normal\r\n"
        );

        // 4. CSPRNG random_hex(64) does not cycle 32-byte blocks.
        let r64 = crypto::random_hex(64);
        assert_eq!(r64.len(), 128);
        assert_ne!(&r64[..64], &r64[64..]);

        // 5. wc_api_keys stores hashed consumer_secret, never raw plaintext.
        let created_key =
            webhooks::create_api_key(&mut cx, 1, "Hashed Test", "read_write").unwrap();
        let db_rows = cx
            .host_db_query(&format!(
                "SELECT consumer_secret FROM wp_wc_api_keys WHERE id = {}",
                created_key.record.id
            ))
            .unwrap();
        let stored_sec = db_rows[0]["consumer_secret"].as_deref().unwrap();
        assert!(stored_sec.starts_with("sha256:"));
        assert_ne!(stored_sec, created_key.consumer_secret);
        assert!(
            webhooks::authenticate_api_key(
                &mut cx,
                &created_key.consumer_key,
                &created_key.consumer_secret
            )
            .unwrap()
            .is_some()
        );
        assert!(
            webhooks::authenticate_api_key(&mut cx, &created_key.consumer_key, "cs_wrong")
                .unwrap()
                .is_none()
        );

        // 6. LIKE wildcard escaping prevents `%` from matching unrelated products.
        let res = catalog::list_products(
            &mut cx,
            &catalog::ProductFilter {
                search: Some("%".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(res.total, 0);
    }

    #[test]
    fn perf_optimizations_storefront_hydration_sessions_cart_settings_tags_and_grids() {
        let mut cx = SqliteTestCtx::new();
        let plugin = WprsCommercePlugin;
        plugin.activate(&mut cx);
        plugin.load(&mut cx);

        // Seed 16 products: 5 variable (each with 2 variations) + 11 simple, plus a tag & cross-sell.
        let tag = tags_attrs::create_tag(
            &mut cx,
            tags_attrs::ProductTag {
                name: "FeaturedPerf".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let mut var_products = Vec::new();
        for i in 0..5 {
            let vp = catalog::create_product(
                &mut cx,
                catalog::Product {
                    name: format!("Var Tee {i}"),
                    product_type: catalog::ProductType::Variable,
                    regular_price_cents: 2500 + i * 100,
                    status: "publish".into(),
                    ..Default::default()
                },
            )
            .unwrap();
            let _ = catalog::create_variation(
                &mut cx,
                catalog::ProductVariation {
                    product_id: vp.id,
                    sku: format!("VT-{i}-S"),
                    regular_price_cents: 2400 + i * 100,
                    ..Default::default()
                },
            )
            .unwrap();
            let _ = catalog::create_variation(
                &mut cx,
                catalog::ProductVariation {
                    product_id: vp.id,
                    sku: format!("VT-{i}-L"),
                    regular_price_cents: 2800 + i * 100,
                    ..Default::default()
                },
            )
            .unwrap();
            var_products.push(vp);
        }
        let mut simple_products = Vec::new();
        for i in 0..11 {
            let sp = catalog::create_product(
                &mut cx,
                catalog::Product {
                    name: format!("Simple Mug {i}"),
                    regular_price_cents: 1500 + i * 50,
                    status: "publish".into(),
                    ..Default::default()
                },
            )
            .unwrap();
            simple_products.push(sp);
        }
        tags_attrs::set_product_tags(&mut cx, simple_products[0].id, &[tag.id]).unwrap();
        tags_attrs::set_product_relations(
            &mut cx,
            simple_products[0].id,
            "cross_sell",
            &[simple_products[1].id],
        )
        .unwrap();

        let route = cx.extensions_ref().frontend_routes[0].clone();

        // 1 & 2. Anonymous GET /cart/ and GET /checkout/: ZERO DB writes, ZERO session rows,
        // no 200-product interactivity JSON bomb, valid cached locale maps in checkout boot JSON.
        cx.current_user = 0;
        let st_init = settings::load_settings_arc(&mut cx);
        let _ = payments::enabled_gateways_with_custom(&cx, &st_init);
        cx.reset_db_counters();
        let cart_resp = (route.handler)(
            &mut cx,
            &PluginFrontendRequest {
                method: "GET".into(),
                path: "/cart/".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(cart_resp.status, 200);
        assert_eq!(
            cx.db_executes, 0,
            "Anonymous GET /cart/ must not write to wp_wc_sessions"
        );
        assert_eq!(
            cx.db_queries, 0,
            "Anonymous GET /cart/ must not query wp_wc_sessions or products"
        );
        let cart_html = String::from_utf8_lossy(&cart_resp.body);
        assert!(
            !cart_html.contains("wp-script-module-data-@wordpress/interactivity"),
            "/cart/ should skip the product interactivity importmap/state"
        );

        cx.reset_db_counters();
        let checkout_resp = (route.handler)(
            &mut cx,
            &PluginFrontendRequest {
                method: "GET".into(),
                path: "/checkout/".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(checkout_resp.status, 200);
        assert_eq!(
            cx.db_executes, 0,
            "Anonymous GET /checkout/ must not write to wp_wc_sessions"
        );
        let checkout_html = String::from_utf8_lossy(&checkout_resp.body);
        assert!(
            !checkout_html.contains("wp-script-module-data-@wordpress/interactivity"),
            "/checkout/ should skip the product interactivity importmap/state"
        );
        let marker = "<script id=\"wprs-ssr-checkout-data\" type=\"application/json\">";
        let start = checkout_html.find(marker).unwrap() + marker.len();
        let end = checkout_html[start..].find("</script>").unwrap() + start;
        let boot_json: JsonValue = serde_json::from_str(&checkout_html[start..end]).unwrap();
        assert!(boot_json["statesMap"]["US"].as_array().unwrap().len() >= 51);
        assert_eq!(boot_json["postcodeLabels"]["US"], "ZIP Code");

        // Verify wp_wc_sessions still has 0 rows after anonymous GET /cart/ and /checkout/.
        let sess_rows = cx
            .host_db_query("SELECT COUNT(*) AS cnt FROM wp_wc_sessions")
            .unwrap();
        assert_eq!(sess_rows[0]["cnt"].as_deref(), Some("0"));

        // Anonymous GET /my-account/ and /order-tracking/: zero product DB queries and empty products map.
        for path in ["/my-account/", "/order-tracking/"] {
            cx.reset_db_counters();
            let resp = (route.handler)(
                &mut cx,
                &PluginFrontendRequest {
                    method: "GET".into(),
                    path: path.into(),
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(resp.status, 200);
            assert_eq!(cx.db_executes, 0, "GET {path} must not write to DB");
            assert_eq!(
                cx.db_queries, 0,
                "Anonymous GET {path} must not query products or sessions"
            );
            let html = String::from_utf8_lossy(&resp.body);
            let im = "<script type=\"application/json\" id=\"wp-script-module-data-@wordpress/interactivity\">";
            let s = html.find(im).unwrap() + im.len();
            let e = html[s..].find("</script>").unwrap() + s;
            let state_json: JsonValue = serde_json::from_str(&html[s..e]).unwrap();
            assert_eq!(
                state_json["state"]["woocommerce/products"]["products"]
                    .as_object()
                    .unwrap()
                    .len(),
                0,
                "{path} must hydrate zero products"
            );
        }

        // Anonymous GET /shop/: hydrates ONLY the 12 visible page products (not all 16) and
        // never writes to wp_wc_sessions.
        cx.reset_db_counters();
        let shop_resp = (route.handler)(
            &mut cx,
            &PluginFrontendRequest {
                method: "GET".into(),
                path: "/shop/".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(shop_resp.status, 200);
        assert_eq!(cx.db_executes, 0, "GET /shop/ must not write to DB");
        let shop_html = String::from_utf8_lossy(&shop_resp.body);
        let im = "<script type=\"application/json\" id=\"wp-script-module-data-@wordpress/interactivity\">";
        let s = shop_html.find(im).unwrap() + im.len();
        let e = shop_html[s..].find("</script>").unwrap() + s;
        let shop_state: JsonValue = serde_json::from_str(&shop_html[s..e]).unwrap();
        assert_eq!(
            shop_state["state"]["woocommerce/products"]["products"]
                .as_object()
                .unwrap()
                .len(),
            12,
            "/shop/ must hydrate only the 12 visible products on page 1"
        );

        // Anonymous GET /product/<slug>/: hydrates only the visible single product (+ related/upsells),
        // never all 16 catalog products, and writes 0 rows to wp_wc_sessions.
        cx.reset_db_counters();
        let prod_path = format!("/product/{}/", simple_products[0].slug);
        let prod_resp = (route.handler)(
            &mut cx,
            &PluginFrontendRequest {
                method: "GET".into(),
                path: prod_path,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(prod_resp.status, 200);
        assert_eq!(
            cx.db_executes, 0,
            "GET /product/<slug>/ must not write to DB"
        );
        let prod_html = String::from_utf8_lossy(&prod_resp.body);
        let ps = prod_html.find(im).unwrap() + im.len();
        let pe = prod_html[ps..].find("</script>").unwrap() + ps;
        let prod_state: JsonValue = serde_json::from_str(&prod_html[ps..pe]).unwrap();
        let hydrated_prod_map = prod_state["state"]["woocommerce/products"]["products"]
            .as_object()
            .unwrap();
        assert!(hydrated_prod_map.contains_key(&simple_products[0].id.to_string()));
        assert!(
            hydrated_prod_map.len() <= 5,
            "/product/<slug>/ must hydrate only the visible product + up to 4 related/upsell items, got {}",
            hydrated_prod_map.len()
        );

        // 5b. Batched variation fetch in storefront_templates::render_shop_or_archive_html:
        // Rendering 5 variable products must run 1 batched variation query, not 5 N+1 queries.
        let var_page = catalog::ProductPage {
            products: var_products.clone(),
            total: 5,
            page: 1,
            per_page: 12,
        };
        let st_arc = settings::load_settings_arc(&mut cx);
        cx.reset_db_counters();
        let grid_html = storefront_templates::render_shop_or_archive_html(
            &mut cx,
            &var_page,
            &st_arc,
            &storefront_templates::ArchiveContext::default(),
        );
        assert!(grid_html.contains("Var Tee 0"));
        assert!(grid_html.contains("24.00"));
        assert!(grid_html.contains("28.00"));
        assert_eq!(
            cx.db_queries, 1,
            "5 variable products in grid must batch variations into 1 SQL query, got {}",
            cx.db_queries
        );

        // 5a. Cached get_product_tags: warm hit does 0 SQL queries with accurate counts,
        // and invalidates immediately on set_product_tags.
        let cold_tags = tags_attrs::get_product_tags(&mut cx, simple_products[0].id).unwrap();
        assert_eq!(cold_tags.len(), 1);
        assert_eq!(cold_tags[0].name, "FeaturedPerf");
        assert_eq!(cold_tags[0].count, 1);

        cx.reset_db_counters();
        let warm_tags = tags_attrs::get_product_tags(&mut cx, simple_products[0].id).unwrap();
        assert_eq!(warm_tags, cold_tags);
        assert_eq!(
            cx.total_db_statements(),
            0,
            "Warm get_product_tags must hit TagsAttrsCache with 0 SQL statements"
        );

        // Link a second product to the same tag -> cache invalidates and count becomes 2.
        tags_attrs::set_product_tags(&mut cx, simple_products[1].id, &[tag.id]).unwrap();
        let updated_tags = tags_attrs::get_product_tags(&mut cx, simple_products[0].id).unwrap();
        assert_eq!(updated_tags[0].count, 2);

        // 4. load_settings_arc returns the exact same Arc allocation on warm hits and refreshes on save.
        let s1 = settings::load_settings_arc(&mut cx);
        let s2 = settings::load_settings_arc(&mut cx);
        assert!(std::sync::Arc::ptr_eq(&s1, &s2));
        let mut modified = (*s1).clone();
        modified.currency = "CAD".into();
        settings::save_settings(&mut cx, &modified).unwrap();
        let s3 = settings::load_settings_arc(&mut cx);
        assert!(!std::sync::Arc::ptr_eq(&s1, &s3));
        assert_eq!(s3.currency, "CAD");

        // 3. cart.rs: compute_cart_totals_with_context skips cross_sell query, compute_cart_totals
        // preserves cross_sell_ids, and guarded external fee/shipping/tax hooks still fire when registered.
        let mut sess = cart::CartSession::new("perf_cart_sess_01");
        cart::add_to_cart(&mut cx, &mut sess, simple_products[0].id, 0, 1).unwrap();
        let ctx_bundle = cart::compute_cart_totals_with_context(&mut cx, &sess, &s3).unwrap();
        assert!(
            ctx_bundle.totals.cross_sell_ids.is_empty(),
            "compute_cart_totals_with_context must skip lazy cross-sell fetching"
        );
        let full_totals = cart::compute_cart_totals(&mut cx, &sess, &s3).unwrap();
        assert_eq!(full_totals.cross_sell_ids, vec![simple_products[1].id]);

        // Register external fee, shipping rate, and tax line hooks -> guarded blocks must execute!
        wprs_sdk::hooks::add_action_dynamic(
            &mut cx,
            "woocommerce_cart_calculate_fees",
            10,
            3,
            |cx: &mut SqliteTestCtx, _args: &[PhpValue]| {
                cx.host_shared_state()
                    .get_or_init(wprs_sdk::ExternalCartFeesRegistry::default)
                    .push_current(wprs_sdk::ExternalCartFee {
                        name: "Handling".into(),
                        amount_cents: 250,
                        taxable: false,
                    });
            },
        );
        wprs_sdk::hooks::add_filter_dynamic(
            &mut cx,
            "wprs_commerce_shipping_rates",
            10,
            2,
            |_cx: &mut SqliteTestCtx, _args: &[PhpValue]| {
                PhpValue::String(
                    br#"[{"id":"ext:courier","label":"Courier","cost_cents":500,"taxable":false}]"#
                        .to_vec(),
                )
            },
        );
        wprs_sdk::hooks::add_filter_dynamic(
            &mut cx,
            "wprs_commerce_tax_lines",
            10,
            2,
            |_cx: &mut SqliteTestCtx, _args: &[PhpValue]| {
                PhpValue::String(
                    br#"[{"label":"Eco Tax","amount_cents":100,"rate_bps":100}]"#.to_vec(),
                )
            },
        );
        let hooked = cart::compute_cart_totals_with_context(&mut cx, &sess, &s3).unwrap();
        assert_eq!(hooked.totals.shipping_total_cents, 500);
        assert_eq!(hooked.totals.tax_total_cents, 100);
        // subtotal (1500) + shipping (500) + fee (250) + tax (100) = 2350
        assert_eq!(hooked.totals.total_cents, 2350);
    }

    #[test]
    fn security_cod_default_disabled_digital_rejected_and_on_hold() {
        let mut cx = SqliteTestCtx::new();
        WprsCommercePlugin.activate(&mut cx);
        WprsCommercePlugin.load(&mut cx);

        // 1. Default settings must disable COD.
        let default_st = settings::load_settings(&mut cx);
        assert!(!default_st.cod_enabled);

        let ebook = catalog::create_product(
            &mut cx,
            catalog::Product {
                name: "Paid Ebook".into(),
                regular_price_cents: 1999,
                virtual_product: true,
                downloadable: true,
                downloads: vec![catalog::DownloadFile {
                    id: "ebook-1".into(),
                    name: "Book.pdf".into(),
                    file: "https://cdn.example.com/book.pdf".into(),
                }],
                ..Default::default()
            },
        )
        .unwrap();
        let physical = catalog::create_product(
            &mut cx,
            catalog::Product {
                name: "Physical Mug".into(),
                regular_price_cents: 1500,
                virtual_product: false,
                downloadable: false,
                ..Default::default()
            },
        )
        .unwrap();

        let billing = cart::Address {
            first_name: "Mallory".into(),
            email: "mallory@example.com".into(),
            country: "US".into(),
            postcode: "94107".into(),
            ..Default::default()
        };

        // 2. COD rejected when disabled by default.
        let k_def = cart::generate_signed_session_key(&mut cx);
        let mut s_def = cart::load_session(&mut cx, &k_def).unwrap();
        cart::add_to_cart(&mut cx, &mut s_def, physical.id, 0, 1).unwrap();
        assert!(
            orders::place_order_from_cart(
                &mut cx,
                &mut s_def,
                orders::CheckoutInput {
                    billing: billing.clone(),
                    payment_method: "cod".into(),
                    ..Default::default()
                },
            )
            .is_err()
        );

        // 3. Even with COD explicitly enabled, paid digital-only cart MUST be rejected.
        let mut st = settings::load_settings(&mut cx);
        st.cod_enabled = true;
        settings::save_settings(&mut cx, &st).unwrap();

        let k_dig = cart::generate_signed_session_key(&mut cx);
        let mut s_dig = cart::load_session(&mut cx, &k_dig).unwrap();
        cart::add_to_cart(&mut cx, &mut s_dig, ebook.id, 0, 1).unwrap();
        let dig_err = orders::place_order_from_cart(
            &mut cx,
            &mut s_dig,
            orders::CheckoutInput {
                billing: billing.clone(),
                payment_method: "cod".into(),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(dig_err.contains("not available for virtual or downloadable"));

        // 4. Physical COD order transitions to `on-hold` (NOT `processing`) and stays unpaid.
        let k_phys = cart::generate_signed_session_key(&mut cx);
        let mut s_phys = cart::load_session(&mut cx, &k_phys).unwrap();
        cart::add_to_cart(&mut cx, &mut s_phys, physical.id, 0, 1).unwrap();
        let phys_res = orders::place_order_from_cart(
            &mut cx,
            &mut s_phys,
            orders::CheckoutInput {
                billing: billing.clone(),
                payment_method: "cod".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(phys_res.order.status, "on-hold");
        assert!(phys_res.order.date_paid.is_empty());

        // 5. Unpaid order with empty date_paid cannot grant digital downloads even if status is forced.
        let k_bacs = cart::generate_signed_session_key(&mut cx);
        let mut s_bacs = cart::load_session(&mut cx, &k_bacs).unwrap();
        cart::add_to_cart(&mut cx, &mut s_bacs, ebook.id, 0, 1).unwrap();
        let bacs_res = orders::place_order_from_cart(
            &mut cx,
            &mut s_bacs,
            orders::CheckoutInput {
                billing,
                payment_method: "bacs".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(bacs_res.order.status, "on-hold");
        assert!(
            downloads::list_downloads_for_order(&mut cx, bacs_res.order.id)
                .unwrap()
                .is_empty()
        );

        let mut forged_unpaid = bacs_res.order.clone();
        forged_unpaid.status = "processing".into();
        forged_unpaid.date_paid = String::new();
        assert!(
            downloads::grant_downloads_for_order(&mut cx, &forged_unpaid)
                .unwrap()
                .is_empty()
        );

        // Once legitimately confirmed paid via update_order_status, downloads are granted.
        orders::update_order_status(&mut cx, bacs_res.order.id, "processing", None, "Admin")
            .unwrap();
        assert_eq!(
            downloads::list_downloads_for_order(&mut cx, bacs_res.order.id)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn security_classic_admin_get_mutations_require_csrf_nonce() {
        let mut cx = SqliteTestCtx::new();
        WprsCommercePlugin.activate(&mut cx);
        WprsCommercePlugin.load(&mut cx);

        let coupon = coupons::create_coupon(
            &mut cx,
            coupons::Coupon {
                code: "CSRF10".into(),
                discount_type: coupons::DiscountType::Percent,
                amount: 10,
                ..Default::default()
            },
        )
        .unwrap();
        let cat = catalog::create_category(
            &mut cx,
            catalog::ProductCategory {
                name: "CsrfCat".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let tag = tags_attrs::create_tag(
            &mut cx,
            tags_attrs::ProductTag {
                name: "CsrfTag".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let attr = tags_attrs::create_attribute(
            &mut cx,
            tags_attrs::GlobalAttribute {
                name: "CsrfAttr".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let term = tags_attrs::create_attribute_term(
            &mut cx,
            tags_attrs::AttributeTerm {
                attribute_id: attr.id,
                name: "CsrfTerm".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let prod = catalog::create_product(
            &mut cx,
            catalog::Product {
                name: "ReviewProd".into(),
                regular_price_cents: 1000,
                ..Default::default()
            },
        )
        .unwrap();
        let rev = catalog::create_review(
            &mut cx,
            catalog::ProductReview {
                product_id: prod.id,
                reviewer_name: "Alice".into(),
                reviewer_email: "alice@example.com".into(),
                rating: 5,
                review_text: "Great!".into(),
                status: "pending".into(),
                ..Default::default()
            },
        )
        .unwrap();

        // Seed a brand via POST with valid admin nonce
        let brands_page = cx.extensions_ref().find_admin_page("wc-brands").unwrap();
        let mut bpost = PhpArray::new();
        bpost.insert(
            Key::from_bytes(b"wprs_commerce_nonce".to_vec()),
            PhpValue::String(b"nonce:wprs_commerce_admin".to_vec()),
        );
        bpost.insert(
            Key::from_bytes(b"tag-name".to_vec()),
            PhpValue::String(b"CsrfBrand".to_vec()),
        );
        let _ = (brands_page.handler)(
            &mut cx,
            &AdminPageRequest {
                method: "POST".into(),
                post: bpost,
                ..Default::default()
            },
        );

        let get_page = |cx: &mut SqliteTestCtx, slug: &str, params: &[(&str, &str)]| {
            let page = cx.extensions_ref().find_admin_page(slug).unwrap();
            let mut query = PhpArray::new();
            for (k, v) in params {
                query.insert(
                    Key::from_bytes(k.as_bytes().to_vec()),
                    PhpValue::String(v.as_bytes().to_vec()),
                );
            }
            (page.handler)(
                cx,
                &AdminPageRequest {
                    method: "GET".into(),
                    query,
                    ..Default::default()
                },
            )
        };

        // 1. Un-nonced GET mutations MUST return 403 on all 6 screens and preserve records.
        let cid_s = coupon.id.to_string();
        assert!(matches!(
            get_page(
                &mut cx,
                "wc-coupons",
                &[("action", "trash"), ("id", &cid_s)]
            ),
            AdminPageResponse::Error { status: 403, .. }
        ));
        assert!(
            coupons::get_coupon_by_code(&mut cx, "CSRF10")
                .unwrap()
                .is_some()
        );

        let cat_s = cat.id.to_string();
        assert!(matches!(
            get_page(
                &mut cx,
                "wc-categories",
                &[("action", "delete"), ("tag_ID", &cat_s)]
            ),
            AdminPageResponse::Error { status: 403, .. }
        ));
        assert!(
            catalog::list_categories(&mut cx)
                .unwrap()
                .iter()
                .any(|c| c.id == cat.id)
        );

        let tag_s = tag.id.to_string();
        assert!(matches!(
            get_page(
                &mut cx,
                "wc-tags",
                &[("action", "delete"), ("tag_ID", &tag_s)]
            ),
            AdminPageResponse::Error { status: 403, .. }
        ));
        assert!(
            tags_attrs::list_tags(&mut cx)
                .unwrap()
                .iter()
                .any(|t| t.id == tag.id)
        );

        assert!(matches!(
            get_page(
                &mut cx,
                "wc-brands",
                &[("action", "delete"), ("tag_ID", "1")]
            ),
            AdminPageResponse::Error { status: 403, .. }
        ));

        let attr_s = attr.id.to_string();
        let term_s = term.id.to_string();
        assert!(matches!(
            get_page(
                &mut cx,
                "wc-attributes",
                &[
                    ("attribute_id", &attr_s),
                    ("action", "delete_term"),
                    ("term_id", &term_s)
                ]
            ),
            AdminPageResponse::Error { status: 403, .. }
        ));
        assert_eq!(
            tags_attrs::list_attribute_terms(&mut cx, attr.id)
                .unwrap()
                .len(),
            1
        );

        assert!(matches!(
            get_page(&mut cx, "wc-attributes", &[("delete", &attr_s)]),
            AdminPageResponse::Error { status: 403, .. }
        ));
        assert!(
            tags_attrs::list_attributes(&mut cx)
                .unwrap()
                .iter()
                .any(|a| a.id == attr.id)
        );

        let rev_s = rev.id.to_string();
        for act in ["approve", "unapprove", "spam", "trash", "delete"] {
            assert!(matches!(
                get_page(
                    &mut cx,
                    "wc-reviews",
                    &[("action", act), ("review_id", &rev_s)]
                ),
                AdminPageResponse::Error { status: 403, .. }
            ));
        }
        assert_eq!(
            catalog::list_reviews(&mut cx, Some(prod.id), None).unwrap()[0].status,
            "pending"
        );

        // 2. Rendered screens include `_wpnonce=` on action links and valid nonces succeed.
        for slug in [
            "wc-coupons",
            "wc-categories",
            "wc-tags",
            "wc-brands",
            "wc-attributes",
            "wc-reviews",
        ] {
            match get_page(&mut cx, slug, &[]) {
                AdminPageResponse::Page { content, .. } => {
                    assert!(
                        content.contains("_wpnonce="),
                        "expected _wpnonce in rendered links for {slug}"
                    );
                }
                other => panic!("expected page for {slug}, got {other:?}"),
            }
        }

        let n_coupon = format!("nonce:trash-coupon_{}", coupon.id);
        assert!(matches!(
            get_page(
                &mut cx,
                "wc-coupons",
                &[("action", "trash"), ("id", &cid_s), ("_wpnonce", &n_coupon)]
            ),
            AdminPageResponse::Redirect(_)
        ));
        assert!(
            coupons::get_coupon_by_code(&mut cx, "CSRF10")
                .unwrap()
                .is_none()
        );

        let n_rev = format!("nonce:approve-review_{}", rev.id);
        assert!(matches!(
            get_page(
                &mut cx,
                "wc-reviews",
                &[
                    ("action", "approve"),
                    ("review_id", &rev_s),
                    ("_wpnonce", &n_rev)
                ]
            ),
            AdminPageResponse::Redirect(_)
        ));
        assert_eq!(
            catalog::list_reviews(&mut cx, Some(prod.id), None).unwrap()[0].status,
            "approved"
        );
    }

    #[test]
    fn security_frontend_ajax_checkout_and_cart_require_post_and_nonce() {
        let mut cx = SqliteTestCtx::new();
        WprsCommercePlugin.activate(&mut cx);
        WprsCommercePlugin.load(&mut cx);

        let prod = catalog::create_product(
            &mut cx,
            catalog::Product {
                name: "Ajax Widget".into(),
                regular_price_cents: 2000,
                ..Default::default()
            },
        )
        .unwrap();
        let sess_key = cart::generate_signed_session_key(&mut cx);
        let mut sess = cart::load_session(&mut cx, &sess_key).unwrap();
        cart::add_to_cart(&mut cx, &mut sess, prod.id, 0, 1).unwrap();
        let fe = cx.extensions_ref().frontend_routes[0].clone();

        // 1. GET /?wc-ajax=checkout MUST be rejected with 405 and place NO order!
        let mut q = PhpArray::new();
        q.insert(
            Key::from_bytes(b"wc-ajax".to_vec()),
            PhpValue::String(b"checkout".to_vec()),
        );
        q.insert(
            Key::from_bytes(b"billing_first_name".to_vec()),
            PhpValue::String(b"Victim".to_vec()),
        );
        q.insert(
            Key::from_bytes(b"billing_email".to_vec()),
            PhpValue::String(b"victim@example.com".to_vec()),
        );
        q.insert(
            Key::from_bytes(b"payment_method".to_vec()),
            PhpValue::String(b"bacs".to_vec()),
        );
        let get_co = (fe.handler)(
            &mut cx,
            &PluginFrontendRequest {
                method: "GET".into(),
                path: "/".into(),
                raw_query: "wc-ajax=checkout".into(),
                query: q,
                cookies: vec![(cart::SESSION_COOKIE_NAME.into(), sess.session_key.clone())],
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(get_co.status, 405);
        assert!(
            orders::list_orders(&mut cx, &orders::OrderFilter::default())
                .unwrap()
                .orders
                .is_empty()
        );

        // 2. GET /?wc-ajax=add_to_cart MUST be rejected with 405!
        let mut q_add = PhpArray::new();
        q_add.insert(
            Key::from_bytes(b"wc-ajax".to_vec()),
            PhpValue::String(b"add_to_cart".to_vec()),
        );
        q_add.insert(
            Key::from_bytes(b"product_id".to_vec()),
            PhpValue::String(prod.id.to_string().into_bytes()),
        );
        let get_add = (fe.handler)(
            &mut cx,
            &PluginFrontendRequest {
                method: "GET".into(),
                path: "/".into(),
                raw_query: "wc-ajax=add_to_cart".into(),
                query: q_add,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(get_add.status, 405);

        // 3. POST /?wc-ajax=checkout WITHOUT nonce MUST be rejected with 403!
        let mut q_co = PhpArray::new();
        q_co.insert(
            Key::from_bytes(b"wc-ajax".to_vec()),
            PhpValue::String(b"checkout".to_vec()),
        );
        let mut post_no_nonce = PhpArray::new();
        post_no_nonce.insert(
            Key::from_bytes(b"billing_first_name".to_vec()),
            PhpValue::String(b"Victim".to_vec()),
        );
        post_no_nonce.insert(
            Key::from_bytes(b"billing_email".to_vec()),
            PhpValue::String(b"victim@example.com".to_vec()),
        );
        post_no_nonce.insert(
            Key::from_bytes(b"payment_method".to_vec()),
            PhpValue::String(b"bacs".to_vec()),
        );
        let post_unauth = (fe.handler)(
            &mut cx,
            &PluginFrontendRequest {
                method: "POST".into(),
                path: "/".into(),
                raw_query: "wc-ajax=checkout".into(),
                query: q_co.clone(),
                post: post_no_nonce.clone(),
                cookies: vec![(cart::SESSION_COOKIE_NAME.into(), sess.session_key.clone())],
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(post_unauth.status, 403);
        assert!(
            orders::list_orders(&mut cx, &orders::OrderFilter::default())
                .unwrap()
                .orders
                .is_empty()
        );

        // 4. POST /?wc-ajax=checkout WITH valid nonce succeeds!
        let mut post_ok = post_no_nonce;
        post_ok.insert(
            Key::from_bytes(b"woocommerce-process-checkout-nonce".to_vec()),
            PhpValue::String(b"nonce:woocommerce-process_checkout".to_vec()),
        );
        let ok_resp = (fe.handler)(
            &mut cx,
            &PluginFrontendRequest {
                method: "POST".into(),
                path: "/".into(),
                raw_query: "wc-ajax=checkout".into(),
                query: q_co,
                post: post_ok,
                cookies: vec![(cart::SESSION_COOKIE_NAME.into(), sess.session_key.clone())],
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(ok_resp.status, 200);
        let ok_json: JsonValue = serde_json::from_slice(&ok_resp.body).unwrap();
        assert_eq!(ok_json["result"], "success");
        assert_eq!(
            orders::list_orders(&mut cx, &orders::OrderFilter::default())
                .unwrap()
                .orders
                .len(),
            1
        );
    }

    #[test]
    fn security_admin_media_modal_dom_xss_and_url_validation() {
        let mut cx = SqliteTestCtx::new();
        WprsCommercePlugin.activate(&mut cx);
        let html = wc_settings_js::media_library_modal_html(&mut cx);
        assert!(
            !html.contains("d.innerHTML"),
            "must not use div.innerHTML as attribute escaper"
        );
        assert!(html.contains("&quot;"), "esc() must escape double quotes");
        assert!(html.contains("&#39;"), "esc() must escape single quotes");
        assert!(
            html.contains("function safeUrl("),
            "must validate attachment URLs via safeUrl()"
        );
        assert!(
            html.contains("^(https?:\\/\\/|\\/(?!\\/))"),
            "safeUrl must allow only http(s):// or /"
        );
    }

    #[test]
    fn security_payment_webhooks_paid_status_amount_currency_terminal_and_replay() {
        let mut cx = SqliteTestCtx::new();
        WprsCommercePlugin.activate(&mut cx);
        WprsCommercePlugin.load(&mut cx);

        let mut st = settings::load_settings(&mut cx);
        st.stripe_enabled = true;
        st.stripe_webhook_secret = "whsec_sec_test".into();
        st.square_enabled = true;
        st.square_webhook_signature_key = "sq_key_sec_test".into();
        st.btcpay_enabled = true;
        st.btcpay_webhook_secret = "btc_key_sec_test".into();
        settings::save_settings(&mut cx, &st).unwrap();

        let ebook = catalog::create_product(
            &mut cx,
            catalog::Product {
                name: "Webhook Ebook".into(),
                regular_price_cents: 2500,
                virtual_product: true,
                downloadable: true,
                downloads: vec![catalog::DownloadFile {
                    id: "wh-dl".into(),
                    name: "Guide.pdf".into(),
                    file: "https://cdn.example.com/guide.pdf".into(),
                }],
                ..Default::default()
            },
        )
        .unwrap();

        let make_order = |cx: &mut SqliteTestCtx, pm: &str| {
            orders::create_order_direct(
                cx,
                cart::Address {
                    first_name: "Bob".into(),
                    email: "bob@example.com".into(),
                    ..Default::default()
                },
                cart::Address::default(),
                pm,
                "on-hold",
                vec![(ebook.id, 0, 1)],
                "",
            )
            .unwrap()
        };

        let stripe_ord = make_order(&mut cx, "bacs");
        let sign_stripe = |ts: i64, payload: &str| {
            let signed = format!("{ts}.{payload}");
            let sig = crypto::hmac_sha256_hex("whsec_sec_test", signed.as_bytes());
            format!("t={ts},v1={sig}")
        };

        // Stripe 1: checkout.session.completed with payment_status="unpaid" MUST NOT fulfill or grant downloads!
        let unpaid_payload = json!({
            "id": "evt_unpaid_1",
            "type": "checkout.session.completed",
            "data": {
                "object": {
                    "id": "cs_unpaid",
                    "payment_status": "unpaid",
                    "amount_total": stripe_ord.total_cents,
                    "currency": "usd",
                    "metadata": { "order_id": stripe_ord.id.to_string() }
                }
            }
        })
        .to_string();
        let unpaid_hdr = sign_stripe(cx.now, &unpaid_payload);
        let res_unpaid =
            payments::handle_stripe_webhook(&mut cx, unpaid_payload.as_bytes(), &unpaid_hdr)
                .unwrap();
        assert_eq!(res_unpaid["ignored"], true);
        assert_eq!(
            orders::get_order(&mut cx, stripe_ord.id)
                .unwrap()
                .unwrap()
                .status,
            "on-hold"
        );
        assert!(
            downloads::list_downloads_for_order(&mut cx, stripe_ord.id)
                .unwrap()
                .is_empty()
        );

        // Stripe 2: mismatched amount rejected!
        let bad_amt_payload = json!({
            "id": "evt_badamt_1",
            "type": "checkout.session.completed",
            "data": {
                "object": {
                    "id": "cs_badamt",
                    "payment_status": "paid",
                    "amount_total": 100,
                    "currency": "usd",
                    "metadata": { "order_id": stripe_ord.id.to_string() }
                }
            }
        })
        .to_string();
        let bad_amt_hdr = sign_stripe(cx.now, &bad_amt_payload);
        assert!(
            payments::handle_stripe_webhook(&mut cx, bad_amt_payload.as_bytes(), &bad_amt_hdr)
                .is_err()
        );

        // Stripe 3: valid paid webhook transitions order to processing and grants download.
        let paid_payload = json!({
            "id": "evt_paid_1",
            "type": "checkout.session.completed",
            "data": {
                "object": {
                    "id": "cs_paid",
                    "payment_intent": "pi_paid_ok",
                    "payment_status": "paid",
                    "amount_total": stripe_ord.total_cents,
                    "currency": "usd",
                    "metadata": { "order_id": stripe_ord.id.to_string() }
                }
            }
        })
        .to_string();
        let paid_hdr = sign_stripe(cx.now, &paid_payload);
        let ok =
            payments::handle_stripe_webhook(&mut cx, paid_payload.as_bytes(), &paid_hdr).unwrap();
        assert_eq!(ok["received"], true);
        assert_eq!(
            orders::get_order(&mut cx, stripe_ord.id)
                .unwrap()
                .unwrap()
                .status,
            "processing"
        );
        assert_eq!(
            downloads::list_downloads_for_order(&mut cx, stripe_ord.id)
                .unwrap()
                .len(),
            1
        );

        // Stripe 4: replaying same event OR sending a new event against a refunded order MUST NOT regress!
        orders::update_order_status(&mut cx, stripe_ord.id, "refunded", None, "Admin").unwrap();
        let replay =
            payments::handle_stripe_webhook(&mut cx, paid_payload.as_bytes(), &paid_hdr).unwrap();
        assert_eq!(replay["ignored"], true);
        assert_eq!(
            orders::get_order(&mut cx, stripe_ord.id)
                .unwrap()
                .unwrap()
                .status,
            "refunded"
        );

        // Square: attacker-supplied x-square-notification-url MUST NOT be trusted for HMAC verification!
        let v3 = cx
            .extensions_ref()
            .rest_routes
            .iter()
            .find(|r| r.namespace == "/wc/v3")
            .unwrap()
            .clone();
        let sq_ord = make_order(&mut cx, "bacs");
        let sq_payload = json!({
            "event_id": "sq_sec_evt_1",
            "created_at": chrono::DateTime::from_timestamp(cx.now, 0).unwrap().to_rfc3339(),
            "type": "payment.completed",
            "data": {
                "object": {
                    "payment": {
                        "id": "sq_sec_pay_1",
                        "status": "COMPLETED",
                        "reference_id": sq_ord.order_number,
                        "amount_money": { "amount": sq_ord.total_cents, "currency": "USD" }
                    }
                }
            }
        })
        .to_string();
        let attacker_url = "https://attacker.invalid/hook";
        let mut attacker_msg = attacker_url.as_bytes().to_vec();
        attacker_msg.extend_from_slice(sq_payload.as_bytes());
        let attacker_sig = crypto::sign_webhook_base64("sq_key_sec_test", &attacker_msg);
        let bad_sq_url = (v3.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "POST".into(),
                route: "/wc/v3/webhooks/square".into(),
                headers: vec![
                    ("x-square-notification-url".into(), attacker_url.into()),
                    ("x-square-hmacsha256-signature".into(), attacker_sig),
                ],
                body: sq_payload.as_bytes().to_vec(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(bad_sq_url.status, 401);

        // Square: valid canonical URL succeeds, then refunded order is NOT regressed by replay or new event.
        let canon_url = "https://shop.wprs.dev/wp-json/wc/v3/webhooks/square";
        let mut canon_msg = canon_url.as_bytes().to_vec();
        canon_msg.extend_from_slice(sq_payload.as_bytes());
        let canon_sig = crypto::sign_webhook_base64("sq_key_sec_test", &canon_msg);
        let ok_sq = (v3.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "POST".into(),
                route: "/wc/v3/webhooks/square".into(),
                headers: vec![("x-square-hmacsha256-signature".into(), canon_sig.clone())],
                body: sq_payload.as_bytes().to_vec(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(ok_sq.status, 200);
        assert_eq!(
            orders::get_order(&mut cx, sq_ord.id)
                .unwrap()
                .unwrap()
                .status,
            "processing"
        );

        orders::update_order_status(&mut cx, sq_ord.id, "refunded", None, "Admin").unwrap();
        let sq_replay = (v3.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "POST".into(),
                route: "/wc/v3/webhooks/square".into(),
                headers: vec![("x-square-hmacsha256-signature".into(), canon_sig)],
                body: sq_payload.as_bytes().to_vec(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(sq_replay.status, 200);
        assert_eq!(
            orders::get_order(&mut cx, sq_ord.id)
                .unwrap()
                .unwrap()
                .status,
            "refunded"
        );

        // BTCPay: amount mismatch rejected (400), stale timestamp rejected (401), valid succeeds, replay ignored.
        let btc_ord = make_order(&mut cx, "bacs");
        let bad_btc_payload = json!({
            "deliveryId": "btc_bad_1",
            "timestamp": cx.now,
            "type": "InvoiceSettled",
            "invoiceId": "inv_bad",
            "amount": "1.00",
            "currency": "USD",
            "metadata": { "wprsOrderId": btc_ord.id }
        })
        .to_string();
        let bad_btc_sig = format!(
            "sha256={}",
            crypto::hmac_sha256_hex("btc_key_sec_test", bad_btc_payload.as_bytes())
        );
        let bad_btc_resp = (v3.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "POST".into(),
                route: "/wc/v3/webhooks/btcpay".into(),
                headers: vec![("btcpay-sig".into(), bad_btc_sig)],
                body: bad_btc_payload.as_bytes().to_vec(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(bad_btc_resp.status, 400);

        let stale_btc_payload = json!({
            "deliveryId": "btc_stale_1",
            "timestamp": cx.now - 9999,
            "type": "InvoiceSettled",
            "invoiceId": "inv_stale",
            "amount": money::cents_to_decimal_str(btc_ord.total_cents, "USD"),
            "currency": "USD",
            "metadata": { "wprsOrderId": btc_ord.id }
        })
        .to_string();
        let stale_sig = format!(
            "sha256={}",
            crypto::hmac_sha256_hex("btc_key_sec_test", stale_btc_payload.as_bytes())
        );
        let stale_resp = (v3.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "POST".into(),
                route: "/wc/v3/webhooks/btcpay".into(),
                headers: vec![("btcpay-sig".into(), stale_sig)],
                body: stale_btc_payload.as_bytes().to_vec(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(stale_resp.status, 401);
    }

    #[test]
    fn security_cart_session_fixation_owner_binding_and_login_rotation() {
        let mut cx = SqliteTestCtx::new();
        WprsCommercePlugin.activate(&mut cx);
        WprsCommercePlugin.load(&mut cx);

        let prod = catalog::create_product(
            &mut cx,
            catalog::Product {
                name: "Private Cart Item".into(),
                regular_price_cents: 3000,
                ..Default::default()
            },
        )
        .unwrap();

        let store = cx
            .extensions_ref()
            .rest_routes
            .iter()
            .find(|r| r.namespace == "/wc/store/v1")
            .unwrap()
            .clone();

        // 1. Caller-chosen unsigned Cart-Token MUST be rejected (server mints fresh signed token).
        cx.current_user = 0;
        let fix_resp = (store.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "GET".into(),
                route: "/wc/store/v1/cart".into(),
                headers: vec![("cart-token".into(), "attacker_chosen_key_12345".into())],
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(fix_resp.status, 200);
        let minted_tok = fix_resp
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("cart-token"))
            .map(|(_, v)| v.clone())
            .unwrap();
        assert_ne!(minted_tok, "attacker_chosen_key_12345");
        assert!(cart::verify_signed_session_key(&mut cx, &minted_tok));

        // 2. Anonymous user adds an item to their signed session.
        let add_resp = (store.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "POST".into(),
                route: "/wc/store/v1/cart/add-item".into(),
                headers: vec![
                    ("cart-token".into(), minted_tok.clone()),
                    ("nonce".into(), "nonce:wc_store_api".into()),
                ],
                body: json!({"id": prod.id, "quantity": 1})
                    .to_string()
                    .into_bytes(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(add_resp.status, 201);

        // 3. User logs in (user_id=42) and saves billing PII -> session MUST rotate to a new key!
        cx.current_user = 42;
        let upd_resp = (store.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "POST".into(),
                route: "/wc/store/v1/cart/update-customer".into(),
                headers: vec![
                    ("cart-token".into(), minted_tok.clone()),
                    ("nonce".into(), "nonce:wc_store_api".into()),
                ],
                body: json!({
                    "billing_address": {
                        "first_name": "SecretUser42",
                        "email": "secret42@example.com"
                    }
                })
                .to_string()
                .into_bytes(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(upd_resp.status, 200);
        let rotated_tok = upd_resp
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("cart-token"))
            .map(|(_, v)| v.clone())
            .unwrap();
        assert_ne!(
            rotated_tok, minted_tok,
            "session key MUST rotate on login/user binding"
        );

        // 4. Unauthenticated attacker holding OLD anon token sees ZERO items and ZERO PII!
        cx.current_user = 0;
        let old_tok_resp = (store.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "GET".into(),
                route: "/wc/store/v1/checkout".into(),
                headers: vec![("cart-token".into(), minted_tok)],
                ..Default::default()
            },
        )
        .unwrap();
        let old_body = String::from_utf8_lossy(&old_tok_resp.body);
        assert!(!old_body.contains("SecretUser42"));
        assert!(!old_body.contains("secret42@example.com"));

        // 5. Unauthenticated attacker OR another user (99) holding ROTATED user_42 token sees ZERO PII!
        for intruder in [0u64, 99u64] {
            cx.current_user = intruder;
            let leak_resp = (store.handler)(
                &mut cx,
                &PluginRestRequest {
                    method: "GET".into(),
                    route: "/wc/store/v1/checkout".into(),
                    headers: vec![("cart-token".into(), rotated_tok.clone())],
                    ..Default::default()
                },
            )
            .unwrap();
            let leak_body = String::from_utf8_lossy(&leak_resp.body);
            assert!(!leak_body.contains("SecretUser42"));
            assert!(!leak_body.contains("secret42@example.com"));
        }

        // 6. Owner (user 42) CAN still read their own rotated session!
        cx.current_user = 42;
        let owner_resp = (store.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "GET".into(),
                route: "/wc/store/v1/checkout".into(),
                headers: vec![("cart-token".into(), rotated_tok)],
                ..Default::default()
            },
        )
        .unwrap();
        let owner_body = String::from_utf8_lossy(&owner_resp.body);
        assert!(owner_body.contains("SecretUser42"));
    }

    #[test]
    fn security_checkout_account_creation_requires_nonempty_cart_and_policy() {
        let mut cx = SqliteTestCtx::new();
        WprsCommercePlugin.activate(&mut cx);
        WprsCommercePlugin.load(&mut cx);

        let prod = catalog::create_product(
            &mut cx,
            catalog::Product {
                name: "Checkout Item".into(),
                regular_price_cents: 1500,
                ..Default::default()
            },
        )
        .unwrap();
        let fe = cx.extensions_ref().frontend_routes[0].clone();

        let submit_checkout = |cx: &mut SqliteTestCtx, sess_key: &str, email: &str| {
            let mut post = PhpArray::new();
            post.insert(
                Key::from_bytes(b"wpc_checkout_nonce".to_vec()),
                PhpValue::String(b"nonce:wprs_commerce_checkout".to_vec()),
            );
            post.insert(
                Key::from_bytes(b"billing_first_name".to_vec()),
                PhpValue::String(b"Guest".to_vec()),
            );
            post.insert(
                Key::from_bytes(b"billing_email".to_vec()),
                PhpValue::String(email.as_bytes().to_vec()),
            );
            post.insert(
                Key::from_bytes(b"billing_country".to_vec()),
                PhpValue::String(b"US".to_vec()),
            );
            post.insert(
                Key::from_bytes(b"billing_postcode".to_vec()),
                PhpValue::String(b"94107".to_vec()),
            );
            post.insert(
                Key::from_bytes(b"payment_method".to_vec()),
                PhpValue::String(b"bacs".to_vec()),
            );
            post.insert(
                Key::from_bytes(b"create_account".to_vec()),
                PhpValue::String(b"1".to_vec()),
            );
            post.insert(
                Key::from_bytes(b"account_password".to_vec()),
                PhpValue::String(b"StrongPass123!".to_vec()),
            );
            (fe.handler)(
                cx,
                &PluginFrontendRequest {
                    method: "POST".into(),
                    path: "/checkout/".into(),
                    cookies: vec![(cart::SESSION_COOKIE_NAME.into(), sess_key.to_owned())],
                    post,
                    ..Default::default()
                },
            )
            .unwrap()
        };

        cx.current_user = 0;
        let users_initial = cx.users.len();

        // 1. users_can_register = 0 + empty cart -> blocked, NO user created!
        wprs_sdk::options::update_option(&mut cx, "users_can_register", "0".to_owned()).unwrap();
        let empty_key = cart::generate_signed_session_key(&mut cx);
        let r1 = submit_checkout(&mut cx, &empty_key, "empty_bypass@example.com");
        assert_eq!(r1.status, 200);
        assert_eq!(cx.users.len(), users_initial);

        // 2. users_can_register = 0 + non-empty cart -> blocked, NO user created!
        let filled_key = cart::generate_signed_session_key(&mut cx);
        let mut s = cart::load_session(&mut cx, &filled_key).unwrap();
        cart::add_to_cart(&mut cx, &mut s, prod.id, 0, 1).unwrap();
        let r2 = submit_checkout(&mut cx, &filled_key, "policy_bypass@example.com");
        assert_eq!(r2.status, 200);
        assert_eq!(cx.users.len(), users_initial);

        // 3. users_can_register = 1 + enable_signup_and_login_from_checkout = true, but EMPTY cart -> NO user created!
        wprs_sdk::options::update_option(&mut cx, "users_can_register", "1".to_owned()).unwrap();
        let mut st = settings::load_settings(&mut cx);
        st.enable_signup_and_login_from_checkout = true;
        settings::save_settings(&mut cx, &st).unwrap();

        let r3 = submit_checkout(&mut cx, &empty_key, "empty_allowed@example.com");
        assert_eq!(r3.status, 200);
        assert_eq!(cx.users.len(), users_initial);

        // 4. Both policies enabled + non-empty cart -> order placed AND user created!
        let r4 = submit_checkout(&mut cx, &filled_key, "legit_signup@example.com");
        assert_eq!(r4.status, 302);
        assert_eq!(cx.users.len(), users_initial + 1);
        assert!(
            cx.users
                .values()
                .any(|u| u.email == "legit_signup@example.com")
        );
    }

    #[test]
    fn security_wc_v3_api_key_checks_user_caps_and_rejects_plain_http_query() {
        let mut cx = SqliteTestCtx::new();
        WprsCommercePlugin.activate(&mut cx);
        WprsCommercePlugin.load(&mut cx);

        // Create shop_manager user (id = 2) and API key for them.
        let mgr_id = cx
            .host_create_user("shopmgr", "mgr@wprs.dev", "Secret123!", "shop_manager")
            .unwrap();
        let key = webhooks::create_api_key(&mut cx, mgr_id, "Mgr Key", "read_write").unwrap();
        let basic_hdr = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD
                .encode(format!("{}:{}", key.consumer_key, key.consumer_secret))
        );
        let v3 = cx
            .extensions_ref()
            .rest_routes
            .iter()
            .find(|r| r.namespace == "/wc/v3")
            .unwrap()
            .clone();

        // Anonymous request context (auth must come purely from API key).
        cx.current_user = 0;
        cx.caps.clear();

        // 1. Active shop_manager key succeeds via Basic Auth.
        let r_ok = (v3.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "GET".into(),
                route: "/wc/v3/orders".into(),
                headers: vec![("authorization".into(), basic_hdr.clone())],
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(r_ok.status, 200);

        // 2. Query-string credentials REJECTED over plain HTTP (non-loopback)!
        let mut q = PhpArray::new();
        q.insert(
            Key::from_bytes(b"consumer_key".to_vec()),
            PhpValue::String(key.consumer_key.as_bytes().to_vec()),
        );
        q.insert(
            Key::from_bytes(b"consumer_secret".to_vec()),
            PhpValue::String(key.consumer_secret.as_bytes().to_vec()),
        );

        cx.site_url = "http://shop.example.com".into();
        let r_http_q = (v3.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "GET".into(),
                route: "/wc/v3/orders".into(),
                query: q.clone(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(r_http_q.status, 401);

        // Allowed over loopback http://127.0.0.1 and over https://
        cx.site_url = "http://127.0.0.1:8080".into();
        let r_loopback = (v3.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "GET".into(),
                route: "/wc/v3/orders".into(),
                query: q.clone(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(r_loopback.status, 200);

        cx.site_url = "https://shop.wprs.dev".into();
        let r_https_q = (v3.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "GET".into(),
                route: "/wc/v3/orders".into(),
                query: q,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(r_https_q.status, 200);

        // 3. Demoting backing user to `subscriber` MUST revoke API key access immediately (403)!
        let mut sub_caps = PhpArray::new();
        sub_caps.insert(
            Key::from_bytes(b"subscriber".to_vec()),
            PhpValue::Bool(true),
        );
        cx.user_meta.insert(
            (mgr_id, "wp_capabilities".into()),
            PhpValue::Array(sub_caps),
        );
        let r_demoted = (v3.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "GET".into(),
                route: "/wc/v3/orders".into(),
                headers: vec![("authorization".into(), basic_hdr.clone())],
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(r_demoted.status, 403);

        // 4. Deleting backing user MUST revoke API key access immediately (403)!
        cx.users.remove(&mgr_id);
        let r_deleted = (v3.handler)(
            &mut cx,
            &PluginRestRequest {
                method: "GET".into(),
                route: "/wc/v3/orders".into(),
                headers: vec![("authorization".into(), basic_hdr)],
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(r_deleted.status, 403);
    }

    #[test]
    fn security_atomic_download_stock_coupon_and_payment_failure_rollback() {
        let mut cx = SqliteTestCtx::new();
        WprsCommercePlugin.activate(&mut cx);
        WprsCommercePlugin.load(&mut cx);

        let mut st = settings::load_settings(&mut cx);
        st.stripe_enabled = true;
        st.stripe_test_mode = false;
        st.stripe_secret_key = "sk_live_rollback_test".into();
        st.download_limit_default = 1;
        settings::save_settings(&mut cx, &st).unwrap();

        let limited = catalog::create_product(
            &mut cx,
            catalog::Product {
                name: "Limited Drop".into(),
                regular_price_cents: 5000,
                manage_stock: true,
                stock_quantity: 2,
                backorders: "no".into(),
                downloadable: true,
                downloads: vec![catalog::DownloadFile {
                    id: "dl-once".into(),
                    name: "Asset.zip".into(),
                    file: "https://cdn.example.com/asset.zip".into(),
                }],
                ..Default::default()
            },
        )
        .unwrap();
        coupons::create_coupon(
            &mut cx,
            coupons::Coupon {
                code: "ONCE10".into(),
                discount_type: coupons::DiscountType::Percent,
                amount: 10,
                usage_limit: 1,
                ..Default::default()
            },
        )
        .unwrap();

        // 1. Failing Stripe payment MUST roll back stock, total_sales, coupon usage, and uncommitted order!
        let k_fail = cart::generate_signed_session_key(&mut cx);
        let mut s_fail = cart::load_session(&mut cx, &k_fail).unwrap();
        cart::add_to_cart(&mut cx, &mut s_fail, limited.id, 0, 1).unwrap();
        cart::apply_coupon_to_cart(&mut cx, &mut s_fail, "ONCE10").unwrap();
        assert!(
            orders::place_order_from_cart(
                &mut cx,
                &mut s_fail,
                orders::CheckoutInput {
                    billing: cart::Address {
                        first_name: "FailTest".into(),
                        email: "fail@example.com".into(),
                        ..Default::default()
                    },
                    payment_method: "stripe".into(),
                    stripe_payment_intent_id: Some("pi_nonexistent_fail".into()),
                    ..Default::default()
                },
            )
            .is_err()
        );
        let prod_after_fail = catalog::get_product(&mut cx, limited.id).unwrap().unwrap();
        assert_eq!(
            prod_after_fail.stock_quantity, 2,
            "stock must roll back on payment failure"
        );
        assert_eq!(
            prod_after_fail.total_sales, 0,
            "total_sales must roll back on payment failure"
        );
        let coup_after_fail = coupons::get_coupon_by_code(&mut cx, "ONCE10")
            .unwrap()
            .unwrap();
        assert_eq!(
            coup_after_fail.usage_count, 0,
            "coupon usage_count must roll back on payment failure"
        );
        assert_eq!(
            coupons::count_coupon_usage_by_email(&mut cx, "ONCE10", "fail@example.com").unwrap(),
            0
        );
        assert!(
            orders::list_orders(&mut cx, &orders::OrderFilter::default())
                .unwrap()
                .orders
                .is_empty()
        );

        // 2. Valid checkout succeeds and consumes stock (2 -> 1) and single-use coupon (0 -> 1).
        let ok_res = orders::place_order_from_cart(
            &mut cx,
            &mut s_fail,
            orders::CheckoutInput {
                billing: cart::Address {
                    first_name: "OkTest".into(),
                    email: "ok@example.com".into(),
                    ..Default::default()
                },
                payment_method: "bacs".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            catalog::get_product(&mut cx, limited.id)
                .unwrap()
                .unwrap()
                .stock_quantity,
            1
        );
        assert_eq!(
            coupons::get_coupon_by_code(&mut cx, "ONCE10")
                .unwrap()
                .unwrap()
                .usage_count,
            1
        );

        // 3. Atomic coupon claim rejects second redemption once limit=1 is reached.
        assert!(coupons::claim_coupon_usage_atomic(&mut cx, "ONCE10").is_err());

        // 4. Atomic stock deduction rejects qty > remaining (1) without going negative.
        assert!(catalog::deduct_stock_atomic(&mut cx, limited.id, 0, 2).is_err());
        assert_eq!(
            catalog::get_product(&mut cx, limited.id)
                .unwrap()
                .unwrap()
                .stock_quantity,
            1
        );

        // 5. Atomic download decrement enforces downloads_remaining = 1 strictly.
        orders::update_order_status(&mut cx, ok_res.order.id, "processing", None, "Admin").unwrap();
        let perms = downloads::list_downloads_for_order(&mut cx, ok_res.order.id).unwrap();
        assert_eq!(perms.len(), 1);
        let tok = perms[0].download_token.clone();
        assert_eq!(
            downloads::serve_tokenized_download(&mut cx, &tok, &ok_res.order.order_key).status,
            302
        );
        assert_eq!(
            downloads::serve_tokenized_download(&mut cx, &tok, &ok_res.order.order_key).status,
            403
        );
        let reloaded_perm = downloads::get_permission_by_token(&mut cx, &tok)
            .unwrap()
            .unwrap();
        assert_eq!(reloaded_perm.downloads_remaining, 0);
        assert_eq!(reloaded_perm.download_count, 1);
    }

    #[test]
    fn security_lost_password_no_arbitrary_email_relay_and_rate_limit() {
        let mut cx = SqliteTestCtx::new();
        WprsCommercePlugin.activate(&mut cx);
        WprsCommercePlugin.load(&mut cx);

        cx.host_create_user("realuser", "real@wprs.dev", "StrongPass123!", "customer")
            .unwrap();
        // Guest-only customer profile (user_id == 0) has no WP user account.
        cx.host_db_execute(
            "INSERT INTO wp_wc_customer_profiles (user_id, email, first_name, username) \
             VALUES (0, 'guestonly@thirdparty.invalid', 'Guest', 'guestonly')",
        )
        .unwrap();

        let fe = cx.extensions_ref().frontend_routes[0].clone();
        let submit_lp = |cx: &mut SqliteTestCtx, login: &str, ip: &str| {
            let mut post = PhpArray::new();
            post.insert(
                Key::from_bytes(b"user_login".to_vec()),
                PhpValue::String(login.as_bytes().to_vec()),
            );
            post.insert(
                Key::from_bytes(b"woocommerce-lost-password-nonce".to_vec()),
                PhpValue::String(b"nonce:wprs_commerce_lost_password".to_vec()),
            );
            (fe.handler)(
                cx,
                &PluginFrontendRequest {
                    method: "POST".into(),
                    path: "/my-account/lost-password/".into(),
                    headers: vec![("x-real-ip".into(), ip.to_owned())],
                    post,
                    ..Default::default()
                },
            )
            .unwrap()
        };

        // 1. Arbitrary non-existent email returns generic success HTML but sends ZERO emails!
        let r_fake = submit_lp(&mut cx, "victim@thirdparty.invalid", "203.0.113.10");
        assert_eq!(r_fake.status, 200);
        assert!(
            String::from_utf8_lossy(&r_fake.body).contains("Password reset email has been sent")
        );
        assert!(cx.sent_emails.is_empty());

        // 2. Guest-only customer profile (user_id=0) sends ZERO emails!
        let r_guest = submit_lp(&mut cx, "guestonly@thirdparty.invalid", "203.0.113.11");
        assert_eq!(r_guest.status, 200);
        assert!(
            String::from_utf8_lossy(&r_guest.body).contains("Password reset email has been sent")
        );
        assert!(cx.sent_emails.is_empty());

        // 3. Existing registered user receives email, capped at per-target rate limit (3 per window).
        for i in 0..6 {
            let ip = format!("203.0.113.{}", 20 + i);
            let r = submit_lp(&mut cx, "real@wprs.dev", &ip);
            assert_eq!(r.status, 200);
            assert!(
                String::from_utf8_lossy(&r.body).contains("Password reset email has been sent")
            );
        }
        assert_eq!(
            cx.sent_emails.len(),
            3,
            "per-target rate limit must cap outbound emails at 3"
        );
        assert!(
            cx.sent_emails
                .iter()
                .all(|(to, _, _)| to == "real@wprs.dev")
        );
    }
}
