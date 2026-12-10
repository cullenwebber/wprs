//! Declarative [`App`] registration builder and dispatch router for WPRS WASM
//! plugins and themes.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Handler function signature for guest callbacks.
pub type HandlerFn = fn(Value) -> Result<Value, String>;

/// Convenience builder for REST API responses returned from guest route handlers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestResponse {
    pub status: u16,
    pub content_type: String,
    pub body: String,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub streaming: bool,
}

impl RestResponse {
    pub fn json<T: Serialize>(status: u16, data: &T) -> Result<Value, String> {
        let body = serde_json::to_string(data).map_err(|e| e.to_string())?;
        serde_json::to_value(Self {
            status,
            content_type: "application/json; charset=UTF-8".into(),
            body,
            headers: BTreeMap::new(),
            streaming: false,
        })
        .map_err(|e| e.to_string())
    }

    pub fn html(status: u16, html: impl Into<String>) -> Result<Value, String> {
        serde_json::to_value(Self {
            status,
            content_type: "text/html; charset=UTF-8".into(),
            body: html.into(),
            headers: BTreeMap::new(),
            streaming: false,
        })
        .map_err(|e| e.to_string())
    }

    /// Return after emitting SSE chunks with [`crate::host::sse::send`].
    pub fn sse_done() -> Result<Value, String> {
        Self::sse_done_with_headers(BTreeMap::new())
    }

    /// Return after emitting SSE chunks with custom HTTP response headers
    /// (e.g. `x-vercel-ai-ui-message-stream: v1`).
    pub fn sse_done_with_headers(headers: BTreeMap<String, String>) -> Result<Value, String> {
        serde_json::to_value(Self {
            status: 200,
            content_type: "text/event-stream; charset=UTF-8".into(),
            body: String::new(),
            headers,
            streaming: true,
        })
        .map_err(|e| e.to_string())
    }

    pub fn json_with_headers<T: Serialize>(
        status: u16,
        data: &T,
        headers: BTreeMap<String, String>,
    ) -> Result<Value, String> {
        let body = serde_json::to_string(data).map_err(|e| e.to_string())?;
        serde_json::to_value(Self {
            status,
            content_type: "application/json; charset=UTF-8".into(),
            body,
            headers,
            streaming: false,
        })
        .map_err(|e| e.to_string())
    }
}

/// Convenience builder for frontend route responses (HTML, XML sitemaps, JSON, or 301/302 redirects).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FrontendResponse {
    pub status: u16,
    pub content_type: String,
    pub body: String,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
}

impl FrontendResponse {
    pub fn html(status: u16, html: impl Into<String>) -> Result<Value, String> {
        serde_json::to_value(Self {
            status,
            content_type: "text/html; charset=UTF-8".into(),
            body: html.into(),
            headers: BTreeMap::new(),
        })
        .map_err(|e| e.to_string())
    }

    pub fn xml(status: u16, xml: impl Into<String>) -> Result<Value, String> {
        serde_json::to_value(Self {
            status,
            content_type: "application/xml; charset=UTF-8".into(),
            body: xml.into(),
            headers: BTreeMap::new(),
        })
        .map_err(|e| e.to_string())
    }

    pub fn json<T: Serialize>(status: u16, data: &T) -> Result<Value, String> {
        let body = serde_json::to_string(data).map_err(|e| e.to_string())?;
        serde_json::to_value(Self {
            status,
            content_type: "application/json; charset=UTF-8".into(),
            body,
            headers: BTreeMap::new(),
        })
        .map_err(|e| e.to_string())
    }

    pub fn redirect(status: u16, location: impl Into<String>) -> Result<Value, String> {
        let mut headers = BTreeMap::new();
        headers.insert("Location".into(), location.into());
        serde_json::to_value(Self {
            status,
            content_type: "text/plain; charset=UTF-8".into(),
            body: String::new(),
            headers,
        })
        .map_err(|e| e.to_string())
    }
}

/// Convenience builder for WP-Admin page responses (standard page, rich SPA page,
/// CSV/JSON download, redirect, or error).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AdminPageResponse {
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body_html: String,
    #[serde(default)]
    pub redirect: Option<String>,
    #[serde(default)]
    pub body_classes: Option<String>,
    #[serde(default)]
    pub head_html: Option<String>,
    #[serde(default)]
    pub footer_html: Option<String>,
    #[serde(default)]
    pub content_type: Option<String>,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub status: Option<u16>,
    #[serde(default)]
    pub message: Option<String>,
}

