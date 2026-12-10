//! Version 3 theme.json resolution for the bundled block theme. Inputs are
//! compiled JSON sources; neither resolution nor builds read or execute PHP.
use crate::ThemeError;
use crate::bundled::Bundled;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use wprs_blocks::registry;

/// Cached `wp_add_global_styles_for_blocks` transient hash and entries for a
/// resolved theme.json tree.
pub(crate) enum BlockStyleCache {
    Ready {
        hash: String,
        entries: Vec<(String, String)>,
    },
    NonCanonicalHash,
    NonCanonicalKey,
}

/// Cached block-node stylesheet entry with its precomputed `wp-block-*`
/// handle (for `core/` blocks) so requests avoid formatting handle names.
pub(crate) struct BlockNodeStyle {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) name: String,
    pub(crate) core_handle: Option<String>,
    pub(crate) css: String,
}

/// Resolved theme.json data together with lazily computed pure stylesheet
/// derivatives. Every field depends solely on `data` (and compiled-in schema /
/// block metadata), so sharing an instance across requests with the same
/// resolved theme.json tree is faithful and avoids recomputing CSS and hashes
/// on every request.
pub(crate) struct ResolvedData {
    data: Arc<Value>,
    root_padding_aware: bool,
    has_gap: bool,
    global_base: OnceLock<String>,
    classic_global: OnceLock<String>,
    block_node_styles: OnceLock<Vec<BlockNodeStyle>>,
    block_style_cache: OnceLock<BlockStyleCache>,
    duotone_block_names: OnceLock<Arc<Vec<(String, String)>>>,
    viewport_queries: OnceLock<Vec<(&'static str, String)>>,
    font_faces_cache: RwLock<Option<(String, Vec<u8>)>>,
    variation_styles_cache: RwLock<std::collections::HashMap<(String, String), String>>,
}

impl std::fmt::Debug for ResolvedData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedData")
            .field("root_padding_aware", &self.root_padding_aware)
            .finish_non_exhaustive()
    }
}

impl ResolvedData {
    fn new(data: Value) -> Self {
        let root_padding_aware = data["settings"]["useRootPaddingAwareAlignments"]
            .as_bool()
            .unwrap_or(false);
        let has_gap = data["settings"]["spacing"]
            .get("blockGap")
            .map_or(data["settings"]["appearanceTools"] == true, |value| {
                !value.is_null()
            });
        Self {
            data: Arc::new(data),
            root_padding_aware,
            has_gap,
            global_base: OnceLock::new(),
            classic_global: OnceLock::new(),
            block_node_styles: OnceLock::new(),
            block_style_cache: OnceLock::new(),
            duotone_block_names: OnceLock::new(),
            viewport_queries: OnceLock::new(),
            font_faces_cache: RwLock::new(None),
            variation_styles_cache: RwLock::new(std::collections::HashMap::new()),
        }
    }

    pub(crate) fn data(&self) -> &Arc<Value> {
        &self.data
    }

    pub(crate) fn root_padding_aware(&self) -> bool {
        self.root_padding_aware
    }

    pub(crate) fn has_gap(&self) -> bool {
        self.has_gap
    }

    pub(crate) fn viewport_queries(&self) -> &[(&'static str, String)] {
        self.viewport_queries
            .get_or_init(|| viewport_media_queries(&self.data["settings"]["viewport"], false))
    }

    pub(crate) fn cached_font_faces(&self, theme_uri: &str) -> Option<Vec<u8>> {
        self.font_faces_cache.read().ok().and_then(|g| {
            g.as_ref()
                .filter(|(u, _)| u == theme_uri)
                .map(|(_, b)| b.clone())
        })
    }

    pub(crate) fn store_font_faces(&self, theme_uri: String, bytes: Vec<u8>) {
        if let Ok(mut g) = self.font_faces_cache.write() {
            *g = Some((theme_uri, bytes));
        }
    }

    pub(crate) fn variation_instance_styles_cached(
        &self,
        block_name: &str,
        variation: &str,
        variation_data: &Value,
        instance: &str,
    ) -> Result<String, ThemeError> {
        const SENTINEL: &str = "__wprs_var_inst__";
        if let Ok(guard) = self.variation_styles_cache.read()
            && let Some(template) = guard
                .iter()
                .find(|((b, v), _)| b == block_name && v == variation)
                .map(|(_, css)| css)
        {
            return Ok(if template.is_empty() {
                String::new()
            } else {
                template.replace(SENTINEL, instance)
            });
        }
        let template = crate::stylesheet::variation_instance_styles(
            variation_data,
            block_name,
            SENTINEL,
            &self.data,
        )?;
        let result = if template.is_empty() {
            String::new()
        } else {
            template.replace(SENTINEL, instance)
        };
        if let Ok(mut guard) = self.variation_styles_cache.write() {
            guard.insert((block_name.to_owned(), variation.to_owned()), template);
        }
        Ok(result)
    }

    pub(crate) fn global_base(&self) -> Result<&str, ThemeError> {
        if let Some(css) = self.global_base.get() {
            return Ok(css);
        }
        let css = crate::stylesheet::global_base(&self.data)?;
        let _ = self.global_base.set(css);
        Ok(self.global_base.get().expect("just initialized"))
    }

    pub(crate) fn classic_global(&self) -> Result<&str, ThemeError> {
        if let Some(css) = self.classic_global.get() {
            return Ok(css);
        }
        let css = crate::stylesheet::classic_global(&self.data)?;
        let _ = self.classic_global.set(css);
        Ok(self.classic_global.get().expect("just initialized"))
    }

    pub(crate) fn block_node_styles(&self) -> Result<&[BlockNodeStyle], ThemeError> {
        if let Some(styles) = self.block_node_styles.get() {
            return Ok(styles);
        }
        let styles = crate::stylesheet::block_node_styles(&self.data)?
            .into_iter()
            .map(|(name, css)| {
                let core_handle = name
                    .strip_prefix("core/")
                    .map(|slug| format!("wp-block-{slug}"));
                BlockNodeStyle {
                    name,
                    core_handle,
                    css,
                }
            })
            .collect();
        let _ = self.block_node_styles.set(styles);
        Ok(self.block_node_styles.get().expect("just initialized"))
    }

    pub(crate) fn block_style_cache(&self) -> Result<&BlockStyleCache, ThemeError> {
        if let Some(cache) = self.block_style_cache.get() {
            return Ok(cache);
        }
        let cache = match wprs_php::functions::json_encode_decoded(&self.data) {
            None => BlockStyleCache::NonCanonicalHash,
            Some(encoded) => {
                let hash = wprs_php::functions::md5_hex(encoded.as_bytes());
                match crate::stylesheet::block_style_cache_entries(&self.data)? {
                    Some(entries) => BlockStyleCache::Ready { hash, entries },
                    None => BlockStyleCache::NonCanonicalKey,
                }
            }
        };
        let _ = self.block_style_cache.set(cache);
        Ok(self.block_style_cache.get().expect("just initialized"))
    }

    pub(crate) fn duotone_block_names(&self) -> Result<Arc<Vec<(String, String)>>, ThemeError> {
        if let Some(names) = self.duotone_block_names.get() {
            return Ok(Arc::clone(names));
        }
        let mut names: Vec<(String, String)> = Vec::new();
        for (name, path) in crate::stylesheet::duotone_block_nodes(&self.data)? {
            let mut value = &*self.data;
            for key in path.iter().map(String::as_str).chain(["filter", "duotone"]) {
                value = &value[key];
            }
            // Only a string (preset reference) counts, not custom colors.
            let Some(attr) = value.as_str().filter(|v| !v.is_empty() && *v != "0") else {
                continue;
            };
            let slug = wprs_php::pcre::preg_match(
                br"/(?|var:preset\|duotone\|(\S+)|var\(--wp--preset--duotone--(\S+)\))/",
                attr.as_bytes(),
            )
            .map_err(|e| ThemeError::Unsupported(format!("{e:?}")))?
            .and_then(|groups| groups.get(1).copied().flatten())
            .map(|(start, end)| attr[start..end].to_owned())
            .unwrap_or_default();
            if !slug.is_empty() && slug != "0" && slug != attr {
                match names.iter_mut().find(|(n, _)| *n == name) {
                    Some(entry) => entry.1 = slug,
                    None => names.push((name, slug)),
                }
            }
        }
        let names = Arc::new(names);
        let _ = self.duotone_block_names.set(names);
        Ok(Arc::clone(
            self.duotone_block_names.get().expect("just initialized"),
        ))
    }
}

/// The pinned WP_Theme_JSON constants, parsed once per process.
pub fn constants() -> &'static Value {
    static PARSED: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    PARSED.get_or_init(|| {
        serde_json::from_str(include_str!("../data/theme-json-constants.json"))
            .expect("pinned schema")
    })
}

pub(crate) fn replace(target: &mut Value, source: &Value) {
    match (target, source) {
        (Value::Object(target), Value::Object(source)) => {
            for (key, value) in source {
                replace(target.entry(key).or_insert(Value::Null), value);
            }
        }
        // PHP array_replace_recursive replaces numeric array entries too.
        (Value::Array(target), Value::Array(source)) => {
            for (i, value) in source.iter().enumerate() {
                if let Some(previous) = target.get_mut(i) {
                    replace(previous, value);
                } else {
                    target.push(value.clone());
                }
            }
        }
        (target, source) => *target = source.clone(),
    }
}

fn set(tree: &mut Value, path: &[&str], value: Value) {
    if let Some((key, rest)) = path.split_first() {
        if !tree.is_object() {
            *tree = json!({});
        }
        set(
            tree.as_object_mut()
                .unwrap()
                .entry(*key)
                .or_insert(Value::Null),
            rest,
            value,
        );
    } else {
        *tree = value;
    }
}

fn get<'a>(tree: &'a Value, path: &[&str]) -> &'a Value {
    path.iter().fold(tree, |value, key| &value[*key])
}

pub fn partials(theme: &Bundled) -> Vec<Value> {
    theme
        .partials
        .iter()
        .map(|source| serde_json::from_str(source).expect("pinned variation"))
        .collect()
}

