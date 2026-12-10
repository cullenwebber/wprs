//! Port of `WP_REST_Widgets_Controller` from pinned
//! `wp-includes/rest-api/endpoints/class-wp-rest-widgets-controller.php`.

use crate::controller::WpRestController;
use crate::request::WpRestRequest;
use crate::response::WpRestResponse;
use crate::rest_misc::rest_is_field_included;
use crate::search_controller::RestOutcome;
use crate::server_registry::{RestServerRegistry, register_rest_route};
use crate::sidebars_controller::{pack_response, unpack_response};
use wprs_formatting::escaping::EscapeContext;
use wprs_formatting::kses::KsesContext;
use wprs_formatting::url::UrlContext;
use wprs_hooks::{apply_filters, do_action};
use wprs_model::widgets_api::{
    WidgetRegistry, wp_assign_widget_to_sidebar, wp_get_sidebar, wp_get_sidebars_widgets,
    wp_parse_widget_id,
};
use wprs_php::functions::parse_str_arrays;
use wprs_php::storage::{php_serialize, php_unserialize};
use wprs_php::{Key, PhpArray, Value};

fn key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}

fn text(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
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

fn php_trim(bytes: &[u8]) -> Vec<u8> {
    let is_ws = |b: &u8| matches!(b, b' ' | b'\n' | b'\r' | b'\t' | 0x0b | 0x00);
    let start = bytes.iter().position(|b| !is_ws(b)).unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|b| !is_ws(b))
        .map_or(start, |i| i + 1);
    bytes[start..end].to_vec()
}

fn is_wp_error(v: &Value) -> bool {
    matches!(v, Value::Object { class, .. } if class == "WP_Error")
}

fn wp_error_object(code: &str, message: &str, status: i64) -> Value {
    let mut data = PhpArray::new();
    data.insert(key("status"), Value::Int(status));
    let mut props = PhpArray::new();
    props.insert(key("code"), text(code));
    props.insert(key("message"), text(message));
    props.insert(key("data"), Value::Array(data));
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

fn closure_value() -> Value {
    Value::Object {
        class: "Closure".into(),
        properties: PhpArray::new(),
    }
}

fn array_key(value: &Value) -> Key {
    match value {
        Value::Int(n) => Key::Int(*n),
        Value::Bool(b) => Key::Int(i64::from(*b)),
        Value::Null => Key::from_bytes(Vec::new()),
        other => Key::from_bytes(other.to_string_bytes()),
    }
}

fn key_to_value(k: &Key) -> Value {
    match k {
        Key::Int(n) => Value::Int(*n),
        Key::String(s) => Value::String(s.clone()),
    }
}

fn strict_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Int(x), Value::Int(y)) => x == y,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Null, Value::Null) => true,
        (Value::Float(x), Value::Float(y)) => x == y,
        _ => false,
    }
}

/// `base64_encode()`.
pub(crate) fn base64_encode(data: &[u8]) -> Vec<u8> {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(TABLE[(n >> 18) as usize & 63]);
        out.push(TABLE[(n >> 12) as usize & 63]);
        out.push(if chunk.len() > 1 {
            TABLE[(n >> 6) as usize & 63]
        } else {
            b'='
        });
        out.push(if chunk.len() > 2 {
            TABLE[n as usize & 63]
        } else {
            b'='
        });
    }
    out
}

