//! Ports of `WP_REST_Icon_Collections_Controller` and `WP_REST_Icons_Controller`
//! from pinned:
//! - `wp-includes/rest-api/endpoints/class-wp-rest-icon-collections-controller.php`
//! - `wp-includes/rest-api/endpoints/class-wp-rest-icons-controller.php`

use crate::controller::WpRestController;
use crate::request::WpRestRequest;
use crate::response::WpRestResponse;
use crate::rest_misc::rest_is_field_included;
use crate::search_controller::RestOutcome;
use crate::server_registry::{RestServerRegistry, register_rest_route};
use wprs_formatting::escaping::EscapeContext;
use wprs_formatting::url::UrlContext;
use wprs_php::{Key, PhpArray, Value};

fn key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}

fn text(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn assoc(entries: Vec<(&str, Value)>) -> PhpArray {
    let mut arr = PhpArray::new();
    for (k, v) in entries {
        arr.insert(key(k), v);
    }
    arr
}

fn list_of_strs(items: &[&str]) -> Value {
    let mut arr = PhpArray::new();
    for (i, item) in items.iter().enumerate() {
        arr.insert(Key::Int(i as i64), text(item));
    }
    Value::Array(arr)
}

fn php_empty(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::Bool(b) => !*b,
        Value::Int(n) => *n == 0,
        Value::Float(f) => *f == 0.0,
        Value::String(s) => s.is_empty() || s == b"0",
        Value::Array(a) => a.iter().next().is_none(),
        Value::Object { .. } => false,
    }
}

fn is_wp_error(v: &Value) -> bool {
    matches!(v, Value::Object { class, .. } if class == "WP_Error")
}

fn wp_error_object(code: &str, message: &str, status: i64) -> Value {
    let data = assoc(vec![("status", Value::Int(status))]);
    let props = assoc(vec![
        ("code", text(code)),
        ("message", text(message)),
        ("data", Value::Array(data)),
    ]);
    Value::Object {
        class: "WP_Error".into(),
        properties: props,
    }
}

fn instance_callable(class: &str, method: &str) -> Value {
    let mut arr = PhpArray::new();
    arr.insert(
        Key::Int(0),
        Value::Object {
            class: class.into(),
            properties: PhpArray::new(),
        },
    );
    arr.insert(Key::Int(1), text(method));
    Value::Array(arr)
}

/// Host context required by [`WpRestIconCollectionsController`] and [`WpRestIconsController`].
pub trait RestIconsContext: EscapeContext + UrlContext {
    fn additional_fields(&self) -> &PhpArray;
    fn invoke_additional_field_get(
        &mut self,
        callback: &Value,
        object: &PhpArray,
        field_name: &[u8],
        request: &WpRestRequest,
        object_type: &Value,
    ) -> Value;
    fn rest_api_init_done(&self) -> bool {
        true
    }

    fn is_user_logged_in(&self) -> bool;
    fn current_user_can(&self, cap: &str) -> bool;

    /// Returns the `cap->edit_posts` capability names of all post types with `show_in_rest => true`.
    fn rest_post_type_edit_caps(&self) -> Vec<String>;

    /// `WP_Icon_Collections_Registry::get_instance()->get_all_registered()`.
    fn get_all_icon_collections(&self) -> Vec<PhpArray>;

    /// `WP_Icon_Collections_Registry::get_instance()->get_registered( $slug )`.
    fn get_icon_collection_registered(&self, slug: &str) -> Option<PhpArray>;

    /// `WP_Icon_Collections_Registry::get_instance()->is_registered( $slug )`.
    fn is_icon_collection_registered(&self, slug: &str) -> bool {
        self.get_icon_collection_registered(slug).is_some()
    }

    /// `WP_Icons_Registry::get_instance()->get_registered_icons( $search )`.
    fn get_registered_icons(&self, search: &str) -> Vec<PhpArray>;

    /// `WP_Icons_Registry::get_instance()->get_registered_icon( $name )`.
    fn get_registered_icon(&self, name: &str) -> Option<PhpArray>;
}

fn can_view_icons<C: RestIconsContext>(ctx: &C) -> bool {
    if ctx.current_user_can("edit_posts") {
        return true;
    }
    for cap in ctx.rest_post_type_edit_caps() {
        if ctx.current_user_can(&cap) {
            return true;
        }
    }
    false
}