fn variation_names(block: &str, partials: &[Value]) -> Vec<String> {
    let mut names: Vec<String> = registry::metadata(block)
        .and_then(|v| v["styles"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|v| v["name"].as_str().map(str::to_owned))
        .collect();
    for partial in partials {
        if partial["blockTypes"]
            .as_array()
            .is_some_and(|blocks| blocks.iter().any(|b| b == block))
        {
            names.push(partial["slug"].as_str().unwrap().to_owned());
        }
    }
    names
}

/// The element part of the WP_Theme_JSON::sanitize schema for the elements
/// present in `input`: each element's styles, its pseudo selectors and its
/// responsive breakpoint states.
fn element_schemas(c: &Value, input: &Value, states: &[&str]) -> Option<Value> {
    let base = &c["VALID_STYLES"];
    let elements = input["elements"].as_object()?;
    let mut schemas = serde_json::Map::new();
    for element in elements
        .keys()
        .filter(|name| c["ELEMENTS"].get(*name).is_some())
    {
        let mut element_schema = base.clone();
        if let Some(pseudos) = c["VALID_ELEMENT_PSEUDO_SELECTORS"][element].as_array() {
            for pseudo in pseudos {
                element_schema[pseudo.as_str().unwrap()] = base.clone();
            }
        }
        for state in states {
            element_schema[*state] = base.clone();
        }
        schemas.insert(element.clone(), element_schema);
    }
    Some(Value::Object(schemas))
}

/// The style part of the WP_Theme_JSON::sanitize schema, built for the keys
/// present in `input`. `states` are the responsive breakpoint states
/// (get_viewport_media_queries keys) for the input's viewport settings.
fn style_schema(
    c: &Value,
    input: &Value,
    block: Option<&str>,
    nested: bool,
    partials: &[Value],
    states: &[&str],
) -> Value {
    let base = &c["VALID_STYLES"];
    let mut schema = base.clone();
    if let Some(elements) = element_schemas(c, input, states) {
        schema["elements"] = elements;
    }
    if let Some(block) = block {
        let pseudos: Vec<&str> = c["VALID_BLOCK_PSEUDO_SELECTORS"][block]
            .as_array()
            .into_iter()
            .flatten()
            .map(|p| p.as_str().unwrap())
            .collect();
        // Responsive breakpoint states hold styles, elements and the
        // block's pseudo selectors.
        for state in states {
            let mut state_schema = base.clone();
            if let Some(elements) = element_schemas(c, &input[*state], states) {
                state_schema["elements"] = elements;
            }
            for pseudo in &pseudos {
                state_schema[*pseudo] = base.clone();
            }
            schema[*state] = state_schema;
        }
        for pseudo in &pseudos {
            schema[*pseudo] = base.clone();
        }
        // Custom states hold styles and the block's pseudo selectors.
        if let Some(custom) = c["VALID_BLOCK_CUSTOM_STATES"][block].as_array() {
            let mut state_schema = base.clone();
            for pseudo in &pseudos {
                state_schema[*pseudo] = base.clone();
            }
            for state in custom {
                schema[state.as_str().unwrap()] = state_schema.clone();
            }
        }
        if !nested && let Some(variations) = input["variations"].as_object() {
            let valid = variation_names(block, partials);
            for (name, styles) in variations.iter().filter(|(name, _)| valid.contains(name)) {
                let mut variation = style_schema(c, styles, Some(block), true, partials, states);
                // A variation's breakpoint states also hold inner block styles.
                for state in states {
                    if let Some(blocks) = inner_block_schemas(c, &styles[*state], partials, states)
                    {
                        variation[*state]["blocks"] = blocks;
                    }
                }
                set(&mut schema, &["variations", name], variation);
            }
        }
    }
    if let Some(blocks) = input["blocks"].as_object() {
        for (name, styles) in blocks
            .iter()
            .filter(|(name, _)| registry::get_registered(name.as_bytes()).is_some())
        {
            let child = style_schema(c, styles, Some(name), nested, partials, states);
            set(&mut schema, &["blocks", name], child);
        }
    }
    schema
}

/// Schemas for the registered blocks in `input["blocks"]`, as nested inside
/// a block style variation (no variations of their own).
fn inner_block_schemas(
    c: &Value,
    input: &Value,
    partials: &[Value],
    states: &[&str],
) -> Option<Value> {
    let blocks = input["blocks"].as_object()?;
    let mut out = serde_json::Map::new();
    for (name, styles) in blocks
        .iter()
        .filter(|(name, _)| registry::get_registered(name.as_bytes()).is_some())
    {
        out.insert(
            name.clone(),
            style_schema(c, styles, Some(name), true, partials, states),
        );
    }
    Some(Value::Object(out))
}

fn prune(tree: &mut Value, schema: &Value) {
    if let Some(map) = tree.as_object_mut() {
        map.retain(|key, value| {
            let Some(rule) = schema.get(key) else {
                return false;
            };
            if rule.is_boolean() {
                return value.is_boolean();
            }
            if rule.is_object() || rule.is_array() {
                if !value.is_object() && !value.is_array() {
                    return false;
                }
                if let Some(items) = value.as_array_mut() {
                    if let Some(item_rule) = rule.get(0).or_else(|| rule.get("0")) {
                        for item in items {
                            prune(item, item_rule);
                        }
                    }
                } else {
                    prune(value, rule);
                    if value.as_object().is_some_and(|v| v.is_empty()) {
                        return false;
                    }
                }
            }
            true
        });
    }
}

fn css_variables(tree: &mut Value) {
    match tree {
        Value::String(text) if text.starts_with("var:") => {
            *text = convert_custom_properties(text);
        }
        Value::Object(map) => map.values_mut().for_each(css_variables),
        Value::Array(items) => items.iter_mut().for_each(css_variables),
        _ => (),
    }
}

pub(crate) fn setting_nodes(tree: &Value) -> Vec<Vec<String>> {
    if tree.get("settings").is_none() {
        return Vec::new();
    }
    let mut nodes = vec![vec!["settings".into()]];
    if let Some(blocks) = tree["settings"]["blocks"].as_object() {
        nodes.extend(
            blocks
                .keys()
                .map(|b| vec!["settings".into(), "blocks".into(), b.clone()]),
        );
    }
    nodes
}

/// WP_Theme_JSON_Schema::V1_TO_V2_RENAMED_PATHS.
const V1_TO_V2_RENAMED_STR_PATHS: [(&str, &str); 4] = [
    ("border.customRadius", "border.radius"),
    ("spacing.customMargin", "spacing.margin"),
    ("spacing.customPadding", "spacing.padding"),
    ("typography.customLineHeight", "typography.lineHeight"),
];

/// PHP 8 loose `$value == $int`, as the `switch` in
/// WP_Theme_JSON_Schema::migrate compares the schema version.
fn php_loose_eq_int(value: &Value, int: i64) -> bool {
    match value {
        Value::Bool(b) => *b == (int != 0),
        Value::Number(n) => n.as_f64() == Some(int as f64),
        Value::String(s) => {
            // A numeric string (leading and trailing whitespace allowed)
            // compares as a number; any other string as a string.
            let t = s.trim_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
            let numeric = t.contains(|c: char| c.is_ascii_digit())
                && t.chars()
                    .all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-'));
            match t.parse::<f64>() {
                Ok(f) if numeric => f == int as f64,
                _ => *s == int.to_string(),
            }
        }
        _ => false,
    }
}

/// WP_Theme_JSON_Schema::unset_setting_by_path: removes a property from within
/// the provided settings by its path.
pub fn unset_setting_by_path(settings: &mut Value, path: &[&str]) {
    let Some((&last_key, parents)) = path.split_last() else {
        return;
    };
    let mut cursor = settings;
    for key in parents {
        match cursor.get_mut(*key) {
            Some(next) => cursor = next,
            None => return,
        }
    }
    if let Some(map) = cursor.as_object_mut() {
        map.shift_remove(last_key);
    }
}

/// WP_Theme_JSON_Schema::rename_settings: renames or moves properties within a
/// settings object.
pub fn rename_settings(settings: &mut Value, paths_to_rename: &[(&str, &str)]) {
    for (original, renamed) in paths_to_rename {
        let original_path: Vec<&str> = original.split('.').collect();
        let renamed_path: Vec<&str> = renamed.split('.').collect();
        // _wp_array_get(): a null value counts as missing.
        let current = get(settings, &original_path).clone();
        if !current.is_null() {
            set(settings, &renamed_path, current);
            unset_setting_by_path(settings, &original_path);
        }
    }
}

/// WP_Theme_JSON_Schema::rename_paths: processes the settings subtree,
/// renaming properties at the root and inside each block's settings.
pub fn rename_paths(settings: &Value, paths_to_rename: &[(&str, &str)]) -> Value {
    let mut new_settings = settings.clone();
    rename_settings(&mut new_settings, paths_to_rename);
    match new_settings.get_mut("blocks") {
        Some(Value::Object(blocks)) => {
            for block_settings in blocks.values_mut() {
                rename_settings(block_settings, paths_to_rename);
            }
        }
        Some(Value::Array(blocks)) => {
            for block_settings in blocks.iter_mut() {
                rename_settings(block_settings, paths_to_rename);
            }
        }
        _ => {}
    }
    new_settings
}

/// WP_Theme_JSON_Schema::migrate_v1_to_v2: rename_paths() on the settings
/// and on each block's settings.
pub fn migrate_v1_to_v2(old: &Value) -> Value {
    let mut new = old.clone();
    if let Some(settings) = old.get("settings").filter(|v| !v.is_null()) {
        new["settings"] = rename_paths(settings, &V1_TO_V2_RENAMED_STR_PATHS);
    }
    new["version"] = json!(2);
    new
}

/// WP_Theme_JSON_Schema::migrate_v2_to_v3.
pub fn migrate_v2_to_v3(old: &Value, origin: &str) -> Value {
    let mut new = old.clone();
    new["version"] = json!(3);
    // Remaining changes do not need to be applied to the custom origin, as they
    // should take on the value of the theme origin.
    if origin == "custom" {
        return new;
    }
    if !old["settings"]["typography"]["fontSizes"].is_null() {
        set(
            &mut new,
            &["settings", "typography", "defaultFontSizes"],
            json!(false),
        );
    }
    if !old["settings"]["spacing"]["spacingSizes"].is_null()
        || !old["settings"]["spacing"]["spacingScale"].is_null()
    {
        set(
            &mut new,
            &["settings", "spacing", "defaultSpacingSizes"],
            json!(false),
        );
    }
    if !old["settings"]["spacing"]["spacingSizes"].is_null()
        && let Some(spacing) = new["settings"]["spacing"].as_object_mut()
    {
        spacing.shift_remove("spacingScale");
    }
    new
}

/// WP_Theme_JSON_Schema::migrate.
pub fn migrate_schema(mut tree: Value, origin: &str) -> Result<Value, ThemeError> {
    // isset( $theme_json['version'] ): data without a version is replaced.
    if tree["version"].is_null() {
        return Ok(json!({"version": 3}));
    }
    if php_loose_eq_int(&tree["version"], 1) {
        tree = migrate_v1_to_v2(&tree);
        tree = migrate_v2_to_v3(&tree, origin);
    } else if php_loose_eq_int(&tree["version"], 2) {
        tree = migrate_v2_to_v3(&tree, origin);
    }
    Ok(tree)
}

pub(crate) fn migrate(tree: Value, origin: &str) -> Result<Value, ThemeError> {
    migrate_schema(tree, origin)
}

/// WP_Theme_JSON::sanitize: top-level keys, the styles and settings
/// schemas, and `var:` references.
pub(crate) fn sanitize(tree: &mut Value, c: &Value, partials: &[Value]) {
    tree.as_object_mut().unwrap().retain(|key, _| {
        c["VALID_TOP_LEVEL_KEYS"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == key)
    });
    let queries = viewport_media_queries(&tree["settings"]["viewport"], false);
    let states: Vec<&str> = queries.iter().map(|(state, _)| *state).collect();
    let mut settings = c["VALID_SETTINGS"].clone();
    for block in registry::all() {
        let mut block_settings = c["VALID_SETTINGS"].clone();
        // `viewport` and `blockVisibility` are global-only settings.
        if let Some(map) = block_settings.as_object_mut() {
            map.shift_remove("viewport");
            map.shift_remove("blockVisibility");
        }
        settings["blocks"][block.name] = block_settings;
    }
    let font_schema = &c["FONT_FAMILY_SCHEMA"];
    let mut family = json!({"default":font_schema,"blocks":font_schema,"theme":font_schema,"custom":font_schema});
    // A numeric schema entry permits the unwrapped font family list as well.
    family["0"] = font_schema[0].clone();
    settings["typography"]["fontFamilies"] = family;
    for (key, schema) in [
        (
            "styles",
            style_schema(c, &tree["styles"], None, false, partials, &states),
        ),
        ("settings", settings),
    ] {
        if let Some(subtree) = tree.get_mut(key) {
            if !subtree.is_object() && !subtree.is_array() {
                tree.as_object_mut().unwrap().shift_remove(key);
                continue;
            }
            let viewport = (key == "settings")
                .then(|| subtree.as_object().and_then(|s| s.get("viewport")).cloned())
                .flatten();
            prune(subtree, &schema);
            if let Some(viewport) = viewport
                && let Some(map) = subtree.as_object_mut()
            {
                map.insert("viewport".into(), sanitize_viewport_settings(&viewport));
            }
            css_variables(subtree);
        }
    }
}

pub(crate) fn normalize(
    tree: Value,
    origin: &str,
    c: &Value,
    partials: &[Value],
) -> Result<Value, ThemeError> {
    let mut tree = migrate(tree, origin)?;
    if let Some(shared) = tree
        .pointer("/styles/variations")
        .and_then(Value::as_object)
        .cloned()
    {
        for block in registry::registration_order() {
            for name in variation_names(block.name, partials) {
                if let Some(styles) = shared.get(&name) {
                    let mut styles = styles.clone();
                    if let Some(local) =
                        tree["styles"]["blocks"][block.name]["variations"].get(&name)
                    {
                        replace(&mut styles, local);
                    }
                    set(
                        &mut tree,
                        &["styles", "blocks", block.name, "variations", &name],
                        styles,
                    );
                }
            }
        }
        tree["styles"]
            .as_object_mut()
            .unwrap()
            .shift_remove("variations");
    }
    sanitize(&mut tree, c, partials);
    for node in setting_nodes(&tree) {
        let path: Vec<&str> = node.iter().map(String::as_str).collect();
        let mut settings = get(&tree, &path).clone();
        if settings["appearanceTools"] == true {
            for opt in c["APPEARANCE_TOOLS_OPT_INS"].as_array().unwrap() {
                let opt: Vec<&str> = opt
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_str().unwrap())
                    .collect();
                // A present null is an explicit opt-out and must survive.
                if settings.pointer(&format!("/{}", opt.join("/"))).is_none() {
                    set(&mut settings, &opt, json!(true));
                }
            }
            settings
                .as_object_mut()
                .unwrap()
                .shift_remove("appearanceTools");
        }
        for preset in c["PRESETS_METADATA"].as_array().unwrap() {
            let preset_path: Vec<&str> = preset["path"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect();
            let value = get(&settings, &preset_path).clone();
            if value.is_array() {
                set(&mut settings, &preset_path, json!({origin:value}));
            }
        }
        set(&mut tree, &path, settings);
    }
    if let Some(scale) = tree.pointer("/settings/spacing/spacingScale").cloned()
        && !c["VALID_ORIGINS"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| scale.get(o.as_str().unwrap()).is_some())
    {
        set(
            &mut tree,
            &["settings", "spacing", "spacingScale"],
            json!({origin:scale}),
        );
    }
    // Pre-generate the spacingSizes from spacingScale.
    if let Some(scale) = tree
        .pointer(&format!("/settings/spacing/spacingScale/{origin}"))
        .filter(|v| !v.is_null())
        .cloned()
    {
        let path = ["settings", "spacing", "spacingSizes", origin];
        let computed = spacing_sizes(&scale)?;
        let explicit = match get(&tree, &path) {
            Value::Null => json!([]),
            sizes => sizes.clone(),
        };
        let merged = merge_spacing_sizes(computed, &explicit)?;
        set(&mut tree, &path, merged);
    }
    Ok(tree)
}

fn merge(target: &mut Value, source: &Value, c: &Value) -> Result<(), ThemeError> {
    replace(target, source);
    let mut incoming = source.clone();
    let mut scale = json!({});
    for origin in c["VALID_ORIGINS"].as_array().unwrap() {
        let origin = origin.as_str().unwrap();
        let path = ["settings", "spacing", "spacingScale", origin];
        if !get(target, &path).is_null() {
            replace(&mut scale, get(target, &path));
        }
        let incoming_scale = get(source, &path);
        if !incoming_scale.is_null() {
            // Allow partial scale settings by merging with lower layers.
            if let (Some(flat), Some(layer)) = (scale.as_object_mut(), incoming_scale.as_object()) {
                for (key, value) in layer {
                    flat.insert(key.clone(), value.clone());
                }
            }
            let sizes_path = ["settings", "spacing", "spacingSizes", origin];
            let explicit = match get(source, &sizes_path) {
                Value::Null => json!([]),
                sizes => sizes.clone(),
            };
            let merged = merge_spacing_sizes(spacing_sizes(&scale)?, &explicit)?;
            set(&mut incoming, &sizes_path, merged);
        }
    }
    for node in setting_nodes(&incoming) {
        let node: Vec<&str> = node.iter().map(String::as_str).collect();
        let mut units = node.clone();
        units.extend(["spacing", "units"]);
        if !get(&incoming, &units).is_null() {
            set(target, &units, get(&incoming, &units).clone());
        }
        for preset in c["PRESETS_METADATA"].as_array().unwrap() {
            let tail: Vec<&str> = preset["path"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect();
            let mut base = node.clone();
            base.extend(&tail);
            for origin in c["VALID_ORIGINS"].as_array().unwrap() {
                let origin = origin.as_str().unwrap();
                let mut path = base.clone();
                path.push(origin);
                if get(&incoming, &path).is_null() {
                    continue;
                }
                let mut content = get(&incoming, &path).clone();
                if origin == "theme" {
                    let mut global_default = vec!["settings"];
                    global_default.extend(&tail);
                    global_default.push("default");
                    let mut local_default = base.clone();
                    local_default.push("default");
                    let defaults: Vec<Value> =
                        [get(target, &global_default), get(target, &local_default)]
                            .into_iter()
                            .filter_map(Value::as_array)
                            .flatten()
                            .cloned()
                            .collect();
                    if let Some(items) = content.as_array_mut() {
                        if preset["use_default_names"] == true {
                            for item in items.iter_mut() {
                                if item.get("name").is_none()
                                    && let Some(default) =
                                        defaults.iter().find(|v| v["slug"] == item["slug"])
                                {
                                    item["name"] = default["name"].clone();
                                }
                            }
                        }
                        let prevent = if let Some(tail) = preset["prevent_override"].as_array() {
                            let tail: Vec<&str> =
                                tail.iter().map(|v| v.as_str().unwrap()).collect();
                            let mut local = node.clone();
                            local.extend(&tail);
                            let mut global = vec!["settings"];
                            global.extend(&tail);
                            let value = if get(target, &local).is_null() {
                                get(target, &global)
                            } else {
                                get(target, &local)
                            };
                            *value == true
                        } else {
                            preset["prevent_override"] == true
                        };
                        if prevent {
                            items
                                .retain(|item| !defaults.iter().any(|v| v["slug"] == item["slug"]));
                        }
                    }
                }
                set(target, &path, content);
            }
        }
    }
    // Background image objects define one image and replace the earlier source.
    fn backgrounds(target: &mut Value, source: &Value) {
        if let Some(image) = source.pointer("/background/backgroundImage")
            && !image.is_null()
        {
            set(target, &["background", "backgroundImage"], image.clone());
        }
        if let Some(blocks) = source["blocks"].as_object() {
            for (name, styles) in blocks {
                backgrounds(&mut target["blocks"][name], styles);
            }
        }
    }
    if let Some(styles) = incoming.get("styles") {
        backgrounds(&mut target["styles"], styles);
    }
    Ok(())
}

/// Resolve the source layers separately as well as the final hierarchy. This
/// makes the input to stylesheet generation inspectable by the native harness.
fn bundled(bundled: &Bundled) -> Result<Value, ThemeError> {
    let c = constants();
    let partials = partials(bundled);
    let (core, blocks) = core_and_blocks(c, &partials)?;
    let mut theme: Value = serde_json::from_str(bundled.theme_json).expect("pinned theme.json");
    // Version 2 sources migrate before partials are merged into them.
    theme = migrate(theme, "theme")?;
    theme = inject_variations_from_block_style_variation_files(theme, &partials)?;
    let theme = normalize(theme, "theme", c, &partials)?;
    let mut supported = normalize(
        json!({"version":3,"settings":{"color":{"custom":true,"customGradient":true},"typography":{"customFontSize":true,"lineHeight":false},"spacing":{"units":false,"padding":false}}}),
        "theme",
        c,
        &partials,
    )?;
    merge(&mut supported, &theme, c)?;
    let mut merged = core.clone();
    for layer in [&blocks, &supported] {
        merge(&mut merged, layer, c)?;
    }
    Ok(json!({"core":core,"blocks":blocks,"theme":supported,"merged":merged}))
}

/// The default (core theme.json) and blocks (block.json
/// `__experimentalStyle`) origins.
fn core_and_blocks(c: &Value, partials: &[Value]) -> Result<(Value, Value), ThemeError> {
    let mut raw_core: Value =
        serde_json::from_str(include_str!("../../../assets/wp-includes/theme.json"))
            .expect("pinned core theme.json");
    // WordPress 7.2 core theme.json defaults for native typography.textShadow
    // (Light and Strong presets). Populate when the pinned core theme.json asset
    // does not yet include them so 7.2 presets work immediately and idempotently.
    if let Some(typo) = raw_core
        .pointer_mut("/settings/typography")
        .and_then(Value::as_object_mut)
    {
        typo.entry("textShadow").or_insert(Value::Bool(true));
        typo.entry("defaultTextShadowPresets")
            .or_insert(Value::Bool(true));
        typo.entry("textShadowPresets").or_insert_with(|| {
            json!([
                {
                    "name": "Light",
                    "slug": "light",
                    "textShadow": "0.05em 0.05em 0.1em rgba(0, 0, 0, 0.3)"
                },
                {
                    "name": "Strong",
                    "slug": "strong",
                    "textShadow": "0.1em 0.1em 0.25em rgba(0, 0, 0, 0.5)"
                }
            ])
        });
    }
    let mut core = normalize(raw_core, "default", c, partials)?;
    let scale = &core["settings"]["spacing"]["spacingScale"]["default"];
    let sizes = spacing_sizes(scale)?;
    set(
        &mut core,
        &["settings", "spacing", "spacingSizes", "default"],
        sizes,
    );
    let mut blocks = json!({"version":3});
    for block in registry::registration_order() {
        let metadata = registry::metadata(block.name).unwrap_or(&Value::Null);
        if let Some(style) = metadata.pointer("/supports/__experimentalStyle") {
            set(
                &mut blocks,
                &["styles", "blocks", block.name],
                remove_json_comments(style.clone()),
            );
        }
        if metadata
            .pointer("/supports/spacing/blockGap/__experimentalDefault")
            .is_some()
            && blocks["styles"]["blocks"][block.name]["spacing"]
                .get("blockGap")
                .is_none()
        {
            set(
                &mut blocks,
                &["styles", "blocks", block.name, "spacing", "blockGap"],
                Value::Null,
            );
        }
    }
    let blocks = normalize(blocks, "blocks", c, partials)?;
    Ok((core, blocks))
}

/// WP_Theme_JSON_Resolver::get_merged_data() for a classic theme without
/// theme.json: the theme origin is `get_theme_data()`, the theme supports
/// converted by WP_Theme_JSON::get_from_editor_settings() (`supports`, already
/// in theme.json shape) merged with an empty theme.json, followed by the
/// user origin.
pub(crate) fn resolve_classic_data(
    supports: Value,
    user: Value,
) -> Result<Arc<ResolvedData>, ThemeError> {
    static CACHE: RwLock<Option<(String, Arc<ResolvedData>)>> = RwLock::new(None);
    static ORIGINS: OnceLock<(Value, Value)> = OnceLock::new();
    let input = format!(
        "{}\n{}",
        serde_json::to_string(&supports).expect("theme.json value serializes"),
        serde_json::to_string(&user).expect("theme.json value serializes")
    );
    {
        let cache = CACHE.read().expect("classic theme.json cache");
        if let Some((key, merged)) = cache.as_ref()
            && key == &input
        {
            return Ok(Arc::clone(merged));
        }
    }
    let mut cache = CACHE.write().expect("classic theme.json cache");
    if let Some((key, merged)) = cache.as_ref()
        && key == &input
    {
        return Ok(Arc::clone(merged));
    }
    let c = constants();
    let (core, blocks) = match ORIGINS.get() {
        Some(origins) => origins.clone(),
        None => {
            let origins = core_and_blocks(c, &[])?;
            ORIGINS.get_or_init(|| origins).clone()
        }
    };
    let theme = normalize(json!({"version":3}), "theme", c, &[])?;
    let mut supported = normalize(supports, "theme", c, &[])?;
    merge(&mut supported, &theme, c)?;
    let mut merged = core;
    for layer in [&blocks, &supported] {
        merge(&mut merged, layer, c)?;
    }
    let user = normalize(
        if user.is_null() {
            json!({"version": 3})
        } else {
            user
        },
        "custom",
        c,
        &[],
    )?;
    merge(&mut merged, &user, c)?;
    let merged = Arc::new(ResolvedData::new(merged));
    *cache = Some((input, Arc::clone(&merged)));
    Ok(merged)
}

pub(crate) fn resolve_classic(supports: Value, user: Value) -> Result<Arc<Value>, ThemeError> {
    Ok(resolve_classic_data(supports, user)?.data().clone())
}

fn bundled_data(theme: &'static Bundled) -> &'static Value {
    theme
        .data
        .get_or_init(|| bundled(theme).expect("pinned theme sources resolve"))
}

/// Resolve all origins for the differential theme.json API.
pub fn resolve(user: Value) -> Result<Value, ThemeError> {
    let theme = &crate::bundled::TWENTY_TWENTY_FIVE;
    let mut result = bundled_data(theme).clone();
    let c = constants();
    let user = normalize(
        if user.is_null() {
            json!({"version":3})
        } else {
            user
        },
        "custom",
        c,
        &partials(theme),
    )?;
    merge(&mut result["merged"], &user, c)?;
    result["user"] = user;
    Ok(result)
}

/// A single retained revision bounds memory as styles are edited. Callers read
/// the published user data on each request, so updates and deletions select a
/// different entry without relying on the lifetime of a database row cache.
#[derive(Default)]
struct MergedCache(Option<(&'static str, Option<String>, Arc<ResolvedData>)>);

impl MergedCache {
    fn hit(&self, stylesheet: &str, user_key: Option<&str>) -> Option<Arc<ResolvedData>> {
        let (cached_sheet, cached_user, resolved) = self.0.as_ref()?;
        if *cached_sheet == stylesheet && cached_user.as_deref() == user_key {
            Some(Arc::clone(resolved))
        } else {
            None
        }
    }

    fn resolve_entry(
        &mut self,
        theme: &'static Bundled,
        user: Value,
        user_key: Option<String>,
    ) -> Result<Arc<ResolvedData>, ThemeError> {
        if let Some(hit) = self.hit(theme.stylesheet, user_key.as_deref()) {
            return Ok(hit);
        }
        // Resolve only the merged origin; cloning the other bundled origins
        // here would allocate trees which front-end rendering never reads.
        let mut merged = bundled_data(theme)["merged"].clone();
        let c = constants();
        let normalized = normalize(
            if user.is_null() {
                json!({"version": 3})
            } else {
                user
            },
            "custom",
            c,
            &partials(theme),
        )?;
        merge(&mut merged, &normalized, c)?;
        let resolved = Arc::new(ResolvedData::new(merged));
        self.0 = Some((theme.stylesheet, user_key, Arc::clone(&resolved)));
        Ok(resolved)
    }
}

pub(crate) fn resolve_merged_data(
    theme: &'static Bundled,
    user: Value,
) -> Result<Arc<ResolvedData>, ThemeError> {
    static CACHE: RwLock<MergedCache> = RwLock::new(MergedCache(None));
    // Object order can affect generated CSS. Value equality ignores that
    // order, so compare the ordered JSON representation instead; `Null` is the
    // common no-user-styles case and skips serialization entirely.
    let user_key = (!user.is_null())
        .then(|| serde_json::to_string(&user).expect("theme.json value serializes"));
    if let Some(hit) = CACHE
        .read()
        .expect("merged theme.json cache")
        .hit(theme.stylesheet, user_key.as_deref())
    {
        return Ok(hit);
    }
    CACHE
        .write()
        .expect("merged theme.json cache")
        .resolve_entry(theme, user, user_key)
}

/// WP_Theme_JSON::compute_spacing_sizes( $spacing_scale ). Values are
/// PHP numbers or numeric strings; the medium size keeps the value as
/// given, the others are round( $step, 2 ) cast to strings.
fn spacing_sizes(scale: &Value) -> Result<Value, ThemeError> {
    use wprs_php::Value as Php;
    let numeric = |key: &str| -> Option<f64> {
        match Php::from_json(scale.get(key)?.clone()).numeric_value()? {
            Php::Int(n) => Some(n as f64),
            Php::Float(f) => Some(f),
            _ => None,
        }
    };
    let isset = |key: &str| scale.get(key).is_some_and(|v| !v.is_null());
    let operator = scale.get("operator").and_then(Value::as_str);
    let (Some(steps), Some(medium), Some(increment), Some(operator)) = (
        numeric("steps"),
        numeric("mediumStep"),
        numeric("increment"),
        operator.filter(|o| matches!(*o, "+" | "*")),
    ) else {
        return Ok(json!([]));
    };
    // `0 === $spacing_scale['steps']`: only the integer zero.
    if scale["steps"].as_i64() == Some(0) || !isset("unit") {
        return Ok(json!([]));
    }
    let unit = match &scale["unit"] {
        Value::String(unit) if unit == "%" => "%".to_string(),
        unit => spacing_unit(unit)?,
    };
    // `$spacing_scale['mediumStep'] . $unit`.
    let medium_text = match &scale["mediumStep"] {
        Value::String(text) => text.clone(),
        Value::Number(n) if n.as_i64().is_some() => n.to_string(),
        _ => wprs_php::storage::php_float_string(medium),
    };
    let size = |name: String, slug: i64, value: String| json!({"name":name,"slug":slug.to_string(),"size":value});
    let rounded = |value: f64| {
        format!(
            "{}{unit}",
            wprs_php::storage::php_float_string(wprs_php::functions::round(value, 2))
        )
    };
    let midpoint = wprs_php::functions::round(steps / 2.0, 0);
    let mut below = Vec::new();
    let mut current = medium;
    let mut remainder = 0.0;
    let mut slug = 40;
    let mut count = midpoint - 1.0;
    let mut index = 0;
    while steps > 1.0 && slug > 0 && count > 0.0 {
        current = if operator == "+" {
            current - increment
        } else if increment > 1.0 {
            current / increment
        } else {
            current * increment
        };
        if current <= 0.0 {
            remainder = count;
            break;
        }
        let name = match index {
            0 => "Small".to_string(),
            1 => "X-Small".to_string(),
            n => format!("{n}X-Small"),
        };
        below.push(size(name, slug, rounded(current)));
        slug -= 10;
        count -= 1.0;
        index += 1;
    }
    below.reverse();
    below.push(size("Medium".into(), 50, format!("{medium_text}{unit}")));
    let above = (steps - midpoint) + remainder;
    if above > 10_000.0 {
        // PHP builds every size until it runs into memory_limit or
        // max_execution_time; neither is modelled.
        return Err(ThemeError::Unsupported(
            "theme.json spacing scale beyond 10000 steps".into(),
        ));
    }
    current = medium;
    let mut index: i64 = 0;
    while (index as f64) < above {
        current = if operator == "+" {
            current + increment
        } else if increment >= 1.0 {
            current * increment
        } else if increment == 0.0 {
            // PHP 8 throws DivisionByZeroError: a fatal error.
            return Err(ThemeError::Unsupported(
                "theme.json spacing scale division by zero (PHP fatal error)".into(),
            ));
        } else {
            current / increment
        };
        let name = match index {
            0 => "Large".to_string(),
            1 => "X-Large".to_string(),
            n => format!("{n}X-Large"),
        };
        below.push(size(name, 60 + index * 10, rounded(current)));
        index += 1;
    }
    Ok(json!(below))
}

/// sanitize_title( $spacing_scale['unit'] ): remove_accents and the default
/// `sanitize_title` callback (sanitize_title_with_dashes, 'save'). The
/// theme.json constructor has no request context, so no other callback runs.
fn spacing_unit(unit: &Value) -> Result<String, ThemeError> {
    let text = match unit {
        Value::String(text) => text.clone(),
        Value::Number(n) if n.as_i64().is_some() || n.as_u64().is_some() => n.to_string(),
        Value::Number(n) => wprs_php::storage::php_float_string(n.as_f64().unwrap_or(0.0)),
        Value::Bool(true) => "1".into(),
        Value::Bool(false) => String::new(),
        _ => {
            return Err(ThemeError::Unsupported(
                "theme.json spacing scale unit that is not a scalar".into(),
            ));
        }
    };
    let slug = wprs_formatting::slug::sanitize_title_with_dashes::<()>(text.as_bytes(), true)
        .map_err(|_| ThemeError::Unsupported("theme.json non-ASCII spacing scale unit".into()))?;
    String::from_utf8(slug)
        .map_err(|_| ThemeError::Unsupported("theme.json non-ASCII spacing scale unit".into()))
}

/// WP_Theme_JSON::merge_spacing_sizes( $base, $incoming ): keyed by slug,
/// incoming items replacing base items in place, then
/// ksort( SORT_NUMERIC ) (stable).
fn merge_spacing_sizes(base: Value, incoming: &Value) -> Result<Value, ThemeError> {
    use wprs_php::Key;
    let base = match base {
        Value::Array(items) if !items.is_empty() => items,
        _ => return Ok(incoming.clone()),
    };
    // foreach over a list or a map; other values iterate nothing.
    let incoming: Vec<Value> = match incoming {
        Value::Array(items) => items.clone(),
        Value::Object(items) => items.values().cloned().collect(),
        _ => Vec::new(),
    };
    let mut merged: Vec<(Key, Value)> = Vec::new();
    for item in base.into_iter().chain(incoming) {
        let key = match &item["slug"] {
            Value::String(slug) => Key::from_bytes(slug.clone().into_bytes()),
            Value::Number(n) => Key::Int(n.as_i64().unwrap_or(n.as_f64().unwrap_or(0.0) as i64)),
            Value::Bool(b) => Key::Int(i64::from(*b)),
            Value::Null => Key::String(Vec::new()),
            _ => {
                return Err(ThemeError::Unsupported(
                    "spacing size slug used as an illegal array offset".into(),
                ));
            }
        };
        match merged.iter_mut().find(|(k, _)| *k == key) {
            Some(entry) => entry.1 = item,
            None => merged.push((key, item)),
        }
    }
    let number = |key: &Key| match key {
        Key::Int(n) => *n as f64,
        Key::String(text) => strtod_prefix(text),
    };
    merged.sort_by(|a, b| number(&a.0).total_cmp(&number(&b.0)));
    Ok(Value::Array(
        merged.into_iter().map(|(_, item)| item).collect(),
    ))
}

/// zend_strtod() of a string array key: its leading decimal number, or 0.
fn strtod_prefix(text: &[u8]) -> f64 {
    let mut end = text
        .iter()
        .position(|b| !b" \t\n\r\x0b\x0c".contains(b))
        .unwrap_or(text.len());
    let start = end;
    let digits = |at: &mut usize| {
        let from = *at;
        while text.get(*at).is_some_and(u8::is_ascii_digit) {
            *at += 1;
        }
        *at - from
    };
    if matches!(text.get(end), Some(b'+' | b'-')) {
        end += 1;
    }
    let mut count = digits(&mut end);
    if text.get(end) == Some(&b'.') {
        let mut after = end + 1;
        let fraction = digits(&mut after);
        if count + fraction > 0 {
            end = after;
            count += fraction;
        }
    }
    if count == 0 {
        return 0.0;
    }
    if matches!(text.get(end), Some(b'e' | b'E')) {
        let mut after = end + 1;
        if matches!(text.get(after), Some(b'+' | b'-')) {
            after += 1;
        }
        if digits(&mut after) > 0 {
            end = after;
        }
    }
    std::str::from_utf8(&text[start..end])
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(0.0)
}

/// WP_Theme_JSON_Resolver::get_merged_data( 'theme' )->get_raw_data(): the
/// core, block and theme origins without user data.
pub fn theme_merged(theme: &'static Bundled) -> &'static Value {
    &bundled_data(theme)["merged"]
}

/// Shared `Arc<Value>` for `theme_merged(theme)`, allocated once per bundled theme.
pub fn theme_merged_arc(theme: &'static Bundled) -> Arc<Value> {
    static CACHE: OnceLock<RwLock<std::collections::HashMap<&'static str, Arc<Value>>>> =
        OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(hit) = cache
        .read()
        .expect("theme_merged_arc")
        .get(theme.stylesheet)
    {
        return Arc::clone(hit);
    }
    let mut guard = cache.write().expect("theme_merged_arc");
    Arc::clone(
        guard
            .entry(theme.stylesheet)
            .or_insert_with(|| Arc::new(theme_merged(theme).clone())),
    )
}

/// Cached `templateParts` area lookup for a bundled theme's `theme.json`,
/// parsed once per bundled theme instead of re-parsing JSON per template part.
pub(crate) fn bundled_template_part_area(
    theme: &'static Bundled,
    slug: &str,
) -> Option<&'static str> {
    type PartAreas = &'static [(String, String)];
    type PartAreaCache = RwLock<std::collections::HashMap<&'static str, PartAreas>>;
    static CACHE: OnceLock<PartAreaCache> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let entries: PartAreas = if let Some(&hit) = cache
        .read()
        .expect("template_part_area")
        .get(theme.stylesheet)
    {
        hit
    } else {
        let mut guard = cache.write().expect("template_part_area");
        guard.entry(theme.stylesheet).or_insert_with(|| {
            let data: Value = serde_json::from_str(theme.theme_json).expect("pinned theme.json");
            let pairs: Vec<(String, String)> = data["templateParts"]
                .as_array()
                .map(|parts| {
                    parts
                        .iter()
                        .filter_map(|part| {
                            Some((
                                part["name"].as_str()?.to_owned(),
                                part["area"].as_str()?.to_owned(),
                            ))
                        })
                        .collect()
                })
                .unwrap_or_default();
            Box::leak(pairs.into_boxed_slice())
        })
    };
    entries
        .iter()
        .find(|(name, _)| name == slug)
        .map(|(_, area)| area.as_str())
}

/// Shared `Arc<Value>` version of [`theme_raw_data`] to avoid deep-cloning the
/// normalized `theme.json` tree on read-only lookups.
pub(crate) fn theme_raw_data_arc(theme: &'static Bundled) -> Result<Arc<Value>, ThemeError> {
    static CACHE: OnceLock<RwLock<std::collections::HashMap<&'static str, Arc<Value>>>> =
        OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(hit) = cache.read().expect("theme_raw_data").get(theme.stylesheet) {
        return Ok(Arc::clone(hit));
    }
    let c = constants();
    let partials = partials(theme);
    let raw: Value = serde_json::from_str(theme.theme_json).expect("pinned theme.json");
    let normalized = Arc::new(normalize(raw, "theme", c, &partials)?);
    let mut guard = cache.write().expect("theme_raw_data");
    Ok(Arc::clone(
        guard.entry(theme.stylesheet).or_insert(normalized),
    ))
}

/// WP_Theme_JSON_Resolver::get_theme_data( array(), array( 'with_supports' => false ) )
/// raw data for a bundled theme (theme.json normalized without classic theme supports).
pub fn theme_raw_data(theme: &'static Bundled) -> Result<Value, ThemeError> {
    Ok((*theme_raw_data_arc(theme)?).clone())
}

/// `WP_Theme_JSON_Resolver::get_theme_data( array(), array( 'with_supports' => false ) )`
/// including migrated schema and injected block style variation files, without
/// classic theme supports.
pub fn theme_data_without_supports(theme: &'static Bundled) -> Result<Value, ThemeError> {
    static CACHE: OnceLock<RwLock<std::collections::HashMap<&'static str, Value>>> =
        OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(hit) = cache
        .read()
        .expect("theme_data_without_supports")
        .get(theme.stylesheet)
    {
        return Ok(hit.clone());
    }
    let c = constants();
    let partials = partials(theme);
    let mut raw: Value = serde_json::from_str(theme.theme_json).expect("pinned theme.json");
    raw = migrate(raw, "theme")?;
    raw = inject_variations_from_block_style_variation_files(raw, &partials)?;
    let normalized = normalize(raw, "theme", c, &partials)?;
    let mut guard = cache.write().expect("theme_data_without_supports");
    Ok(guard.entry(theme.stylesheet).or_insert(normalized).clone())
}

/// Normalize an arbitrary theme.json document for the given origin.
pub fn normalize_for_origin(
    tree: Value,
    origin: &str,
    partials: &[Value],
) -> Result<Value, ThemeError> {
    normalize(tree, origin, constants(), partials)
}

/// WP_Theme_JSON::get_settings().
pub fn get_settings(tree: &Value) -> Value {
    match tree.get("settings") {
        Some(v) if !v.is_null() => v.clone(),
        _ => json!([]),
    }
}

/// WP_Theme_JSON::get_raw_data().
pub fn get_raw_data(tree: &Value) -> Value {
    tree.clone()
}

/// WP_Theme_JSON::get_custom_templates().
pub fn get_custom_templates(tree: &Value) -> Value {
    let Some(items) = tree.get("customTemplates").and_then(Value::as_array) else {
        return json!([]);
    };
    let mut out = serde_json::Map::new();
    for item in items {
        if let Some(name) = item.get("name").and_then(Value::as_str) {
            let title = item
                .get("title")
                .filter(|v| !v.is_null())
                .cloned()
                .unwrap_or_else(|| json!(""));
            let post_types = item
                .get("postTypes")
                .filter(|v| !v.is_null())
                .cloned()
                .unwrap_or_else(|| json!(["page"]));
            out.insert(
                name.to_owned(),
                json!({ "title": title, "postTypes": post_types }),
            );
        }
    }
    if out.is_empty() {
        json!([])
    } else {
        Value::Object(out)
    }
}

/// WP_Theme_JSON::get_template_parts().
pub fn get_template_parts(tree: &Value) -> Value {
    let Some(items) = tree.get("templateParts").and_then(Value::as_array) else {
        return json!([]);
    };
    let mut out = serde_json::Map::new();
    for item in items {
        if let Some(name) = item.get("name").and_then(Value::as_str) {
            let title = item
                .get("title")
                .filter(|v| !v.is_null())
                .cloned()
                .unwrap_or_else(|| json!(""));
            let area = item
                .get("area")
                .filter(|v| !v.is_null())
                .cloned()
                .unwrap_or_else(|| json!(""));
            out.insert(name.to_owned(), json!({ "title": title, "area": area }));
        }
    }
    if out.is_empty() {
        json!([])
    } else {
        Value::Object(out)
    }
}

/// WP_Theme_JSON::get_patterns().
pub fn get_patterns(tree: &Value) -> Value {
    match tree.get("patterns") {
        Some(Value::Array(items)) => Value::Array(items.clone()),
        _ => json!([]),
    }
}

fn php_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty() && s != "0",
        Value::Array(a) => !a.is_empty(),
        Value::Object(m) => !m.is_empty(),
    }
}

fn php_is_numeric(v: &Value) -> Option<String> {
    match v {
        Value::Number(n) => Some(n.to_string()),
        Value::String(s) => {
            let t = s.trim_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
            if t.is_empty() {
                return None;
            }
            let has_digit = t.contains(|c: char| c.is_ascii_digit());
            if has_digit && t.parse::<f64>().is_ok() {
                Some(s.clone())
            } else {
                None
            }
        }
        _ => None,
    }
}

/// WP_Theme_JSON::get_from_editor_settings( $settings ).
pub fn get_from_editor_settings(settings: &Value) -> Value {
    let mut theme_settings = json!({
        "version": 3,
        "settings": {}
    });

    let has = |key: &str| settings.get(key).is_some_and(|v| !v.is_null());

    if has("disableCustomColors") {
        set(
            &mut theme_settings,
            &["settings", "color", "custom"],
            Value::Bool(!php_truthy(&settings["disableCustomColors"])),
        );
    }
    if has("disableCustomGradients") {
        set(
            &mut theme_settings,
            &["settings", "color", "customGradient"],
            Value::Bool(!php_truthy(&settings["disableCustomGradients"])),
        );
    }
    if has("disableCustomFontSizes") {
        set(
            &mut theme_settings,
            &["settings", "typography", "customFontSize"],
            Value::Bool(!php_truthy(&settings["disableCustomFontSizes"])),
        );
    }
    if has("enableCustomLineHeight") {
        set(
            &mut theme_settings,
            &["settings", "typography", "lineHeight"],
            settings["enableCustomLineHeight"].clone(),
        );
    }
    if has("enableCustomUnits") {
        let units = if settings["enableCustomUnits"] == Value::Bool(true) {
            json!(["px", "em", "rem", "vh", "vw", "%"])
        } else {
            settings["enableCustomUnits"].clone()
        };
        set(
            &mut theme_settings,
            &["settings", "spacing", "units"],
            units,
        );
    }
    if has("colors") {
        set(
            &mut theme_settings,
            &["settings", "color", "palette"],
            settings["colors"].clone(),
        );
    }
    if has("gradients") {
        set(
            &mut theme_settings,
            &["settings", "color", "gradients"],
            settings["gradients"].clone(),
        );
    }
    if has("fontSizes") {
        let mut font_sizes = settings["fontSizes"].clone();
        if let Some(items) = font_sizes.as_array_mut() {
            for item in items {
                if let Some(size) = item.get("size").and_then(php_is_numeric) {
                    item["size"] = Value::String(format!("{size}px"));
                }
            }
        }
        set(
            &mut theme_settings,
            &["settings", "typography", "fontSizes"],
            font_sizes,
        );
    }
    if has("enableCustomSpacing") {
        set(
            &mut theme_settings,
            &["settings", "spacing", "padding"],
            settings["enableCustomSpacing"].clone(),
        );
    }
    if has("spacingSizes") {
        set(
            &mut theme_settings,
            &["settings", "spacing", "spacingSizes"],
            settings["spacingSizes"].clone(),
        );
    }

    theme_settings
}

fn get_opt<'a>(tree: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut current = tree;
    for key in path {
        match current {
            Value::Object(map) => current = map.get(*key)?,
            Value::Array(arr) => {
                let idx: usize = key.parse().ok()?;
                current = arr.get(idx)?;
            }
            _ => return None,
        }
    }
    Some(current)
}

fn recursive_ksort(value: &mut Value) {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = std::mem::take(map).into_iter().collect();
            for (_, v) in &mut entries {
                recursive_ksort(v);
            }
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            for (k, v) in entries {
                map.insert(k, v);
            }
        }
        Value::Array(items) => {
            for item in items {
                recursive_ksort(item);
            }
        }
        _ => {}
    }
}

