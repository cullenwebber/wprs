//! Port of `wp-includes/connectors.php` (WordPress 7.0/7.1 Connectors API).

use serde_json::{Map, Value as Json, json};
use std::collections::BTreeMap;
use std::path::Path;

use crate::class_wp_connector_registry::WpConnectorRegistry;
use crate::{HookContext, apply_filters, do_action};
use wprs_php::Value;

/// `wp_is_connector_registered( string $id ): bool`
pub fn wp_is_connector_registered(id: &str) -> bool {
    WpConnectorRegistry::get_instance().is_some_and(|reg| reg.is_registered(id))
}

/// `wp_get_connector( string $id ): ?array`
pub fn wp_get_connector(id: &str) -> Option<Map<String, Json>> {
    WpConnectorRegistry::get_instance().and_then(|reg| reg.get_registered(id).cloned())
}

/// `wp_get_connectors(): array`
pub fn wp_get_connectors() -> BTreeMap<String, Map<String, Json>> {
    WpConnectorRegistry::get_instance()
        .map(|reg| {
            reg.get_all_registered()
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        })
        .unwrap_or_default()
}

/// `_wp_connectors_mask_api_key( string $key ): string`
pub fn mask_api_key(key: &str) -> String {
    let char_count = key.chars().count();
    if char_count <= 4 {
        return key.to_string();
    }
    let dots = "\u{2022}".repeat((char_count - 4).min(16));
    let tail_start = key
        .char_indices()
        .nth(char_count - 4)
        .map_or(key.len(), |(idx, _)| idx);
    format!("{dots}{}", &key[tail_start..])
}

/// `_wp_connectors_resolve_ai_provider_logo_url( string $path ): ?string`
pub fn resolve_ai_provider_logo_url<C: HookContext>(
    ctx: &mut C,
    path: &str,
    plugin_dir: &str,
    mu_plugin_dir: &str,
    plugins_url: &str,
    mu_plugins_url: &str,
) -> Option<String> {
    if path.is_empty() || path.contains('\0') {
        return None;
    }
    let norm_path = path.replace('\\', "/");
    if Path::new(&norm_path)
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return None;
    }
    let canon_target = std::fs::canonicalize(&norm_path).ok()?;
    if let Ok(canon_mu) = std::fs::canonicalize(mu_plugin_dir.replace('\\', "/"))
        && let Ok(rel) = canon_target.strip_prefix(&canon_mu)
    {
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if !rel_str.is_empty() {
            let base = mu_plugins_url.trim_end_matches('/');
            return Some(format!("{base}/{rel_str}"));
        }
    }
    if let Ok(canon_pl) = std::fs::canonicalize(plugin_dir.replace('\\', "/"))
        && let Ok(rel) = canon_target.strip_prefix(&canon_pl)
    {
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if !rel_str.is_empty() {
            let base = plugins_url.trim_end_matches('/');
            return Some(format!("{base}/{rel_str}"));
        }
    }
    do_action(
        ctx,
        "doing_it_wrong_run",
        &[
            Value::String(b"_wp_connectors_resolve_ai_provider_logo_url".to_vec()),
            Value::String(
                b"Provider logo path must be located within the plugins or must-use plugins directory."
                    .to_vec(),
            ),
            Value::String(b"7.0.0".to_vec()),
        ],
    );
    None
}

/// `_wp_connectors_register_default_ai_providers( WP_Connector_Registry $registry )`
pub fn register_default_ai_providers<C: HookContext>(
    ctx: &mut C,
    registry: &mut WpConnectorRegistry,
) {
    let defaults = [
        (
            "anthropic",
            "Anthropic",
            "Text generation with Claude.",
            "ai-provider-for-anthropic/plugin.php",
            "https://platform.claude.com/settings/keys",
        ),
        (
            "google",
            "Google",
            "Text and image generation with Gemini and Imagen.",
            "ai-provider-for-google/plugin.php",
            "https://aistudio.google.com/api-keys",
        ),
        (
            "openai",
            "OpenAI",
            "Text and image generation with GPT and Dall-E.",
            "ai-provider-for-openai/plugin.php",
            "https://platform.openai.com/api-keys",
        ),
    ];

    for (id, name, desc, file, creds_url) in defaults {
        let sanitized_id = id.replace('-', "_");
        let setting_name = format!("connectors_ai_{sanitized_id}_api_key");
        let const_key = format!("{}_API_KEY", sanitized_id.to_ascii_uppercase());
        let args = json!({
            "name": name,
            "description": desc,
            "type": "ai_provider",
            "plugin": { "file": file },
            "authentication": {
                "method": "api_key",
                "credentials_url": creds_url,
                "setting_name": setting_name,
                "constant_name": const_key,
                "env_var_name": const_key,
            },
        });
        if let Some(obj) = args.as_object() {
            registry.register(ctx, id, obj);
        }
    }
}