impl AdminPageResponse {
    pub fn html(title: impl Into<String>, body_html: impl Into<String>) -> Result<Value, String> {
        serde_json::to_value(Self {
            kind: Some("html".into()),
            title: title.into(),
            body_html: body_html.into(),
            ..Self::default()
        })
        .map_err(|e| e.to_string())
    }

    /// Rich WP-Admin page with custom body classes, `<head>` CSS/scripts, and footer JS (ideal for React/Vue SPAs).
    pub fn page(
        body_classes: impl Into<String>,
        head_html: impl Into<String>,
        content: impl Into<String>,
        footer_html: impl Into<String>,
    ) -> Result<Value, String> {
        serde_json::to_value(Self {
            kind: Some("page".into()),
            body_html: content.into(),
            body_classes: Some(body_classes.into()),
            head_html: Some(head_html.into()),
            footer_html: Some(footer_html.into()),
            ..Self::default()
        })
        .map_err(|e| e.to_string())
    }

    /// Return a file download (e.g. CSV export) directly from a WP-Admin page handler.
    pub fn download(
        content_type: impl Into<String>,
        filename: impl Into<String>,
        body: impl Into<String>,
    ) -> Result<Value, String> {
        serde_json::to_value(Self {
            kind: Some("download".into()),
            content_type: Some(content_type.into()),
            filename: Some(filename.into()),
            body: Some(body.into()),
            ..Self::default()
        })
        .map_err(|e| e.to_string())
    }

    pub fn redirect(url: impl Into<String>) -> Result<Value, String> {
        serde_json::to_value(Self {
            kind: Some("redirect".into()),
            redirect: Some(url.into()),
            ..Self::default()
        })
        .map_err(|e| e.to_string())
    }

    pub fn error(status: u16, message: impl Into<String>) -> Result<Value, String> {
        serde_json::to_value(Self {
            kind: Some("error".into()),
            status: Some(status),
            message: Some(message.into()),
            ..Self::default()
        })
        .map_err(|e| e.to_string())
    }
}

/// Convenience builder for custom Commerce payment gateway results.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaymentResult {
    pub next_status: String,
    pub transaction_id: String,
    #[serde(default)]
    pub redirect_url: Option<String>,
    pub note: String,
    pub paid: bool,
}

impl PaymentResult {
    pub fn paid(
        transaction_id: impl Into<String>,
        note: impl Into<String>,
    ) -> Result<Value, String> {
        serde_json::to_value(Self {
            next_status: "processing".into(),
            transaction_id: transaction_id.into(),
            redirect_url: None,
            note: note.into(),
            paid: true,
        })
        .map_err(|e| e.to_string())
    }

    pub fn redirect(url: impl Into<String>, note: impl Into<String>) -> Result<Value, String> {
        serde_json::to_value(Self {
            next_status: "pending".into(),
            transaction_id: String::new(),
            redirect_url: Some(url.into()),
            note: note.into(),
            paid: false,
        })
        .map_err(|e| e.to_string())
    }
}

/// Convenience builder for custom Commerce payment gateway refund results.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RefundResult {
    pub refund_id: String,
    pub note: String,
}

impl RefundResult {
    pub fn ok(refund_id: impl Into<String>, note: impl Into<String>) -> Result<Value, String> {
        serde_json::to_value(Self {
            refund_id: refund_id.into(),
            note: note.into(),
        })
        .map_err(|e| e.to_string())
    }
}

/// Convenience builder for custom Commerce shipping rates returned by shipping providers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShippingRate {
    pub id: String,
    pub label: String,
    pub cost_cents: i64,
    #[serde(default)]
    pub description: String,
}

impl ShippingRate {
    pub fn new(
        id: impl Into<String>,
        label: impl Into<String>,
        cost_cents: i64,
        description: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            cost_cents,
            description: description.into(),
        }
    }
}

/// Registration builder passed to your `register(app: &mut App)` function.
pub struct App {
    kind: &'static str,
    slug: &'static str,
    name: &'static str,
    version: &'static str,
    actions: Vec<Value>,
    filters: Vec<Value>,
    rest_routes: Vec<Value>,
    ajax_actions: Vec<Value>,
    admin_pages: Vec<Value>,
    meta_boxes: Vec<Value>,
    shortcodes: Vec<Value>,
    cron_tasks: Vec<Value>,
    frontend_routes: Vec<Value>,
    dynamic_blocks: Vec<Value>,
    block_bindings: Vec<Value>,
    rest_post_fields: Vec<Value>,
    cli_commands: Vec<Value>,
    template_controllers: Vec<Value>,
    template_renderers: Vec<Value>,
    product_types: Vec<Value>,
    payment_gateways: Vec<Value>,
    shipping_providers: Vec<Value>,
    tax_providers: Vec<Value>,
    has_activate: bool,
    has_deactivate: bool,
    handlers: BTreeMap<String, HandlerFn>,
    next_id: usize,
}

