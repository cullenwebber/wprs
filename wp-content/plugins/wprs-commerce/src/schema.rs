//! Cross-database schema migration & portable SQL helpers (SQLite, PostgreSQL, MySQL).
//!
//! Tables use WooCommerce HPOS-compatible `{prefix}wc_*` naming while keeping
//! strict normalized relational integrity and fast indexed lookups.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, RwLock};
use wprs_sdk::PluginHost;

/// Current schema version stored in `wp_options` (`wprs_commerce_db_version`).
pub const SCHEMA_VERSION: &str = "1.0.0";
pub const OPTION_DB_VERSION: &str = "wprs_commerce_db_version";

/// MySQL does not allow literal `DEFAULT '...'` clauses on `TEXT` columns
/// (`ERROR 1101: BLOB, TEXT, GEOMETRY or JSON column can't have a default value`).
/// Strip `NOT NULL DEFAULT '...'` on `TEXT` definitions so `CREATE TABLE` and
/// `ALTER TABLE` succeed on MySQL 5.7/8.x and MariaDB while keeping SQLite and
/// PostgreSQL unchanged.
fn strip_mysql_text_defaults(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    let mut rest = sql;
    while let Some(pos) = rest.find("TEXT NOT NULL DEFAULT '") {
        out.push_str(&rest[..pos]);
        out.push_str("TEXT");
        let after_quote = &rest[pos + "TEXT NOT NULL DEFAULT '".len()..];
        if let Some(end_q) = after_quote.find('\'') {
            rest = &after_quote[end_q + 1..];
        } else {
            rest = after_quote;
        }
    }
    out.push_str(rest);
    out
}

/// Process-wide marker indicating schema has been verified on this boot.
/// Stored in `PluginHost::host_shared_state` so each server/test instance tracks
/// its own DB independently, with multisite table-prefix awareness and a cold-boot
/// initialization lock to prevent concurrent DDL races.
#[derive(Default)]
struct SchemaInitFlag {
    ready: AtomicBool,
    primary_prefix: OnceLock<String>,
    extra_prefixes: RwLock<HashSet<String>>,
    init_lock: Mutex<()>,
}

/// Ensure all WPRS Commerce tables exist (fast-path cached per server instance).
pub fn ensure_schema<C: PluginHost>(cx: &mut C) -> Result<(), String> {
    let flag = cx.host_shared_state().get_or_init(SchemaInitFlag::default);
    let prefix = cx.host_table_prefix();
    if flag.ready.load(Ordering::Acquire) {
        if flag.primary_prefix.get().is_some_and(|p| p == &prefix) {
            return Ok(());
        }
        if let Ok(extra) = flag.extra_prefixes.read()
            && extra.contains(&prefix)
        {
            return Ok(());
        }
    }

    let _guard = flag.init_lock.lock().unwrap_or_else(|e| e.into_inner());
    // Re-check after acquiring the cold-boot mutex.
    if flag.ready.load(Ordering::Acquire) {
        if flag.primary_prefix.get().is_some_and(|p| p == &prefix) {
            return Ok(());
        }
        if let Ok(extra) = flag.extra_prefixes.read()
            && extra.contains(&prefix)
        {
            return Ok(());
        }
    }

    create_tables(cx)?;
    let _ = wprs_sdk::options::update_option(cx, OPTION_DB_VERSION, SCHEMA_VERSION.to_owned());
    if flag.primary_prefix.set(prefix.clone()).is_err()
        && let Ok(mut extra) = flag.extra_prefixes.write()
    {
        extra.insert(prefix);
    }
    flag.ready.store(true, Ordering::Release);
    Ok(())
}