/// `base64_decode()` (non-strict, matching PHP default).
pub(crate) fn base64_decode(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for &byte in data {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => continue,
        };
        acc = (acc << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    out
}

/// Constant-time `hash_equals( $known, $user )`.
pub(crate) fn hash_equals(known: &[u8], user: &[u8]) -> bool {
    if known.len() != user.len() {
        return false;
    }
    known
        .iter()
        .zip(user.iter())
        .fold(0u8, |acc, (a, b)| acc | (a ^ b))
        == 0
}

/// `wp_slash()` over a `Value` (recursive over arrays, `addslashes()` on strings).
fn wp_slash_value(v: &Value) -> Value {
    match v {
        Value::Array(arr) => {
            let mut out = PhpArray::new();
            for (k, val) in arr.iter() {
                out.insert(k.clone(), wp_slash_value(val));
            }
            Value::Array(out)
        }
        Value::String(bytes) => {
            let mut out = Vec::with_capacity(bytes.len());
            for &b in bytes {
                match b {
                    b'\'' | b'"' | b'\\' => {
                        out.push(b'\\');
                        out.push(b);
                    }
                    0 => {
                        out.push(b'\\');
                        out.push(b'0');
                    }
                    _ => out.push(b),
                }
            }
            Value::String(out)
        }
        other => other.clone(),
    }
}

/// `wp_find_widgets_sidebar( $widget_id )`.
pub fn wp_find_widgets_sidebar<C: EscapeContext>(
    ctx: &mut C,
    registry: &mut WidgetRegistry,
    widget_id: &Value,
) -> Option<Value> {
    let sidebars = wp_get_sidebars_widgets(ctx, registry);
    let Value::Array(sw) = sidebars else {
        return None;
    };
    for (sidebar_k, widget_ids_v) in sw.iter() {
        let Value::Array(widget_ids) = widget_ids_v else {
            continue;
        };
        for (_, maybe_widget_id) in widget_ids.iter() {
            if strict_eq(maybe_widget_id, widget_id) {
                let sb_bytes = match sidebar_k {
                    Key::Int(n) => n.to_string().into_bytes(),
                    Key::String(s) => s.clone(),
                };
                return Some(Value::String(sb_bytes));
            }
        }
    }
    None
}

/// `sanitize_callback` closure on `form_data` in `WP_REST_Widgets_Controller::get_item_schema()`
/// and `WP_REST_Widget_Types_Controller::register_routes()`.
pub fn sanitize_widget_form_data<C: wprs_hooks::HookContext>(
    ctx: &mut C,
    form_data: &[u8],
) -> PhpArray {
    let parsed = parse_str_arrays(form_data);
    match apply_filters(ctx, "wp_parse_str", Value::Array(parsed), &[]) {
        Value::Array(a) => a,
        _ => PhpArray::new(),
    }
}

fn request_object<C: EscapeContext>(ctx: &mut C, request: &mut WpRestRequest) -> Value {
    let mut props = PhpArray::new();
    props.insert(key("context"), request.get_param(ctx, &text("context")));
    props.insert(key("id"), request.get_param(ctx, &text("id")));
    props.insert(key("sidebar"), request.get_param(ctx, &text("sidebar")));
    Value::Object {
        class: "WP_REST_Request".into(),
        properties: props,
    }
}

/// Environment hooks required by `WP_REST_Widgets_Controller`.
pub trait RestWidgetsContext: EscapeContext + UrlContext + KsesContext {
    /// Widget and sidebar registries.
    fn widget_registry(&self) -> &WidgetRegistry;
    fn widget_registry_mut(&mut self) -> &mut WidgetRegistry;
    /// Core `retrieve_widgets()` call.
    fn run_retrieve_widgets(&mut self);
    /// `current_user_can( $capability )`.
    fn current_user_can(&self, capability: &[u8]) -> bool;
    /// `is_user_logged_in()`.
    fn is_user_logged_in(&self) -> bool;
    /// `rest_url( $path )`.
    fn rest_url_for_widgets(&mut self, path: &[u8]) -> Vec<u8>;
    /// `$wp_rest_additional_fields`.
    fn additional_fields(&self) -> &PhpArray;
    /// Invoke an additional field's `get_callback`.
    fn invoke_additional_field_get(
        &mut self,
        callback: &Value,
        object: &PhpArray,
        field_name: &[u8],
        request: &WpRestRequest,
        object_type: &Value,
    ) -> Value;
    /// `did_action( 'rest_api_init' ) > 0`.
    fn rest_api_init_done(&self) -> bool {
        true
    }
    /// Whether `$wp_widget_factory->get_widget_object( $id_base )` is non-null.
    fn has_widget_object(&self, id_base: &[u8]) -> bool;
    /// `! empty( $widget_object->widget_options['show_instance_in_rest'] )`.
    fn widget_object_show_instance_in_rest(&self, id_base: &[u8]) -> bool;
    /// `$widget_object->get_settings()`.
    fn widget_object_get_settings(&self, id_base: &[u8]) -> PhpArray;
    /// `$widget_object->_set( $number ); $widget_object->_register_one( $number ); $widget_object->updated = false;`.
    fn widget_object_register_one(&mut self, id_base: &[u8], number: i64);
    /// `$widget_object->updated = false;`.
    fn widget_object_reset_updated(&mut self, id_base: &[u8]);
    /// `next_widget_id_number( $id_base )`.
    fn next_widget_id_number(&self, id_base: &[u8]) -> i64 {
        let mut number = 1i64;
        let prefix = [id_base, b"-"].concat();
        for (wk, _) in self.widget_registry().widgets.iter() {
            let bytes = match wk {
                Key::String(s) => s.as_slice(),
                Key::Int(_) => continue,
            };
            if let Some(rest) = bytes.strip_prefix(prefix.as_slice())
                && !rest.is_empty()
                && rest.iter().all(u8::is_ascii_digit)
            {
                let n = Value::String(rest.to_vec()).to_int();
                if n > number {
                    number = n;
                }
            }
        }
        number + 1
    }
    /// Invoke `$wp_registered_widget_updates[ $id_base ]['callback']` with `$_POST`/`$_REQUEST`
    /// set to `post_data` (already slashed via `wp_slash()`), restoring them afterward.
    fn invoke_widget_update_callback(&mut self, id_base: &[u8], post_data: &PhpArray);
    /// `wp_render_widget( $widget_id, $sidebar_id )`.
    fn render_widget(&mut self, widget_id: &[u8], sidebar_id: &[u8]) -> Vec<u8>;
    /// `wp_render_widget_control( $widget_id )`.
    fn render_widget_control(&mut self, widget_id: &[u8]) -> Option<Vec<u8>>;
    /// `wp_hash( $data )` (default `'auth'` scheme).
    fn wp_hash_auth(&mut self, data: &[u8]) -> Vec<u8>;
}

/// Port of `WP_REST_Widgets_Controller`
/// (`wp-includes/rest-api/endpoints/class-wp-rest-widgets-controller.php`).
#[derive(Clone, Debug)]
pub struct WpRestWidgetsController {
    pub base: WpRestController,
    widgets_retrieved: bool,
    pub allow_batch: PhpArray,
}

impl Default for WpRestWidgetsController {
    fn default() -> Self {
        Self::new()
    }
}

impl WpRestWidgetsController {
    /// `WP_REST_Widgets_Controller::__construct()`.
    pub fn new() -> Self {
        let mut base = WpRestController::new();
        base.namespace = text("wp/v2");
        base.rest_base = text("widgets");
        base.base_schema = Self::build_base_schema();
        let mut allow_batch = PhpArray::new();
        allow_batch.insert(key("v1"), Value::Bool(true));
        Self {
            base,
            widgets_retrieved: false,
            allow_batch,
        }
    }

    pub fn widgets_retrieved(&self) -> bool {
        self.widgets_retrieved
    }

    fn build_base_schema() -> PhpArray {
        let mut ctx_all = PhpArray::new();
        ctx_all.insert(Key::Int(0), text("view"));
        ctx_all.insert(Key::Int(1), text("edit"));
        ctx_all.insert(Key::Int(2), text("embed"));

        let mut ctx_edit = PhpArray::new();
        ctx_edit.insert(Key::Int(0), text("edit"));

        let mut props = PhpArray::new();

        let mut p_id = PhpArray::new();
        p_id.insert(
            key("description"),
            text("Unique identifier for the widget."),
        );
        p_id.insert(key("type"), text("string"));
        p_id.insert(key("context"), Value::Array(ctx_all.clone()));
        props.insert(key("id"), Value::Array(p_id));

        let mut p_id_base = PhpArray::new();
        p_id_base.insert(
            key("description"),
            text("The type of the widget. Corresponds to ID in widget-types endpoint."),
        );
        p_id_base.insert(key("type"), text("string"));
        p_id_base.insert(key("context"), Value::Array(ctx_all.clone()));
        props.insert(key("id_base"), Value::Array(p_id_base));

        let mut p_sidebar = PhpArray::new();
        p_sidebar.insert(
            key("description"),
            text("The sidebar the widget belongs to."),
        );
        p_sidebar.insert(key("type"), text("string"));
        p_sidebar.insert(key("default"), text("wp_inactive_widgets"));
        p_sidebar.insert(key("required"), Value::Bool(true));
        p_sidebar.insert(key("context"), Value::Array(ctx_all.clone()));
        props.insert(key("sidebar"), Value::Array(p_sidebar));

        let mut p_rendered = PhpArray::new();
        p_rendered.insert(
            key("description"),
            text("HTML representation of the widget."),
        );
        p_rendered.insert(key("type"), text("string"));
        p_rendered.insert(key("context"), Value::Array(ctx_all));
        p_rendered.insert(key("readonly"), Value::Bool(true));
        props.insert(key("rendered"), Value::Array(p_rendered));

        let mut p_rendered_form = PhpArray::new();
        p_rendered_form.insert(
            key("description"),
            text("HTML representation of the widget admin form."),
        );
        p_rendered_form.insert(key("type"), text("string"));
        p_rendered_form.insert(key("context"), Value::Array(ctx_edit.clone()));
        p_rendered_form.insert(key("readonly"), Value::Bool(true));
        props.insert(key("rendered_form"), Value::Array(p_rendered_form));

        let mut inst_props = PhpArray::new();
        let mut p_enc = PhpArray::new();
        p_enc.insert(
            key("description"),
            text("Base64 encoded representation of the instance settings."),
        );
        p_enc.insert(key("type"), text("string"));
        p_enc.insert(key("context"), Value::Array(ctx_edit.clone()));
        inst_props.insert(key("encoded"), Value::Array(p_enc));

        let mut p_hash = PhpArray::new();
        p_hash.insert(
            key("description"),
            text("Cryptographic hash of the instance settings."),
        );
        p_hash.insert(key("type"), text("string"));
        p_hash.insert(key("context"), Value::Array(ctx_edit.clone()));
        inst_props.insert(key("hash"), Value::Array(p_hash));

        let mut p_raw = PhpArray::new();
        p_raw.insert(
            key("description"),
            text("Unencoded instance settings, if supported."),
        );
        p_raw.insert(key("type"), text("object"));
        p_raw.insert(key("context"), Value::Array(ctx_edit.clone()));
        inst_props.insert(key("raw"), Value::Array(p_raw));

        let mut p_instance = PhpArray::new();
        p_instance.insert(
            key("description"),
            text("Instance settings of the widget, if supported."),
        );
        p_instance.insert(key("type"), text("object"));
        p_instance.insert(key("context"), Value::Array(ctx_edit));
        p_instance.insert(key("default"), Value::Null);
        p_instance.insert(key("properties"), Value::Array(inst_props));
        props.insert(key("instance"), Value::Array(p_instance));

        let mut arg_opts = PhpArray::new();
        arg_opts.insert(key("sanitize_callback"), closure_value());
        let mut p_form_data = PhpArray::new();
        p_form_data.insert(
            key("description"),
            text("URL-encoded form data from the widget admin form. Used to update a widget that does not support instance. Write only."),
        );
        p_form_data.insert(key("type"), text("string"));
        p_form_data.insert(key("context"), Value::Array(PhpArray::new()));
        p_form_data.insert(key("arg_options"), Value::Array(arg_opts));
        props.insert(key("form_data"), Value::Array(p_form_data));

        let mut schema = PhpArray::new();
        schema.insert(
            key("$schema"),
            text("http://json-schema.org/draft-04/schema#"),
        );
        schema.insert(key("title"), text("widget"));
        schema.insert(key("type"), text("object"));
        schema.insert(key("properties"), Value::Array(props));
        schema
    }

    /// `WP_REST_Widgets_Controller::register_routes()`.
    pub fn register_routes<C: RestWidgetsContext>(
        &mut self,
        ctx: &mut C,
        server: &mut RestServerRegistry,
    ) {
        let additional = ctx.additional_fields().clone();
        let init_done = ctx.rest_api_init_done();

        // Collection route: wp/v2 / widgets
        let mut coll_get = PhpArray::new();
        coll_get.insert(key("methods"), text("GET"));
        coll_get.insert(
            key("callback"),
            instance_callable("WP_REST_Widgets_Controller", "get_items"),
        );
        coll_get.insert(
            key("permission_callback"),
            instance_callable("WP_REST_Widgets_Controller", "get_items_permissions_check"),
        );
        coll_get.insert(
            key("args"),
            Value::Array(self.get_collection_params(&additional)),
        );

        let mut coll_create = PhpArray::new();
        coll_create.insert(key("methods"), text("POST"));
        coll_create.insert(
            key("callback"),
            instance_callable("WP_REST_Widgets_Controller", "create_item"),
        );
        coll_create.insert(
            key("permission_callback"),
            instance_callable(
                "WP_REST_Widgets_Controller",
                "create_item_permissions_check",
            ),
        );
        coll_create.insert(
            key("args"),
            Value::Array(
                self.base
                    .get_endpoint_args_for_item_schema(b"POST", &additional),
            ),
        );

        let mut coll_route = PhpArray::new();
        coll_route.insert(Key::Int(0), Value::Array(coll_get));
        coll_route.insert(Key::Int(1), Value::Array(coll_create));
        coll_route.insert(key("allow_batch"), Value::Array(self.allow_batch.clone()));
        coll_route.insert(
            key("schema"),
            instance_callable("WP_REST_Widgets_Controller", "get_public_item_schema"),
        );

        register_rest_route(
            ctx,
            server,
            &self.base.namespace,
            &self.base.rest_base,
            &Value::Array(coll_route),
            false,
            init_done,
        );

        // Item route: widgets/(?P<id>[\w\-]+)
        let mut ctx_default = PhpArray::new();
        ctx_default.insert(key("default"), text("view"));
        let mut item_get_args = PhpArray::new();
        item_get_args.insert(
            key("context"),
            Value::Array(self.base.get_context_param(&ctx_default, &additional)),
        );

        let mut item_get = PhpArray::new();
        item_get.insert(key("methods"), text("GET"));
        item_get.insert(
            key("callback"),
            instance_callable("WP_REST_Widgets_Controller", "get_item"),
        );
        item_get.insert(
            key("permission_callback"),
            instance_callable("WP_REST_Widgets_Controller", "get_item_permissions_check"),
        );
        item_get.insert(key("args"), Value::Array(item_get_args));

        let mut item_edit = PhpArray::new();
        item_edit.insert(key("methods"), text("POST, PUT, PATCH"));
        item_edit.insert(
            key("callback"),
            instance_callable("WP_REST_Widgets_Controller", "update_item"),
        );
        item_edit.insert(
            key("permission_callback"),
            instance_callable(
                "WP_REST_Widgets_Controller",
                "update_item_permissions_check",
            ),
        );
        item_edit.insert(
            key("args"),
            Value::Array(
                self.base
                    .get_endpoint_args_for_item_schema(b"POST, PUT, PATCH", &additional),
            ),
        );

        let mut force_arg = PhpArray::new();
        force_arg.insert(
            key("description"),
            text("Whether to force removal of the widget, or move it to the inactive sidebar."),
        );
        force_arg.insert(key("type"), text("boolean"));
        let mut item_del_args = PhpArray::new();
        item_del_args.insert(key("force"), Value::Array(force_arg));

        let mut item_del = PhpArray::new();
        item_del.insert(key("methods"), text("DELETE"));
        item_del.insert(
            key("callback"),
            instance_callable("WP_REST_Widgets_Controller", "delete_item"),
        );
        item_del.insert(
            key("permission_callback"),
            instance_callable(
                "WP_REST_Widgets_Controller",
                "delete_item_permissions_check",
            ),
        );
        item_del.insert(key("args"), Value::Array(item_del_args));

        let mut item_route = PhpArray::new();
        item_route.insert(Key::Int(0), Value::Array(item_get));
        item_route.insert(Key::Int(1), Value::Array(item_edit));
        item_route.insert(Key::Int(2), Value::Array(item_del));
        item_route.insert(key("allow_batch"), Value::Array(self.allow_batch.clone()));
        item_route.insert(
            key("schema"),
            instance_callable("WP_REST_Widgets_Controller", "get_public_item_schema"),
        );

        let item_path = Value::String(
            [
                self.base.rest_base.to_string_bytes().as_slice(),
                b"/(?P<id>[\\w\\-]+)",
            ]
            .concat(),
        );
        register_rest_route(
            ctx,
            server,
            &self.base.namespace,
            &item_path,
            &Value::Array(item_route),
            false,
            init_done,
        );
    }

    /// `WP_REST_Widgets_Controller::retrieve_widgets()`.
    pub fn retrieve_widgets<C: RestWidgetsContext>(&mut self, ctx: &mut C) {
        if !self.widgets_retrieved {
            ctx.run_retrieve_widgets();
            self.widgets_retrieved = true;
        }
    }

    /// `WP_REST_Widgets_Controller::permissions_check( $request )`.
    pub fn permissions_check<C: RestWidgetsContext>(
        &self,
        ctx: &C,
        _request: &WpRestRequest,
    ) -> Value {
        if !ctx.current_user_can(b"edit_theme_options") {
            let status = if ctx.is_user_logged_in() { 403 } else { 401 };
            return wp_error_object(
                "rest_cannot_manage_widgets",
                "Sorry, you are not allowed to manage widgets on this site.",
                status,
            );
        }
        Value::Bool(true)
    }

    /// `WP_REST_Widgets_Controller::check_read_sidebar_permission( $sidebar_id )`.
    pub fn check_read_sidebar_permission<C: RestWidgetsContext>(
        &self,
        ctx: &C,
        sidebar_id: &Value,
    ) -> bool {
        match wp_get_sidebar(ctx.widget_registry(), sidebar_id) {
            Some(Value::Array(sidebar)) => sidebar
                .get_bytes(b"show_in_rest")
                .is_some_and(|v| !php_empty(v)),
            _ => false,
        }
    }

    /// `WP_REST_Widgets_Controller::get_items_permissions_check( $request )`.
    pub fn get_items_permissions_check<C: RestWidgetsContext>(
        &mut self,
        ctx: &mut C,
        request: &mut WpRestRequest,
    ) -> Value {
        if request
            .get_param(ctx, &text("context"))
            .to_string_bytes()
            .eq_ignore_ascii_case(b"edit")
        {
            return self.permissions_check(ctx, request);
        }
        self.retrieve_widgets(ctx);
        if request.offset_exists(ctx, &text("sidebar")) {
            let sidebar_param = request.get_param(ctx, &text("sidebar"));
            if self.check_read_sidebar_permission(ctx, &sidebar_param) {
                return Value::Bool(true);
            }
        }

        let mut reg = ctx.widget_registry().clone();
        let sidebars_widgets = wp_get_sidebars_widgets(ctx, &mut reg);
        *ctx.widget_registry_mut() = reg;
        if let Value::Array(sw) = sidebars_widgets {
            for (sidebar_k, _) in sw.iter() {
                let sidebar_id = key_to_value(sidebar_k);
                if self.check_read_sidebar_permission(ctx, &sidebar_id) {
                    return Value::Bool(true);
                }
            }
        }

        self.permissions_check(ctx, request)
    }

    /// `WP_REST_Widgets_Controller::get_items( $request )`.
    pub fn get_items<C: RestWidgetsContext>(
        &mut self,
        ctx: &mut C,
        request: &mut WpRestRequest,
    ) -> WpRestResponse {
        if request.is_method(b"HEAD") {
            return WpRestResponse::new(
                Value::Array(PhpArray::new()),
                &Value::Int(200),
                Value::Array(PhpArray::new()),
            );
        }

        self.retrieve_widgets(ctx);

        let mut prepared = PhpArray::new();
        let permissions_check = self.permissions_check(ctx, request);
        let perm_is_err = is_wp_error(&permissions_check);

        let sidebar_filter = if request.offset_exists(ctx, &text("sidebar")) {
            Some(request.get_param(ctx, &text("sidebar")))
        } else {
            None
        };

        let mut reg = ctx.widget_registry().clone();
        let sidebars_widgets = wp_get_sidebars_widgets(ctx, &mut reg);
        *ctx.widget_registry_mut() = reg;

        let mut out_idx = 0i64;
        if let Value::Array(sw) = sidebars_widgets {
            for (sidebar_k, widget_ids_v) in sw.iter() {
                let sidebar_id = key_to_value(sidebar_k);
                if let Some(ref filter) = sidebar_filter
                    && !strict_eq(&sidebar_id, filter)
                {
                    continue;
                }
                if perm_is_err && !self.check_read_sidebar_permission(ctx, &sidebar_id) {
                    continue;
                }
                let Value::Array(widget_ids) = widget_ids_v else {
                    continue;
                };
                for (_, widget_id) in widget_ids.iter() {
                    let mut item = PhpArray::new();
                    item.insert(key("sidebar_id"), sidebar_id.clone());
                    item.insert(key("widget_id"), widget_id.clone());
                    if let RestOutcome::Response(resp) =
                        self.prepare_item_for_response(ctx, &item, request)
                    {
                        let coll_item = self.base.prepare_response_for_collection(ctx, &resp);
                        prepared.insert(Key::Int(out_idx), Value::Array(coll_item));
                        out_idx += 1;
                    }
                }
            }
        }

        WpRestResponse::new(
            Value::Array(prepared),
            &Value::Int(200),
            Value::Array(PhpArray::new()),
        )
    }

    /// `WP_REST_Widgets_Controller::get_item_permissions_check( $request )`.
    pub fn get_item_permissions_check<C: RestWidgetsContext>(
        &mut self,
        ctx: &mut C,
        request: &mut WpRestRequest,
    ) -> Value {
        if request
            .get_param(ctx, &text("context"))
            .to_string_bytes()
            .eq_ignore_ascii_case(b"edit")
        {
            return self.permissions_check(ctx, request);
        }
        self.retrieve_widgets(ctx);
        let widget_id = request.get_param(ctx, &text("id"));
        let mut reg = ctx.widget_registry().clone();
        let sidebar_id = wp_find_widgets_sidebar(ctx, &mut reg, &widget_id);
        *ctx.widget_registry_mut() = reg;
        if let Some(sb) = sidebar_id
            && !php_empty(&sb)
            && self.check_read_sidebar_permission(ctx, &sb)
        {
            return Value::Bool(true);
        }
        self.permissions_check(ctx, request)
    }

    /// `WP_REST_Widgets_Controller::get_item( $request )`.
    pub fn get_item<C: RestWidgetsContext>(
        &mut self,
        ctx: &mut C,
        request: &mut WpRestRequest,
    ) -> RestOutcome {
        self.retrieve_widgets(ctx);
        let widget_id = request.get_param(ctx, &text("id"));
        let mut reg = ctx.widget_registry().clone();
        let sidebar_id = wp_find_widgets_sidebar(ctx, &mut reg, &widget_id);
        *ctx.widget_registry_mut() = reg;
        let Some(sidebar_id) = sidebar_id else {
            return RestOutcome::Error(wp_error_object(
                "rest_widget_not_found",
                "No widget was found with that id.",
                404,
            ));
        };
        let mut item = PhpArray::new();
        item.insert(key("widget_id"), widget_id);
        item.insert(key("sidebar_id"), sidebar_id);
        self.prepare_item_for_response(ctx, &item, request)
    }

    /// `WP_REST_Widgets_Controller::create_item_permissions_check( $request )`.
    pub fn create_item_permissions_check<C: RestWidgetsContext>(
        &self,
        ctx: &C,
        request: &WpRestRequest,
    ) -> Value {
        self.permissions_check(ctx, request)
    }

    /// `WP_REST_Widgets_Controller::create_item( $request )`.
    pub fn create_item<C: RestWidgetsContext>(
        &mut self,
        ctx: &mut C,
        request: &mut WpRestRequest,
    ) -> RestOutcome {
        let sidebar_id = request.get_param(ctx, &text("sidebar"));
        let widget_id = match self.save_widget(ctx, request, &sidebar_id) {
            Ok(id) => id,
            Err(err) => return RestOutcome::Error(err),
        };

        let mut reg = ctx.widget_registry().clone();
        wp_assign_widget_to_sidebar(ctx, &mut reg, &widget_id, &sidebar_id);
        *ctx.widget_registry_mut() = reg;

        request.set_param(ctx, &text("context"), &text("edit"));

        let mut item = PhpArray::new();
        item.insert(key("sidebar_id"), sidebar_id);
        item.insert(key("widget_id"), widget_id);
        match self.prepare_item_for_response(ctx, &item, request) {
            RestOutcome::Error(err) => RestOutcome::Error(err),
            RestOutcome::Response(mut resp) => {
                resp.set_status(&Value::Int(201));
                RestOutcome::Response(resp)
            }
        }
    }

    /// `WP_REST_Widgets_Controller::update_item_permissions_check( $request )`.
    pub fn update_item_permissions_check<C: RestWidgetsContext>(
        &self,
        ctx: &C,
        request: &WpRestRequest,
    ) -> Value {
        self.permissions_check(ctx, request)
    }

    /// `WP_REST_Widgets_Controller::update_item( $request )`.
    pub fn update_item<C: RestWidgetsContext>(
        &mut self,
        ctx: &mut C,
        request: &mut WpRestRequest,
    ) -> RestOutcome {
        let mut reg = ctx.widget_registry().clone();
        let _ = wp_get_sidebars_widgets(ctx, &mut reg);
        *ctx.widget_registry_mut() = reg;
        self.retrieve_widgets(ctx);

        let widget_id = request.get_param(ctx, &text("id"));
        let mut reg = ctx.widget_registry().clone();
        let mut sidebar_id = wp_find_widgets_sidebar(ctx, &mut reg, &widget_id);
        *ctx.widget_registry_mut() = reg;

        let parsed_id = wp_parse_widget_id(&widget_id.to_string_bytes());
        let id_base = parsed_id
            .get_bytes(b"id_base")
            .map(Value::to_string_bytes)
            .unwrap_or_default();
        let has_widget_object = ctx.has_widget_object(&id_base);
        if sidebar_id.is_none() && has_widget_object {
            return RestOutcome::Error(wp_error_object(
                "rest_widget_not_found",
                "No widget was found with that id.",
                404,
            ));
        }

        if request.has_param(ctx, &text("instance")) || request.has_param(ctx, &text("form_data")) {
            let sb_val = sidebar_id.clone().unwrap_or(Value::Null);
            if let Err(err) = self.save_widget(ctx, request, &sb_val) {
                return RestOutcome::Error(err);
            }
        }

        if request.has_param(ctx, &text("sidebar")) {
            let req_sb = request.get_param(ctx, &text("sidebar"));
            let cur_sb = sidebar_id.clone().unwrap_or(Value::Null);
            if !strict_eq(&cur_sb, &req_sb) {
                sidebar_id = Some(req_sb.clone());
                let mut reg = ctx.widget_registry().clone();
                wp_assign_widget_to_sidebar(ctx, &mut reg, &widget_id, &req_sb);
                *ctx.widget_registry_mut() = reg;
            }
        }

        request.set_param(ctx, &text("context"), &text("edit"));

        let mut item = PhpArray::new();
        item.insert(key("widget_id"), widget_id);
        item.insert(key("sidebar_id"), sidebar_id.unwrap_or(Value::Null));
        self.prepare_item_for_response(ctx, &item, request)
    }

    /// `WP_REST_Widgets_Controller::delete_item_permissions_check( $request )`.
    pub fn delete_item_permissions_check<C: RestWidgetsContext>(
        &self,
        ctx: &C,
        request: &WpRestRequest,
    ) -> Value {
        self.permissions_check(ctx, request)
    }

    /// `WP_REST_Widgets_Controller::delete_item( $request )`.
    pub fn delete_item<C: RestWidgetsContext>(
        &mut self,
        ctx: &mut C,
        request: &mut WpRestRequest,
    ) -> RestOutcome {
        let mut reg = ctx.widget_registry().clone();
        let _ = wp_get_sidebars_widgets(ctx, &mut reg);
        *ctx.widget_registry_mut() = reg;
        self.retrieve_widgets(ctx);

        let widget_id = request.get_param(ctx, &text("id"));
        let mut reg = ctx.widget_registry().clone();
        let sidebar_id = wp_find_widgets_sidebar(ctx, &mut reg, &widget_id);
        *ctx.widget_registry_mut() = reg;

        let Some(sidebar_id) = sidebar_id else {
            return RestOutcome::Error(wp_error_object(
                "rest_widget_not_found",
                "No widget was found with that id.",
                404,
            ));
        };

        request.set_param(ctx, &text("context"), &text("edit"));

        let force = !php_empty(&request.get_param(ctx, &text("force")));
        let outcome = if force {
            let mut item = PhpArray::new();
            item.insert(key("widget_id"), widget_id.clone());
            item.insert(key("sidebar_id"), sidebar_id.clone());
            let mut prev_outcome = self.prepare_item_for_response(ctx, &item, request);

            let parsed_id = wp_parse_widget_id(&widget_id.to_string_bytes());
            let id_base_val = parsed_id
                .get_bytes(b"id_base")
                .cloned()
                .unwrap_or_else(|| text(""));
            let id_base = id_base_val.to_string_bytes();

            let mut post_data = PhpArray::new();
            post_data.insert(key("sidebar"), sidebar_id.clone());
            let widget_field = [b"widget-".as_slice(), &id_base].concat();
            post_data.insert(Key::from_bytes(widget_field), Value::Array(PhpArray::new()));
            post_data.insert(key("the-widget-id"), widget_id.clone());
            post_data.insert(key("delete_widget"), text("1"));

            do_action(
                ctx,
                "delete_widget",
                &[widget_id.clone(), sidebar_id.clone(), id_base_val],
            );

            ctx.invoke_widget_update_callback(&id_base, &post_data);

            if ctx.has_widget_object(&id_base) {
                ctx.widget_object_reset_updated(&id_base);
            }

            let mut reg = ctx.widget_registry().clone();
            wp_assign_widget_to_sidebar(ctx, &mut reg, &widget_id, &text(""));
            *ctx.widget_registry_mut() = reg;

            if let RestOutcome::Response(ref mut resp) = prev_outcome {
                let mut wrapped = PhpArray::new();
                wrapped.insert(key("deleted"), Value::Bool(true));
                wrapped.insert(key("previous"), resp.get_data().clone());
                resp.set_data(Value::Array(wrapped));
            }
            prev_outcome
        } else {
            let mut reg = ctx.widget_registry().clone();
            wp_assign_widget_to_sidebar(ctx, &mut reg, &widget_id, &text("wp_inactive_widgets"));
            *ctx.widget_registry_mut() = reg;

            let mut item = PhpArray::new();
            item.insert(key("sidebar_id"), text("wp_inactive_widgets"));
            item.insert(key("widget_id"), widget_id.clone());
            self.prepare_item_for_response(ctx, &item, request)
        };

        let resp_arg = match &outcome {
            RestOutcome::Response(resp) => pack_response(resp),
            RestOutcome::Error(err) => err.clone(),
        };
        let req_arg = request_object(ctx, request);
        do_action(
            ctx,
            "rest_delete_widget",
            &[widget_id, sidebar_id, resp_arg, req_arg],
        );

        outcome
    }

    /// `WP_REST_Widgets_Controller::save_widget( $request, $sidebar_id )`.
    pub fn save_widget<C: RestWidgetsContext>(
        &mut self,
        ctx: &mut C,
        request: &mut WpRestRequest,
        sidebar_id: &Value,
    ) -> Result<Value, Value> {
        let (id_val, id_base, number, has_widget_object, creating) =
            if request.offset_exists(ctx, &text("id")) {
                let id_v = request.get_param(ctx, &text("id"));
                let parsed = wp_parse_widget_id(&id_v.to_string_bytes());
                let id_base = parsed
                    .get_bytes(b"id_base")
                    .map(Value::to_string_bytes)
                    .unwrap_or_default();
                let number = parsed.get_bytes(b"number").map(Value::to_int);
                let has_obj = ctx.has_widget_object(&id_base);
                (id_v, id_base, number, has_obj, false)
            } else {
                let id_base_param = request.get_param(ctx, &text("id_base"));
                if !php_empty(&id_base_param) {
                    let id_base = id_base_param.to_string_bytes();
                    let has_obj = ctx.has_widget_object(&id_base);
                    let number = if has_obj {
                        Some(ctx.next_widget_id_number(&id_base))
                    } else {
                        None
                    };
                    let id_v = if let Some(n) = number {
                        Value::String([id_base.as_slice(), b"-", n.to_string().as_bytes()].concat())
                    } else {
                        id_base_param
                    };
                    (id_v, id_base, number, has_obj, true)
                } else {
                    return Err(wp_error_object(
                        "rest_invalid_widget",
                        "Widget type (id_base) is required.",
                        400,
                    ));
                }
            };

        let has_update = ctx
            .widget_registry()
            .updates
            .get(&Key::from_bytes(id_base.clone()))
            .is_some_and(|v| !matches!(v, Value::Null));
        if !has_update {
            return Err(wp_error_object(
                "rest_invalid_widget",
                "The provided widget type (id_base) cannot be updated.",
                400,
            ));
        }

        let form_data = if request.offset_exists(ctx, &text("instance")) {
            if !has_widget_object {
                return Err(wp_error_object(
                    "rest_invalid_widget",
                    "Cannot set instance on a widget that does not extend WP_Widget.",
                    400,
                ));
            }
            let inst_param = request.get_param(ctx, &text("instance"));
            let inst_arr = match &inst_param {
                Value::Array(a) => a,
                _ => {
                    return Err(wp_error_object(
                        "rest_invalid_widget",
                        "The provided instance is invalid. Must contain raw OR encoded and hash.",
                        400,
                    ));
                }
            };
            let instance = if let Some(raw) = inst_arr
                .get_bytes(b"raw")
                .filter(|v| !matches!(v, Value::Null))
            {
                if !ctx.widget_object_show_instance_in_rest(&id_base) {
                    return Err(wp_error_object(
                        "rest_invalid_widget",
                        "Widget type does not support raw instances.",
                        400,
                    ));
                }
                raw.clone()
            } else if let (Some(enc), Some(hash)) = (
                inst_arr
                    .get_bytes(b"encoded")
                    .filter(|v| !matches!(v, Value::Null)),
                inst_arr
                    .get_bytes(b"hash")
                    .filter(|v| !matches!(v, Value::Null)),
            ) {
                let serialized = base64_decode(&enc.to_string_bytes());
                let expected = ctx.wp_hash_auth(&serialized);
                if !hash_equals(&expected, &hash.to_string_bytes()) {
                    return Err(wp_error_object(
                        "rest_invalid_widget",
                        "The provided instance is malformed.",
                        400,
                    ));
                }
                php_unserialize(&serialized).unwrap_or(Value::Bool(false))
            } else {
                return Err(wp_error_object(
                    "rest_invalid_widget",
                    "The provided instance is invalid. Must contain raw OR encoded and hash.",
                    400,
                ));
            };

            let mut per_number = PhpArray::new();
            let num_key = match number {
                Some(n) => Key::Int(n),
                None => Key::from_bytes(Vec::new()),
            };
            per_number.insert(num_key, instance);
            let mut fd = PhpArray::new();
            fd.insert(
                Key::from_bytes([b"widget-".as_slice(), &id_base].concat()),
                Value::Array(per_number),
            );
            fd.insert(key("sidebar"), sidebar_id.clone());
            fd
        } else if request.offset_exists(ctx, &text("form_data")) {
            match request.get_param(ctx, &text("form_data")) {
                Value::Array(a) => a,
                _ => PhpArray::new(),
            }
        } else {
            PhpArray::new()
        };

        let mut slashed_post = PhpArray::new();
        for (k, v) in form_data.iter() {
            slashed_post.insert(k.clone(), wp_slash_value(v));
        }

        ctx.invoke_widget_update_callback(&id_base, &slashed_post);

        if has_widget_object {
            if let Some(n) = number {
                ctx.widget_object_register_one(&id_base, n);
            } else {
                ctx.widget_object_reset_updated(&id_base);
            }
        }

        let req_arg = request_object(ctx, request);
        do_action(
            ctx,
            "rest_after_save_widget",
            &[
                id_val.clone(),
                sidebar_id.clone(),
                req_arg,
                Value::Bool(creating),
            ],
        );

        Ok(id_val)
    }

    /// `WP_REST_Widgets_Controller::prepare_item_for_response( $item, $request )`.
    pub fn prepare_item_for_response<C: RestWidgetsContext>(
        &mut self,
        ctx: &mut C,
        item: &PhpArray,
        request: &mut WpRestRequest,
    ) -> RestOutcome {
        let widget_id = item
            .get_bytes(b"widget_id")
            .cloned()
            .unwrap_or_else(|| text(""));
        let sidebar_id = item
            .get_bytes(b"sidebar_id")
            .cloned()
            .unwrap_or_else(|| text(""));

        let widget_key = array_key(&widget_id);
        let Some(widget) = ctx
            .widget_registry()
            .widgets
            .get(&widget_key)
            .filter(|v| !matches!(v, Value::Null))
            .cloned()
        else {
            return RestOutcome::Error(wp_error_object(
                "rest_invalid_widget",
                "The requested widget is invalid.",
                500,
            ));
        };

        if request.is_method(b"HEAD") {
            let empty_resp = WpRestResponse::new(
                Value::Array(PhpArray::new()),
                &Value::Int(200),
                Value::Array(PhpArray::new()),
            );
            let packed = pack_response(&empty_resp);
            let req_arg = request_object(ctx, request);
            let filtered = apply_filters(ctx, "rest_prepare_widget", packed, &[widget, req_arg]);
            return RestOutcome::Response(unpack_response(filtered, empty_resp));
        }

        let widget_id_bytes = widget_id.to_string_bytes();
        let sidebar_id_bytes = sidebar_id.to_string_bytes();
        let parsed_id = wp_parse_widget_id(&widget_id_bytes);
        let id_base_val = parsed_id
            .get_bytes(b"id_base")
            .cloned()
            .unwrap_or_else(|| text(""));
        let id_base_bytes = id_base_val.to_string_bytes();

        let additional = ctx.additional_fields().clone();
        let fields_arr = self.base.get_fields_for_response(ctx, request, &additional);
        let fields: Vec<Vec<u8>> = fields_arr
            .iter()
            .map(|(_, v)| v.to_string_bytes())
            .collect();

        let mut prepared = PhpArray::new();
        prepared.insert(key("id"), widget_id);
        prepared.insert(key("id_base"), id_base_val);
        prepared.insert(key("sidebar"), sidebar_id);
        prepared.insert(key("rendered"), text(""));
        prepared.insert(key("rendered_form"), Value::Null);
        prepared.insert(key("instance"), Value::Null);

        if rest_is_field_included(b"rendered", &fields)
            && sidebar_id_bytes != b"wp_inactive_widgets"
        {
            let rendered = ctx.render_widget(&widget_id_bytes, &sidebar_id_bytes);
            prepared.insert(key("rendered"), Value::String(php_trim(&rendered)));
        }

        if rest_is_field_included(b"rendered_form", &fields)
            && let Some(form) = ctx.render_widget_control(&widget_id_bytes)
        {
            prepared.insert(key("rendered_form"), Value::String(php_trim(&form)));
        }

        if rest_is_field_included(b"instance", &fields)
            && ctx.has_widget_object(&id_base_bytes)
            && let Some(number_v) = parsed_id
                .get_bytes(b"number")
                .filter(|v| !matches!(v, Value::Null))
        {
            let all_instances = ctx.widget_object_get_settings(&id_base_bytes);
            let num_key = Key::Int(number_v.to_int());
            let instance = all_instances.get(&num_key).cloned().unwrap_or(Value::Null);
            let serialized = php_serialize(&instance).unwrap_or_else(|_| b"N;".to_vec());
            let hash = ctx.wp_hash_auth(&serialized);
            let mut inst_obj = PhpArray::new();
            inst_obj.insert(key("encoded"), Value::String(base64_encode(&serialized)));
            inst_obj.insert(key("hash"), Value::String(hash));
            if ctx.widget_object_show_instance_in_rest(&id_base_bytes) {
                let raw = if php_empty(&instance) {
                    Value::Object {
                        class: "stdClass".into(),
                        properties: PhpArray::new(),
                    }
                } else {
                    instance
                };
                inst_obj.insert(key("raw"), raw);
            }
            prepared.insert(key("instance"), Value::Array(inst_obj));
        }

        let ctx_param = request.get_param(ctx, &text("context"));
        let context = if !php_empty(&ctx_param) {
            ctx_param.to_string_bytes()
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
            let val = ctx.invoke_additional_field_get(
                get_cb,
                &prepared,
                &field_bytes,
                request,
                &object_type,
            );
            prepared.insert(field_name.clone(), val);
        }

        let filtered_val = self.base.filter_response_by_context(
            ctx,
            &Value::Array(prepared.clone()),
            &context,
            &additional,
        );
        let prepared_for_links = match &filtered_val {
            Value::Array(a) => a.clone(),
            _ => prepared,
        };

        let mut response = WpRestResponse::new(
            filtered_val,
            &Value::Int(200),
            Value::Array(PhpArray::new()),
        );

        if rest_is_field_included(b"_links", &fields)
            || rest_is_field_included(b"_embedded", &fields)
        {
            let links = self.prepare_links(ctx, &prepared_for_links);
            response.add_links(&links);
        }

        let packed = pack_response(&response);
        let req_arg = request_object(ctx, request);
        let filtered = apply_filters(ctx, "rest_prepare_widget", packed, &[widget, req_arg]);
        if is_wp_error(&filtered) {
            return RestOutcome::Error(filtered);
        }
        RestOutcome::Response(unpack_response(filtered, response))
    }

    /// `WP_REST_Widgets_Controller::prepare_links( $prepared )`.
    pub fn prepare_links<C: RestWidgetsContext>(
        &self,
        ctx: &mut C,
        prepared: &PhpArray,
    ) -> PhpArray {
        let id = prepared
            .get_bytes(b"id")
            .map(Value::to_string_bytes)
            .unwrap_or_default();
        let id_base_v = prepared.get_bytes(b"id_base");
        let id_base = match id_base_v {
            Some(v) if !php_empty(v) => v.to_string_bytes(),
            _ => id.clone(),
        };
        let sidebar = prepared
            .get_bytes(b"sidebar")
            .map(Value::to_string_bytes)
            .unwrap_or_default();

        let ns = self.base.namespace.to_string_bytes();
        let rb = self.base.rest_base.to_string_bytes();

        let self_path = [ns.as_slice(), b"/", &rb, b"/", &id].concat();
        let mut self_link = PhpArray::new();
        self_link.insert(
            key("href"),
            Value::String(ctx.rest_url_for_widgets(&self_path)),
        );

        let coll_path = [ns.as_slice(), b"/", &rb].concat();
        let mut coll_link = PhpArray::new();
        coll_link.insert(
            key("href"),
            Value::String(ctx.rest_url_for_widgets(&coll_path)),
        );

        let about_path = [b"wp/v2/widget-types/".as_slice(), &id_base].concat();
        let mut about_link = PhpArray::new();
        about_link.insert(
            key("href"),
            Value::String(ctx.rest_url_for_widgets(&about_path)),
        );
        about_link.insert(key("embeddable"), Value::Bool(true));

        let sb_path = [b"wp/v2/sidebars/".as_slice(), &sidebar, b"/"].concat();
        let mut sb_link = PhpArray::new();
        sb_link.insert(
            key("href"),
            Value::String(ctx.rest_url_for_widgets(&sb_path)),
        );

        let mut links = PhpArray::new();
        links.insert(key("self"), Value::Array(self_link));
        links.insert(key("collection"), Value::Array(coll_link));
        links.insert(key("about"), Value::Array(about_link));
        links.insert(key("https://api.w.org/sidebar"), Value::Array(sb_link));
        links
    }

    /// `WP_REST_Widgets_Controller::get_collection_params()`.
    pub fn get_collection_params(&self, wp_rest_additional_fields: &PhpArray) -> PhpArray {
        let mut ctx_default = PhpArray::new();
        ctx_default.insert(key("default"), text("view"));

        let mut sidebar_arg = PhpArray::new();
        sidebar_arg.insert(
            key("description"),
            text("The sidebar to return widgets for."),
        );
        sidebar_arg.insert(key("type"), text("string"));

        let mut params = PhpArray::new();
        params.insert(
            key("context"),
            Value::Array(
                self.base
                    .get_context_param(&ctx_default, wp_rest_additional_fields),
            ),
        );
        params.insert(key("sidebar"), Value::Array(sidebar_arg));
        params
    }

    /// `WP_REST_Widgets_Controller::get_item_schema()`.
    pub fn get_item_schema<C: RestWidgetsContext>(&mut self, ctx: &C) -> PhpArray {
        let schema = match &self.base.schema {
            Some(cached) => cached.clone(),
            None => {
                let s = Self::build_base_schema();
                self.base.schema = Some(s.clone());
                self.base.base_schema = s.clone();
                s
            }
        };
        self.base
            .add_additional_fields_schema(schema, ctx.additional_fields())
    }
}