/// WP_Theme_JSON::get_data(): flattens `theme` & `custom` preset origins,
/// collapses all-true `APPEARANCE_TOOLS_OPT_INS` into `appearanceTools: true`,
/// and recursively ksorts the output.
pub fn get_data(tree: &Value) -> Value {
    let c = constants();
    let mut output = tree.clone();
    let nodes = setting_nodes(&output);

    for node in &nodes {
        for preset_meta in c["PRESETS_METADATA"].as_array().unwrap() {
            let mut path: Vec<&str> = node.iter().map(String::as_str).collect();
            for seg in preset_meta["path"].as_array().unwrap() {
                path.push(seg.as_str().unwrap());
            }
            let Some(preset) = get_opt(&output, &path).filter(|v| !v.is_null()).cloned() else {
                continue;
            };
            let mut items: Vec<(String, serde_json::Map<String, Value>)> = Vec::new();
            for origin in ["theme", "custom"] {
                if let Some(arr) = preset.get(origin).and_then(Value::as_array) {
                    for item in arr {
                        let Some(obj) = item.as_object() else {
                            continue;
                        };
                        let slug = match obj.get("slug") {
                            Some(Value::String(s)) => s.clone(),
                            Some(Value::Number(n)) => n.to_string(),
                            _ => continue,
                        };
                        let mut rest = obj.clone();
                        rest.shift_remove("slug");
                        if let Some((_, existing)) = items.iter_mut().find(|(s, _)| s == &slug) {
                            *existing = rest;
                        } else {
                            items.push((slug, rest));
                        }
                    }
                }
            }
            let flattened: Vec<Value> = items
                .into_iter()
                .map(|(slug, rest)| {
                    let mut m = serde_json::Map::new();
                    m.insert("slug".into(), Value::String(slug));
                    for (k, v) in rest {
                        m.insert(k, v);
                    }
                    Value::Object(m)
                })
                .collect();
            set(&mut output, &path, Value::Array(flattened));
        }
    }

    let opt_ins = c["APPEARANCE_TOOLS_OPT_INS"].as_array().unwrap();
    for node in &nodes {
        let mut all_set = true;
        for opt_in in opt_ins {
            let mut full_path: Vec<&str> = node.iter().map(String::as_str).collect();
            for seg in opt_in.as_array().unwrap() {
                full_path.push(seg.as_str().unwrap());
            }
            if get_opt(&output, &full_path).is_none() {
                all_set = false;
                break;
            }
        }
        if all_set {
            let mut at_path: Vec<&str> = node.iter().map(String::as_str).collect();
            at_path.push("appearanceTools");
            set(&mut output, &at_path, Value::Bool(true));

            for opt_in in opt_ins {
                let segs = opt_in.as_array().unwrap();
                let k0 = segs[0].as_str().unwrap();
                let k1 = segs[1].as_str().unwrap();
                let mut full_path: Vec<&str> = node.iter().map(String::as_str).collect();
                full_path.push(k0);
                full_path.push(k1);
                if get_opt(&output, &full_path) != Some(&Value::Bool(true)) {
                    continue;
                }
                if node.len() == 1 && node[0] == "settings" {
                    if let Some(group) = output["settings"]
                        .get_mut(k0)
                        .and_then(Value::as_object_mut)
                    {
                        group.shift_remove(k1);
                        if group.is_empty()
                            && let Some(settings) = output["settings"].as_object_mut()
                        {
                            settings.shift_remove(k0);
                        }
                    }
                } else if node.len() == 3 && node[0] == "settings" && node[1] == "blocks" {
                    let block_name = node[2].as_str();
                    if let Some(group) = output["settings"]["blocks"][block_name]
                        .get_mut(k0)
                        .and_then(Value::as_object_mut)
                    {
                        group.shift_remove(k1);
                        if group.is_empty()
                            && let Some(bsettings) =
                                output["settings"]["blocks"][block_name].as_object_mut()
                        {
                            bsettings.shift_remove(k0);
                        }
                    }
                }
            }
        }
    }

    recursive_ksort(&mut output);
    output
}