/// Run `CREATE TABLE IF NOT EXISTS` statements tailored for the active database driver.
pub fn create_tables<C: PluginHost>(cx: &mut C) -> Result<(), String> {
    let p = cx.host_table_prefix();
    let driver = cx.host_db_driver();
    let pk = match driver {
        "postgres" => "BIGSERIAL PRIMARY KEY",
        "mysql" => "BIGINT AUTO_INCREMENT PRIMARY KEY",
        _ => "INTEGER PRIMARY KEY AUTOINCREMENT",
    };

    let statements = [
        // 1. Products
        format!(
            "CREATE TABLE IF NOT EXISTS {p}wc_products (
                id {pk},
                slug VARCHAR(200) NOT NULL UNIQUE,
                name VARCHAR(255) NOT NULL,
                product_type VARCHAR(32) NOT NULL DEFAULT 'simple',
                status VARCHAR(32) NOT NULL DEFAULT 'publish',
                sku VARCHAR(100) NOT NULL DEFAULT '',
                regular_price_cents BIGINT NOT NULL DEFAULT 0,
                sale_price_cents BIGINT NULL,
                sale_start VARCHAR(32) NOT NULL DEFAULT '',
                sale_end VARCHAR(32) NOT NULL DEFAULT '',
                date_on_sale_from VARCHAR(32) NOT NULL DEFAULT '',
                date_on_sale_to VARCHAR(32) NOT NULL DEFAULT '',
                description TEXT NOT NULL DEFAULT '',
                short_description TEXT NOT NULL DEFAULT '',
                manage_stock INTEGER NOT NULL DEFAULT 0,
                stock_quantity INTEGER NOT NULL DEFAULT 0,
                stock_status VARCHAR(32) NOT NULL DEFAULT 'instock',
                backorders VARCHAR(16) NOT NULL DEFAULT 'no',
                weight_grams INTEGER NOT NULL DEFAULT 0,
                length_mm INTEGER NOT NULL DEFAULT 0,
                width_mm INTEGER NOT NULL DEFAULT 0,
                height_mm INTEGER NOT NULL DEFAULT 0,
                virtual_product INTEGER NOT NULL DEFAULT 0,
                downloadable INTEGER NOT NULL DEFAULT 0,
                downloads_json TEXT NOT NULL DEFAULT '[]',
                image_url TEXT NOT NULL DEFAULT '',
                gallery_json TEXT NOT NULL DEFAULT '[]',
                gallery_urls_json TEXT NOT NULL DEFAULT '[]',
                grouped_ids_json TEXT NOT NULL DEFAULT '[]',
                attributes_json TEXT NOT NULL DEFAULT '[]',
                tax_status VARCHAR(32) NOT NULL DEFAULT 'taxable',
                tax_class VARCHAR(64) NOT NULL DEFAULT '',
                shipping_class VARCHAR(64) NOT NULL DEFAULT '',
                external_url TEXT NOT NULL DEFAULT '',
                button_text VARCHAR(120) NOT NULL DEFAULT '',
                featured INTEGER NOT NULL DEFAULT 0,
                catalog_visibility VARCHAR(32) NOT NULL DEFAULT 'visible',
                menu_order INTEGER NOT NULL DEFAULT 0,
                rating_avg INTEGER NOT NULL DEFAULT 0,
                review_count INTEGER NOT NULL DEFAULT 0,
                total_sales INTEGER NOT NULL DEFAULT 0,
                created_at VARCHAR(32) NOT NULL DEFAULT '',
                updated_at VARCHAR(32) NOT NULL DEFAULT ''
            )"
        ),
        // 2. Product Variations
        format!(
            "CREATE TABLE IF NOT EXISTS {p}wc_product_variations (
                id {pk},
                product_id BIGINT NOT NULL,
                sku VARCHAR(100) NOT NULL DEFAULT '',
                attributes_json TEXT NOT NULL DEFAULT '{{}}',
                regular_price_cents BIGINT NOT NULL DEFAULT 0,
                sale_price_cents BIGINT NULL,
                manage_stock INTEGER NOT NULL DEFAULT 0,
                stock_quantity INTEGER NOT NULL DEFAULT 0,
                stock_status VARCHAR(32) NOT NULL DEFAULT 'instock',
                image_url TEXT NOT NULL DEFAULT '',
                weight_grams INTEGER NOT NULL DEFAULT 0,
                status VARCHAR(32) NOT NULL DEFAULT 'publish',
                created_at VARCHAR(32) NOT NULL DEFAULT ''
            )"
        ),
        // 3. Product Categories
        format!(
            "CREATE TABLE IF NOT EXISTS {p}wc_product_categories (
                id {pk},
                name VARCHAR(200) NOT NULL,
                slug VARCHAR(200) NOT NULL UNIQUE,
                parent_id BIGINT NOT NULL DEFAULT 0,
                description TEXT NOT NULL DEFAULT '',
                image_url TEXT NOT NULL DEFAULT '',
                display_order INTEGER NOT NULL DEFAULT 0
            )"
        ),
        // 4. Product <-> Category Pivot
        format!(
            "CREATE TABLE IF NOT EXISTS {p}wc_product_category_links (
                product_id BIGINT NOT NULL,
                category_id BIGINT NOT NULL,
                PRIMARY KEY (product_id, category_id)
            )"
        ),
        // 5. Product Reviews
        format!(
            "CREATE TABLE IF NOT EXISTS {p}wc_product_reviews (
                id {pk},
                product_id BIGINT NOT NULL,
                user_id BIGINT NOT NULL DEFAULT 0,
                reviewer_name VARCHAR(150) NOT NULL,
                reviewer_email VARCHAR(200) NOT NULL DEFAULT '',
                rating INTEGER NOT NULL DEFAULT 5,
                review_text TEXT NOT NULL DEFAULT '',
                verified_purchase INTEGER NOT NULL DEFAULT 0,
                status VARCHAR(24) NOT NULL DEFAULT 'approved',
                created_at VARCHAR(32) NOT NULL DEFAULT ''
            )"
        ),
        // 6. Coupons
        format!(
            "CREATE TABLE IF NOT EXISTS {p}wc_coupons (
                id {pk},
                code VARCHAR(100) NOT NULL UNIQUE,
                discount_type VARCHAR(32) NOT NULL DEFAULT 'percent',
                amount BIGINT NOT NULL DEFAULT 0,
                description TEXT NOT NULL DEFAULT '',
                minimum_amount_cents BIGINT NOT NULL DEFAULT 0,
                maximum_amount_cents BIGINT NOT NULL DEFAULT 0,
                individual_use INTEGER NOT NULL DEFAULT 0,
                free_shipping INTEGER NOT NULL DEFAULT 0,
                usage_limit INTEGER NOT NULL DEFAULT 0,
                usage_limit_per_user INTEGER NOT NULL DEFAULT 0,
                usage_count INTEGER NOT NULL DEFAULT 0,
                expires_at VARCHAR(32) NOT NULL DEFAULT '',
                email_restrictions_json TEXT NOT NULL DEFAULT '[]',
                exclude_sale_items INTEGER NOT NULL DEFAULT 0,
                product_ids_json TEXT NOT NULL DEFAULT '[]',
                excluded_product_ids_json TEXT NOT NULL DEFAULT '[]',
                category_ids_json TEXT NOT NULL DEFAULT '[]',
                excluded_category_ids_json TEXT NOT NULL DEFAULT '[]',
                status VARCHAR(24) NOT NULL DEFAULT 'publish',
                created_at VARCHAR(32) NOT NULL DEFAULT ''
            )"
        ),
        // 7. Tax Rates
        format!(
            "CREATE TABLE IF NOT EXISTS {p}wc_tax_rates (
                id {pk},
                country VARCHAR(8) NOT NULL DEFAULT '',
                state VARCHAR(32) NOT NULL DEFAULT '',
                postcode VARCHAR(32) NOT NULL DEFAULT '',
                city VARCHAR(100) NOT NULL DEFAULT '',
                rate_bps BIGINT NOT NULL DEFAULT 0,
                name VARCHAR(120) NOT NULL DEFAULT 'Tax',
                priority INTEGER NOT NULL DEFAULT 1,
                compound INTEGER NOT NULL DEFAULT 0,
                shipping_taxable INTEGER NOT NULL DEFAULT 1,
                tax_class VARCHAR(64) NOT NULL DEFAULT ''
            )"
        ),
        // 8. Shipping Zones
        format!(
            "CREATE TABLE IF NOT EXISTS {p}wc_shipping_zones (
                id {pk},
                name VARCHAR(150) NOT NULL,
                countries_json TEXT NOT NULL DEFAULT '[]',
                states_json TEXT NOT NULL DEFAULT '[]',
                postcodes_json TEXT NOT NULL DEFAULT '[]',
                sort_order INTEGER NOT NULL DEFAULT 0
            )"
        ),
        // 9. Shipping Methods
        format!(
            "CREATE TABLE IF NOT EXISTS {p}wc_shipping_methods (
                id {pk},
                zone_id BIGINT NOT NULL,
                method_type VARCHAR(32) NOT NULL DEFAULT 'flat_rate',
                title VARCHAR(150) NOT NULL,
                cost_cents BIGINT NOT NULL DEFAULT 0,
                min_order_cents BIGINT NOT NULL DEFAULT 0,
                taxable INTEGER NOT NULL DEFAULT 1,
                enabled INTEGER NOT NULL DEFAULT 1,
                sort_order INTEGER NOT NULL DEFAULT 0,
                cost_formula VARCHAR(255) NOT NULL DEFAULT '',
                class_costs_json TEXT NOT NULL DEFAULT '{{}}'
            )"
        ),
        // 10. Persistent Cart Sessions
        format!(
            "CREATE TABLE IF NOT EXISTS {p}wc_sessions (
                session_key VARCHAR(128) PRIMARY KEY,
                user_id BIGINT NOT NULL DEFAULT 0,
                cart_json TEXT NOT NULL DEFAULT '[]',
                customer_json TEXT NOT NULL DEFAULT '{{}}',
                applied_coupons_json TEXT NOT NULL DEFAULT '[]',
                chosen_shipping_method VARCHAR(64) NOT NULL DEFAULT '',
                expires_at BIGINT NOT NULL DEFAULT 0,
                updated_at VARCHAR(32) NOT NULL DEFAULT ''
            )"
        ),
        // 11. Orders (HPOS-style dedicated table)
        format!(
            "CREATE TABLE IF NOT EXISTS {p}wc_orders (
                id {pk},
                order_number VARCHAR(64) NOT NULL,
                order_key VARCHAR(64) NOT NULL UNIQUE,
                status VARCHAR(32) NOT NULL DEFAULT 'pending',
                currency VARCHAR(8) NOT NULL DEFAULT 'USD',
                customer_id BIGINT NOT NULL DEFAULT 0,
                customer_email VARCHAR(200) NOT NULL DEFAULT '',
                billing_json TEXT NOT NULL DEFAULT '{{}}',
                shipping_json TEXT NOT NULL DEFAULT '{{}}',
                payment_method VARCHAR(64) NOT NULL DEFAULT '',
                payment_method_title VARCHAR(150) NOT NULL DEFAULT '',
                transaction_id VARCHAR(200) NOT NULL DEFAULT '',
                shipping_method VARCHAR(64) NOT NULL DEFAULT '',
                shipping_method_title VARCHAR(150) NOT NULL DEFAULT '',
                subtotal_cents BIGINT NOT NULL DEFAULT 0,
                discount_total_cents BIGINT NOT NULL DEFAULT 0,
                shipping_total_cents BIGINT NOT NULL DEFAULT 0,
                tax_total_cents BIGINT NOT NULL DEFAULT 0,
                total_cents BIGINT NOT NULL DEFAULT 0,
                refunded_total_cents BIGINT NOT NULL DEFAULT 0,
                coupons_json TEXT NOT NULL DEFAULT '[]',
                customer_note TEXT NOT NULL DEFAULT '',
                created_via VARCHAR(32) NOT NULL DEFAULT 'checkout',
                date_paid VARCHAR(32) NOT NULL DEFAULT '',
                date_completed VARCHAR(32) NOT NULL DEFAULT '',
                created_at VARCHAR(32) NOT NULL DEFAULT '',
                updated_at VARCHAR(32) NOT NULL DEFAULT ''
            )"
        ),
        // 12. Order Line Items
        format!(
            "CREATE TABLE IF NOT EXISTS {p}wc_order_items (
                id {pk},
                order_id BIGINT NOT NULL,
                product_id BIGINT NOT NULL DEFAULT 0,
                variation_id BIGINT NOT NULL DEFAULT 0,
                name VARCHAR(255) NOT NULL,
                sku VARCHAR(100) NOT NULL DEFAULT '',
                quantity INTEGER NOT NULL DEFAULT 1,
                unit_price_cents BIGINT NOT NULL DEFAULT 0,
                subtotal_cents BIGINT NOT NULL DEFAULT 0,
                total_cents BIGINT NOT NULL DEFAULT 0,
                tax_cents BIGINT NOT NULL DEFAULT 0,
                meta_json TEXT NOT NULL DEFAULT '{{}}'
            )"
        ),
        // 13. Order Notes
        format!(
            "CREATE TABLE IF NOT EXISTS {p}wc_order_notes (
                id {pk},
                order_id BIGINT NOT NULL,
                author VARCHAR(120) NOT NULL DEFAULT 'System',
                note TEXT NOT NULL,
                is_customer_note INTEGER NOT NULL DEFAULT 0,
                created_at VARCHAR(32) NOT NULL DEFAULT ''
            )"
        ),
        // 14. Order Refunds
        format!(
            "CREATE TABLE IF NOT EXISTS {p}wc_order_refunds (
                id {pk},
                order_id BIGINT NOT NULL,
                amount_cents BIGINT NOT NULL DEFAULT 0,
                reason TEXT NOT NULL DEFAULT '',
                refunded_by BIGINT NOT NULL DEFAULT 0,
                restock_items INTEGER NOT NULL DEFAULT 1,
                transaction_id VARCHAR(200) NOT NULL DEFAULT '',
                line_items_json TEXT NOT NULL DEFAULT '[]',
                created_at VARCHAR(32) NOT NULL DEFAULT ''
            )"
        ),
        // 15. WooCommerce-compatible REST API Keys
        format!(
            "CREATE TABLE IF NOT EXISTS {p}wc_api_keys (
                id {pk},
                user_id BIGINT NOT NULL DEFAULT 1,
                description VARCHAR(200) NOT NULL DEFAULT '',
                permissions VARCHAR(24) NOT NULL DEFAULT 'read',
                consumer_key_hash VARCHAR(64) NOT NULL UNIQUE,
                consumer_secret VARCHAR(128) NOT NULL,
                truncated_key VARCHAR(16) NOT NULL DEFAULT '',
                last_access VARCHAR(32) NOT NULL DEFAULT '',
                created_at VARCHAR(32) NOT NULL DEFAULT ''
            )"
        ),
        // 16. Outbound Webhooks
        format!(
            "CREATE TABLE IF NOT EXISTS {p}wc_webhooks (
                id {pk},
                name VARCHAR(150) NOT NULL,
                topic VARCHAR(64) NOT NULL,
                delivery_url TEXT NOT NULL,
                secret VARCHAR(128) NOT NULL DEFAULT '',
                status VARCHAR(24) NOT NULL DEFAULT 'active',
                failure_count INTEGER NOT NULL DEFAULT 0,
                created_at VARCHAR(32) NOT NULL DEFAULT ''
            )"
        ),
        // 17. Tokenized Digital Download Permissions
        format!(
            "CREATE TABLE IF NOT EXISTS {p}wc_download_permissions (
                id {pk},
                download_token VARCHAR(96) NOT NULL UNIQUE,
                order_id BIGINT NOT NULL,
                order_key VARCHAR(64) NOT NULL DEFAULT '',
                product_id BIGINT NOT NULL,
                download_id VARCHAR(64) NOT NULL DEFAULT '',
                file_name VARCHAR(255) NOT NULL,
                file_path TEXT NOT NULL,
                customer_id BIGINT NOT NULL DEFAULT 0,
                customer_email VARCHAR(200) NOT NULL DEFAULT '',
                downloads_remaining INTEGER NOT NULL DEFAULT -1,
                download_count INTEGER NOT NULL DEFAULT 0,
                expires_at BIGINT NOT NULL DEFAULT 0,
                created_at VARCHAR(32) NOT NULL DEFAULT ''
            )"
        ),
        // 18. Product Tags
        format!(
            "CREATE TABLE IF NOT EXISTS {p}wc_product_tags (
                id {pk},
                name VARCHAR(200) NOT NULL,
                slug VARCHAR(200) NOT NULL UNIQUE,
                description TEXT NOT NULL DEFAULT ''
            )"
        ),
        // 20. Product <-> Tag Pivot
        format!(
            "CREATE TABLE IF NOT EXISTS {p}wc_product_tag_links (
                product_id BIGINT NOT NULL,
                tag_id BIGINT NOT NULL,
                PRIMARY KEY (product_id, tag_id)
            )"
        ),
        // 21. Global Product Attributes
        format!(
            "CREATE TABLE IF NOT EXISTS {p}wc_attributes (
                id {pk},
                name VARCHAR(200) NOT NULL,
                slug VARCHAR(200) NOT NULL UNIQUE,
                attr_type VARCHAR(32) NOT NULL DEFAULT 'select',
                order_by VARCHAR(32) NOT NULL DEFAULT 'menu_order'
            )"
        ),
        // 22. Global Product Attribute Terms
        format!(
            "CREATE TABLE IF NOT EXISTS {p}wc_attribute_terms (
                id {pk},
                attribute_id BIGINT NOT NULL,
                name VARCHAR(200) NOT NULL,
                slug VARCHAR(200) NOT NULL,
                description TEXT NOT NULL DEFAULT '',
                sort_order INTEGER NOT NULL DEFAULT 0
            )"
        ),
        // 23. Shipping Classes
        format!(
            "CREATE TABLE IF NOT EXISTS {p}wc_shipping_classes (
                id {pk},
                name VARCHAR(200) NOT NULL,
                slug VARCHAR(200) NOT NULL UNIQUE,
                description TEXT NOT NULL DEFAULT '',
                extra_cost_cents BIGINT NOT NULL DEFAULT 0
            )"
        ),
        // 24. Product Relations (upsell, cross_sell, grouped)
        format!(
            "CREATE TABLE IF NOT EXISTS {p}wc_product_relations (
                product_id BIGINT NOT NULL,
                related_id BIGINT NOT NULL,
                relation_type VARCHAR(32) NOT NULL,
                PRIMARY KEY (product_id, related_id, relation_type)
            )"
        ),
        // 25. Customer Profiles (saved addresses + Stripe Customer/PaymentMethod for off-session billing)
        format!(
            "CREATE TABLE IF NOT EXISTS {p}wc_customer_profiles (
                id {pk},
                user_id BIGINT NOT NULL DEFAULT 0,
                email VARCHAR(200) NOT NULL UNIQUE,
                first_name VARCHAR(120) NOT NULL DEFAULT '',
                last_name VARCHAR(120) NOT NULL DEFAULT '',
                username VARCHAR(120) NOT NULL DEFAULT '',
                stripe_customer_id VARCHAR(120) NOT NULL DEFAULT '',
                stripe_payment_method_id VARCHAR(120) NOT NULL DEFAULT '',
                billing_json TEXT NOT NULL DEFAULT '{{}}',
                shipping_json TEXT NOT NULL DEFAULT '{{}}',
                created_at VARCHAR(32) NOT NULL DEFAULT '',
                updated_at VARCHAR(32) NOT NULL DEFAULT ''
            )"
        ),
        // 26. Per-email Coupon Usage Log (for usage_limit_per_user)
        format!(
            "CREATE TABLE IF NOT EXISTS {p}wc_coupon_usage (
                id {pk},
                coupon_code VARCHAR(100) NOT NULL,
                customer_email VARCHAR(200) NOT NULL,
                order_id BIGINT NOT NULL DEFAULT 0,
                used_at VARCHAR(32) NOT NULL DEFAULT ''
            )"
        ),
        // 27. Multi-Currency Exchange Rates (rate_x10000: 1.0000 = 10000 relative to base store currency)
        format!(
            "CREATE TABLE IF NOT EXISTS {p}wc_currencies (
                id {pk},
                code VARCHAR(8) NOT NULL UNIQUE,
                name VARCHAR(100) NOT NULL,
                symbol VARCHAR(16) NOT NULL,
                rate_x10000 BIGINT NOT NULL DEFAULT 10000,
                enabled INTEGER NOT NULL DEFAULT 1
            )"
        ),
        // 28. Action Scheduler persistent background jobs queue
        format!(
            "CREATE TABLE IF NOT EXISTS {p}wc_scheduled_actions (
                id {pk},
                hook VARCHAR(191) NOT NULL,
                status VARCHAR(32) NOT NULL DEFAULT 'pending',
                args_json TEXT NOT NULL DEFAULT '{{}}',
                group_name VARCHAR(100) NOT NULL DEFAULT 'woocommerce',
                scheduled_at BIGINT NOT NULL DEFAULT 0,
                started_at BIGINT NOT NULL DEFAULT 0,
                completed_at BIGINT NOT NULL DEFAULT 0,
                attempts INTEGER NOT NULL DEFAULT 0,
                max_attempts INTEGER NOT NULL DEFAULT 3,
                recurrence_seconds BIGINT NOT NULL DEFAULT 0,
                last_error TEXT NOT NULL DEFAULT '',
                created_at VARCHAR(32) NOT NULL DEFAULT ''
            )"
        ),
        // 29. Processed inbound payment webhook events (replay/idempotency guard)
        format!(
            "CREATE TABLE IF NOT EXISTS {p}wc_processed_webhook_events (
                provider VARCHAR(32) NOT NULL,
                event_id VARCHAR(191) NOT NULL,
                order_id BIGINT NOT NULL DEFAULT 0,
                processed_at BIGINT NOT NULL DEFAULT 0,
                PRIMARY KEY (provider, event_id)
            )"
        ),
    ];

    for sql in statements {
        let stmt = if driver == "mysql" {
            strip_mysql_text_defaults(&sql)
        } else {
            sql
        };
        cx.host_db_execute(&stmt)?;
    }

    // Safe additive column migrations for existing databases (SQLite / Postgres / MySQL).
    // On SQLite, inspect `PRAGMA table_info` once per table instead of running 15 probe queries.
    let table_migrations: &[(&str, &[(&str, &str)])] = &[
        (
            "wc_products",
            &[
                ("gallery_urls_json", "TEXT NOT NULL DEFAULT '[]'"),
                ("grouped_ids_json", "TEXT NOT NULL DEFAULT '[]'"),
                ("date_on_sale_from", "VARCHAR(32) NOT NULL DEFAULT ''"),
                ("date_on_sale_to", "VARCHAR(32) NOT NULL DEFAULT ''"),
            ],
        ),
        (
            "wc_coupons",
            &[
                ("usage_limit_per_user", "INTEGER NOT NULL DEFAULT 0"),
                ("email_restrictions_json", "TEXT NOT NULL DEFAULT '[]'"),
                ("exclude_sale_items", "INTEGER NOT NULL DEFAULT 0"),
                ("product_ids_json", "TEXT NOT NULL DEFAULT '[]'"),
                ("excluded_product_ids_json", "TEXT NOT NULL DEFAULT '[]'"),
                ("category_ids_json", "TEXT NOT NULL DEFAULT '[]'"),
                ("excluded_category_ids_json", "TEXT NOT NULL DEFAULT '[]'"),
            ],
        ),
        (
            "wc_order_refunds",
            &[("line_items_json", "TEXT NOT NULL DEFAULT '[]'")],
        ),
        (
            "wc_tax_rates",
            &[("compound", "INTEGER NOT NULL DEFAULT 0")],
        ),
        (
            "wc_shipping_methods",
            &[
                ("cost_formula", "VARCHAR(255) NOT NULL DEFAULT ''"),
                ("class_costs_json", "TEXT NOT NULL DEFAULT '{}'"),
            ],
        ),
    ];
    for (tbl, cols) in table_migrations {
        let full_table = format!("{p}{tbl}");
        if driver == "sqlite"
            && let Ok(info_rows) = cx.host_db_query(&format!("PRAGMA table_info({full_table})"))
        {
            let existing: HashSet<&str> = info_rows
                .iter()
                .filter_map(|r| row_str_ref(r, "name"))
                .collect();
            for (col, def) in *cols {
                if !existing.contains(*col) {
                    let _ = cx.host_db_execute(&format!(
                        "ALTER TABLE {full_table} ADD COLUMN {col} {def}"
                    ));
                }
            }
            continue;
        }
        for (col, def) in *cols {
            let col_def = if driver == "mysql" {
                strip_mysql_text_defaults(def)
            } else {
                (*def).to_owned()
            };
            ensure_column(cx, &full_table, col, &col_def);
        }
    }

    // Performance indexes for all hot storefront, cart, checkout, order, tax, shipping, and coupon queries.
    // Note: PRIMARY KEY and UNIQUE columns (`wc_sessions.session_key`, `wc_products.slug`,
    // `wc_product_categories.slug`, `wc_product_category_links(product_id, category_id)`,
    // `wc_product_tag_links(product_id, tag_id)`, `wc_coupons.code`, `wc_orders.order_key`,
    // `wc_download_permissions.download_token`, `wc_customer_profiles.email`) are already indexed.
    let indexes: &[(&str, &str, &str)] = &[
        // Sessions
        ("wc_sessions_expires_at", "wc_sessions", "expires_at"),
        ("wc_sessions_user_id", "wc_sessions", "user_id"),
        // Products
        (
            "wc_products_status_order_id",
            "wc_products",
            "status, menu_order, id",
        ),
        ("wc_products_sku", "wc_products", "sku"),
        (
            "wc_products_featured_status",
            "wc_products",
            "featured, status",
        ),
        (
            "wc_products_status_sales",
            "wc_products",
            "status, total_sales, id",
        ),
        (
            "wc_products_status_created",
            "wc_products",
            "status, created_at, id",
        ),
        // Product variations
        (
            "wc_prod_vars_prod_status",
            "wc_product_variations",
            "product_id, status, id",
        ),
        ("wc_prod_vars_sku", "wc_product_variations", "sku"),
        // Categories, tags, reviews, relations, attributes
        (
            "wc_prod_cats_parent_order",
            "wc_product_categories",
            "parent_id, display_order, id",
        ),
        (
            "wc_prod_cat_links_cat",
            "wc_product_category_links",
            "category_id, product_id",
        ),
        (
            "wc_prod_tag_links_tag",
            "wc_product_tag_links",
            "tag_id, product_id",
        ),
        (
            "wc_prod_reviews_prod_status",
            "wc_product_reviews",
            "product_id, status, created_at",
        ),
        (
            "wc_prod_relations_prod_type",
            "wc_product_relations",
            "product_id, relation_type, related_id",
        ),
        (
            "wc_attr_terms_attr_order",
            "wc_attribute_terms",
            "attribute_id, sort_order, id",
        ),
        // Orders & related
        (
            "wc_orders_customer_created",
            "wc_orders",
            "customer_id, created_at",
        ),
        (
            "wc_orders_status_created",
            "wc_orders",
            "status, created_at",
        ),
        (
            "wc_orders_email_created",
            "wc_orders",
            "customer_email, created_at",
        ),
        ("wc_orders_order_number", "wc_orders", "order_number"),
        ("wc_order_items_order_id", "wc_order_items", "order_id"),
        ("wc_order_items_product_id", "wc_order_items", "product_id"),
        (
            "wc_order_notes_order_id",
            "wc_order_notes",
            "order_id, created_at",
        ),
        ("wc_order_refunds_order_id", "wc_order_refunds", "order_id"),
        // Digital downloads
        (
            "wc_dl_perms_customer_id",
            "wc_download_permissions",
            "customer_id",
        ),
        (
            "wc_dl_perms_order_id",
            "wc_download_permissions",
            "order_id",
        ),
        (
            "wc_dl_perms_email",
            "wc_download_permissions",
            "customer_email",
        ),
        // Tax & shipping
        (
            "wc_tax_rates_class_priority",
            "wc_tax_rates",
            "tax_class, priority, id",
        ),
        ("wc_tax_rates_priority", "wc_tax_rates", "priority, id"),
        ("wc_ship_zones_order", "wc_shipping_zones", "sort_order, id"),
        (
            "wc_ship_methods_zone_en_ord",
            "wc_shipping_methods",
            "zone_id, enabled, sort_order, id",
        ),
        (
            "wc_ship_methods_order",
            "wc_shipping_methods",
            "sort_order, id",
        ),
        // Coupons & usage
        ("wc_coupons_status_id", "wc_coupons", "status, id"),
        (
            "wc_coupon_usage_code_email",
            "wc_coupon_usage",
            "coupon_code, customer_email",
        ),
        // Customers, webhooks, scheduled actions
        (
            "wc_cust_profiles_user_id",
            "wc_customer_profiles",
            "user_id",
        ),
        ("wc_webhooks_topic_status", "wc_webhooks", "topic, status"),
        (
            "wc_sched_actions_status_at",
            "wc_scheduled_actions",
            "status, scheduled_at",
        ),
        (
            "wc_sched_actions_hook_status",
            "wc_scheduled_actions",
            "hook, status",
        ),
    ];
    for (idx_suffix, tbl, cols) in indexes {
        if driver == "mysql" {
            let _ = cx.host_db_execute(&format!(
                "CREATE INDEX idx_{p}{idx_suffix} ON {p}{tbl} ({cols})"
            ));
        } else {
            cx.host_db_execute(&format!(
                "CREATE INDEX IF NOT EXISTS idx_{p}{idx_suffix} ON {p}{tbl} ({cols})"
            ))?;
        }
    }

    // Seed default currencies if table is empty.
    if let Ok(cur_rows) = cx.host_db_query(&format!("SELECT id FROM {p}wc_currencies LIMIT 1"))
        && cur_rows.is_empty()
    {
        for (code, name, sym, rate) in [
            ("USD", "US Dollar", "$", 10000i64),
            ("EUR", "Euro", "€", 9200),
            ("GBP", "British Pound", "£", 7900),
            ("CAD", "Canadian Dollar", "CA$", 13600),
            ("AUD", "Australian Dollar", "A$", 15300),
            ("JPY", "Japanese Yen", "¥", 1500000),
        ] {
            let _ = cx.host_db_execute(&format!(
                "INSERT INTO {p}wc_currencies (code, name, symbol, rate_x10000, enabled) VALUES ({c}, {n}, {s}, {rate}, 1)",
                c = sql_str(cx, code),
                n = sql_str(cx, name),
                s = sql_str(cx, sym),
            ));
        }
    }

    // Seed a default "Everywhere" shipping zone if none exists yet.
    let zones = cx.host_db_query(&format!("SELECT id FROM {p}wc_shipping_zones LIMIT 1"))?;
    if zones.is_empty() {
        let zone_id = insert_returning_id(
            cx,
            &format!(
                "INSERT INTO {p}wc_shipping_zones (name, countries_json, states_json, postcodes_json, sort_order) \
                 VALUES ('Everywhere', '[]', '[]', '[]', 100)"
            ),
            &format!("{p}wc_shipping_zones"),
        )?;
        cx.host_db_execute(&format!(
            "INSERT INTO {p}wc_shipping_methods (zone_id, method_type, title, cost_cents, min_order_cents, taxable, enabled, sort_order) \
             VALUES ({zone_id}, 'flat_rate', 'Standard Shipping', 500, 0, 1, 1, 1)"
        ))?;
        cx.host_db_execute(&format!(
            "INSERT INTO {p}wc_shipping_methods (zone_id, method_type, title, cost_cents, min_order_cents, taxable, enabled, sort_order) \
             VALUES ({zone_id}, 'free_shipping', 'Free Shipping', 0, 5000, 0, 1, 2)"
        ))?;
        crate::tax_shipping::invalidate_shipping_cache(cx);
    }

    Ok(())
}

