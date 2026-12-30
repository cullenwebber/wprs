#![forbid(unsafe_code)]
//! Owned option reads and autoload policy from pinned wp-includes/option.php.
pub mod class_wp_paused_extensions_storage;
pub mod deprecated;
#[path = "option/settings.rs"]
pub mod settings;
#[path = "option/site.rs"]
pub mod site;
#[path = "option/site_transients.rs"]
pub mod site_transients;
#[path = "option/transients.rs"]
pub mod transients;
#[path = "option/user_settings.rs"]
pub mod user_settings;

use std::{borrow::Cow, collections::HashMap, error::Error, fmt, sync::Arc};
use wprs_cache::ObjectCache;
use wprs_hooks::{HookContext, apply_filters};
use wprs_php::{FastBuildHasher, Key, PhpArray, Value, decode_stored, encode_stored};

/// Fast non-cryptographic map for trusted autoloaded `wp_options` rows.
pub type DecodedAllOptions = HashMap<Vec<u8>, Value, FastBuildHasher>;

const DECODED_ALLOPTIONS_KEY: &str = "decoded_alloptions";

fn build_decoded_alloptions(all: &Value) -> Option<Arc<DecodedAllOptions>> {
    let Value::Array(arr) = all else {
        return None;
    };
    let mut decoded = HashMap::with_capacity_and_hasher(arr.len(), FastBuildHasher);
    for (k, v) in arr.iter() {
        if matches!(v, Value::Null) {
            continue;
        }
        let name = match k {
            Key::String(bytes) => bytes.clone(),
            Key::Int(n) => n.to_string().into_bytes(),
        };
        let is_url = matches!(
            name.as_slice(),
            b"home" | b"siteurl" | b"category_base" | b"tag_base"
        );
        if is_url {
            let Value::String(bytes) = v else {
                // Non-string URL option must fall back to the slow path so
                // `OptionError::Unsupported` is raised faithfully.
                continue;
            };
            if name.as_slice() == b"home" && bytes.is_empty() {
                // Empty `home` delegates to `get(ctx, "siteurl", None)` (including
                // `pre_option_siteurl` / `option_siteurl` hooks), so omit it here.
                continue;
            }
            let mut trimmed = bytes.as_slice();
            while matches!(trimmed.last(), Some(b'/' | b'\\')) {
                trimmed = &trimmed[..trimmed.len() - 1];
            }
            decoded.insert(name, decode_stored(trimmed));
            continue;
        }
        let val = match v {
            Value::String(bytes) => decode_stored(bytes),
            other => other.clone(),
        };
        decoded.insert(name, val);
    }
    Some(Arc::new(decoded))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OptionError {
    Database,
    ProtectedOption,
    Storage,
    Clock,
    Unsupported(&'static str),
}
impl fmt::Display for OptionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Clock => f.write_str("Could not represent system clock as PHP Unix time"),
            Self::Storage => f.write_str("Could not encode option value"),
            Self::ProtectedOption => f.write_str("Protected WordPress option may not be modified"),
            Self::Database => f.write_str("Options database operation failed"),
            Self::Unsupported(name) => write!(f, "Option behavior is not implemented: {name}"),
        }
    }
}
impl Error for OptionError {}

#[derive(Default, Clone, Copy)]
pub struct Flags {
    pub installing: bool,
    pub external_cache: bool,
    pub multisite: bool,
    pub setup_config_defined: bool,
}
pub type Rows = Vec<(Vec<u8>, Vec<u8>)>;
/// SQL implementations must return raw stored bytes, preserving row order.
/// None selects all rows; Some selects rows matching the autoload values.
pub trait OptionsContext: HookContext {
    fn cache(&mut self) -> &mut ObjectCache;
    fn option_flags(&self) -> Flags;
    fn option_rows(&mut self, autoload: Option<&[Vec<u8>]>) -> Result<Rows, OptionError>;
    fn option_rows_named(&mut self, names: &[Vec<u8>]) -> Result<Rows, OptionError>;
    fn option_value(&mut self, name: &[u8]) -> Result<Option<Vec<u8>>, OptionError>;
    /// Current multisite network ID (`get_current_network_id()`), defaults to 1.
    fn network_id(&self) -> i64 {
        1
    }
    /// Read one row from `{base_prefix}sitemeta` for `(network_id, name)`.
    fn network_option_value(
        &mut self,
        _network_id: i64,
        _name: &[u8],
    ) -> Result<Option<Vec<u8>>, OptionError> {
        Err(OptionError::Unsupported("multisite sitemeta read"))
    }
    /// Batch-read rows from `{base_prefix}sitemeta` for `(network_id, names)`.
    fn network_option_rows_named(
        &mut self,
        _network_id: i64,
        _names: &[Vec<u8>],
    ) -> Result<Rows, OptionError> {
        Err(OptionError::Unsupported("multisite sitemeta batch read"))
    }
    /// Optional process-wide decoded `alloptions` snapshot for fast read-through
    /// when no `alloptions` / `pre_cache_alloptions` filter is active.
    fn shared_decoded_alloptions(&mut self) -> Option<Arc<DecodedAllOptions>> {
        None
    }
    /// Store a freshly computed decoded `alloptions` snapshot in the optional
    /// process-wide cache.
    fn store_shared_decoded_alloptions(&mut self, _decoded: Arc<DecodedAllOptions>) {}
    /// Whether this context backs [`Self::shared_decoded_alloptions`] with a
    /// process-wide cache.
    fn has_shared_decoded_alloptions_cache(&self) -> bool {
        false
    }
}
fn string(bytes: &[u8]) -> Value {
    Value::String(bytes.to_vec())
}
fn lookup(array: &Value, name: &[u8]) -> Option<Value> {
    let Value::Array(array) = array else {
        return None;
    };
    array
        .get_bytes(name)
        .filter(|value| !matches!(value, Value::Null))
        .cloned()
}
pub(crate) fn has_key(array: &Value, name: &[u8]) -> bool {
    let Value::Array(array) = array else {
        return false;
    };
    array
        .get_bytes(name)
        .is_some_and(|value| !matches!(value, Value::Null))
}
fn with_prefixed_hook<R>(prefix: &str, name: &str, f: impl FnOnce(&str) -> R) -> R {
    let total = prefix.len() + name.len();
    if total <= 128 {
        let mut buf = [0u8; 128];
        buf[..prefix.len()].copy_from_slice(prefix.as_bytes());
        buf[prefix.len()..total].copy_from_slice(name.as_bytes());
        // Both `prefix` and `name` are valid UTF-8 `&str`.
        let hook = std::str::from_utf8(&buf[..total]).expect("valid UTF-8 hook name");
        f(hook)
    } else {
        let hook = format!("{prefix}{name}");
        f(&hook)
    }
}
fn cached<C: OptionsContext>(ctx: &mut C, name: &[u8], force: bool) -> Value {
    ctx.cache()
        .get(&string(name), b"options", force)
        .expect("internal nonempty cache key")
        .value
}
fn cache_set<C: OptionsContext>(ctx: &mut C, name: &[u8], value: Value, add: bool) {
    if add {
        ctx.cache().add(&string(name), value, b"options", 0)
    } else {
        ctx.cache().set(&string(name), value, b"options", 0)
    }
    .expect("internal nonempty cache key");
}