/// Port of `WP_REST_Icon_Collections_Controller`.
#[derive(Clone, Debug)]
pub struct WpRestIconCollectionsController {
    pub base: WpRestController,
    schema_cached: bool,
}

impl Default for WpRestIconCollectionsController {
    fn default() -> Self {
        Self::new()
    }
}

impl WpRestIconCollectionsController {
    /// `WP_REST_Icon_Collections_Controller::__construct()`.
    pub fn new() -> Self {
        let mut base = WpRestController::new();
        base.namespace = text("wp/v2");
        base.rest_base = text("icon-collections");
        base.base_schema = Self::build_base_schema();
        Self {
            base,
            schema_cached: false,
        }
    }

    fn auth_required_code<C: RestIconsContext>(ctx: &C) -> i64 {
        if ctx.is_user_logged_in() { 403 } else { 401 }
    }

    fn build_base_schema() -> PhpArray {
        let properties = assoc(vec![
            (
                "slug",
                Value::Array(assoc(vec![
                    ("description", text("The icon collection slug.")),
                    ("type", text("string")),
                    ("readonly", Value::Bool(true)),
                    ("context", list_of_strs(&["view", "edit", "embed"])),
                ])),
            ),
            (
                "label",
                Value::Array(assoc(vec![
                    ("description", text("The icon collection label.")),
                    ("type", text("string")),
                    ("readonly", Value::Bool(true)),
                    ("context", list_of_strs(&["view", "edit", "embed"])),
                ])),
            ),
            (
                "description",
                Value::Array(assoc(vec![
                    ("description", text("The icon collection description.")),
                    ("type", text("string")),
                    ("readonly", Value::Bool(true)),
                    ("context", list_of_strs(&["view", "edit", "embed"])),
                ])),
            ),
        ]);

        assoc(vec![
            ("$schema", text("http://json-schema.org/draft-04/schema#")),
            ("title", text("icon-collection")),
            ("type", text("object")),
            ("properties", Value::Array(properties)),
        ])
    }

    /// `WP_REST_Icon_Collections_Controller::register_routes()`.
    pub fn register_routes<C: RestIconsContext>(
        &mut self,
        ctx: &mut C,
        server: &mut RestServerRegistry,
    ) {
        let init_done = ctx.rest_api_init_done();
        let rest_base =
            String::from_utf8_lossy(&self.base.rest_base.to_string_bytes()).into_owned();

        let col_ep = assoc(vec![
            ("methods", text("GET")),
            (
                "callback",
                instance_callable("WP_REST_Icon_Collections_Controller", "get_items"),
            ),
            (
                "permission_callback",
                instance_callable(
                    "WP_REST_Icon_Collections_Controller",
                    "get_items_permissions_check",
                ),
            ),
            ("args", Value::Array(self.get_collection_params(ctx))),
        ]);
        let mut col_route_args = PhpArray::new();
        col_route_args.insert(Key::Int(0), Value::Array(col_ep));
        col_route_args.insert(
            key("schema"),
            instance_callable(
                "WP_REST_Icon_Collections_Controller",
                "get_public_item_schema",
            ),
        );
        register_rest_route(
            ctx,
            server,
            &self.base.namespace,
            &text(&format!("/{rest_base}")),
            &Value::Array(col_route_args),
            false,
            init_done,
        );

        let additional = ctx.additional_fields().clone();
        let context_param = self
            .base
            .get_context_param(&assoc(vec![("default", text("view"))]), &additional);
        let item_common_args = assoc(vec![(
            "slug",
            Value::Array(assoc(vec![
                ("description", text("Icon collection slug.")),
                ("type", text("string")),
            ])),
        )]);
        let item_ep = assoc(vec![
            ("methods", text("GET")),
            (
                "callback",
                instance_callable("WP_REST_Icon_Collections_Controller", "get_item"),
            ),
            (
                "permission_callback",
                instance_callable(
                    "WP_REST_Icon_Collections_Controller",
                    "get_item_permissions_check",
                ),
            ),
            (
                "args",
                Value::Array(assoc(vec![("context", Value::Array(context_param))])),
            ),
        ]);
        let mut item_route_args = PhpArray::new();
        item_route_args.insert(key("args"), Value::Array(item_common_args));
        item_route_args.insert(Key::Int(0), Value::Array(item_ep));
        item_route_args.insert(
            key("schema"),
            instance_callable(
                "WP_REST_Icon_Collections_Controller",
                "get_public_item_schema",
            ),
        );
        register_rest_route(
            ctx,
            server,
            &self.base.namespace,
            &text(&format!(
                "/{rest_base}/(?P<slug>[a-z0-9](?:[a-z0-9_-]*[a-z0-9])?)"
            )),
            &Value::Array(item_route_args),
            false,
            init_done,
        );
    }