impl App {
    pub fn new(
        kind: &'static str,
        slug: &'static str,
        name: &'static str,
        version: &'static str,
    ) -> Self {
        Self {
            kind,
            slug,
            name,
            version,
            actions: Vec::new(),
            filters: Vec::new(),
            rest_routes: Vec::new(),
            ajax_actions: Vec::new(),
            admin_pages: Vec::new(),
            meta_boxes: Vec::new(),
            shortcodes: Vec::new(),
            cron_tasks: Vec::new(),
            frontend_routes: Vec::new(),
            dynamic_blocks: Vec::new(),
            block_bindings: Vec::new(),
            rest_post_fields: Vec::new(),
            cli_commands: Vec::new(),
            template_controllers: Vec::new(),
            template_renderers: Vec::new(),
            product_types: Vec::new(),
            payment_gateways: Vec::new(),
            shipping_providers: Vec::new(),
            tax_providers: Vec::new(),
            has_activate: false,
            has_deactivate: false,
            handlers: BTreeMap::new(),
            next_id: 0,
        }
    }

    fn alloc_handler(&mut self, prefix: &str, f: HandlerFn) -> String {
        self.next_id += 1;
        let id = format!("{prefix}_{}", self.next_id);
        self.handlers.insert(id.clone(), f);
        id
    }

    pub fn on_activate(&mut self, f: HandlerFn) -> &mut Self {
        self.has_activate = true;
        self.handlers.insert("activate".into(), f);
        self
    }

    pub fn on_deactivate(&mut self, f: HandlerFn) -> &mut Self {
        self.has_deactivate = true;
        self.handlers.insert("deactivate".into(), f);
        self
    }

    pub fn add_action(&mut self, hook: &str, priority: i32, f: HandlerFn) -> &mut Self {
        let handler = self.alloc_handler("action", f);
        self.actions.push(json!({
            "hook": hook,
            "priority": priority,
            "handler": handler,
        }));
        self
    }

    pub fn add_filter(&mut self, hook: &str, priority: i32, f: HandlerFn) -> &mut Self {
        let handler = self.alloc_handler("filter", f);
        self.filters.push(json!({
            "hook": hook,
            "priority": priority,
            "handler": handler,
        }));
        self
    }

    pub fn add_rest_route(
        &mut self,
        namespace: &str,
        route: &str,
        methods: &[&str],
        f: HandlerFn,
    ) -> &mut Self {
        let handler = self.alloc_handler("rest", f);
        self.rest_routes.push(json!({
            "namespace": namespace,
            "route": route,
            "methods": methods,
            "handler": handler,
            "streaming": false,
        }));
        self
    }

    /// Register a REST route that streams Server-Sent Events via [`crate::host::sse::send`].
    pub fn add_sse_route(
        &mut self,
        namespace: &str,
        route: &str,
        methods: &[&str],
        f: HandlerFn,
    ) -> &mut Self {
        let handler = self.alloc_handler("sse", f);
        self.rest_routes.push(json!({
            "namespace": namespace,
            "route": route,
            "methods": methods,
            "handler": handler,
            "streaming": true,
        }));
        self
    }

    pub fn add_ajax_action(&mut self, action: &str, nopriv: bool, f: HandlerFn) -> &mut Self {
        let handler = self.alloc_handler("ajax", f);
        self.ajax_actions.push(json!({
            "action": action,
            "nopriv": nopriv,
            "handler": handler,
        }));
        self
    }

    pub fn add_admin_page(
        &mut self,
        slug: &str,
        page_title: &str,
        menu_title: &str,
        capability: &str,
        f: HandlerFn,
    ) -> &mut Self {
        let handler = self.alloc_handler("admin", f);
        self.admin_pages.push(json!({
            "slug": slug,
            "parent_slug": null,
            "page_title": page_title,
            "menu_title": menu_title,
            "capability": capability,
            "icon": "dashicons-admin-generic",
            "position": null,
            "handler": handler,
        }));
        self
    }