/// wp-includes/option.php::wp_autoload_values_to_autoload. PHP array_intersect
/// preserves filtered keys, duplicates and order; callers can inspect the array.
pub fn autoload_values<C: HookContext>(ctx: &mut C) -> Result<PhpArray, OptionError> {
    let defaults = ["yes", "on", "auto-on", "auto"];
    let mut values = PhpArray::new();
    for (i, value) in defaults.iter().enumerate() {
        values.insert(Key::Int(i as i64), string(value.as_bytes()));
    }
    let filtered = apply_filters(
        ctx,
        "wp_autoload_values_to_autoload",
        Value::Array(values),
        &[],
    );
    let Value::Array(filtered) = filtered else {
        return Err(OptionError::Unsupported("non-array autoload filter result"));
    };
    let mut result = PhpArray::new();
    for (key, value) in filtered.iter() {
        // No other scalar PHP string conversion can equal these four names.
        if let Value::String(bytes) = value
            && defaults.iter().any(|v| v.as_bytes() == bytes)
        {
            result.insert(key.clone(), value.clone());
        }
    }
    Ok(result)
}

/// wp-includes/option.php::wp_load_alloptions; empty autoload selection falls
/// back to all rows, and pre_wp_load_alloptions bypasses the final filter.
pub fn load_all<C: OptionsContext>(ctx: &mut C, force: bool) -> Result<Value, OptionError> {
    load_all_projected(ctx, force, |all| all.into_owned())
}