/// WP_Theme_JSON_Resolver::get_merged_data( 'theme' )->get_raw_data() for
/// the loaded classic theme: the core and block origins and its supports.
pub fn classic_theme_merged<C: crate::ThemeContext>(ctx: &mut C) -> Result<Arc<Value>, ThemeError> {
    let supports = crate::classic::supports::theme_json_data(ctx)?;
    resolve_classic(supports, Value::Null)
}

/// user_raw_data() for a classic theme, which has no block style partials.
pub fn classic_user_raw_data(config: Value) -> Result<Value, ThemeError> {
    normalize(config, "custom", constants(), &[])
}

/// `( new WP_Theme_JSON( $config, 'custom' ) )->get_raw_data()` before the
/// theme's block style partials are registered: only the blocks' own
/// styles are valid variations.
pub fn user_raw_data_unregistered_partials(config: Value) -> Result<Value, ThemeError> {
    normalize(config, "custom", constants(), &[])
}

/// `( new WP_Theme_JSON( $config, 'custom' ) )->get_raw_data()` for a
/// decoded user global styles post.
pub fn user_raw_data(theme: &'static Bundled, config: Value) -> Result<Value, ThemeError> {
    normalize(config, "custom", constants(), &partials(theme))
}

/// WP_Theme_JSON_Resolver::get_style_variations( $scope ) for the bundled
/// theme: every styles/**/*.json file in ksort()ed path order whose scope
/// matches (`block` when it declares blockTypes, `theme` otherwise),
/// normalized through `new WP_Theme_JSON( $translated )` (theme origin),
/// titled by its basename when untitled. Translation is the identity for
/// the en_US locale; callers refuse other locales.
pub fn style_variations(theme: &'static Bundled, scope: &str) -> Result<Vec<Value>, ThemeError> {
    // A pure function of the compiled-in theme files: computed once per
    // theme and scope for the process.
    type Cache = Mutex<Vec<(usize, String, Vec<Value>)>>;
    static CACHE: std::sync::OnceLock<Cache> = std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(Vec::new()));
    let key = std::ptr::from_ref(theme) as usize;
    if let Some((_, _, found)) = cache
        .lock()
        .expect("style variation cache")
        .iter()
        .find(|(t, s, _)| *t == key && s == scope)
    {
        return Ok(found.clone());
    }
    let computed = compute_style_variations(theme, scope)?;
    cache
        .lock()
        .expect("style variation cache")
        .push((key, scope.to_string(), computed.clone()));
    Ok(computed)
}

