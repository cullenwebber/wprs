//! Port of `wp-includes/class-wp-connector-registry.php` (`WP_Connector_Registry`).

use indexmap::IndexMap;
use serde_json::{Map, Value as Json};
use std::cell::RefCell;

use crate::{HookContext, apply_filters};
use wprs_php::Value;

thread_local! {
    static INSTANCE: RefCell<Option<WpConnectorRegistry>> = const { RefCell::new(None) };
}

/// WordPress `WP_Connector_Registry` class.
#[derive(Debug, Clone, Default)]
pub struct WpConnectorRegistry {
    registered_connectors: IndexMap<String, Map<String, Json>>,
}

impl WpConnectorRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// `WP_Connector_Registry::register( string $id, array $args )`.
    pub fn register<C: HookContext>(
        &mut self,
        ctx: &mut C,
        id: &str,
        args: &Map<String, Json>,
    ) -> Option<Map<String, Json>> {
        if !is_valid_connector_id(id) {
            return None;
        }
        if self.is_registered(id) {
            return None;
        }

        let name = args
            .get("name")
            .and_then(Json::as_str)
            .filter(|s| !s.is_empty())?;
        let conn_type = args
            .get("type")
            .and_then(Json::as_str)
            .filter(|s| !s.is_empty())?;
        let auth_in = args.get("authentication").and_then(Json::as_object)?;
        let method = auth_in
            .get("method")
            .and_then(Json::as_str)
            .filter(|m| matches!(*m, "api_key" | "application_password" | "none"))?;

        if conn_type == "ai_provider" {
            let supports_ai =
                apply_filters(ctx, "wp_supports_ai", Value::Bool(true), &[]).to_bool();
            if !supports_ai {
                return None;
            }
        }

        let description = args
            .get("description")
            .and_then(Json::as_str)
            .unwrap_or("")
            .to_string();

        let mut auth = Map::new();
        auth.insert("method".into(), Json::String(method.to_string()));

        let mut connector = Map::new();
        connector.insert("name".into(), Json::String(name.to_string()));
        connector.insert("description".into(), Json::String(description));
        connector.insert("type".into(), Json::String(conn_type.to_string()));

        if let Some(logo) = args
            .get("logo_url")
            .and_then(Json::as_str)
            .filter(|s| !s.is_empty())
        {
            connector.insert("logo_url".into(), Json::String(logo.to_string()));
        }

        let requires_credentials = matches!(method, "api_key" | "application_password");
        if requires_credentials {
            if let Some(cred_url) = auth_in
                .get("credentials_url")
                .and_then(Json::as_str)
                .filter(|s| !s.is_empty())
            {
                auth.insert("credentials_url".into(), Json::String(cred_url.to_string()));
            }
            if let Some(sn_val) = auth_in.get("setting_name") {
                let sn = sn_val.as_str().filter(|s| !s.is_empty())?;
                auth.insert("setting_name".into(), Json::String(sn.to_string()));
            } else {
                let generated = format!("connectors_{conn_type}_{id}_{method}").replace('-', "_");
                auth.insert("setting_name".into(), Json::String(generated));
            }
            if let Some(cn_val) = auth_in.get("constant_name") {
                let cn = cn_val.as_str().filter(|s| !s.is_empty())?;
                auth.insert("constant_name".into(), Json::String(cn.to_string()));
            }
            if let Some(ev_val) = auth_in.get("env_var_name") {
                let ev = ev_val.as_str().filter(|s| !s.is_empty())?;
                auth.insert("env_var_name".into(), Json::String(ev.to_string()));
            }
        }
        connector.insert("authentication".into(), Json::Object(auth));

        let mut plugin = Map::new();
        if let Some(pin) = args.get("plugin").and_then(Json::as_object) {
            if let Some(file) = pin
                .get("file")
                .and_then(Json::as_str)
                .filter(|s| !s.is_empty())
            {
                plugin.insert("file".into(), Json::String(file.to_string()));
            }
            if let Some(active) = pin.get("is_active") {
                let s = active.as_str().filter(|s| !s.is_empty())?;
                plugin.insert("is_active".into(), Json::String(s.to_string()));
            }
        }
        if !plugin.contains_key("is_active") {
            plugin.insert("is_active".into(), Json::String("__return_true".into()));
        }
        connector.insert("plugin".into(), Json::Object(plugin));

        self.registered_connectors
            .insert(id.to_string(), connector.clone());
        Some(connector)
    }

    /// `WP_Connector_Registry::unregister( string $id )`.
    pub fn unregister(&mut self, id: &str) -> Option<Map<String, Json>> {
        self.registered_connectors.shift_remove(id)
    }

    /// `WP_Connector_Registry::get_all_registered()`.
    pub fn get_all_registered(&self) -> &IndexMap<String, Map<String, Json>> {
        &self.registered_connectors
    }

    /// `WP_Connector_Registry::is_registered( string $id )`.
    pub fn is_registered(&self, id: &str) -> bool {
        self.registered_connectors.contains_key(id)
    }

    /// `WP_Connector_Registry::get_registered( string $id )`.
    pub fn get_registered(&self, id: &str) -> Option<&Map<String, Json>> {
        self.registered_connectors.get(id)
    }

    /// `WP_Connector_Registry::get_instance()`.
    pub fn get_instance() -> Option<Self> {
        INSTANCE.with(|cell| cell.borrow().clone())
    }

    /// `WP_Connector_Registry::set_instance( WP_Connector_Registry $registry )`.
    pub fn set_instance(doing_init: bool, registry: Self) -> bool {
        if !doing_init {
            return false;
        }
        INSTANCE.with(|cell| {
            *cell.borrow_mut() = Some(registry);
        });
        true
    }
}

fn is_valid_connector_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}