pub(crate) fn load_all_projected<C: OptionsContext, Output>(
    ctx: &mut C,
    force: bool,
    project: impl FnOnce(Cow<'_, Value>) -> Output,
) -> Result<Output, OptionError> {
    if ctx.hooks().observes_filter("pre_wp_load_alloptions") {
        let pre = apply_filters(
            ctx,
            "pre_wp_load_alloptions",
            Value::Null,
            &[Value::Bool(force)],
        );
        if matches!(pre, Value::Array(_)) {
            return Ok(project(Cow::Owned(pre)));
        }
    } else {
        ctx.hooks()
            .record_unobserved_filter("pre_wp_load_alloptions");
    }
    let flags = ctx.option_flags();
    let use_cache = !flags.installing || !flags.multisite;
    if use_cache {
        let observed = ctx.hooks().observes_filter("alloptions");
        if let Some(all) = ctx
            .cache()
            .get_alloptions_ref(force)
            .filter(|value| value.to_bool())
        {
            if observed {
                let all = all.clone();
                let filtered = apply_filters(ctx, "alloptions", all, &[]);
                return Ok(project(Cow::Owned(filtered)));
            }
            let result = project(Cow::Borrowed(all));
            ctx.hooks().record_unobserved_filter("alloptions");
            return Ok(result);
        }
    }
    let values = autoload_values(ctx)?;
    let values: Vec<_> = values
        .iter()
        .filter_map(|(_, value)| {
            if let Value::String(bytes) = value {
                Some(bytes.clone())
            } else {
                None
            }
        })
        .collect();
    let mut rows = ctx.option_rows(Some(&values))?;
    if rows.is_empty() {
        rows = ctx.option_rows(None)?;
    }
    let mut data = PhpArray::new();
    for (name, value) in rows {
        data.insert(Key::from_bytes(name), Value::String(value));
    }
    let mut all = Value::Array(data);
    if use_cache {
        let shareable = !ctx.hooks().observes_filter("pre_cache_alloptions");
        all = apply_filters(ctx, "pre_cache_alloptions", all, &[]);
        ctx.cache().add_alloptions(all.clone(), shareable);
        if shareable
            && !flags.multisite
            && (ctx.cache().shared_active() || ctx.has_shared_decoded_alloptions_cache())
            && let Some(decoded) = build_decoded_alloptions(&all)
        {
            if ctx.cache().shared_active() {
                ctx.cache()
                    .set_options_derived(DECODED_ALLOPTIONS_KEY, Arc::clone(&decoded));
            }
            ctx.store_shared_decoded_alloptions(decoded);
        }
    }
    let filtered = apply_filters(ctx, "alloptions", all, &[]);
    Ok(project(Cow::Owned(filtered)))
}

fn default<C: HookContext>(ctx: &mut C, name: &str, value: Value, passed: bool) -> Value {
    with_prefixed_hook("default_option_", name, |hook| {
        if ctx.hooks().observes_filter(hook) {
            apply_filters(
                ctx,
                hook,
                value,
                &[string(name.as_bytes()), Value::Bool(passed)],
            )
        } else {
            ctx.hooks().record_unobserved_filter(hook);
            value
        }
    })
}
/// wp-includes/option.php::get_option for string option names. None means the
/// caller omitted the default argument; Some(false) preserves passed_default.
/// Deprecated option diagnostics remain an explicit unsupported adapter.
pub fn get<C: OptionsContext>(
    ctx: &mut C,
    name: &str,
    fallback: Option<Value>,
) -> Result<Value, OptionError> {
    let name = name.trim_matches([' ', '\t', '\n', '\r', '\u{b}', '\0']);
    if name.is_empty() || name == "0" {
        return Ok(Value::Bool(false));
    }
    let flags = ctx.option_flags();
    if !flags.installing && matches!(name, "blacklist_keys" | "comment_whitelist") {
        return Err(OptionError::Unsupported(
            "deprecated option diagnostic adapter",
        ));
    }
    let passed = fallback.is_some();
    let fallback = fallback.unwrap_or(Value::Bool(false));
    let pre = with_prefixed_hook("pre_option_", name, |pre_hook| {
        let pre_named = ctx.hooks().observes_filter(pre_hook);
        let pre_global = ctx.hooks().observes_filter("pre_option");
        if !pre_named && !pre_global {
            ctx.hooks().record_unobserved_filter(pre_hook);
            ctx.hooks().record_unobserved_filter("pre_option");
            Value::Bool(false)
        } else {
            let args = [string(name.as_bytes()), fallback.clone()];
            let pre = apply_filters(ctx, pre_hook, Value::Bool(false), &args);
            apply_filters(ctx, "pre_option", pre, &args)
        }
    });
    if pre != Value::Bool(false) {
        return Ok(pre);
    }
    if flags.setup_config_defined {
        return Ok(Value::Bool(false));
    }
    let mut skip_alloptions_lookup = false;
    if !flags.installing
        && !flags.multisite
        && !ctx.hooks().observes_filter("pre_wp_load_alloptions")
        && !ctx.hooks().observes_filter("alloptions")
        && !ctx.hooks().observes_filter("pre_cache_alloptions")
    {
        let decoded_lookup: Option<Option<Value>> = if ctx.cache().shared_active() {
            ctx.cache()
                .get_options_derived_ref::<DecodedAllOptions>(DECODED_ALLOPTIONS_KEY)
                .map(|m| m.get(name.as_bytes()).cloned())
        } else {
            ctx.shared_decoded_alloptions()
                .map(|m| m.get(name.as_bytes()).cloned())
        };
        if let Some(found_opt) = decoded_lookup {
            if let Some(decoded) = found_opt {
                ctx.hooks()
                    .record_unobserved_filter("pre_wp_load_alloptions");
                ctx.hooks().record_unobserved_filter("alloptions");
                return Ok(with_prefixed_hook("option_", name, |option_hook| {
                    if ctx.hooks().observes_filter(option_hook) {
                        apply_filters(ctx, option_hook, decoded, &[string(name.as_bytes())])
                    } else {
                        ctx.hooks().record_unobserved_filter(option_hook);
                        decoded
                    }
                }));
            }
            // Every non-Null, non-URL autoloaded option is present in `decoded_map`,
            // so a miss proves `name` is not in `alloptions` and avoids materializing
            // the full `alloptions` PhpArray per request.
            if !matches!(name, "home" | "siteurl" | "category_base" | "tag_base") {
                ctx.hooks()
                    .record_unobserved_filter("pre_wp_load_alloptions");
                ctx.hooks().record_unobserved_filter("alloptions");
                skip_alloptions_lookup = true;
            }
        }
    }
    let mut value;
    if !flags.installing {
        let from_all = if skip_alloptions_lookup {
            None
        } else {
            load_all_projected(ctx, false, |all| lookup(&all, name.as_bytes()))?
        };
        if let Some(found) = from_all {
            value = found;
        } else {
            let mut not = cached(ctx, b"notoptions", false);
            if !matches!(not, Value::Array(_)) {
                not = Value::Array(PhpArray::new());
                cache_set(ctx, b"notoptions", not.clone(), false);
            }
            if lookup(&not, name.as_bytes()).is_some() {
                return Ok(default(ctx, name, fallback, passed));
            }
            value = cached(ctx, name.as_bytes(), false);
            if value == Value::Bool(false) {
                if let Some(raw) = ctx.option_value(name.as_bytes())? {
                    value = Value::String(raw);
                    cache_set(ctx, name.as_bytes(), value.clone(), true);
                } else {
                    if let Value::Array(array) = &mut not {
                        array.insert(Key::from_bytes(name.as_bytes().to_vec()), Value::Bool(true));
                    }
                    cache_set(ctx, b"notoptions", not, false);
                    return Ok(default(ctx, name, fallback, passed));
                }
            }
        }
    } else {
        let Some(raw) = ctx.option_value(name.as_bytes())? else {
            return Ok(default(ctx, name, fallback, passed));
        };
        value = Value::String(raw);
    }
    if name == "home" && value == string(b"") {
        return get(ctx, "siteurl", None);
    }
    if matches!(name, "home" | "siteurl" | "category_base" | "tag_base") {
        let Value::String(bytes) = &mut value else {
            return Err(OptionError::Unsupported(
                "non-string URL option cache value",
            ));
        };
        while matches!(bytes.last(), Some(b'/' | b'\\')) {
            bytes.pop();
        }
    }
    let decoded = if let Value::String(bytes) = value {
        decode_stored(&bytes)
    } else {
        value
    };
    Ok(with_prefixed_hook("option_", name, |option_hook| {
        if ctx.hooks().observes_filter(option_hook) {
            apply_filters(ctx, option_hook, decoded, &[string(name.as_bytes())])
        } else {
            ctx.hooks().record_unobserved_filter(option_hook);
            decoded
        }
    }))
}

/// wp-includes/option.php::wp_determine_option_autoload_value. Explicit legacy
/// yes/no values become on/off; other values invoke the default policy hook.
pub fn determine_autoload<C: HookContext>(
    ctx: &mut C,
    option: &str,
    value: Value,
    stored: &[u8],
    autoload: &Value,
) -> &'static str {
    determine_autoload_data(ctx, option, value, string(stored), autoload)
}
fn determine_autoload_data<C: HookContext>(
    ctx: &mut C,
    option: &str,
    value: Value,
    stored: Value,
    autoload: &Value,
) -> &'static str {
    match autoload {
        Value::Bool(true) => return "on",
        Value::Bool(false) => return "off",
        Value::String(bytes) if bytes == b"on" || bytes == b"yes" => return "on",
        Value::String(bytes) if bytes == b"off" || bytes == b"no" => return "off",
        _ => (),
    }
    match apply_filters(
        ctx,
        "wp_default_autoload_value",
        Value::Null,
        &[string(option.as_bytes()), value, stored],
    ) {
        Value::Bool(true) => "auto-on",
        Value::Bool(false) => "auto-off",
        _ => "auto",
    }
}