fn compute_style_variations(
    theme: &'static Bundled,
    scope: &str,
) -> Result<Vec<Value>, ThemeError> {
    let c = constants();
    let partials = partials(theme);
    let mut out = Vec::new();
    for (path, source) in theme.style_variations {
        let decoded: Value = serde_json::from_str(source)
            .map_err(|_| ThemeError::Unsupported("invalid style variation JSON".into()))?;
        if !decoded.is_object() {
            continue;
        }
        let in_scope = match scope {
            "block" | "theme" => style_variation_has_scope(&decoded, scope),
            _ => {
                return Err(ThemeError::Unsupported(format!(
                    "style variation scope {scope}"
                )));
            }
        };
        if !in_scope {
            continue;
        }
        let mut variation = normalize(decoded, "theme", c, &partials)?;
        let untitled = match variation.get("title") {
            None | Some(Value::Null) => true,
            Some(Value::String(s)) => s.is_empty() || s == "0",
            Some(Value::Bool(b)) => !b,
            Some(_) => false,
        };
        if untitled {
            let base = path.rsplit('/').next().unwrap_or(path);
            let base = base.strip_suffix(".json").unwrap_or(base);
            variation["title"] = Value::String(base.to_string());
        }
        out.push(variation);
    }
    Ok(out)
}