/// `_wp_connectors_init()`
pub fn connectors_init<C: HookContext>(ctx: &mut C) -> WpConnectorRegistry {
    let mut registry = WpConnectorRegistry::new();
    let supports_ai = apply_filters(ctx, "wp_supports_ai", Value::Bool(true), &[]).to_bool();
    if supports_ai {
        register_default_ai_providers(ctx, &mut registry);
    }
    let akismet = json!({
        "name": "Akismet Anti-spam",
        "description": "Protect your site from spam.",
        "type": "spam_filtering",
        "plugin": { "file": "akismet/akismet.php" },
        "authentication": {
            "method": "api_key",
            "credentials_url": "https://akismet.com/get/",
            "setting_name": "wordpress_api_key",
            "constant_name": "WPCOM_API_KEY",
        },
    });
    if let Some(obj) = akismet.as_object() {
        registry.register(ctx, "akismet", obj);
    }
    if !ctx.hooks().doing_action(Some("init")) {
        do_action(
            ctx,
            "doing_it_wrong_run",
            &[
                Value::String(b"WP_Connector_Registry::set_instance".to_vec()),
                Value::String(
                    b"Connector registry must be initialized during the `init` action.".to_vec(),
                ),
                Value::String(b"7.0.0".to_vec()),
            ],
        );
    }
    if WpConnectorRegistry::get_instance().is_none() || ctx.hooks().doing_action(Some("init")) {
        WpConnectorRegistry::set_instance(true, registry.clone());
    }
    do_action(ctx, "wp_connectors_init", &[]);
    registry
}

/// `_wp_connectors_get_api_key_source( string $setting_name, string $env_var_name = '', string $constant_name = '' ): string`
pub fn get_api_key_source(
    env_var_name: &str,
    env_value: Option<&str>,
    constant_name: &str,
    constant_value: Option<&str>,
    db_value: &str,
) -> &'static str {
    if !env_var_name.is_empty()
        && let Some(v) = env_value
        && !v.is_empty()
    {
        return "env";
    }
    if !constant_name.is_empty()
        && let Some(v) = constant_value
        && !v.is_empty()
    {
        return "constant";
    }
    if !db_value.is_empty() {
        return "database";
    }
    "none"
}

/// `wp_connectors_parse_application_password_credentials( string $value ): array`
pub fn parse_application_password_credentials(value: &str) -> (String, String) {
    let Some((raw_u, raw_p)) = value.split_once(':') else {
        return (String::new(), String::new());
    };
    let username = raw_u.trim();
    let password = raw_p.trim();
    if username.is_empty() || password.is_empty() {
        return (String::new(), String::new());
    }
    (username.to_string(), password.to_string())
}

/// `wp_connectors_get_application_password_credentials( array $auth ): array`
pub fn get_application_password_credentials<C: HookContext>(
    ctx: &mut C,
    env_var_name: &str,
    env_value: Option<&str>,
    constant_name: &str,
    constant_value: Option<&str>,
    stored_username: &str,
    stored_password: &str,
) -> (String, String, &'static str) {
    if !env_var_name.is_empty()
        && let Some(v) = env_value
        && !v.is_empty()
    {
        let (u, p) = parse_application_password_credentials(v);
        if !u.is_empty() && !p.is_empty() {
            return (u, p, "env");
        }
        do_action(
            ctx,
            "doing_it_wrong_run",
            &[
                Value::String(b"wp_connectors_get_application_password_credentials".to_vec()),
                Value::String(
                    format!(
                        "The {env_var_name} environment variable must contain application password credentials in \"username:password\" format."
                    )
                    .into_bytes(),
                ),
                Value::String(b"7.1.0".to_vec()),
            ],
        );
    }

    if !constant_name.is_empty()
        && let Some(v) = constant_value
        && !v.is_empty()
    {
        let (u, p) = parse_application_password_credentials(v);
        if !u.is_empty() && !p.is_empty() {
            return (u, p, "constant");
        }
        do_action(
            ctx,
            "doing_it_wrong_run",
            &[
                Value::String(b"wp_connectors_get_application_password_credentials".to_vec()),
                Value::String(
                    format!(
                        "The {constant_name} constant must contain application password credentials in \"username:password\" format."
                    )
                    .into_bytes(),
                ),
                Value::String(b"7.1.0".to_vec()),
            ],
        );
    }

    let source = if !stored_username.is_empty() && !stored_password.is_empty() {
        "database"
    } else {
        "none"
    };
    (
        stored_username.to_string(),
        stored_password.to_string(),
        source,
    )
}