/// wp-includes/option.php::wp_filter_default_autoload_value_via_option_size.
/// Size is the actual stored byte length; the SPEC JSON format is used by callers.
pub fn filter_autoload_size<C: HookContext>(
    ctx: &mut C,
    autoload: Value,
    option: &str,
    stored: &[u8],
) -> Value {
    let max = apply_filters(
        ctx,
        "wp_max_autoloaded_option_size",
        Value::Int(150_000),
        &[string(option.as_bytes())],
    )
    .to_int();
    let size = if stored.is_empty() || stored == b"0" {
        0
    } else {
        stored.len()
    };
    if (size as i128) > i128::from(max) {
        Value::Bool(false)
    } else {
        autoload
    }
}

/// wp-includes/default-filters.php's priority-5 registration for the option size
/// policy only. Other core default-filter registrations remain separate ports.
pub fn register_autoload_filter<C: HookContext + 'static>(registry: &mut wprs_hooks::Registry<C>) {
    registry.add(
        "wp_default_autoload_value",
        "core:option-autoload-size",
        5,
        wprs_hooks::Callback {
            accepted_args: 4,
            function: std::sync::Arc::new(|ctx: &mut C, args| {
                let [autoload, Value::String(option), _, stored] = args else {
                    panic!("unimplemented: non-string option-size callback adapter")
                };
                let option = std::str::from_utf8(option).expect("option API accepts UTF-8 names");
                let bytes = if !stored.to_bool() {
                    Vec::new()
                } else {
                    match stored {
                        Value::String(bytes) => bytes.clone(),
                        Value::Null | Value::Bool(_) | Value::Int(_) | Value::Float(_) => {
                            encode_stored(stored).expect("scalar encoding")
                        }
                        _ => panic!("unimplemented: non-scalar stored option-size adapter"),
                    }
                };
                filter_autoload_size(ctx, autoload.clone(), option, &bytes)
            }),
        },
    );
}

/// wp-includes/option.php::wp_prime_option_caches. Load uncached requested names
/// in one query, keeping duplicate requests and negative-cache behavior intact.
pub fn prime<C: OptionsContext>(ctx: &mut C, names: &[&str]) -> Result<(), OptionError> {
    let in_all: Vec<bool> = load_all_projected(ctx, false, |all| {
        names
            .iter()
            .map(|name| has_key(&all, name.as_bytes()))
            .collect()
    })?;
    let keys: Vec<_> = names.iter().map(|name| string(name.as_bytes())).collect();
    let cache = ctx
        .cache()
        .read_multiple(&keys, b"options", false)
        .map_err(|_| OptionError::Unsupported("invalid cache-key diagnostic adapter"))?;
    let cache = Value::Array(cache);
    let mut not = cached(ctx, b"notoptions", false);
    if !matches!(not, Value::Array(_)) {
        not = Value::Array(PhpArray::new());
    }
    let requested: Vec<Vec<u8>> = names
        .iter()
        .zip(in_all)
        .filter(|(name, is_in_all)| {
            let cached = lookup(&cache, name.as_bytes());
            (cached.is_none() || cached == Some(Value::Bool(false)))
                && !is_in_all
                && !has_key(&not, name.as_bytes())
        })
        .map(|(name, _)| name.as_bytes().to_vec())
        .collect();
    if requested.is_empty() {
        return Ok(());
    }
    let rows = ctx.option_rows_named(&requested)?;
    let mut found = PhpArray::new();
    for (name, value) in rows {
        found.insert(Key::from_bytes(name), Value::String(value));
    }
    ctx.cache()
        .write_multiple(&found, b"options", 0, false)
        .map_err(|_| OptionError::Unsupported("invalid cache-key diagnostic adapter"))?;
    if found.iter().count() == requested.len() {
        return Ok(());
    }
    let found = Value::Array(found);
    let mut update = false;
    for name in requested {
        if !has_key(&found, &name) && !has_key(&not, &name) {
            if let Value::Array(array) = &mut not {
                array.insert(Key::from_bytes(name), Value::Bool(true));
            }
            update = true;
        }
    }
    if update {
        cache_set(ctx, b"notoptions", not, false);
    }
    Ok(())
}

/// wp-includes/option.php::get_options. Result keys retain the original names,
/// while individual get_option calls trim their lookup names as usual.
pub fn get_many<C: OptionsContext>(ctx: &mut C, names: &[&str]) -> Result<PhpArray, OptionError> {
    prime(ctx, names)?;
    let mut result = PhpArray::new();
    for name in names {
        result.insert(
            Key::from_bytes(name.as_bytes().to_vec()),
            get(ctx, name, None)?,
        );
    }
    Ok(result)
}