/// WP_Theme_JSON::DEFAULT_VIEWPORT_BREAKPOINTS.
const DEFAULT_VIEWPORT_BREAKPOINTS: [(&str, &str); 2] = [("mobile", "480px"), ("tablet", "782px")];

/// PHP trim()'s default character list.
fn php_trim(value: &str) -> &str {
    value.trim_matches([' ', '\t', '\n', '\r', '\0', '\x0B'])
}

/// WP_Theme_JSON::get_viewport_breakpoint_value_in_pixels(): a numeric
/// `px`/`em`/`rem` length (em and rem on a 16px base), else None.
fn viewport_breakpoint_px(value: &Value) -> Option<f64> {
    let value = php_trim(value.as_str()?);
    let (number, unit) = if let Some(number) = value.strip_suffix("rem") {
        (number, "rem")
    } else if let Some(number) = value.strip_suffix("px") {
        (number, "px")
    } else {
        (value.strip_suffix("em")?, "em")
    };
    // /^(?:\d+|\d*\.\d+)$/ on the number.
    let (whole, fraction) = match number.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (number, None),
    };
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    let valid = match fraction {
        None => !whole.is_empty() && digits(whole),
        Some(fraction) => digits(whole) && !fraction.is_empty() && digits(fraction),
    };
    if !valid {
        return None;
    }
    let number: f64 = number.parse().ok()?;
    Some(if unit == "px" { number } else { number * 16.0 })
}

/// WP_Theme_JSON::sanitize_viewport_settings().
pub(crate) fn sanitize_viewport_settings(settings: &Value) -> Value {
    let defaults = || {
        Value::Object(
            DEFAULT_VIEWPORT_BREAKPOINTS
                .iter()
                .map(|(k, v)| ((*k).to_owned(), Value::String((*v).to_owned())))
                .collect(),
        )
    };
    // A PHP array: a JSON object or list (a list has no named breakpoints).
    let Some(map) = settings.as_object() else {
        return defaults();
    };
    let mut breakpoints = Vec::new();
    for (name, _) in DEFAULT_VIEWPORT_BREAKPOINTS {
        let value = map.get(name).unwrap_or(&Value::Null);
        if let Some(px) = viewport_breakpoint_px(value) {
            let trimmed = php_trim(value.as_str().unwrap_or_default()).to_owned();
            breakpoints.push((name, trimmed, px));
        }
    }
    let mut sanitized = serde_json::Map::new();
    match breakpoints.as_slice() {
        [] => return defaults(),
        [(name, value, _)] => {
            sanitized.insert((*name).to_owned(), Value::String(value.clone()));
        }
        [(_, mobile, mobile_px), (_, tablet, tablet_px), ..] => {
            sanitized.insert("mobile".into(), Value::String(mobile.clone()));
            if mobile_px < tablet_px {
                sanitized.insert("tablet".into(), Value::String(tablet.clone()));
            }
        }
    }
    Value::Object(sanitized)
}

/// WP_Theme_JSON::get_viewport_media_queries( $viewport_settings, $options ):
/// the `@mobile`/`@tablet` (and with `include_desktop`, `@desktop`) media
/// queries for the sanitized breakpoints, in that order.
pub fn viewport_media_queries(
    settings: &Value,
    include_desktop: bool,
) -> Vec<(&'static str, String)> {
    let breakpoints = sanitize_viewport_settings(settings);
    let mobile = breakpoints["mobile"].as_str();
    let tablet = breakpoints["tablet"].as_str();
    let mut queries = Vec::new();
    if let Some(mobile) = mobile {
        queries.push(("@mobile", format!("@media (width <= {mobile})")));
    }
    if let Some(tablet) = tablet {
        queries.push((
            "@tablet",
            match mobile {
                Some(mobile) => format!("@media ({mobile} < width <= {tablet})"),
                None => format!("@media (width <= {tablet})"),
            },
        ));
    }
    if include_desktop && let Some(desktop) = tablet.or(mobile) {
        queries.push(("@desktop", format!("@media (width > {desktop})")));
    }
    queries
}

/// `WP_Theme_JSON_Data`: container to access and update a theme.json structure.
#[derive(Debug, Clone)]
pub struct WpThemeJsonData {
    theme_json: Value,
    origin: String,
}

impl WpThemeJsonData {
    /// `WP_Theme_JSON_Data::__construct( $data, $origin )`.
    pub fn new(data: Value, origin: &str, partials: &[Value]) -> Result<Self, ThemeError> {
        let theme_json = normalize(data, origin, constants(), partials)?;
        Ok(Self {
            theme_json,
            origin: origin.to_string(),
        })
    }

    /// `WP_Theme_JSON_Data::update_with( $new_data )`.
    pub fn update_with(
        &mut self,
        new_data: Value,
        partials: &[Value],
    ) -> Result<&mut Self, ThemeError> {
        let c = constants();
        let incoming = normalize(new_data, &self.origin, c, partials)?;
        merge(&mut self.theme_json, &incoming, c)?;
        Ok(self)
    }

    /// `WP_Theme_JSON_Data::get_data()`.
    pub fn get_data(&self) -> Value {
        get_raw_data(&self.theme_json)
    }

    /// `WP_Theme_JSON_Data::get_theme_json()`.
    pub fn get_theme_json(&self) -> &Value {
        &self.theme_json
    }
}

fn php_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Bool(b) => !*b,
        Value::Number(n) => n.as_i64() == Some(0) || n.as_f64() == Some(0.0),
        Value::String(s) => s.is_empty() || s == "0",
        Value::Array(a) => a.is_empty(),
        Value::Object(m) => m.is_empty(),
    }
}

/// `WP_Theme_JSON_Resolver::remove_json_comments( $input_array )`:
/// recursively removes any keys named `//`.
pub fn remove_json_comments(input: Value) -> Value {
    match input {
        Value::Object(mut map) => {
            map.shift_remove("//");
            for v in map.values_mut() {
                let taken = std::mem::replace(v, Value::Null);
                *v = remove_json_comments(taken);
            }
            Value::Object(map)
        }
        Value::Array(arr) => Value::Array(arr.into_iter().map(remove_json_comments).collect()),
        other => other,
    }
}

/// `WP_Theme_JSON_Resolver::style_variation_has_scope( $variation, $scope )`.
pub fn style_variation_has_scope(variation: &Value, scope: &str) -> bool {
    let has_block_types = variation.get("blockTypes").is_some_and(|v| !v.is_null());
    match scope {
        "block" => has_block_types,
        "theme" => !has_block_types,
        _ => false,
    }
}

/// `WP_Theme_JSON_Resolver::inject_variations_from_block_style_variation_files( $data, $variations )`.
pub fn inject_variations_from_block_style_variation_files(
    mut data: Value,
    variations: &[Value],
) -> Result<Value, ThemeError> {
    if variations.is_empty() {
        return Ok(data);
    }
    for variation in variations {
        if php_empty(&variation["styles"]) || php_empty(&variation["blockTypes"]) {
            continue;
        }
        let variation_name = match variation.get("slug").and_then(Value::as_str) {
            Some(slug) => slug.to_string(),
            None => crate::stylesheet::kebab(variation["title"].as_str().unwrap_or(""))?,
        };
        let mut styles = variation["styles"].clone();
        let Some(block_types) = variation["blockTypes"].as_array() else {
            continue;
        };
        for block_type in block_types {
            let Some(block_type) = block_type.as_str() else {
                continue;
            };
            if let Some(top_level) = data.pointer(&format!("/styles/variations/{variation_name}"))
                && !php_empty(top_level)
            {
                let top_level = top_level.clone();
                replace(&mut styles, &top_level);
            }
            if let Some(block_level) =
                data["styles"]["blocks"][block_type]["variations"].get(&variation_name)
                && !php_empty(block_level)
            {
                let block_level = block_level.clone();
                replace(&mut styles, &block_level);
            }
            set(
                &mut data,
                &[
                    "styles",
                    "blocks",
                    block_type,
                    "variations",
                    &variation_name,
                ],
                styles.clone(),
            );
        }
    }
    Ok(data)
}

/// `WP_Theme_JSON_Resolver::inject_variations_from_block_styles_registry( $data )`.
/// `registered_styles` has the shape `{ block_type: { variation_name: { style_data: ... } } }`.
pub fn inject_variations_from_block_styles_registry(
    mut data: Value,
    registered_styles: &Value,
) -> Value {
    let Some(blocks_map) = registered_styles.as_object() else {
        return data;
    };
    for (block_type, variations) in blocks_map {
        let Some(variations_map) = variations.as_object() else {
            continue;
        };
        for (variation_name, variation) in variations_map {
            if php_empty(&variation["style_data"]) {
                continue;
            }
            let mut style_data = variation["style_data"].clone();
            if let Some(top_level) = data.pointer(&format!("/styles/variations/{variation_name}"))
                && !php_empty(top_level)
            {
                let top_level = top_level.clone();
                replace(&mut style_data, &top_level);
            }
            if let Some(block_level) =
                data["styles"]["blocks"][block_type]["variations"].get(variation_name)
                && !php_empty(block_level)
            {
                let block_level = block_level.clone();
                replace(&mut style_data, &block_level);
            }
            set(
                &mut data,
                &["styles", "blocks", block_type, "variations", variation_name],
                style_data,
            );
        }
    }
    data
}

/// `wp_register_block_style_variations_from_theme_json_partials( $variations )`:
/// computes the `(block_type, name, label)` registrations to add to
/// `WP_Block_Styles_Registry`, skipping entries already present in `already_registered`.
pub fn register_block_style_variations_from_theme_json_partials(
    variations: &[Value],
    already_registered: &[(String, String)],
) -> Result<Vec<(String, String, String)>, ThemeError> {
    if variations.is_empty() {
        return Ok(Vec::new());
    }
    let mut registered: Vec<(String, String, String)> = Vec::new();
    for variation in variations {
        if php_empty(&variation["blockTypes"]) || php_empty(&variation["styles"]) {
            continue;
        }
        let variation_name = match variation.get("slug").and_then(Value::as_str) {
            Some(slug) => slug.to_string(),
            None => crate::stylesheet::kebab(variation["title"].as_str().unwrap_or(""))?,
        };
        let variation_label = variation
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or(&variation_name)
            .to_string();
        let Some(block_types) = variation["blockTypes"].as_array() else {
            continue;
        };
        for block_type in block_types {
            let Some(block_type) = block_type.as_str() else {
                continue;
            };
            let exists = already_registered
                .iter()
                .any(|(b, n)| b == block_type && n == &variation_name)
                || registered
                    .iter()
                    .any(|(b, n, _)| b == block_type && n == &variation_name);
            if !exists {
                registered.push((
                    block_type.to_string(),
                    variation_name.clone(),
                    variation_label.clone(),
                ));
            }
        }
    }
    Ok(registered)
}

#[derive(Default)]
struct PureUrlCtx {
    hooks: wprs_hooks::Hooks<Self>,
    protocols: wprs_formatting::protocols::ProtocolState,
    entities: wprs_formatting::entities::EntityTables,
}

impl wprs_hooks::HookContext for PureUrlCtx {
    fn hooks(&mut self) -> &mut wprs_hooks::Hooks<Self> {
        &mut self.hooks
    }
}

impl wprs_formatting::protocols::ProtocolContext for PureUrlCtx {
    fn protocol_state(&mut self) -> &mut wprs_formatting::protocols::ProtocolState {
        &mut self.protocols
    }
}

impl wprs_formatting::url::UrlContext for PureUrlCtx {
    fn url_entity_tables(&self) -> &wprs_formatting::entities::EntityTables {
        &self.entities
    }
}