    pub fn add_admin_submenu(
        &mut self,
        parent_slug: &str,
        slug: &str,
        page_title: &str,
        menu_title: &str,
        capability: &str,
        f: HandlerFn,
    ) -> &mut Self {
        let handler = self.alloc_handler("admin_sub", f);
        self.admin_pages.push(json!({
            "slug": slug,
            "parent_slug": parent_slug,
            "page_title": page_title,
            "menu_title": menu_title,
            "capability": capability,
            "icon": "",
            "position": null,
            "handler": handler,
        }));
        self
    }

    pub fn add_meta_box(
        &mut self,
        id: &str,
        title: &str,
        post_types: &[&str],
        render: HandlerFn,
        save: Option<HandlerFn>,
    ) -> &mut Self {
        let render_handler = self.alloc_handler("mb_render", render);
        let save_handler = save.map(|s| self.alloc_handler("mb_save", s));
        self.meta_boxes.push(json!({
            "id": id,
            "title": title,
            "post_types": post_types,
            "context": "advanced",
            "priority": "default",
            "render_handler": render_handler,
            "save_handler": save_handler,
        }));
        self
    }

    pub fn add_shortcode(&mut self, tag: &str, f: HandlerFn) -> &mut Self {
        let handler = self.alloc_handler("shortcode", f);
        self.shortcodes
            .push(json!({ "tag": tag, "handler": handler }));
        self
    }

    pub fn add_cron_task(&mut self, hook: &str, interval_secs: u64, f: HandlerFn) -> &mut Self {
        let handler = self.alloc_handler("cron", f);
        self.cron_tasks.push(json!({
            "hook": hook,
            "interval_secs": interval_secs,
            "handler": handler,
        }));
        self
    }

    pub fn add_frontend_route(&mut self, prefix: &str, f: HandlerFn) -> &mut Self {
        let handler = self.alloc_handler("frontend", f);
        self.frontend_routes
            .push(json!({ "prefix": prefix, "handler": handler }));
        self
    }

    /// Register a server-rendered Gutenberg dynamic block (e.g. `"my-plugin/hero"`).
    pub fn add_dynamic_block(&mut self, name: &str, title: &str, f: HandlerFn) -> &mut Self {
        let handler = self.alloc_handler("block", f);
        self.dynamic_blocks.push(json!({
            "name": name,
            "title": title,
            "handler": handler,
        }));
        self
    }

    /// Register a Gutenberg Block Bindings source (e.g. `"my-plugin/meta"`).
    pub fn add_block_binding(&mut self, name: &str, label: &str, f: HandlerFn) -> &mut Self {
        let handler = self.alloc_handler("binding", f);
        self.block_bindings.push(json!({
            "name": name,
            "label": label,
            "handler": handler,
        }));
        self
    }

    /// Register a custom field on WordPress REST post responses (`register_rest_field`).
    pub fn add_rest_post_field(
        &mut self,
        name: &str,
        post_types: &[&str],
        get_fn: HandlerFn,
        update_fn: Option<HandlerFn>,
    ) -> &mut Self {
        let get_handler = self.alloc_handler("rest_field_get", get_fn);
        let update_handler = update_fn.map(|u| self.alloc_handler("rest_field_set", u));
        self.rest_post_fields.push(json!({
            "name": name,
            "post_types": post_types,
            "get_handler": get_handler,
            "update_handler": update_handler,
        }));
        self
    }

    /// Register a custom `wprs wp <name>` CLI subcommand.
    pub fn add_cli_command(&mut self, name: &str, description: &str, f: HandlerFn) -> &mut Self {
        let handler = self.alloc_handler("cli", f);
        self.cli_commands.push(json!({
            "name": name,
            "description": description,
            "handler": handler,
        }));
        self
    }

    /// For themes: enrich the MiniJinja template context before rendering `template`
    /// (e.g. `"single-product.html"` or `"*"` for all views).
    pub fn add_template_controller(&mut self, template: &str, f: HandlerFn) -> &mut Self {
        let handler = self.alloc_handler("tpl", f);
        self.template_controllers.push(json!({
            "template": template,
            "handler": handler,
        }));
        self
    }