/// Write adapters extend read contexts with option metadata and affected-row
/// semantics. Database errors remain explicit; zero rows is a successful miss.
pub trait OptionsWriteContext:
    OptionsContext + wprs_formatting::OptionSanitizeContext<Error = OptionError>
{
    fn autoload_candidates(
        &mut self,
        on: &[Vec<u8>],
        off: &[Vec<u8>],
    ) -> Result<Vec<Vec<u8>>, OptionError>;
    fn set_autoload_rows(&mut self, names: &[Vec<u8>], mode: &[u8]) -> Result<bool, OptionError>;

    fn update_option_row(
        &mut self,
        name: &[u8],
        value: &[u8],
        autoload: Option<&[u8]>,
    ) -> Result<bool, OptionError>;

    fn insert_option_row(
        &mut self,
        name: &[u8],
        value: &[u8],
        autoload: &[u8],
    ) -> Result<bool, OptionError>;
    fn option_autoload(&mut self, name: &[u8]) -> Result<Option<Vec<u8>>, OptionError>;
    fn delete_option_row(&mut self, name: &[u8]) -> Result<bool, OptionError>;
    /// Insert one row into `{base_prefix}sitemeta`.
    fn insert_network_option_row(
        &mut self,
        _network_id: i64,
        _name: &[u8],
        _value: &[u8],
    ) -> Result<bool, OptionError> {
        Err(OptionError::Unsupported("multisite sitemeta insert"))
    }
    /// Update one row in `{base_prefix}sitemeta`.
    fn update_network_option_row(
        &mut self,
        _network_id: i64,
        _name: &[u8],
        _value: &[u8],
    ) -> Result<bool, OptionError> {
        Err(OptionError::Unsupported("multisite sitemeta update"))
    }
    /// Delete one row from `{base_prefix}sitemeta`.
    fn delete_network_option_row(
        &mut self,
        _network_id: i64,
        _name: &[u8],
    ) -> Result<bool, OptionError> {
        Err(OptionError::Unsupported("multisite sitemeta delete"))
    }
}

/// wp-includes/option.php::wp_protect_special_option guard.
pub fn protect_special(name: &str) -> Result<(), OptionError> {
    if matches!(name, "alloptions" | "notoptions") {
        Err(OptionError::ProtectedOption)
    } else {
        Ok(())
    }
}

/// wp-includes/option.php::wp_protect_special_option with its die message.
pub fn wp_protect_special_option_message(name: &str) -> Option<String> {
    if matches!(name, "alloptions" | "notoptions") {
        Some(format!(
            "{name} is a protected WP option and may not be modified"
        ))
    } else {
        None
    }
}

/// wp-includes/option.php::form_option: `esc_attr( get_option( $option ) )`.
pub fn form_option<C>(ctx: &mut C, option: &str) -> Result<Value, OptionError>
where
    C: OptionsContext + wprs_formatting::escaping::EscapeContext<Error = OptionError>,
{
    let value = get(ctx, option, None)?;
    wprs_formatting::escaping::esc_attr_value(ctx, value).map_err(|err| match err {
        wprs_formatting::escaping::EscapeError::Context(e) => e,
        _ => OptionError::Storage,
    })
}

/// wp-includes/option.php::delete_option, string-name API and request cache.
/// Preserve cache invalidation even if a reentrant callback removes the row
/// before the DELETE, making its affected-row count zero.
pub fn delete<C: OptionsWriteContext>(ctx: &mut C, name: &str) -> Result<bool, OptionError> {
    let name = name.trim_matches([' ', '\t', '\n', '\r', '\u{b}', '\0']);
    if name.is_empty() || name == "0" {
        return Ok(false);
    }
    protect_special(name)?;
    let Some(autoload) = ctx.option_autoload(name.as_bytes())? else {
        return Ok(false);
    };
    let option = string(name.as_bytes());
    wprs_hooks::do_action(ctx, "delete_option", std::slice::from_ref(&option));
    let deleted = ctx.delete_option_row(name.as_bytes())?;
    ctx.cache().invalidate_shared_options();
    if !ctx.option_flags().installing {
        let autoload_values = autoload_values(ctx)?;
        let is_autoload = autoload_values
            .iter()
            .any(|(_, value)| *value == Value::String(autoload.clone()));
        if is_autoload {
            let mut all = load_all(ctx, true)?;
            if lookup(&all, name.as_bytes()).is_some() {
                if let Value::Array(array) = &mut all {
                    array.remove(&Key::from_bytes(name.as_bytes().to_vec()));
                }
                cache_set(ctx, b"alloptions", all, false);
            }
        } else {
            ctx.cache()
                .delete(&option, b"options")
                .expect("validated nonempty option key");
        }
        let mut not = cached(ctx, b"notoptions", false);
        if !matches!(not, Value::Array(_)) {
            not = Value::Array(PhpArray::new());
        }
        if let Value::Array(array) = &mut not {
            array.insert(Key::from_bytes(name.as_bytes().to_vec()), Value::Bool(true));
        }
        cache_set(ctx, b"notoptions", not, false);
    }
    if deleted {
        wprs_hooks::do_action(
            ctx,
            &format!("delete_option_{name}"),
            std::slice::from_ref(&option),
        );
        wprs_hooks::do_action(ctx, "deleted_option", &[option]);
    }
    Ok(deleted)
}