    /// `WP_REST_Icon_Collections_Controller::get_items_permissions_check( $request )`.
    pub fn get_items_permissions_check<C: RestIconsContext>(
        &self,
        ctx: &C,
        _request: &WpRestRequest,
    ) -> Value {
        if can_view_icons(ctx) {
            return Value::Bool(true);
        }

        wp_error_object(
            "rest_cannot_view",
            "Sorry, you are not allowed to view the registered icon collections.",
            Self::auth_required_code(ctx),
        )
    }

    /// `WP_REST_Icon_Collections_Controller::get_item_permissions_check( $request )`.
    pub fn get_item_permissions_check<C: RestIconsContext>(
        &self,
        ctx: &C,
        request: &WpRestRequest,
    ) -> Value {
        let check = self.get_items_permissions_check(ctx, request);
        if is_wp_error(&check) {
            return check;
        }
        Value::Bool(true)
    }

    /// `WP_REST_Icon_Collections_Controller::get_items( $request )`.
    pub fn get_items<C: RestIconsContext>(
        &mut self,
        ctx: &mut C,
        request: &mut WpRestRequest,
    ) -> WpRestResponse {
        let collections = ctx.get_all_icon_collections();
        let mut response = PhpArray::new();
        for (i, collection) in collections.iter().enumerate() {
            let prepared = self.prepare_item_for_response(ctx, collection, request);
            let col_item = self.base.prepare_response_for_collection(ctx, &prepared);
            response.insert(Key::Int(i as i64), Value::Array(col_item));
        }
        WpRestResponse::new(
            Value::Array(response),
            &Value::Int(200),
            Value::Array(PhpArray::new()),
        )
    }

    /// `WP_REST_Icon_Collections_Controller::get_item( $request )`.
    pub fn get_item<C: RestIconsContext>(
        &mut self,
        ctx: &mut C,
        request: &mut WpRestRequest,
    ) -> RestOutcome {
        let slug_val = request.get_param(ctx, &text("slug"));
        let slug = if matches!(slug_val, Value::Null) {
            String::new()
        } else {
            String::from_utf8_lossy(&slug_val.to_string_bytes()).into_owned()
        };
        let collection = match self.get_icon_collection(ctx, &slug) {
            Ok(c) => c,
            Err(err) => return RestOutcome::Error(err),
        };
        let resp = self.prepare_item_for_response(ctx, &collection, request);
        RestOutcome::Response(resp)
    }

    /// `WP_REST_Icon_Collections_Controller::get_icon_collection( $slug )`.
    pub fn get_icon_collection<C: RestIconsContext>(
        &self,
        ctx: &C,
        slug: &str,
    ) -> Result<PhpArray, Value> {
        match ctx.get_icon_collection_registered(slug) {
            Some(c) => Ok(c),
            None => Err(wp_error_object(
                "rest_icon_collection_not_found",
                &format!("Icon collection not found: \"{slug}\"."),
                404,
            )),
        }
    }