    /// For pure-WASM themes: directly render HTML for a WordPress template hierarchy slug
    /// (e.g. `"front-page"`, `"single-product"`, `"single"`, `"page"`, `"404"`, `"index"`, or `"*"`).
    /// The handler receives `{ "template", "candidates", "context" }` (including `wp_head` and `wp_footer`)
    /// and returns either an HTML string or `{ "html": "...", "status": 200, "headers": {} }`.
    pub fn add_template_renderer(&mut self, template: &str, f: HandlerFn) -> &mut Self {
        let handler = self.alloc_handler("render", f);
        self.template_renderers.push(json!({
            "template": template,
            "handler": handler,
        }));
        self
    }

    /// Register a custom Commerce product type (e.g. `"course"`, `"membership"`).
    pub fn register_product_type(&mut self, slug: &str, label: &str) -> &mut Self {
        self.product_types
            .push(json!({ "slug": slug, "label": label }));
        self
    }

    /// Register a custom Commerce payment gateway (e.g. eWAY, custom offline/API gateways).
    pub fn register_payment_gateway(
        &mut self,
        id: &str,
        title: &str,
        description: &str,
        supports: &[&str],
        process_payment: HandlerFn,
        process_refund: Option<HandlerFn>,
    ) -> &mut Self {
        let process_handler = self.alloc_handler("gw_pay", process_payment);
        let refund_handler = process_refund.map(|r| self.alloc_handler("gw_refund", r));
        self.payment_gateways.push(json!({
            "id": id,
            "title": title,
            "description": description,
            "supports": supports,
            "process_handler": process_handler,
            "refund_handler": refund_handler,
        }));
        self
    }

    /// Register a custom Commerce shipping rate provider (e.g. AusPost, FedEx, local courier).
    /// Handler receives `{ cart, destination }` and returns a JSON array of [`ShippingRate`].
    pub fn register_shipping_provider(&mut self, id: &str, title: &str, f: HandlerFn) -> &mut Self {
        let handler = self.alloc_handler("shipping", f);
        self.shipping_providers.push(json!({
            "id": id,
            "title": title,
            "handler": handler,
        }));
        self
    }

    /// Register a custom Commerce tax calculation provider (e.g. Avalara, TaxJar).
    pub fn register_tax_provider(&mut self, id: &str, title: &str, f: HandlerFn) -> &mut Self {
        let handler = self.alloc_handler("tax", f);
        self.tax_providers.push(json!({
            "id": id,
            "title": title,
            "handler": handler,
        }));
        self
    }

    pub fn manifest_json(&self) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "abi_version": 1,
            "kind": self.kind,
            "slug": self.slug,
            "name": self.name,
            "version": self.version,
            "has_activate": self.has_activate,
            "has_deactivate": self.has_deactivate,
            "actions": self.actions,
            "filters": self.filters,
            "rest_routes": self.rest_routes,
            "ajax_actions": self.ajax_actions,
            "admin_pages": self.admin_pages,
            "meta_boxes": self.meta_boxes,
            "shortcodes": self.shortcodes,
            "cron_tasks": self.cron_tasks,
            "frontend_routes": self.frontend_routes,
            "dynamic_blocks": self.dynamic_blocks,
            "block_bindings": self.block_bindings,
            "rest_post_fields": self.rest_post_fields,
            "cli_commands": self.cli_commands,
            "template_controllers": self.template_controllers,
            "template_renderers": self.template_renderers,
            "product_types": self.product_types,
            "payment_gateways": self.payment_gateways,
            "shipping_providers": self.shipping_providers,
            "tax_providers": self.tax_providers,
        }))
        .unwrap_or_else(|_| b"{}".to_vec())
    }

    pub fn dispatch_bytes(&self, req_bytes: &[u8]) -> Vec<u8> {
        let resp = match serde_json::from_slice::<Value>(req_bytes) {
            Ok(req) => {
                let handler_name = req.get("handler").and_then(Value::as_str).unwrap_or("");
                let payload = req.get("payload").cloned().unwrap_or(Value::Null);
                if let Some(f) = self.handlers.get(handler_name) {
                    match f(payload) {
                        Ok(data) => json!({ "ok": true, "data": data, "error": null }),
                        Err(err) => json!({ "ok": false, "data": null, "error": err }),
                    }
                } else {
                    json!({
                        "ok": false,
                        "data": null,
                        "error": format!("unknown handler '{handler_name}'")
                    })
                }
            }
            Err(e) => json!({ "ok": false, "data": null, "error": format!("bad request: {e}") }),
        };
        serde_json::to_vec(&resp).unwrap_or_else(|_| {
            br#"{"ok":false,"data":null,"error":"serialize response failed"}"#.to_vec()
        })
    }
}