/// wp-includes/option.php::add_option, with SPEC §5.3 stored JSON adaptation.
/// Scalar cache entries retain PHP's pre-persistence types; fresh SQL reads
/// return database text. Dependent core sanitizers refuse writes explicitly.
pub fn add<C: OptionsWriteContext>(
    ctx: &mut C,
    name: &str,
    value: Value,
    autoload: &Value,
) -> Result<bool, OptionError> {
    let name = name.trim_matches([' ', '\t', '\n', '\r', '\u{b}', '\0']);
    if name.is_empty() || name == "0" {
        return Ok(false);
    }
    if !ctx.option_flags().installing && matches!(name, "blacklist_keys" | "comment_whitelist") {
        return Err(OptionError::Unsupported(
            "deprecated option diagnostic adapter",
        ));
    }
    protect_special(name)?;
    let value =
        wprs_formatting::sanitize_option(ctx, name, value).map_err(|error| match error {
            wprs_formatting::SanitizeError::Unsupported(part) => OptionError::Unsupported(part),
            wprs_formatting::SanitizeError::Context(error) => error,
        })?;
    let not = cached(ctx, b"notoptions", false);
    if lookup(&not, name.as_bytes()).is_none() {
        let default = default(ctx, name, Value::Bool(false), false);
        if default != get(ctx, name, None)? {
            return Ok(false);
        }
    }
    let bytes = encode_stored(&value).map_err(|_| OptionError::Storage)?;
    let stored = match &value {
        Value::Null | Value::Bool(_) | Value::Int(_) | Value::Float(_) => value.clone(),
        _ => Value::String(bytes.clone()),
    };
    let autoload = determine_autoload_data(ctx, name, value.clone(), stored.clone(), autoload);
    let option = string(name.as_bytes());
    wprs_hooks::do_action(ctx, "add_option", &[option.clone(), value.clone()]);
    if !ctx.insert_option_row(name.as_bytes(), &bytes, autoload.as_bytes())? {
        return Ok(false);
    }
    ctx.cache().invalidate_shared_options();
    if !ctx.option_flags().installing {
        let values = autoload_values(ctx)?;
        if values
            .iter()
            .any(|(_, value)| *value == string(autoload.as_bytes()))
        {
            let mut all = load_all(ctx, true)?;
            let Value::Array(array) = &mut all else {
                return Err(OptionError::Unsupported(
                    "non-array alloptions write adapter",
                ));
            };
            array.insert(Key::from_bytes(name.as_bytes().to_vec()), stored);
            cache_set(ctx, b"alloptions", all, false);
        } else {
            cache_set(ctx, name.as_bytes(), stored, false);
        }
    }
    let mut not = cached(ctx, b"notoptions", false);
    if lookup(&not, name.as_bytes()).is_some() {
        if let Value::Array(array) = &mut not {
            array.remove(&Key::from_bytes(name.as_bytes().to_vec()));
        }
        cache_set(ctx, b"notoptions", not, false);
    }
    wprs_hooks::do_action(
        ctx,
        &format!("add_option_{name}"),
        &[option.clone(), value.clone()],
    );
    wprs_hooks::do_action(ctx, "added_option", &[option, value]);
    Ok(true)
}

fn cache_value(value: &Value, bytes: &[u8]) -> Value {
    match value {
        Value::Null | Value::Bool(_) | Value::Int(_) | Value::Float(_) => value.clone(),
        _ => Value::String(bytes.to_vec()),
    }
}
fn remove_negative<C: OptionsContext>(ctx: &mut C, name: &str) {
    let mut not = cached(ctx, b"notoptions", false);
    if lookup(&not, name.as_bytes()).is_some() {
        if let Value::Array(array) = &mut not {
            array.remove(&Key::from_bytes(name.as_bytes().to_vec()));
        }
        cache_set(ctx, b"notoptions", not, false);
    }
}
fn put_all<C: OptionsContext>(
    ctx: &mut C,
    mut all: Value,
    name: &str,
    value: Value,
) -> Result<(), OptionError> {
    let Value::Array(array) = &mut all else {
        return Err(OptionError::Unsupported(
            "non-array alloptions write adapter",
        ));
    };
    array.insert(Key::from_bytes(name.as_bytes().to_vec()), value);
    cache_set(ctx, b"alloptions", all, false);
    Ok(())
}

/// wp-includes/option.php::update_option with SPEC §5.3's stored-value codec.
/// Strict scalar comparisons retain PHP types before database coercion; byte
/// equality alone must not suppress before-update actions or autoload changes.
pub fn update<C: OptionsWriteContext>(
    ctx: &mut C,
    name: &str,
    value: Value,
    autoload: &Value,
) -> Result<bool, OptionError> {
    let name = name.trim_matches([' ', '\t', '\n', '\r', '\u{b}', '\0']);
    if name.is_empty() || name == "0" {
        return Ok(false);
    }
    if !ctx.option_flags().installing && matches!(name, "blacklist_keys" | "comment_whitelist") {
        return Err(OptionError::Unsupported(
            "deprecated option diagnostic adapter",
        ));
    }
    protect_special(name)?;
    let value =
        wprs_formatting::sanitize_option(ctx, name, value).map_err(|error| match error {
            wprs_formatting::SanitizeError::Unsupported(part) => OptionError::Unsupported(part),
            wprs_formatting::SanitizeError::Context(error) => error,
        })?;
    let old = get(ctx, name, None)?;
    let option = string(name.as_bytes());
    let value = apply_filters(
        ctx,
        &format!("pre_update_option_{name}"),
        value,
        &[old.clone(), option.clone()],
    );
    let value = apply_filters(
        ctx,
        "pre_update_option",
        value,
        &[option.clone(), old.clone()],
    );
    if value == old {
        return Ok(false);
    }
    let bytes = encode_stored(&value).map_err(|_| OptionError::Storage)?;
    let stored = cache_value(&value, &bytes);
    let old_bytes = encode_stored(&old).map_err(|_| OptionError::Storage)?;
    if stored == cache_value(&old, &old_bytes) {
        return Ok(false);
    }
    if default(ctx, name, Value::Bool(false), false) == old {
        return add(ctx, name, value, autoload);
    }
    wprs_hooks::do_action(
        ctx,
        "update_option",
        &[option.clone(), old.clone(), value.clone()],
    );
    let mode = if !matches!(autoload, Value::Null) {
        Some(determine_autoload_data(
            ctx,
            name,
            value.clone(),
            stored.clone(),
            autoload,
        ))
    } else {
        let raw = ctx.option_autoload(name.as_bytes())?;
        if raw
            .as_deref()
            .is_some_and(|mode| matches!(mode, b"auto-on" | b"auto-off" | b"auto"))
        {
            let mode = determine_autoload_data(ctx, name, value.clone(), stored.clone(), autoload);
            if raw.as_deref() != Some(mode.as_bytes()) {
                Some(mode)
            } else {
                None
            }
        } else {
            None
        }
    };
    if !ctx.update_option_row(name.as_bytes(), &bytes, mode.map(str::as_bytes))? {
        return Ok(false);
    }
    ctx.cache().invalidate_shared_options();
    remove_negative(ctx, name);
    if !ctx.option_flags().installing {
        if let Some(mode) = mode {
            let values = autoload_values(ctx)?;
            if values
                .iter()
                .any(|(_, value)| *value == string(mode.as_bytes()))
            {
                ctx.cache()
                    .delete(&option, b"options")
                    .expect("validated option key");
                let all = load_all(ctx, true)?;
                put_all(ctx, all, name, stored)?;
            } else {
                let mut all = load_all(ctx, true)?;
                if lookup(&all, name.as_bytes()).is_some() {
                    if let Value::Array(array) = &mut all {
                        array.remove(&Key::from_bytes(name.as_bytes().to_vec()));
                    }
                    cache_set(ctx, b"alloptions", all, false);
                }
                cache_set(ctx, name.as_bytes(), stored, false);
            }
        } else {
            let all = load_all(ctx, true)?;
            if lookup(&all, name.as_bytes()).is_some() {
                put_all(ctx, all, name, stored)?;
            } else {
                cache_set(ctx, name.as_bytes(), stored, false);
            }
        }
    }
    wprs_hooks::do_action(
        ctx,
        &format!("update_option_{name}"),
        &[old.clone(), value.clone(), option.clone()],
    );
    wprs_hooks::do_action(ctx, "updated_option", &[option, old, value]);
    Ok(true)
}