    /// `WP_REST_Icon_Collections_Controller::prepare_item_for_response( $item, $request )`.
    pub fn prepare_item_for_response<C: RestIconsContext>(
        &mut self,
        ctx: &mut C,
        item: &PhpArray,
        request: &mut WpRestRequest,
    ) -> WpRestResponse {
        let additional = ctx.additional_fields().clone();
        let fields_arr = self.base.get_fields_for_response(ctx, request, &additional);
        let fields: Vec<Vec<u8>> = fields_arr
            .iter()
            .map(|(_, v)| v.to_string_bytes())
            .collect();
        let mut data = PhpArray::new();
        for k_name in ["slug", "label", "description"] {
            if let Some(val) = item.get(&key(k_name))
                && !matches!(val, Value::Null)
                && rest_is_field_included(k_name.as_bytes(), &fields)
            {
                data.insert(key(k_name), val.clone());
            }
        }

        let ctx_val = request.get_param(ctx, &text("context"));
        let context = if !php_empty(&ctx_val) {
            ctx_val.to_string_bytes()
        } else {
            b"view".to_vec()
        };
        let additional_fields = self.base.get_additional_fields(None, &additional);
        let object_type = self.base.get_object_type(&additional);
        for (field_name, field_options) in additional_fields.iter() {
            let Value::Array(opts) = field_options else {
                continue;
            };
            let Some(get_cb) = opts.get_bytes(b"get_callback").filter(|v| !php_empty(v)) else {
                continue;
            };
            let field_bytes = match field_name {
                Key::Int(n) => n.to_string().into_bytes(),
                Key::String(s) => s.clone(),
            };
            if !rest_is_field_included(&field_bytes, &fields) {
                continue;
            }
            let val =
                ctx.invoke_additional_field_get(get_cb, &data, &field_bytes, request, &object_type);
            data.insert(field_name.clone(), val);
        }
        let data =
            self.base
                .filter_response_by_context(ctx, &Value::Array(data), &context, &additional);

        WpRestResponse::new(data, &Value::Int(200), Value::Array(PhpArray::new()))
    }

    /// `WP_REST_Icon_Collections_Controller::get_item_schema()`.
    pub fn get_item_schema<C: RestIconsContext>(&mut self, ctx: &C) -> PhpArray {
        if !self.schema_cached {
            self.base.base_schema = Self::build_base_schema();
            self.schema_cached = true;
        }
        self.base.get_item_schema(ctx.additional_fields())
    }

    /// `WP_REST_Icon_Collections_Controller::get_public_item_schema()`.
    pub fn get_public_item_schema<C: RestIconsContext>(&mut self, ctx: &C) -> PhpArray {
        let _ = self.get_item_schema(ctx);
        self.base.get_public_item_schema(ctx.additional_fields())
    }

    /// `WP_REST_Icon_Collections_Controller::get_collection_params()`.
    pub fn get_collection_params<C: RestIconsContext>(&self, ctx: &C) -> PhpArray {
        let mut query_params = self.base.get_collection_params(ctx.additional_fields());
        if let Some(Value::Array(mut ctx_param)) = query_params.get(&key("context")).cloned() {
            ctx_param.insert(key("default"), text("view"));
            query_params.insert(key("context"), Value::Array(ctx_param));
        }
        query_params
    }
}

/// Port of `WP_REST_Icons_Controller`.
#[derive(Clone, Debug)]
pub struct WpRestIconsController {
    pub base: WpRestController,
    schema_cached: bool,
}

impl Default for WpRestIconsController {
    fn default() -> Self {
        Self::new()
    }
}

impl WpRestIconsController {
    /// `WP_REST_Icons_Controller::__construct()`.
    pub fn new() -> Self {
        let mut base = WpRestController::new();
        base.namespace = text("wp/v2");
        base.rest_base = text("icons");
        base.base_schema = Self::build_base_schema();
        Self {
            base,
            schema_cached: false,
        }
    }

    fn auth_required_code<C: RestIconsContext>(ctx: &C) -> i64 {
        if ctx.is_user_logged_in() { 403 } else { 401 }
    }

    fn build_base_schema() -> PhpArray {
        let properties = assoc(vec![
            (
                "name",
                Value::Array(assoc(vec![
                    ("description", text("The icon name.")),
                    ("type", text("string")),
                    ("readonly", Value::Bool(true)),
                    ("context", list_of_strs(&["view", "edit", "embed"])),
                ])),
            ),
            (
                "label",
                Value::Array(assoc(vec![
                    ("description", text("The icon label.")),
                    ("type", text("string")),
                    ("readonly", Value::Bool(true)),
                    ("context", list_of_strs(&["view", "edit", "embed"])),
                ])),
            ),
            (
                "content",
                Value::Array(assoc(vec![
                    ("description", text("The icon content (SVG markup).")),
                    ("type", text("string")),
                    ("readonly", Value::Bool(true)),
                    ("context", list_of_strs(&["view", "edit", "embed"])),
                ])),
            ),
            (
                "collection",
                Value::Array(assoc(vec![
                    (
                        "description",
                        text("The slug of the collection this icon belongs to."),
                    ),
                    ("type", text("string")),
                    ("readonly", Value::Bool(true)),
                    ("context", list_of_strs(&["view", "edit", "embed"])),
                ])),
            ),
            (
                "keywords",
                Value::Array(assoc(vec![
                    ("description", text("Additional search terms for the icon.")),
                    ("type", text("array")),
                    ("items", Value::Array(assoc(vec![("type", text("string"))]))),
                    ("readonly", Value::Bool(true)),
                    ("context", list_of_strs(&["view", "edit", "embed"])),
                ])),
            ),
        ]);

        assoc(vec![
            ("$schema", text("http://json-schema.org/draft-04/schema#")),
            ("title", text("icon")),
            ("type", text("object")),
            ("properties", Value::Array(properties)),
        ])
    }