/// Idempotently add a column to an existing table across SQLite, PostgreSQL, and MySQL.
fn ensure_column<C: PluginHost>(cx: &mut C, table: &str, column: &str, col_def: &str) {
    // Fast probe: if selecting the column succeeds, it already exists.
    if cx
        .host_db_query(&format!("SELECT {column} FROM {table} LIMIT 0"))
        .is_ok()
    {
        return;
    }
    let _ = cx.host_db_execute(&format!(
        "ALTER TABLE {table} ADD COLUMN {column} {col_def}"
    ));
}

/// Format a current UTC ISO-8601 timestamp (`YYYY-MM-DD HH:MM:SS`).
pub fn now_utc_str<C: PluginHost>(cx: &C) -> String {
    let ts = cx.host_unix_time();
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_else(|| "2026-01-01 00:00:00".into())
}

/// Format a Unix timestamp in UTC (`YYYY-MM-DD HH:MM UTC`), or `—` when `<= 0`.
pub fn format_unix(ts: i64) -> String {
    if ts <= 0 {
        return "—".into();
    }
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|dt| dt.format("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_else(|| ts.to_string())
}

/// Quote and escape a SQL string literal safely for the active DB driver.
pub fn sql_str<C: PluginHost>(cx: &C, val: &str) -> String {
    let escaped = cx.host_esc_sql(val);
    let mut out = String::with_capacity(escaped.len() + 2);
    out.push('\'');
    out.push_str(&escaped);
    out.push('\'');
    out
}

/// Escape SQL `LIKE` wildcard characters (`\`, `%`, `_`).
/// Pair with `ESCAPE <sql_str(cx, "\\")>` in SQL queries.
pub fn esc_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            other => out.push(other),
        }
    }
    out
}