/// default-filters.php hooks wp_update_https_migration_required() to
/// 'update_option_home'; call this once the home option has changed.
pub fn update_https_migration_required<C: OptionsWriteContext>(
    ctx: &mut C,
    old: &Value,
    new: &Value,
) -> Result<(), OptionError> {
    let installing = ctx.option_flags().installing;
    let fresh_site = get(ctx, "fresh_site", None)?.to_bool();
    let old = String::from_utf8_lossy(&old.to_string_bytes()).into_owned();
    let new = String::from_utf8_lossy(&new.to_string_bytes()).into_owned();
    match wprs_hooks::core_apis_compat::wp_update_https_migration_required(
        installing, &old, &new, fresh_site,
    ) {
        Some(required) => {
            update(
                ctx,
                "https_migration_required",
                Value::Bool(required),
                &Value::Null,
            )?;
        }
        None if !installing => {
            delete(ctx, "https_migration_required")?;
        }
        None => {}
    }
    Ok(())
}

fn name_bytes(key: &Key) -> Vec<u8> {
    match key {
        Key::Int(number) => number.to_string().into_bytes(),
        Key::String(bytes) => bytes.clone(),
    }
}
/// wp-includes/option.php::wp_set_option_autoload_values. Group writes by their
/// exact target mode and invalidate cache entries only for successful groups.
pub fn set_autoload_values<C: OptionsWriteContext>(
    ctx: &mut C,
    options: &PhpArray,
) -> Result<PhpArray, OptionError> {
    let mut result = PhpArray::new();
    if options.is_empty() {
        return Ok(result);
    }
    let mut on = Vec::new();
    let mut off = Vec::new();
    for (key, value) in options.iter() {
        let name = name_bytes(key);
        if name == b"alloptions" || name == b"notoptions" {
            return Err(OptionError::ProtectedOption);
        }
        if *value == Value::Bool(false)
            || matches!(value,Value::String(bytes) if bytes == b"off" || bytes == b"no")
        {
            off.push(name);
        } else {
            on.push(name);
        }
        result.insert(key.clone(), Value::Bool(false));
    }
    let candidates = ctx.autoload_candidates(&on, &off)?;
    if candidates.is_empty() {
        return Ok(result);
    }
    on.retain(|name| candidates.contains(name));
    off.retain(|name| candidates.contains(name));
    for (names, mode) in [(&mut on, b"on".as_slice()), (&mut off, b"off".as_slice())] {
        if names.is_empty() {
            continue;
        }
        if !ctx.set_autoload_rows(names, mode)? {
            names.clear();
            continue;
        }
        for name in names.iter() {
            result.insert(Key::from_bytes(name.clone()), Value::Bool(true));
        }
    }
    if !on.is_empty() || !off.is_empty() {
        ctx.cache().invalidate_shared_options();
    }
    if !on.is_empty() {
        let keys: Vec<_> = on.iter().map(|name| string(name)).collect();
        ctx.cache()
            .read_multiple(&keys, b"options", true)
            .map_err(|_| OptionError::Unsupported("invalid cache-key diagnostic adapter"))?;
        ctx.cache()
            .delete(&string(b"alloptions"), b"options")
            .expect("internal nonempty cache key");
    } else if !off.is_empty() {
        let mut all = load_all(ctx, true)?;
        for name in off {
            if lookup(&all, &name).is_some()
                && let Value::Array(array) = &mut all
            {
                array.remove(&Key::from_bytes(name));
            }
        }
        cache_set(ctx, b"alloptions", all, false);
    }
    Ok(result)
}
/// wp-includes/option.php::wp_set_options_autoload, string-name list API.
pub fn set_options_autoload<C: OptionsWriteContext>(
    ctx: &mut C,
    names: &[&str],
    value: &Value,
) -> Result<PhpArray, OptionError> {
    let mut options = PhpArray::new();
    for name in names {
        options.insert(Key::from_bytes(name.as_bytes().to_vec()), value.clone());
    }
    set_autoload_values(ctx, &options)
}
/// wp-includes/option.php::wp_set_option_autoload, preserving untrimmed names.
pub fn set_option_autoload<C: OptionsWriteContext>(
    ctx: &mut C,
    name: &str,
    value: &Value,
) -> Result<bool, OptionError> {
    let result = set_options_autoload(ctx, &[name], value)?;
    Ok(result
        .iter()
        .next()
        .is_some_and(|(_, value)| value.to_bool()))
}