    /// `WP_REST_Icons_Controller::register_routes()`.
    pub fn register_routes<C: RestIconsContext>(
        &mut self,
        ctx: &mut C,
        server: &mut RestServerRegistry,
    ) {
        let init_done = ctx.rest_api_init_done();
        let rest_base =
            String::from_utf8_lossy(&self.base.rest_base.to_string_bytes()).into_owned();
        let col_params = self.get_collection_params(ctx);

        // 1. /icons
        let col_ep = assoc(vec![
            ("methods", text("GET")),
            (
                "callback",
                instance_callable("WP_REST_Icons_Controller", "get_items"),
            ),
            (
                "permission_callback",
                instance_callable("WP_REST_Icons_Controller", "get_items_permissions_check"),
            ),
            ("args", Value::Array(col_params.clone())),
        ]);
        let mut col_route_args = PhpArray::new();
        col_route_args.insert(Key::Int(0), Value::Array(col_ep));
        col_route_args.insert(
            key("schema"),
            instance_callable("WP_REST_Icons_Controller", "get_public_item_schema"),
        );
        register_rest_route(
            ctx,
            server,
            &self.base.namespace,
            &text(&format!("/{rest_base}")),
            &Value::Array(col_route_args),
            false,
            init_done,
        );

        // 2. /icons/(?P<collection>...)
        let scoped_common_args = assoc(vec![(
            "collection",
            Value::Array(assoc(vec![
                ("description", text("Icon collection slug.")),
                ("type", text("string")),
            ])),
        )]);
        let scoped_ep = assoc(vec![
            ("methods", text("GET")),
            (
                "callback",
                instance_callable("WP_REST_Icons_Controller", "get_items"),
            ),
            (
                "permission_callback",
                instance_callable("WP_REST_Icons_Controller", "get_items_permissions_check"),
            ),
            ("args", Value::Array(col_params)),
        ]);
        let mut scoped_route_args = PhpArray::new();
        scoped_route_args.insert(key("args"), Value::Array(scoped_common_args));
        scoped_route_args.insert(Key::Int(0), Value::Array(scoped_ep));
        scoped_route_args.insert(
            key("schema"),
            instance_callable("WP_REST_Icons_Controller", "get_public_item_schema"),
        );
        register_rest_route(
            ctx,
            server,
            &self.base.namespace,
            &text(&format!(
                "/{rest_base}/(?P<collection>[a-z0-9](?:[a-z0-9_-]*[a-z0-9])?)"
            )),
            &Value::Array(scoped_route_args),
            false,
            init_done,
        );

        // 3. /icons/(?P<name>.../...)
        let additional = ctx.additional_fields().clone();
        let context_param = self
            .base
            .get_context_param(&assoc(vec![("default", text("view"))]), &additional);
        let item_common_args = assoc(vec![(
            "name",
            Value::Array(assoc(vec![
                ("description", text("Icon name.")),
                ("type", text("string")),
            ])),
        )]);
        let item_ep = assoc(vec![
            ("methods", text("GET")),
            (
                "callback",
                instance_callable("WP_REST_Icons_Controller", "get_item"),
            ),
            (
                "permission_callback",
                instance_callable("WP_REST_Icons_Controller", "get_item_permissions_check"),
            ),
            (
                "args",
                Value::Array(assoc(vec![("context", Value::Array(context_param))])),
            ),
        ]);
        let mut item_route_args = PhpArray::new();
        item_route_args.insert(key("args"), Value::Array(item_common_args));
        item_route_args.insert(Key::Int(0), Value::Array(item_ep));
        item_route_args.insert(
            key("schema"),
            instance_callable("WP_REST_Icons_Controller", "get_public_item_schema"),
        );
        register_rest_route(
            ctx,
            server,
            &self.base.namespace,
            &text(&format!(
                "/{rest_base}/(?P<name>[a-z0-9](?:[a-z0-9_-]*[a-z0-9])?/[a-z0-9](?:[a-z0-9_-]*[a-z0-9])?)"
            )),
            &Value::Array(item_route_args),
            false,
            init_done,
        );
    }