/// Portable insert helper returning the newly created primary key `id`.
pub fn insert_returning_id<C: PluginHost>(
    cx: &mut C,
    insert_sql: &str,
    table_name: &str,
) -> Result<i64, String> {
    if cx.host_db_driver() == "postgres" {
        let rows = cx.host_db_query(&format!("{insert_sql} RETURNING id"))?;
        if let Some(id) = rows.first().and_then(|r| row_i64(r, "id")) {
            return Ok(id);
        }
    } else {
        cx.host_db_execute(insert_sql)?;
        let query = if cx.host_db_driver() == "mysql" {
            "SELECT LAST_INSERT_ID() AS id"
        } else {
            "SELECT last_insert_rowid() AS id"
        };
        if let Ok(rows) = cx.host_db_query(query)
            && let Some(id) = rows.first().and_then(|r| row_i64(r, "id"))
            && id > 0
        {
            return Ok(id);
        }
    }
    // Safe fallback for any backend where last_insert_rowid wasn't returned on the same handle.
    let rows = cx.host_db_query(&format!("SELECT MAX(id) AS id FROM {table_name}"))?;
    rows.first()
        .and_then(|r| row_i64(r, "id"))
        .ok_or_else(|| format!("Failed to determine inserted ID for {table_name}"))
}