fn sanitize_theme_uri(raw: &str) -> String {
    let mut ctx = PureUrlCtx::default();
    match wprs_formatting::url::sanitize_url(
        &mut ctx,
        wprs_php::Value::String(raw.as_bytes().to_vec()),
        wprs_php::Value::Null,
    ) {
        Ok(wprs_php::Value::String(bytes)) => String::from_utf8_lossy(&bytes).into_owned(),
        _ => String::new(),
    }
}

fn theme_file_uri(theme_uri_base: &str, file: &str) -> String {
    let trimmed = file.trim_start_matches('/');
    let base = theme_uri_base.trim_end_matches('/');
    if trimmed.is_empty() {
        base.to_string()
    } else {
        format!("{base}/{trimmed}")
    }
}

/// `WP_Theme_JSON_Resolver::get_resolved_theme_uris( $theme_json )`.
pub fn get_resolved_theme_uris(theme_json_raw: &Value, theme_uri_base: &str) -> Value {
    const PLACEHOLDER: &str = "file:./";
    let mut resolved = Vec::new();
    let resolve_one = |url: &str, target: String| -> Option<Value> {
        if !url.starts_with(PLACEHOLDER) {
            return None;
        }
        let file_type =
            wprs_media::mime::check_filetype(url.as_bytes(), wprs_media::mime::MIME_TYPES);
        let src_url = url.replace(PLACEHOLDER, "");
        let href = sanitize_theme_uri(&theme_file_uri(theme_uri_base, &src_url));
        let mut entry = serde_json::Map::new();
        entry.insert("name".into(), Value::String(url.to_string()));
        entry.insert("href".into(), Value::String(href));
        entry.insert("target".into(), Value::String(target));
        entry.insert(
            "type".into(),
            match file_type {
                Some((_, mime)) => Value::String(mime.to_string()),
                None => Value::Bool(false),
            },
        );
        Some(Value::Object(entry))
    };

    if let Some(url) = theme_json_raw
        .pointer("/styles/background/backgroundImage/url")
        .and_then(Value::as_str)
        && let Some(entry) = resolve_one(url, "styles.background.backgroundImage.url".to_string())
    {
        resolved.push(entry);
    }

    if let Some(blocks) = theme_json_raw
        .pointer("/styles/blocks")
        .and_then(Value::as_object)
        && !blocks.is_empty()
    {
        for (block_name, block_styles) in blocks {
            if let Some(url) = block_styles
                .pointer("/background/backgroundImage/url")
                .and_then(Value::as_str)
                && let Some(entry) = resolve_one(
                    url,
                    format!("styles.blocks.{block_name}.background.backgroundImage.url"),
                )
            {
                resolved.push(entry);
            }
        }
    }

    Value::Array(resolved)
}

/// `WP_Theme_JSON_Resolver::resolve_theme_file_uris( $theme_json )`.
pub fn resolve_theme_file_uris(
    theme_json_raw: &Value,
    theme_uri_base: &str,
    partials: &[Value],
) -> Result<Value, ThemeError> {
    let resolved_urls = get_resolved_theme_uris(theme_json_raw, theme_uri_base);
    let Some(entries) = resolved_urls.as_array() else {
        return Ok(theme_json_raw.clone());
    };
    if entries.is_empty() {
        return Ok(theme_json_raw.clone());
    }
    let mut data = theme_json_raw.clone();
    for entry in entries {
        let Some(target) = entry["target"].as_str() else {
            continue;
        };
        let path: Vec<&str> = target.split('.').collect();
        set(&mut data, &path, entry["href"].clone());
    }
    normalize(data, "theme", constants(), partials)
}

/// `WP_Theme_JSON_Resolver::get_core_data()->get_raw_data()`.
pub fn get_core_data(theme: &'static Bundled) -> Value {
    bundled_data(theme)["core"].clone()
}

/// `WP_Theme_JSON_Resolver::get_block_data()->get_raw_data()`.
pub fn get_block_data(theme: &'static Bundled) -> Value {
    bundled_data(theme)["blocks"].clone()
}

/// `WP_Theme_JSON_Resolver::get_theme_data( [], [ 'with_supports' => $with_supports ] )->get_raw_data()`.
pub fn get_theme_data(theme: &'static Bundled, with_supports: bool) -> Result<Value, ThemeError> {
    if with_supports {
        return Ok(bundled_data(theme)["theme"].clone());
    }
    theme_data_without_supports(theme)
}

/// `WP_Theme_JSON_Resolver::get_merged_data( $origin )->get_raw_data()`.
pub fn get_merged_data_for_origin(
    theme: &'static Bundled,
    origin: &str,
    user: Value,
) -> Result<Value, ThemeError> {
    let c = constants();
    let data = bundled_data(theme);
    let mut result = normalize(json!({"version": 3}), "theme", c, &[])?;
    merge(&mut result, &data["core"], c)?;
    if origin == "default" {
        return Ok(result);
    }
    merge(&mut result, &data["blocks"], c)?;
    if origin == "blocks" {
        return Ok(result);
    }
    merge(&mut result, &data["theme"], c)?;
    if origin == "theme" {
        return Ok(result);
    }
    let user_norm = normalize(
        if user.is_null() {
            json!({"version": 3})
        } else {
            user
        },
        "custom",
        c,
        &partials(theme),
    )?;
    merge(&mut result, &user_norm, c)?;
    Ok(result)
}

/// `WP_Theme_JSON_Resolver::get_fields_to_translate()` (deprecated 5.9.0; returns empty array).
pub fn get_fields_to_translate() -> Value {
    json!([])
}

/// `WP_Theme_JSON_Resolver::translate( $theme_json, $domain )`:
/// identity in the default `en_US` locale (translations are deferred).
pub fn translate(theme_json: Value, _domain: &str) -> Value {
    theme_json
}

/// `WP_Theme_JSON_Resolver::read_json_file( $file_path )`.
pub fn read_json_file(file_path: &std::path::Path) -> Value {
    if file_path.as_os_str().is_empty() {
        return json!([]);
    }
    let Ok(bytes) = std::fs::read(file_path) else {
        return json!([]);
    };
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(v @ (Value::Object(_) | Value::Array(_))) => v,
        _ => json!([]),
    }
}

/// `WP_Theme_JSON_Resolver::recursively_iterate_json( $dir )`:
/// returns all nested `.json` file paths (case-insensitive) under `dir`, sorted.
pub fn recursively_iterate_json(dir: &std::path::Path) -> Vec<String> {
    fn walk(dir: &std::path::Path, out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("json"))
            {
                out.push(path.to_string_lossy().into_owned());
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, &mut out);
    out.sort();
    out
}

/// `WP_Theme_JSON_Resolver::get_file_path_from_theme( $file_name, $template )`.
pub fn get_file_path_from_theme(theme_dir: &std::path::Path, file_name: &str) -> String {
    let candidate = theme_dir.join(file_name);
    if std::fs::File::open(&candidate).is_ok() {
        candidate.to_string_lossy().into_owned()
    } else {
        String::new()
    }
}

/// `WP_Theme_JSON_Resolver::has_same_registered_blocks( $origin )`.
pub fn has_same_registered_blocks(cached_blocks: &[String]) -> bool {
    registry::registration_order().all(|b| cached_blocks.iter().any(|c| c == b.name))
}

/// `WP_Theme_JSON::convert_custom_properties( $value )`.
pub fn convert_custom_properties(input: &str) -> String {
    let prefix = "var:";
    let token_in = '|';
    let token_out = "--";
    if let Some(rest) = input.strip_prefix(prefix) {
        let mut parts: Vec<String> = rest.split(token_in).map(str::to_owned).collect();
        // WordPress 7.2: kebab-case preset reference slugs so they match the
        // generated custom property names.
        if parts.len() == 3
            && parts[0] == "preset"
            && let Ok(kebab) = crate::stylesheet::kebab_case(&parts[2])
        {
            parts[2] = kebab;
        }
        format!("var(--wp--{})", parts.join(token_out))
    } else {
        input.to_owned()
    }
}

/// `WP_Theme_JSON::resolve_custom_css_format( $tree )`.
pub fn resolve_custom_css_format(mut tree: Value) -> Value {
    css_variables(&mut tree);
    tree
}

/// `WP_Theme_JSON::do_opt_in_into_settings( &$context )`.
pub fn do_opt_in_into_settings(context: &mut Value) {
    let c = constants();
    for opt in c["APPEARANCE_TOOLS_OPT_INS"].as_array().unwrap() {
        let path: Vec<&str> = opt
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        if get_opt(context, &path).is_none() {
            set(context, &path, Value::Bool(true));
        }
    }
    if let Some(map) = context.as_object_mut() {
        map.shift_remove("appearanceTools");
    }
}

/// `WP_Theme_JSON::maybe_opt_in_into_settings( $theme_json )`.
pub fn maybe_opt_in_into_settings(mut theme_json: Value) -> Value {
    if theme_json
        .pointer("/settings/appearanceTools")
        .is_some_and(|v| *v == Value::Bool(true))
        && let Some(settings) = theme_json.get_mut("settings")
    {
        do_opt_in_into_settings(settings);
    }
    if let Some(blocks) = theme_json
        .get_mut("settings")
        .and_then(|s| s.get_mut("blocks"))
        .and_then(Value::as_object_mut)
    {
        for block in blocks.values_mut() {
            if block.get("appearanceTools") == Some(&Value::Bool(true)) {
                do_opt_in_into_settings(block);
            }
        }
    }
    theme_json
}

/// `WP_Theme_JSON::unwrap_shared_block_style_variations( $theme_json, $valid_variations )`.
pub fn unwrap_shared_block_style_variations(
    mut theme_json: Value,
    valid_variations: &Value,
) -> Value {
    let Some(variations) = theme_json
        .pointer("/styles/variations")
        .and_then(Value::as_object)
        .filter(|m| !m.is_empty())
        .cloned()
    else {
        return theme_json;
    };
    let Some(valid_map) = valid_variations.as_object().filter(|m| !m.is_empty()) else {
        return theme_json;
    };

    for (block_type, registered_variations) in valid_map {
        let Some(names) = registered_variations.as_array() else {
            continue;
        };
        for name_val in names {
            let Some(variation_name) = name_val.as_str() else {
                continue;
            };
            let top_level_data = variations
                .get(variation_name)
                .cloned()
                .unwrap_or_else(|| json!({}));
            let block_level_data = theme_json
                .get("styles")
                .and_then(|s| s.get("blocks"))
                .and_then(|b| b.get(block_type))
                .and_then(|bt| bt.get("variations"))
                .and_then(|v| v.get(variation_name))
                .cloned()
                .unwrap_or_else(|| json!({}));
            let mut merged = top_level_data;
            if merged.is_array() && merged.as_array().is_some_and(Vec::is_empty) {
                merged = json!({});
            }
            if !(block_level_data.is_array()
                && block_level_data.as_array().is_some_and(Vec::is_empty))
            {
                replace(&mut merged, &block_level_data);
            }
            if !php_empty(&merged) {
                set(
                    &mut theme_json,
                    &["styles", "blocks", block_type, "variations", variation_name],
                    merged,
                );
            }
        }
    }
    if let Some(styles) = theme_json.get_mut("styles").and_then(Value::as_object_mut) {
        styles.shift_remove("variations");
    }
    theme_json
}

/// `WP_Theme_JSON::get_metadata_boolean( $data, $path, $default_value = false )`.
pub fn get_metadata_boolean(data: &Value, path: &Value, default_value: bool) -> Value {
    if let Value::Bool(b) = path {
        return Value::Bool(*b);
    }
    if let Value::Array(segs) = path {
        let keys: Vec<&str> = segs.iter().filter_map(Value::as_str).collect();
        if keys.len() == segs.len()
            && let Some(val) = get_opt(data, &keys)
            && !val.is_null()
        {
            return val.clone();
        }
    }
    Value::Bool(default_value)
}

/// `WP_Theme_JSON::should_override_preset( $theme_json, $path, $override )`.
pub fn should_override_preset(theme_json: &Value, path: &[&str], override_val: &Value) -> Value {
    if let Value::Bool(b) = override_val {
        return Value::Bool(*b);
    }
    if let Value::Array(segs) = override_val {
        let tail: Vec<&str> = segs.iter().filter_map(Value::as_str).collect();
        let mut node_path = path.to_vec();
        node_path.extend_from_slice(&tail);
        if let Some(val) = get_opt(theme_json, &node_path)
            && !val.is_null()
        {
            return Value::Bool(!php_truthy(val));
        }
        let mut root_path = vec!["settings"];
        root_path.extend_from_slice(&tail);
        if let Some(val) = get_opt(theme_json, &root_path)
            && !val.is_null()
        {
            return Value::Bool(!php_truthy(val));
        }
        return Value::Bool(true);
    }
    Value::Null
}