    /// `WP_REST_Icons_Controller::get_items_permissions_check( $request )`.
    pub fn get_items_permissions_check<C: RestIconsContext>(
        &self,
        ctx: &C,
        _request: &WpRestRequest,
    ) -> Value {
        if can_view_icons(ctx) {
            return Value::Bool(true);
        }

        wp_error_object(
            "rest_cannot_view",
            "Sorry, you are not allowed to view the registered icons.",
            Self::auth_required_code(ctx),
        )
    }

    /// `WP_REST_Icons_Controller::get_item_permissions_check( $request )`.
    pub fn get_item_permissions_check<C: RestIconsContext>(
        &self,
        ctx: &C,
        request: &WpRestRequest,
    ) -> Value {
        let check = self.get_items_permissions_check(ctx, request);
        if is_wp_error(&check) {
            return check;
        }
        Value::Bool(true)
    }

    /// `WP_REST_Icons_Controller::get_items( $request )`.
    pub fn get_items<C: RestIconsContext>(
        &mut self,
        ctx: &mut C,
        request: &mut WpRestRequest,
    ) -> RestOutcome {
        let col_val = request.get_param(ctx, &text("collection"));
        let collection = if matches!(col_val, Value::Null) {
            None
        } else {
            Some(String::from_utf8_lossy(&col_val.to_string_bytes()).into_owned())
        };

        if let Some(ref col_slug) = collection
            && !ctx.is_icon_collection_registered(col_slug)
        {
            return RestOutcome::Error(wp_error_object(
                "rest_icon_collection_not_found",
                &format!("Icon collection not found: \"{col_slug}\"."),
                404,
            ));
        }

        let search_val = request.get_param(ctx, &text("search"));
        let search = if matches!(search_val, Value::Null) {
            String::new()
        } else {
            String::from_utf8_lossy(&search_val.to_string_bytes()).into_owned()
        };

        let icons = ctx.get_registered_icons(&search);
        let mut response = PhpArray::new();
        let mut idx = 0i64;
        for icon in &icons {
            if let Some(ref col_slug) = collection {
                let icon_col = icon.get(&key("collection")).and_then(|v| match v {
                    Value::String(s) => Some(String::from_utf8_lossy(s).into_owned()),
                    _ => None,
                });
                if icon_col.as_deref() != Some(col_slug.as_str()) {
                    continue;
                }
            }
            let prepared = self.prepare_item_for_response(ctx, icon, request);
            let col_item = self.base.prepare_response_for_collection(ctx, &prepared);
            response.insert(Key::Int(idx), Value::Array(col_item));
            idx += 1;
        }

        RestOutcome::Response(WpRestResponse::new(
            Value::Array(response),
            &Value::Int(200),
            Value::Array(PhpArray::new()),
        ))
    }

    /// `WP_REST_Icons_Controller::get_item( $request )`.
    pub fn get_item<C: RestIconsContext>(
        &mut self,
        ctx: &mut C,
        request: &mut WpRestRequest,
    ) -> RestOutcome {
        let name_val = request.get_param(ctx, &text("name"));
        let name = if matches!(name_val, Value::Null) {
            String::new()
        } else {
            String::from_utf8_lossy(&name_val.to_string_bytes()).into_owned()
        };
        let icon = match self.get_icon(ctx, &name) {
            Ok(i) => i,
            Err(err) => return RestOutcome::Error(err),
        };
        let resp = self.prepare_item_for_response(ctx, &icon, request);
        RestOutcome::Response(resp)
    }