/// Zero-allocation case-insensitive column lookup helper on `HashMap<String, Option<String>>`.
pub fn row_str_ref<'a>(row: &'a HashMap<String, Option<String>>, col: &str) -> Option<&'a str> {
    row.get(col)
        .or_else(|| {
            row.iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(col))
                .map(|(_, v)| v)
        })
        .and_then(|v| v.as_deref())
}

/// Case-insensitive column lookup helpers on `HashMap<String, Option<String>>`.
pub fn row_str(row: &HashMap<String, Option<String>>, col: &str) -> String {
    row_str_ref(row, col).map(str::to_owned).unwrap_or_default()
}

pub fn row_opt_str(row: &HashMap<String, Option<String>>, col: &str) -> Option<String> {
    row_str_ref(row, col).map(str::to_owned)
}

pub fn row_i64(row: &HashMap<String, Option<String>>, col: &str) -> Option<i64> {
    row_str_ref(row, col)?.trim().parse::<i64>().ok()
}

pub fn row_i32(row: &HashMap<String, Option<String>>, col: &str) -> i32 {
    row_i64(row, col).unwrap_or(0) as i32
}

pub fn row_bool(row: &HashMap<String, Option<String>>, col: &str) -> bool {
    let Some(raw) = row_str_ref(row, col) else {
        return false;
    };
    let s = raw.trim();
    s == "1"
        || s.eq_ignore_ascii_case("true")
        || s.eq_ignore_ascii_case("t")
        || s.eq_ignore_ascii_case("yes")
}