/// wp-includes/functions.php::_delete_option_fresh_site().
pub fn delete_option_fresh_site<C: OptionsWriteContext>(ctx: &mut C) -> Result<bool, OptionError> {
    update(
        ctx,
        "fresh_site",
        Value::String(b"0".to_vec()),
        &Value::Bool(false),
    )
}

/// wp-includes/functions.php::is_blog_installed().
/// Returns `Ok(Some(true))` if installed (or `WP_REPAIRING`), `Ok(Some(false))` if
/// clean installation is allowed (no WP tables exist), or `Ok(None)` when one or more
/// WP tables exist without `siteurl` (where PHP calls `wp_die()` suggesting repair).
pub fn is_blog_installed<C: OptionsContext>(
    ctx: &mut C,
    wp_repairing: bool,
    any_table_exists: bool,
) -> Result<Option<bool>, OptionError> {
    if ctx
        .cache()
        .get(&string(b"is_blog_installed"), b"default", false)
        .expect("internal nonempty cache key")
        .value
        .to_bool()
    {
        return Ok(Some(true));
    }
    let installed_val = if !ctx.option_flags().installing {
        let all = load_all(ctx, false)?;
        if let Some(v) = lookup(&all, b"siteurl") {
            Some(v)
        } else {
            ctx.option_value(b"siteurl")?.map(Value::String)
        }
    } else {
        ctx.option_value(b"siteurl")?.map(Value::String)
    };
    let installed = installed_val.is_some_and(|v| v.to_bool());
    ctx.cache()
        .set(
            &string(b"is_blog_installed"),
            Value::Bool(installed),
            b"default",
            0,
        )
        .expect("internal nonempty cache key");
    if installed || wp_repairing {
        return Ok(Some(true));
    }
    if any_table_exists {
        Ok(None)
    } else {
        Ok(Some(false))
    }
}

#[cfg(test)]
mod shared_decoded_tests {
    use super::*;
    use std::sync::Mutex;
    use wprs_hooks::Hooks;

    type DecodedMap = Arc<DecodedAllOptions>;

    #[derive(Default)]
    struct SharedStore {
        decoded: Mutex<Option<DecodedMap>>,
        option_rows_calls: Mutex<usize>,
        option_value_calls: Mutex<usize>,
    }

    struct MockCtx {
        hooks: Hooks<Self>,
        cache: ObjectCache,
        store: Arc<SharedStore>,
    }

    impl MockCtx {
        fn new(store: Arc<SharedStore>) -> Self {
            Self {
                hooks: Hooks::default(),
                cache: ObjectCache::default(),
                store,
            }
        }
    }

    impl HookContext for MockCtx {
        fn hooks(&mut self) -> &mut Hooks<Self> {
            &mut self.hooks
        }
    }

    impl OptionsContext for MockCtx {
        fn cache(&mut self) -> &mut ObjectCache {
            &mut self.cache
        }
        fn option_flags(&self) -> Flags {
            Flags::default()
        }
        fn option_rows(&mut self, _autoload: Option<&[Vec<u8>]>) -> Result<Rows, OptionError> {
            *self.store.option_rows_calls.lock().unwrap() += 1;
            Ok(vec![
                (b"blogname".to_vec(), b"WPRS Store".to_vec()),
                (b"siteurl".to_vec(), b"http://localhost:8090/".to_vec()),
                (b"home".to_vec(), Vec::new()),
            ])
        }
        fn option_rows_named(&mut self, _names: &[Vec<u8>]) -> Result<Rows, OptionError> {
            Ok(Vec::new())
        }
        fn option_value(&mut self, name: &[u8]) -> Result<Option<Vec<u8>>, OptionError> {
            *self.store.option_value_calls.lock().unwrap() += 1;
            if name == b"non_autoload_key" {
                Ok(Some(b"lazy-val".to_vec()))
            } else {
                Ok(None)
            }
        }
        fn shared_decoded_alloptions(&mut self) -> Option<Arc<DecodedAllOptions>> {
            self.store.decoded.lock().unwrap().clone()
        }
        fn store_shared_decoded_alloptions(&mut self, decoded: Arc<DecodedAllOptions>) {
            *self.store.decoded.lock().unwrap() = Some(decoded);
        }
        fn has_shared_decoded_alloptions_cache(&self) -> bool {
            true
        }
    }

    #[test]
    fn shared_decoded_alloptions_eliminates_cross_request_autoload_queries() {
        let store = Arc::new(SharedStore::default());

        // Request 1: cold load queries `option_rows` once and populates shared decoded map.
        let mut req1 = MockCtx::new(Arc::clone(&store));
        assert_eq!(
            get(&mut req1, "blogname", None).unwrap(),
            Value::String(b"WPRS Store".to_vec())
        );
        assert_eq!(*store.option_rows_calls.lock().unwrap(), 1);

        // Request 2 (fresh ObjectCache, shared = false): hits decoded alloptions with 0 `option_rows` calls!
        let mut req2 = MockCtx::new(Arc::clone(&store));
        assert_eq!(
            get(&mut req2, "blogname", None).unwrap(),
            Value::String(b"WPRS Store".to_vec())
        );
        assert_eq!(
            get(&mut req2, "siteurl", None).unwrap(),
            Value::String(b"http://localhost:8090".to_vec())
        );
        // Non-autoloaded option miss in decoded map skips `option_rows` and goes directly to `option_value`.
        assert_eq!(
            get(&mut req2, "non_autoload_key", None).unwrap(),
            Value::String(b"lazy-val".to_vec())
        );
        assert_eq!(*store.option_rows_calls.lock().unwrap(), 1);
        assert_eq!(*store.option_value_calls.lock().unwrap(), 1);

        // Empty `home` still falls back to `siteurl` faithfully.
        let mut req3 = MockCtx::new(Arc::clone(&store));
        assert_eq!(
            get(&mut req3, "home", None).unwrap(),
            Value::String(b"http://localhost:8090".to_vec())
        );
    }
}