    /// `WP_REST_Icons_Controller::get_icon( $name )`.
    pub fn get_icon<C: RestIconsContext>(&self, ctx: &C, name: &str) -> Result<PhpArray, Value> {
        match ctx.get_registered_icon(name) {
            Some(i) => Ok(i),
            None => Err(wp_error_object(
                "rest_icon_not_found",
                &format!("Icon not found: \"{name}\"."),
                404,
            )),
        }
    }

    /// `WP_REST_Icons_Controller::prepare_item_for_response( $item, $request )`.
    pub fn prepare_item_for_response<C: RestIconsContext>(
        &mut self,
        ctx: &mut C,
        item: &PhpArray,
        request: &mut WpRestRequest,
    ) -> WpRestResponse {
        let additional = ctx.additional_fields().clone();
        let fields_arr = self.base.get_fields_for_response(ctx, request, &additional);
        let fields: Vec<Vec<u8>> = fields_arr
            .iter()
            .map(|(_, v)| v.to_string_bytes())
            .collect();
        let mut data = PhpArray::new();
        for k_name in ["name", "label", "content", "collection"] {
            if let Some(val) = item.get(&key(k_name))
                && !matches!(val, Value::Null)
                && rest_is_field_included(k_name.as_bytes(), &fields)
            {
                data.insert(key(k_name), val.clone());
            }
        }
        if rest_is_field_included(b"keywords", &fields) {
            let mut kw_out = PhpArray::new();
            if let Some(Value::Array(kws)) = item.get(&key("keywords")) {
                for (idx, (_, v)) in kws.iter().enumerate() {
                    kw_out.insert(Key::Int(idx as i64), v.clone());
                }
            }
            data.insert(key("keywords"), Value::Array(kw_out));
        }

        let ctx_val = request.get_param(ctx, &text("context"));
        let context = if !php_empty(&ctx_val) {
            ctx_val.to_string_bytes()
        } else {
            b"view".to_vec()
        };
        let additional_fields = self.base.get_additional_fields(None, &additional);
        let object_type = self.base.get_object_type(&additional);
        for (field_name, field_options) in additional_fields.iter() {
            let Value::Array(opts) = field_options else {
                continue;
            };
            let Some(get_cb) = opts.get_bytes(b"get_callback").filter(|v| !php_empty(v)) else {
                continue;
            };
            let field_bytes = match field_name {
                Key::Int(n) => n.to_string().into_bytes(),
                Key::String(s) => s.clone(),
            };
            if !rest_is_field_included(&field_bytes, &fields) {
                continue;
            }
            let val =
                ctx.invoke_additional_field_get(get_cb, &data, &field_bytes, request, &object_type);
            data.insert(field_name.clone(), val);
        }
        let data =
            self.base
                .filter_response_by_context(ctx, &Value::Array(data), &context, &additional);

        WpRestResponse::new(data, &Value::Int(200), Value::Array(PhpArray::new()))
    }

    /// `WP_REST_Icons_Controller::get_item_schema()`.
    pub fn get_item_schema<C: RestIconsContext>(&mut self, ctx: &C) -> PhpArray {
        if !self.schema_cached {
            self.base.base_schema = Self::build_base_schema();
            self.schema_cached = true;
        }
        self.base.get_item_schema(ctx.additional_fields())
    }

    /// `WP_REST_Icons_Controller::get_public_item_schema()`.
    pub fn get_public_item_schema<C: RestIconsContext>(&mut self, ctx: &C) -> PhpArray {
        let _ = self.get_item_schema(ctx);
        self.base.get_public_item_schema(ctx.additional_fields())
    }

    /// `WP_REST_Icons_Controller::get_collection_params()`.
    pub fn get_collection_params<C: RestIconsContext>(&self, ctx: &C) -> PhpArray {
        let mut query_params = self.base.get_collection_params(ctx.additional_fields());
        if let Some(Value::Array(mut ctx_param)) = query_params.get(&key("context")).cloned() {
            ctx_param.insert(key("default"), text("view"));
            query_params.insert(key("context"), Value::Array(ctx_param));
        }
        query_params.insert(
            key("collection"),
            Value::Array(assoc(vec![
                (
                    "description",
                    text("Limit results to icons belonging to the given collection slug."),
                ),
                ("type", text("string")),
                ("pattern", text("^[a-z0-9]([a-z0-9_-]*[a-z0-9])?$")),
            ])),
        );
        query_params
    }
}