/// `WP_Theme_JSON::get_default_slugs( $data, $node_path )`.
pub fn get_default_slugs(data: &Value, node_path: &[&str]) -> Value {
    let c = constants();
    let mut slugs = json!({});
    for metadata in c["PRESETS_METADATA"].as_array().unwrap() {
        let tail: Vec<&str> = metadata["path"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        let mut path = node_path.to_vec();
        path.extend_from_slice(&tail);
        path.push("default");
        let Some(preset) = get_opt(data, &path).and_then(Value::as_array) else {
            continue;
        };
        let list: Vec<Value> = preset
            .iter()
            .filter_map(|item| item.get("slug").cloned())
            .collect();
        set(&mut slugs, &tail, Value::Array(list));
    }
    if slugs.as_object().is_some_and(|m| m.is_empty()) {
        json!([])
    } else {
        slugs
    }
}

/// `WP_Theme_JSON::get_name_from_defaults( $slug, $base_path )`.
pub fn get_name_from_defaults(
    theme_json: &Value,
    slug: &str,
    base_path: &[&str],
) -> Option<String> {
    let mut path = base_path.to_vec();
    path.push("default");
    let default_content = get_opt(theme_json, &path)?.as_array()?;
    if default_content.is_empty() {
        return None;
    }
    for item in default_content {
        if item.get("slug").and_then(Value::as_str) == Some(slug) {
            return item.get("name").and_then(Value::as_str).map(str::to_owned);
        }
    }
    None
}

/// `WP_Theme_JSON::filter_slugs( $node, $slugs )`.
pub fn filter_slugs(node: &Value, slugs: &[String]) -> Value {
    if slugs.is_empty() {
        return node.clone();
    }
    let Some(items) = node.as_array() else {
        return json!([]);
    };
    let filtered: Vec<Value> = items
        .iter()
        .filter(|value| {
            value
                .get("slug")
                .and_then(Value::as_str)
                .is_some_and(|s| !slugs.iter().any(|blocked| blocked == s))
        })
        .cloned()
        .collect();
    Value::Array(filtered)
}

/// `WP_Theme_JSON::merge( $incoming )` on already-normalized theme.json raw data.
pub fn merge_theme_json(mut base: Value, incoming: &Value) -> Result<Value, ThemeError> {
    merge(&mut base, incoming, constants())?;
    Ok(base)
}

#[cfg(test)]
mod cache_tests {
    use super::*;

    #[test]
    fn spacing_sizes_match_php_vectors() {
        let vectors: Value =
            serde_json::from_str(include_str!("spacing_sizes_vectors.json")).unwrap();
        for case in vectors["cases"].as_array().unwrap() {
            let computed = spacing_sizes(&case["scale"]);
            if case["sizes"].is_string() {
                assert!(computed.is_err(), "{}", case["scale"]);
            } else {
                assert_eq!(computed.unwrap(), case["sizes"], "{}", case["scale"]);
            }
        }
    }

    #[test]
    fn merge_spacing_sizes_orders_slugs_numerically() {
        let base = json!([{"slug":"10"},{"slug":"50","size":"a"},{"slug":"60"}]);
        let incoming = json!([{"slug":"50","size":"b"},{"slug":"5"},{"slug":"x"},{"slug":"2e1"}]);
        let merged = merge_spacing_sizes(base, &incoming).unwrap();
        let slugs: Vec<&str> = merged
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["slug"].as_str().unwrap())
            .collect();
        assert_eq!(slugs, ["x", "5", "10", "2e1", "50", "60"]);
        assert_eq!(merged[4]["size"], "b");
        // Without generated sizes the explicit list keeps its order.
        assert_eq!(merge_spacing_sizes(json!([]), &incoming).unwrap(), incoming);
    }

    #[test]
    fn merged_cache_tracks_edits_deletion_and_rejected_updates() {
        let mut cache = MergedCache::default();
        let resolve_cached = |cache: &mut MergedCache, theme: &'static Bundled, user: Value| {
            let key = (!user.is_null())
                .then(|| serde_json::to_string(&user).expect("theme.json value serializes"));
            cache.resolve_entry(theme, user, key)
        };
        let tt5 = &crate::bundled::TWENTY_TWENTY_FIVE;
        let original = resolve_cached(&mut cache, tt5, Value::Null).unwrap();
        assert_eq!(**original.data(), resolve(Value::Null).unwrap()["merged"]);
        assert!(Arc::ptr_eq(
            &original,
            &resolve_cached(&mut cache, tt5, Value::Null).unwrap()
        ));
        // Cached stylesheet derivatives match uncached computation.
        assert_eq!(
            original.global_base().unwrap(),
            crate::stylesheet::global_base(original.data()).unwrap()
        );
        let uncached_blocks = crate::stylesheet::block_node_styles(original.data()).unwrap();
        let cached_blocks: Vec<(String, String)> = original
            .block_node_styles()
            .unwrap()
            .iter()
            .map(|entry| (entry.name.clone(), entry.css.clone()))
            .collect();
        assert_eq!(cached_blocks, uncached_blocks);
        let BlockStyleCache::Ready { hash, entries } = original.block_style_cache().unwrap() else {
            panic!("expected ready block style cache");
        };
        let expected_hash = wprs_php::functions::md5_hex(
            wprs_php::functions::json_encode_decoded(original.data())
                .unwrap()
                .as_bytes(),
        );
        assert_eq!(hash, &expected_hash);
        assert_eq!(
            entries,
            &crate::stylesheet::block_style_cache_entries(original.data())
                .unwrap()
                .unwrap()
        );

        for color in ["#123456", "#abcdef"] {
            let user = json!({"version": 3, "styles": {"color": {"text": color}}});
            let edited = resolve_cached(&mut cache, tt5, user.clone()).unwrap();
            assert_eq!(**edited.data(), resolve(user.clone()).unwrap()["merged"]);
            assert_eq!(edited.data()["styles"]["color"]["text"], color);
            assert!(Arc::ptr_eq(
                &edited,
                &resolve_cached(&mut cache, tt5, user.clone()).unwrap()
            ));
            assert_ne!(
                edited.global_base().unwrap(),
                original.global_base().unwrap()
            );
            // PHP 8 throws DivisionByZeroError for a "*" scale with increment 0.
            let refused = json!({"version":3,"settings":{"spacing":{"spacingScale":{"steps":3,"mediumStep":1.5,"increment":0,"unit":"rem","operator":"*"}}}});
            assert!(resolve_cached(&mut cache, tt5, refused).is_err());
            // Rejected edits must not replace the last valid cache entry.
            assert!(Arc::ptr_eq(
                &edited,
                &resolve_cached(&mut cache, tt5, user).unwrap()
            ));
        }
        assert_eq!(
            **resolve_cached(&mut cache, tt5, Value::Null).unwrap().data(),
            **original.data()
        );

        let first: Value = serde_json::from_str(
            r##"{"version":3,"settings":{"custom":{"first":"a","second":"b"}}}"##,
        )
        .unwrap();
        let reordered: Value = serde_json::from_str(
            r##"{"version":3,"settings":{"custom":{"second":"b","first":"a"}}}"##,
        )
        .unwrap();
        let first = resolve_cached(&mut cache, tt5, first).unwrap();
        let second = resolve_cached(&mut cache, tt5, reordered.clone()).unwrap();
        assert!(!Arc::ptr_eq(&first, &second));
        assert_eq!(
            serde_json::to_string(&**second.data()).unwrap(),
            serde_json::to_string(&resolve(reordered).unwrap()["merged"]).unwrap()
        );
    }

    #[test]
    fn classic_merged_data_populates_block_style_cache_entries() {
        let merged = resolve_classic(json!({"version": 3}), Value::Null).unwrap();
        let encoded = wprs_php::functions::json_encode_decoded(&merged)
            .expect("classic merged data encodes as canonical PHP JSON");
        assert!(!wprs_php::functions::md5_hex(encoded.as_bytes()).is_empty());
        let entries = crate::stylesheet::block_style_cache_entries(&merged)
            .unwrap()
            .expect("classic block style cache keys encode as canonical PHP JSON");
        assert!(!entries.is_empty());
        assert!(
            entries
                .iter()
                .any(|(_, css)| css.contains(".wp-block-pullquote")),
            "expected core block node CSS in classic cache entries"
        );
    }
}

#[cfg(test)]
mod viewport_tests {
    use super::{migrate, sanitize_viewport_settings, viewport_media_queries};
    use serde_json::json;

    #[test]
    fn sanitizes_like_wp_theme_json() {
        let defaults = json!({"mobile": "480px", "tablet": "782px"});
        assert_eq!(sanitize_viewport_settings(&json!(null)), defaults);
        assert_eq!(
            sanitize_viewport_settings(&json!({"mobile": "40%", "tablet": 700})),
            defaults
        );
        assert_eq!(
            sanitize_viewport_settings(&json!({"tablet": " 50rem\n", "mobile": "calc(1px)"})),
            json!({"tablet": "50rem"})
        );
        assert_eq!(
            sanitize_viewport_settings(&json!({"mobile": "900px", "tablet": "50rem"})),
            json!({"mobile": "900px"})
        );
        assert_eq!(
            sanitize_viewport_settings(&json!({"mobile": ".5em", "tablet": "1.", "x": "1px"})),
            json!({"mobile": ".5em"})
        );
    }

    #[test]
    fn media_queries() {
        let queries =
            viewport_media_queries(&json!({"mobile": "37.5em", "tablet": "1024px"}), true);
        assert_eq!(
            queries,
            vec![
                ("@mobile", "@media (width <= 37.5em)".to_owned()),
                ("@tablet", "@media (37.5em < width <= 1024px)".to_owned()),
                ("@desktop", "@media (width > 1024px)".to_owned()),
            ]
        );
        assert_eq!(
            viewport_media_queries(&json!({"tablet": "50rem"}), false),
            vec![("@tablet", "@media (width <= 50rem)".to_owned())]
        );
    }

    #[test]
    fn schema_migration_matches_wp_theme_json_schema() {
        let v1 = json!({"version":"1","settings":{
            "border":{"customRadius":true,"color":true},
            "spacing":{"customPadding":null,"customMargin":false},
            "typography":{"customLineHeight":true,"lineHeight":false},
            "blocks":{"core/group":{"border":{"customRadius":true}},"core/paragraph":"x"}}});
        let migrated = migrate(v1, "theme").unwrap();
        assert_eq!(
            serde_json::to_string(&migrated).unwrap(),
            r#"{"version":3,"settings":{"border":{"color":true,"radius":true},"spacing":{"customPadding":null,"margin":false},"typography":{"lineHeight":true},"blocks":{"core/group":{"border":{"radius":true}},"core/paragraph":"x"}}}"#
        );
        assert_eq!(
            migrate(json!({"styles":{"color":{"text":"red"}}}), "custom").unwrap(),
            json!({"version":3})
        );
        assert_eq!(
            migrate(json!({"version":4,"a":1}), "custom").unwrap(),
            json!({"version":4,"a":1})
        );
        assert_eq!(
            migrate(json!({"version":true}), "custom").unwrap(),
            json!({"version":3})
        );
        assert_eq!(
            migrate(json!({"version":" 2.0"}), "custom").unwrap(),
            json!({"version":3})
        );
        assert_eq!(
            migrate(json!({"version":"2x"}), "custom").unwrap(),
            json!({"version":"2x"})
        );
    }

    #[test]
    fn resolver_file_and_block_helpers() {
        use super::{
            get_file_path_from_theme, has_same_registered_blocks, read_json_file,
            recursively_iterate_json, registry, translate,
        };
        let dir = std::env::temp_dir().join(format!("wprs_tj_test_{}", std::process::id()));
        let sub = dir.join("nested");
        std::fs::create_dir_all(&sub).unwrap();
        let f1 = dir.join("a.json");
        let f2 = sub.join("b.JSON");
        let f3 = dir.join("ignore.txt");
        std::fs::write(&f1, r#"{"version": 3}"#).unwrap();
        std::fs::write(&f2, r#"{"title": "B"}"#).unwrap();
        std::fs::write(&f3, "not json").unwrap();

        assert_eq!(read_json_file(&f1), json!({"version": 3}));
        assert_eq!(read_json_file(&dir.join("missing.json")), json!([]));
        assert_eq!(read_json_file(&f3), json!([]));

        let found = recursively_iterate_json(&dir);
        assert_eq!(found.len(), 2);
        assert!(found.iter().any(|p| p.ends_with("a.json")));
        assert!(found.iter().any(|p| p.ends_with("b.JSON")));

        assert_eq!(
            get_file_path_from_theme(&dir, "a.json"),
            f1.to_string_lossy().as_ref()
        );
        assert_eq!(get_file_path_from_theme(&dir, "nope.json"), "");

        let all_blocks: Vec<String> = registry::registration_order()
            .map(|b| b.name.to_string())
            .collect();
        assert!(has_same_registered_blocks(&all_blocks));
        assert!(!has_same_registered_blocks(&[]));
        assert_eq!(
            translate(json!({"title": "Hi"}), "default"),
            json!({"title": "Hi"})
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