/// `wp_connectors_sanitize_application_password_credentials( $value, string $option = '' ): array`
pub fn sanitize_application_password_credentials(
    value_username: Option<&str>,
    value_password: Option<&str>,
    stored_username: &str,
    stored_password: &str,
) -> (String, String) {
    let clean = |s: &str| -> String { s.split_whitespace().collect::<Vec<_>>().join(" ") };
    let username = match value_username {
        Some(u) => clean(u),
        None => stored_username.to_string(),
    };
    let mut password = match value_password {
        Some(p) => clean(p),
        None => stored_password.to_string(),
    };
    if password == "\u{2022}".repeat(16) {
        password = stored_password.to_string();
    }
    if username.is_empty() {
        return (String::new(), String::new());
    }
    (username, password)
}

/// `_wp_connectors_is_ai_api_key_valid( string $key, string $provider_id ): ?bool`
pub fn is_ai_api_key_valid<C: HookContext>(
    ctx: &mut C,
    _key: &str,
    provider_id: &str,
    has_provider: bool,
) -> Option<bool> {
    if !has_provider {
        do_action(
            ctx,
            "doing_it_wrong_run",
            &[
                Value::String(b"_wp_connectors_is_ai_api_key_valid".to_vec()),
                Value::String(
                    format!(
                        "The provider \"{provider_id}\" is not registered in the AI client registry."
                    )
                    .into_bytes(),
                ),
                Value::String(b"7.0.0".to_vec()),
            ],
        );
        return None;
    }
    Some(true)
}

/// `_wp_connectors_rest_settings_dispatch( WP_REST_Response $response, WP_REST_Server $server, WP_REST_Request $request )`
pub fn rest_settings_dispatch(
    route: &str,
    data: &mut Map<String, Json>,
    connectors: &BTreeMap<String, Map<String, Json>>,
) {
    if route != "/wp/v2/settings" {
        return;
    }
    for connector_data in connectors.values() {
        let Some(auth) = connector_data
            .get("authentication")
            .and_then(Json::as_object)
        else {
            continue;
        };
        let method = auth.get("method").and_then(Json::as_str).unwrap_or("");
        let setting_name = auth
            .get("setting_name")
            .and_then(Json::as_str)
            .unwrap_or("");
        if setting_name.is_empty() {
            continue;
        }
        if method == "application_password" {
            if let Some(obj) = data.get_mut(setting_name).and_then(Json::as_object_mut)
                && let Some(pw) = obj.get("password").and_then(Json::as_str)
                && !pw.is_empty()
            {
                obj.insert("password".into(), Json::String("\u{2022}".repeat(16)));
            }
            continue;
        }
        if method == "api_key"
            && let Some(val) = data.get(setting_name).and_then(Json::as_str)
            && !val.is_empty()
        {
            data.insert(setting_name.to_string(), Json::String(mask_api_key(val)));
        }
    }
}

/// `_wp_register_default_connector_settings()` — returns setting names that would be registered
/// for active connectors with `api_key` or `application_password` auth.
pub fn collect_default_connector_settings(
    connectors: &BTreeMap<String, Map<String, Json>>,
    active_ids: &[&str],
) -> Vec<String> {
    let mut out = Vec::new();
    for (id, connector_data) in connectors {
        let Some(auth) = connector_data
            .get("authentication")
            .and_then(Json::as_object)
        else {
            continue;
        };
        let method = auth.get("method").and_then(Json::as_str).unwrap_or("");
        if method != "api_key" && method != "application_password" {
            continue;
        }
        let setting_name = auth
            .get("setting_name")
            .and_then(Json::as_str)
            .unwrap_or("");
        if setting_name.is_empty() || !active_ids.contains(&id.as_str()) {
            continue;
        }
        out.push(setting_name.to_string());
    }
    out
}

/// `_wp_connectors_pass_default_keys_to_ai_client()` — returns `(provider_id, api_key)` pairs
/// that have non-empty DB keys (and no env/const override) for active AI providers.
pub fn collect_default_keys_for_ai_client(
    connectors: &BTreeMap<String, Map<String, Json>>,
    registered_providers: &[&str],
    db_keys: &BTreeMap<String, String>,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (id, connector_data) in connectors {
        if connector_data.get("type").and_then(Json::as_str) != Some("ai_provider") {
            continue;
        }
        let Some(auth) = connector_data
            .get("authentication")
            .and_then(Json::as_object)
        else {
            continue;
        };
        if auth.get("method").and_then(Json::as_str) != Some("api_key") {
            continue;
        }
        let setting_name = auth
            .get("setting_name")
            .and_then(Json::as_str)
            .unwrap_or("");
        if setting_name.is_empty() || !registered_providers.contains(&id.as_str()) {
            continue;
        }
        if let Some(key) = db_keys.get(setting_name)
            && !key.is_empty()
        {
            out.push((id.clone(), key.clone()));
        }
    }
    out
}
