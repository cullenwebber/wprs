//! WordPress 7.1.4 block runtime objects and helpers:
//! - `WP_Block_Metadata_Registry` (`class-wp-block-metadata-registry.php`) + `wp_register_block_metadata_collection`
//! - `WP_Block_Supports` (`class-wp-block-supports.php`)
//! - `WP_Block_List` (`class-wp-block-list.php`)
//! - `WP_Block` (`class-wp-block.php`)
//! - `wp_normalize_remote_block_pattern` (`block-patterns.php`)
//! - `_excerpt_render_inner_blocks` (`blocks.php`)

use crate::registries::{
    BlockBindingsRegistry, DoingItWrong, DynamicBlockType, DynamicBlockTypeRegistry,
    get_block_bindings_supported_attributes,
};
use std::path::Path;
use wprs_hooks::{HookContext, apply_filters};
use wprs_html::processor::Processor;
use wprs_html::tag_processor::{AttributeValue, Query, TagProcessor};
use wprs_php::{Key, PhpArray, Value};

fn key(s: &str) -> Key {
    Key::from_bytes(s.as_bytes().to_vec())
}

fn php_empty(v: &Value) -> bool {
    match v {
        Value::Array(a) => a.is_empty(),
        Value::Object { .. } => false,
        other => !other.to_bool(),
    }
}

fn php_array_merge(a: &PhpArray, b: &PhpArray) -> PhpArray {
    let mut out = PhpArray::new();
    let mut next_int = 0i64;
    for (k, v) in a.iter().chain(b.iter()) {
        match k {
            Key::Int(_) => {
                out.insert(Key::Int(next_int), v.clone());
                next_int += 1;
            }
            Key::String(s) => {
                out.insert(Key::String(s.clone()), v.clone());
            }
        }
    }
    out
}

fn wp_normalize_path(path: &str) -> String {
    let mut out = path.replace('\\', "/");
    while out.contains("//") {
        // Preserve leading wrapper or collapse repeated slashes as wp_normalize_path does
        out = out.replace("//", "/");
    }
    out
}

fn esc_html_simple(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#039;"),
            other => out.push(other),
        }
    }
    out
}

// ============================================================================
// 1. WP_Block_Metadata_Registry + wp_register_block_metadata_collection
// ============================================================================

#[derive(Debug, Clone)]
struct MetadataCollection {
    manifest: String,
    metadata: Option<PhpArray>,
}

/// `wp-includes/class-wp-block-metadata-registry.php`
#[derive(Debug, Default, Clone)]
pub struct BlockMetadataRegistry {
    collections: Vec<(String, MetadataCollection)>,
    last_matched_collection: Option<String>,
    default_collection_roots: Option<Vec<String>>,
}

impl BlockMetadataRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// `WP_Block_Metadata_Registry::get_default_collection_roots()`
    pub fn get_default_collection_roots(
        &mut self,
        abspath_wpinc: &str,
        wp_content_dir: &str,
        wpmu_plugin_dir: &str,
        wp_plugin_dir: &str,
        theme_roots: &[String],
    ) -> Vec<String> {
        if let Some(cached) = &self.default_collection_roots {
            return cached.clone();
        }
        let mut roots = vec![
            wp_normalize_path(abspath_wpinc),
            wp_normalize_path(wp_content_dir),
            wp_normalize_path(wpmu_plugin_dir),
            wp_normalize_path(wp_plugin_dir),
        ];
        let content_norm = format!(
            "{}/",
            wp_normalize_path(wp_content_dir).trim_end_matches('/')
        );
        for tr in theme_roots {
            let tr_norm = wp_normalize_path(tr);
            roots.push(format!("{content_norm}{}", tr_norm.trim_start_matches('/')));
        }
        let mut unique = Vec::new();
        for r in roots {
            if !unique.contains(&r) {
                unique.push(r);
            }
        }
        self.default_collection_roots = Some(unique.clone());
        unique
    }

    /// `WP_Block_Metadata_Registry::is_valid_collection_path( $path, $collection_roots )`
    pub fn is_valid_collection_path(path: &str, collection_roots: &[String]) -> bool {
        for allowed_root in collection_roots {
            if allowed_root == path || allowed_root.starts_with(path) {
                return false;
            }
        }
        true
    }

    /// `WP_Block_Metadata_Registry::default_identifier_callback( $path )`
    pub fn default_identifier_callback(path: &str) -> String {
        if path.is_empty() || path == "0" {
            return String::new();
        }
        if path.ends_with("block.json") {
            let trimmed = path.trim_end_matches('/');
            let parent = match trimmed.rfind('/') {
                Some(0) => "/",
                Some(idx) => &trimmed[..idx],
                None => ".",
            };
            let parent_trimmed = parent.trim_end_matches('/');
            return match parent_trimmed.rfind('/') {
                Some(idx) => parent_trimmed[idx + 1..].to_string(),
                None => parent_trimmed.to_string(),
            };
        }
        let trimmed = path.trim_end_matches('/');
        match trimmed.rfind('/') {
            Some(idx) => trimmed[idx + 1..].to_string(),
            None => trimmed.to_string(),
        }
    }

    /// `WP_Block_Metadata_Registry::find_collection_path( $file_or_folder )`
    pub fn find_collection_path(&mut self, file_or_folder: &str) -> Option<String> {
        if file_or_folder.is_empty() || file_or_folder == "0" {
            return None;
        }
        let path = file_or_folder.trim_end_matches('/');
        if let Some(last) = &self.last_matched_collection
            && !last.is_empty()
            && path.starts_with(last.as_str())
        {
            return Some(last.clone());
        }
        for (collection_path, _) in &self.collections {
            if path.starts_with(collection_path.as_str()) {
                self.last_matched_collection = Some(collection_path.clone());
                return Some(collection_path.clone());
            }
        }
        None
    }

    /// `WP_Block_Metadata_Registry::register_collection( $path, $manifest )`
    #[allow(clippy::too_many_arguments)]
    pub fn register_collection<C: HookContext>(
        &mut self,
        ctx: &mut C,
        path: &str,
        manifest: &str,
        default_roots: &[String],
        notices: &mut Vec<DoingItWrong>,
    ) -> bool {
        let norm_path = wp_normalize_path(path).trim_end_matches('/').to_string();

        let mut roots_arr = PhpArray::new();
        for (i, r) in default_roots.iter().enumerate() {
            roots_arr.insert(Key::Int(i as i64), Value::String(r.as_bytes().to_vec()));
        }
        let filtered = apply_filters(
            ctx,
            "wp_allowed_block_metadata_collection_roots",
            Value::Array(roots_arr),
            &[],
        );
        let mut collection_roots = Vec::new();
        if let Value::Array(arr) = filtered {
            for (_, v) in arr.iter() {
                let s = String::from_utf8_lossy(&v.to_string_bytes()).into_owned();
                let nr = wp_normalize_path(&s).trim_end_matches('/').to_string();
                if !collection_roots.contains(&nr) {
                    collection_roots.push(nr);
                }
            }
        }

        if !Self::is_valid_collection_path(&norm_path, &collection_roots) {
            let list = esc_html_simple(&collection_roots.join(", "));
            notices.push(DoingItWrong {
                function: "WP_Block_Metadata_Registry::register_collection".into(),
                message: format!(
                    "Block metadata collections cannot be registered as one of the following directories or their parent directories: {list}"
                ),
                version: "6.7.2".into(),
            });
            return false;
        }

        if !Path::new(manifest).exists() {
            notices.push(DoingItWrong {
                function: "WP_Block_Metadata_Registry::register_collection".into(),
                message: "The specified manifest file does not exist.".into(),
                version: "6.7.0".into(),
            });
            return false;
        }

        let entry = MetadataCollection {
            manifest: manifest.to_string(),
            metadata: None,
        };
        if let Some((_, existing)) = self.collections.iter_mut().find(|(p, _)| *p == norm_path) {
            *existing = entry;
        } else {
            self.collections.push((norm_path, entry));
        }
        true
    }

    /// `WP_Block_Metadata_Registry::get_metadata( $file_or_folder )`
    pub fn get_metadata<F>(&mut self, file_or_folder: &str, mut load_manifest: F) -> Value
    where
        F: FnMut(&str) -> PhpArray,
    {
        let norm = wp_normalize_path(file_or_folder);
        let Some(col_path) = self.find_collection_path(&norm) else {
            return Value::Null;
        };
        let Some((_, col)) = self.collections.iter_mut().find(|(p, _)| *p == col_path) else {
            return Value::Null;
        };
        if col.metadata.is_none() {
            col.metadata = Some(load_manifest(&col.manifest));
        }
        let block_name = Self::default_identifier_callback(&norm);
        col.metadata
            .as_ref()
            .and_then(|m| m.get(&key(&block_name)))
            .cloned()
            .unwrap_or(Value::Null)
    }

    /// `WP_Block_Metadata_Registry::has_metadata( $file_or_folder )`
    pub fn has_metadata<F>(&mut self, file_or_folder: &str, load_manifest: F) -> bool
    where
        F: FnMut(&str) -> PhpArray,
    {
        self.get_metadata(file_or_folder, load_manifest) != Value::Null
    }

    /// `WP_Block_Metadata_Registry::get_collection_block_metadata_files( $path )`
    pub fn get_collection_block_metadata_files<F>(
        &mut self,
        path: &str,
        mut load_manifest: F,
        notices: &mut Vec<DoingItWrong>,
    ) -> Vec<String>
    where
        F: FnMut(&str) -> PhpArray,
    {
        let norm = wp_normalize_path(path).trim_end_matches('/').to_string();
        let Some((_, col)) = self.collections.iter_mut().find(|(p, _)| *p == norm) else {
            notices.push(DoingItWrong {
                function: "WP_Block_Metadata_Registry::get_collection_block_metadata_files".into(),
                message: "No registered block metadata collection was found for the provided path."
                    .into(),
                version: "6.8.0".into(),
            });
            return Vec::new();
        };
        if col.metadata.is_none() {
            col.metadata = Some(load_manifest(&col.manifest));
        }
        let Some(meta) = &col.metadata else {
            return Vec::new();
        };
        meta.iter()
            .map(|(k, _)| {
                let bn = match k {
                    Key::String(s) => String::from_utf8_lossy(s).into_owned(),
                    Key::Int(n) => n.to_string(),
                };
                format!("{norm}/{bn}/block.json")
            })
            .collect()
    }
}

/// `blocks.php::wp_register_block_metadata_collection( $path, $manifest )`
pub fn wp_register_block_metadata_collection<C: HookContext>(
    registry: &mut BlockMetadataRegistry,
    ctx: &mut C,
    path: &str,
    manifest: &str,
    default_roots: &[String],
    notices: &mut Vec<DoingItWrong>,
) {
    registry.register_collection(ctx, path, manifest, default_roots, notices);
}

// ============================================================================
// 2. WP_Block_Supports
// ============================================================================

/// `wp-includes/class-wp-block-supports.php`
#[derive(Debug, Default, Clone)]
pub struct BlockSupports {
    block_supports: Vec<(Vec<u8>, PhpArray)>,
}

impl BlockSupports {
    pub fn new() -> Self {
        Self::default()
    }

    /// `WP_Block_Supports::register( $block_support_name, $block_support_config )`
    pub fn register(&mut self, block_support_name: &[u8], block_support_config: &PhpArray) {
        let mut name_arr = PhpArray::new();
        name_arr.insert(key("name"), Value::String(block_support_name.to_vec()));
        let merged = php_array_merge(block_support_config, &name_arr);
        if let Some((_, existing)) = self
            .block_supports
            .iter_mut()
            .find(|(k, _)| k.as_slice() == block_support_name)
        {
            *existing = merged;
        } else {
            self.block_supports
                .push((block_support_name.to_vec(), merged));
        }
    }

    /// `WP_Block_Supports::init()` -> calls `register_attributes()`.
    pub fn init<F>(&self, block_types: &mut [DynamicBlockType], invoke_register_attr: F)
    where
        F: FnMut(&Value, &mut DynamicBlockType),
    {
        self.register_attributes(block_types, invoke_register_attr);
    }

    /// `WP_Block_Supports::register_attributes()`
    pub fn register_attributes<F>(
        &self,
        block_types: &mut [DynamicBlockType],
        mut invoke_register_attr: F,
    ) where
        F: FnMut(&Value, &mut DynamicBlockType),
    {
        for bt in block_types.iter_mut() {
            let needs_init = bt.props.get(&key("attributes")).is_none_or(php_empty);
            if needs_init {
                bt.props
                    .insert(key("attributes"), Value::Array(PhpArray::new()));
            }
            for (_, config) in &self.block_supports {
                if let Some(cb) = config
                    .get(&key("register_attribute"))
                    .filter(|v| **v != Value::Null)
                {
                    invoke_register_attr(cb, bt);
                }
            }
        }
    }

    /// `WP_Block_Supports::apply_block_supports()`
    pub fn apply_block_supports<V, A>(
        &self,
        block_to_render: Option<&PhpArray>,
        registry: &DynamicBlockTypeRegistry,
        validate: V,
        mut invoke_apply: A,
    ) -> PhpArray
    where
        V: FnMut(&Value, &Value, &[u8]) -> bool,
        A: FnMut(&Value, &DynamicBlockType, &PhpArray) -> Value,
    {
        let Some(block) = block_to_render else {
            return PhpArray::new();
        };
        let block_name = block.get(&key("blockName")).cloned().unwrap_or(Value::Null);
        let Some(block_type) = registry.get_registered(&block_name) else {
            return PhpArray::new();
        };
        let block_attributes = match block.get(&key("attrs")) {
            Some(Value::Array(attrs)) => block_type.prepare_attributes_for_render(attrs, validate),
            _ => PhpArray::new(),
        };
        let mut output = PhpArray::new();
        for (_, config) in &self.block_supports {
            let Some(cb) = config.get(&key("apply")).filter(|v| **v != Value::Null) else {
                continue;
            };
            let new_attrs = invoke_apply(cb, block_type, &block_attributes);
            if let Value::Array(arr) = new_attrs
                && !arr.is_empty()
            {
                for (attr_key, attr_val) in arr.iter() {
                    if !matches!(attr_val, Value::String(_) | Value::Int(_) | Value::Float(_)) {
                        continue;
                    }
                    let val_bytes = attr_val.to_string_bytes();
                    match output.get(attr_key).cloned() {
                        None => {
                            output.insert(attr_key.clone(), Value::String(val_bytes));
                        }
                        Some(Value::String(existing)) if existing.is_empty() => {
                            output.insert(attr_key.clone(), Value::String(val_bytes));
                        }
                        Some(Value::String(mut existing)) => {
                            existing.push(b' ');
                            existing.extend_from_slice(&val_bytes);
                            output.insert(attr_key.clone(), Value::String(existing));
                        }
                        _ => {
                            output.insert(attr_key.clone(), Value::String(val_bytes));
                        }
                    }
                }
            }
        }
        output
    }
}

// ============================================================================
// 3. WP_Block & WP_Block_List
// ============================================================================

/// An entry in `WP_Block_List::$blocks`: either raw parsed block data (lazy)
/// or an already-instantiated `WP_Block`.
#[derive(Debug, Clone, PartialEq)]
pub enum BlockListItem {
    Parsed(PhpArray),
    Instantiated(Box<BlockInstance>),
    Other(Value),
}

/// `wp-includes/class-wp-block-list.php`
#[derive(Debug, Clone, PartialEq)]
pub struct BlockList {
    blocks: Vec<(Key, BlockListItem)>,
    cursor: usize,
    next_int_key: i64,
    pub available_context: PhpArray,
}

impl BlockList {
    /// `WP_Block_List::__construct( $blocks, $available_context = array(), $registry = null )`
    pub fn new(blocks: &PhpArray, available_context: PhpArray) -> Self {
        let mut items = Vec::new();
        let mut next_int_key = 0i64;
        for (k, v) in blocks.iter() {
            if let Key::Int(n) = k
                && *n >= next_int_key
            {
                next_int_key = n + 1;
            }
            let item = match v {
                Value::Array(a) => BlockListItem::Parsed(a.clone()),
                other => BlockListItem::Other(other.clone()),
            };
            items.push((k.clone(), item));
        }
        Self {
            blocks: items,
            cursor: 0,
            next_int_key,
            available_context,
        }
    }

    /// `WP_Block_List::offsetExists( $offset )`
    pub fn offset_exists(&self, offset: &Key) -> bool {
        self.blocks
            .iter()
            .any(|(k, item)| k == offset && !matches!(item, BlockListItem::Other(Value::Null)))
    }

    /// `WP_Block_List::offsetGet( $offset )`
    pub fn offset_get<C, V>(
        &mut self,
        ctx: &mut C,
        offset: &Key,
        registry: &DynamicBlockTypeRegistry,
        validate: &mut V,
    ) -> Option<BlockListItem>
    where
        C: HookContext,
        V: FnMut(&Value, &Value, &[u8]) -> bool,
    {
        let pos = self.blocks.iter().position(|(k, _)| k == offset)?;
        if let BlockListItem::Parsed(parsed) = &self.blocks[pos].1 {
            let inst = BlockInstance::new(
                ctx,
                parsed.clone(),
                self.available_context.clone(),
                registry,
                validate,
            );
            self.blocks[pos].1 = BlockListItem::Instantiated(Box::new(inst));
        }
        Some(self.blocks[pos].1.clone())
    }

    /// `WP_Block_List::offsetSet( $offset, $value )`
    pub fn offset_set(&mut self, offset: Option<Key>, value: BlockListItem) {
        let key = match offset {
            None => {
                let k = Key::Int(self.next_int_key);
                self.next_int_key += 1;
                k
            }
            Some(k) => {
                if let Key::Int(n) = k
                    && n >= self.next_int_key
                {
                    self.next_int_key = n + 1;
                }
                k
            }
        };
        if let Some((_, existing)) = self.blocks.iter_mut().find(|(k, _)| *k == key) {
            *existing = value;
        } else {
            self.blocks.push((key, value));
        }
    }

    /// `WP_Block_List::offsetUnset( $offset )`
    pub fn offset_unset(&mut self, offset: &Key) {
        if let Some(pos) = self.blocks.iter().position(|(k, _)| k == offset) {
            self.blocks.remove(pos);
            if pos < self.cursor {
                self.cursor -= 1;
            }
        }
    }

    /// `WP_Block_List::rewind()`
    pub fn rewind(&mut self) {
        self.cursor = 0;
    }

    /// `WP_Block_List::key()`
    pub fn key(&self) -> Option<Key> {
        self.blocks.get(self.cursor).map(|(k, _)| k.clone())
    }

    /// `WP_Block_List::current()`
    pub fn current<C, V>(
        &mut self,
        ctx: &mut C,
        registry: &DynamicBlockTypeRegistry,
        validate: &mut V,
    ) -> Option<BlockListItem>
    where
        C: HookContext,
        V: FnMut(&Value, &Value, &[u8]) -> bool,
    {
        let k = self.key()?;
        self.offset_get(ctx, &k, registry, validate)
    }

    /// `WP_Block_List::next()`
    pub fn next_item(&mut self) {
        if self.cursor < self.blocks.len() {
            self.cursor += 1;
        }
    }

    /// `WP_Block_List::valid()`
    pub fn valid(&self) -> bool {
        self.cursor < self.blocks.len()
    }

    /// `WP_Block_List::count()`
    pub fn count(&self) -> usize {
        self.blocks.len()
    }
}

/// `wp-includes/class-wp-block.php`
#[derive(Debug, Clone, PartialEq)]
pub struct BlockInstance {
    pub parsed_block: PhpArray,
    pub name: Value,
    pub block_type: Option<DynamicBlockType>,
    pub context: PhpArray,
    pub available_context: PhpArray,
    pub inner_blocks: Option<BlockList>,
    pub inner_html: Vec<u8>,
    pub inner_content: PhpArray,
    /// Lazily initialized `$this->attributes` (set on first `__get('attributes')`).
    pub attributes: Option<PhpArray>,
}

impl BlockInstance {
    /// `WP_Block::__construct( $block, $available_context = array(), $registry = null )`
    pub fn new<C, V>(
        ctx: &mut C,
        block: PhpArray,
        available_context: PhpArray,
        registry: &DynamicBlockTypeRegistry,
        validate: &mut V,
    ) -> Self
    where
        C: HookContext,
        V: FnMut(&Value, &Value, &[u8]) -> bool,
    {
        let name = block.get(&key("blockName")).cloned().unwrap_or(Value::Null);
        let block_type = registry.get_registered(&name).cloned();
        let mut inst = Self {
            parsed_block: block,
            name,
            block_type,
            context: PhpArray::new(),
            available_context,
            inner_blocks: None,
            inner_html: Vec::new(),
            inner_content: PhpArray::new(),
            attributes: None,
        };
        inst.refresh_context_dependents(ctx, validate);
        inst
    }

    /// `WP_Block::refresh_context_dependents()`
    pub fn refresh_context_dependents<C, V>(&mut self, ctx: &mut C, validate: &mut V)
    where
        C: HookContext,
        V: FnMut(&Value, &Value, &[u8]) -> bool,
    {
        self.available_context = php_array_merge(&self.available_context, &self.context);
        if let Some(bt) = &self.block_type {
            let uses_ctx = bt.get_uses_context(ctx);
            if let Value::Array(list) = uses_ctx {
                for (_, ctx_name) in list.iter() {
                    let k = Key::from_bytes(ctx_name.to_string_bytes());
                    if let Some(val) = self.available_context.get(&k).cloned() {
                        self.context.insert(k, val);
                    }
                }
            }
        }
        self.refresh_parsed_block_dependents(validate);
    }

    /// `WP_Block::refresh_parsed_block_dependents()`
    pub fn refresh_parsed_block_dependents<V>(&mut self, validate: &mut V)
    where
        V: FnMut(&Value, &Value, &[u8]) -> bool,
    {
        if let Some(Value::Array(inner_blocks)) =
            self.parsed_block.get(&key("innerBlocks")).cloned()
            && !inner_blocks.is_empty()
        {
            let mut child_context = self.available_context.clone();
            if let Some(bt) = &self.block_type
                && let Some(Value::Array(provides)) =
                    bt.props.get(&key("provides_context")).cloned()
                && !provides.is_empty()
            {
                let attrs = self.get_attributes(validate);
                for (ctx_key, attr_val) in provides.iter() {
                    let attr_k = Key::from_bytes(attr_val.to_string_bytes());
                    if let Some(val) = attrs.get(&attr_k).cloned() {
                        child_context.insert(ctx_key.clone(), val);
                    }
                }
            }
            self.inner_blocks = Some(BlockList::new(&inner_blocks, child_context));
        }

        if let Some(ih) = self.parsed_block.get(&key("innerHTML"))
            && !php_empty(ih)
        {
            self.inner_html = ih.to_string_bytes();
        }

        if let Some(Value::Array(ic)) = self.parsed_block.get(&key("innerContent"))
            && !ic.is_empty()
        {
            self.inner_content = ic.clone();
        }
    }

    /// Lazily initializes and returns `$this->attributes` (used by `__get('attributes')`).
    pub fn get_attributes<V>(&mut self, validate: &mut V) -> PhpArray
    where
        V: FnMut(&Value, &Value, &[u8]) -> bool,
    {
        if let Some(attrs) = &self.attributes {
            return attrs.clone();
        }
        let raw = match self.parsed_block.get(&key("attrs")) {
            Some(Value::Array(a)) => a.clone(),
            _ => PhpArray::new(),
        };
        let prepared = match &self.block_type {
            Some(bt) => bt.prepare_attributes_for_render(&raw, validate),
            None => raw,
        };
        self.attributes = Some(prepared.clone());
        prepared
    }

    /// `WP_Block::__get( $name )`
    pub fn magic_get<V>(&mut self, name: &str, validate: &mut V) -> Value
    where
        V: FnMut(&Value, &Value, &[u8]) -> bool,
    {
        if name == "attributes" {
            return Value::Array(self.get_attributes(validate));
        }
        Value::Null
    }

    /// `WP_Block::process_block_bindings()`
    pub fn process_block_bindings<C, F>(
        &mut self,
        ctx: &mut C,
        bindings_registry: &BlockBindingsRegistry,
        mut invoke_source_cb: F,
    ) -> PhpArray
    where
        C: HookContext,
        F: FnMut(&Value, &PhpArray, &Value, &[u8]) -> Value,
    {
        let mut computed = PhpArray::new();
        let supported_val = get_block_bindings_supported_attributes(ctx, &self.name);
        let Value::Array(supported_arr) = supported_val else {
            return computed;
        };
        if supported_arr.is_empty() {
            return computed;
        }
        let supported: Vec<Vec<u8>> = supported_arr
            .iter()
            .filter_map(|(_, v)| match v {
                Value::String(s) => Some(s.clone()),
                _ => None,
            })
            .collect();

        let metadata = match self.parsed_block.get(&key("attrs")) {
            Some(Value::Array(attrs)) => match attrs.get(&key("metadata")) {
                Some(Value::Array(m)) => m.clone(),
                _ => return computed,
            },
            _ => return computed,
        };
        let mut bindings = match metadata.get(&key("bindings")) {
            Some(Value::Array(b)) if !b.is_empty() => b.clone(),
            _ => return computed,
        };

        let is_pattern_overrides_default = match bindings.get(&key("__default")) {
            Some(Value::Array(def)) => {
                def.get(&key("source")) == Some(&Value::String(b"core/pattern-overrides".to_vec()))
            }
            _ => false,
        };
        if is_pattern_overrides_default {
            let mut updated = PhpArray::new();
            for attr_name in &supported {
                let ak = Key::from_bytes(attr_name.clone());
                let binding = bindings.get(&ak).cloned().unwrap_or_else(|| {
                    let mut po = PhpArray::new();
                    po.insert(
                        key("source"),
                        Value::String(b"core/pattern-overrides".to_vec()),
                    );
                    Value::Array(po)
                });
                updated.insert(ak, binding);
            }
            bindings = updated;
            let mut extra = PhpArray::new();
            extra.insert(key("bindings"), Value::Array(bindings.clone()));
            computed.insert(
                key("metadata"),
                Value::Array(php_array_merge(&metadata, &extra)),
            );
        }

        for (attr_key, block_binding) in bindings.iter() {
            let attr_bytes = match attr_key {
                Key::String(s) => s.clone(),
                Key::Int(n) => n.to_string().into_bytes(),
            };
            if !supported.iter().any(|s| s == &attr_bytes) {
                continue;
            }
            let Value::Array(binding_arr) = block_binding else {
                continue;
            };
            let Some(Value::String(source_name)) = binding_arr.get(&key("source")) else {
                continue;
            };
            let Some(source) = bindings_registry.get_registered(source_name).cloned() else {
                continue;
            };
            if let Value::Array(uses_ctx) = &source.uses_context {
                for (_, ctx_name) in uses_ctx.iter() {
                    let ck = Key::from_bytes(ctx_name.to_string_bytes());
                    if let Some(val) = self.available_context.get(&ck).cloned() {
                        self.context.insert(ck, val);
                    }
                }
            }
            let source_args = match binding_arr.get(&key("args")) {
                Some(Value::Array(a)) if !a.is_empty() => a.clone(),
                _ => PhpArray::new(),
            };
            let block_marker = Value::Array(self.context.clone());
            let source_val = source.get_value(
                ctx,
                &source_args,
                &block_marker,
                &attr_bytes,
                &mut invoke_source_cb,
            );
            if source_val != Value::Null {
                computed.insert(Key::from_bytes(attr_bytes), source_val);
            }
        }
        computed
    }

    /// `WP_Block::get_block_bindings_processor( string $block_content )`
    pub fn get_block_bindings_processor(block_content: &[u8]) -> Option<Processor> {
        Processor::create_fragment(block_content, b"<body>", "UTF-8")
    }

    /// `WP_Block::replace_html( $block_content, $attribute_name, $source_value, $inner_block_offsets = array() )`
    pub fn replace_html<K>(
        &self,
        block_content: &[u8],
        attribute_name: &str,
        source_value: &Value,
        inner_block_offsets: &[usize],
        mut kses_post: K,
    ) -> Vec<u8>
    where
        K: FnMut(&[u8]) -> Vec<u8>,
    {
        let Some(bt) = &self.block_type else {
            return block_content.to_vec();
        };
        let Some(Value::Array(attrs_schema)) = bt.props.get(&key("attributes")) else {
            return block_content.to_vec();
        };
        let Some(Value::Array(attr_def)) = attrs_schema.get(&key(attribute_name)) else {
            return block_content.to_vec();
        };
        let Some(Value::String(source_kind)) = attr_def.get(&key("source")) else {
            return block_content.to_vec();
        };
        match source_kind.as_slice() {
            b"html" | b"rich-text" => {
                let Some(mut reader) = Self::get_block_bindings_processor(block_content) else {
                    return block_content.to_vec();
                };
                let selector_bytes = attr_def
                    .get(&key("selector"))
                    .map_or_else(Vec::new, Value::to_string_bytes);
                let selector_str = String::from_utf8_lossy(&selector_bytes);
                reader.next_tag(None);
                reader.set_bookmark(b"iterate-selectors");
                for selector in selector_str.split(',') {
                    let matches_current = reader
                        .get_tag()
                        .is_some_and(|t| t.eq_ignore_ascii_case(selector.as_bytes()));
                    let q = wprs_html::processor::Query {
                        tag_name: Some(selector.as_bytes().to_vec()),
                        ..wprs_html::processor::Query::default()
                    };
                    if matches_current || reader.next_tag(Some(&q)) {
                        reader.release_bookmark(b"iterate-selectors");
                        let safe = kses_post(&source_value.to_string_bytes());
                        reader.replace_rich_text(&safe, inner_block_offsets);
                        return reader.get_updated_html();
                    } else {
                        reader.seek(b"iterate-selectors");
                    }
                }
                reader.release_bookmark(b"iterate-selectors");
                block_content.to_vec()
            }
            b"attribute" => {
                let selector_bytes = attr_def
                    .get(&key("selector"))
                    .map_or_else(Vec::new, Value::to_string_bytes);
                let attr_name_bytes = attr_def
                    .get(&key("attribute"))
                    .map_or_else(Vec::new, Value::to_string_bytes);
                let mut tp = TagProcessor::new(block_content);
                let q = Query {
                    tag_name: Some(selector_bytes),
                    ..Query::default()
                };
                if !tp.next_tag(Some(&q)) {
                    return block_content.to_vec();
                }
                let val = match source_value {
                    Value::Bool(b) => AttributeValue::Bool(*b),
                    other if attr_name_bytes.eq_ignore_ascii_case(b"srcset") => {
                        AttributeValue::Text(sanitize_srcset_value(&other.to_string_bytes()))
                    }
                    other if is_uri_attribute(&attr_name_bytes) => {
                        AttributeValue::Text(sanitize_uri_value(&other.to_string_bytes()))
                    }
                    other => AttributeValue::Text(other.to_string_bytes()),
                };
                tp.set_attribute(&attr_name_bytes, val);
                tp.get_updated_html()
            }
            _ => block_content.to_vec(),
        }
    }
}

// ============================================================================
// 4. block-patterns.php::wp_normalize_remote_block_pattern & blocks.php::_excerpt_render_inner_blocks
// ============================================================================

/// `block-patterns.php::wp_normalize_remote_block_pattern( $pattern )`
pub fn wp_normalize_remote_block_pattern(pattern: &Value) -> PhpArray {
    let mut out = match pattern {
        Value::Array(a) => a.clone(),
        Value::Null => PhpArray::new(),
        other => {
            let mut a = PhpArray::new();
            a.insert(Key::Int(0), other.clone());
            a
        }
    };
    if let Some(bt) = out.get(&key("block_types")).cloned()
        && bt != Value::Null
    {
        out.insert(key("blockTypes"), bt);
        out.remove(&key("block_types"));
    }
    if let Some(vw) = out.get(&key("viewport_width")).cloned()
        && vw != Value::Null
    {
        out.insert(key("viewportWidth"), vw);
        out.remove(&key("viewport_width"));
    }
    out
}

/// `blocks.php::_excerpt_render_inner_blocks( $parsed_block, $allowed_blocks )`
pub fn excerpt_render_inner_blocks<R>(
    parsed_block: &PhpArray,
    allowed_blocks: &[Vec<u8>],
    render_block: &mut R,
) -> Vec<u8>
where
    R: FnMut(&PhpArray) -> Vec<u8>,
{
    let mut output = Vec::new();
    let Some(Value::Array(inner_blocks)) = parsed_block.get(&key("innerBlocks")) else {
        return output;
    };
    for (_, ib_val) in inner_blocks.iter() {
        let Value::Array(inner_block) = ib_val else {
            continue;
        };
        let hidden = matches!(
            inner_block
                .get(&key("attrs"))
                .and_then(|a| match a {
                    Value::Array(attrs) => attrs.get(&key("metadata")),
                    _ => None,
                })
                .and_then(|m| match m {
                    Value::Array(meta) => meta.get(&key("blockVisibility")),
                    _ => None,
                }),
            Some(Value::Bool(false))
        );
        if hidden {
            continue;
        }
        let is_allowed = matches!(
            inner_block.get(&key("blockName")),
            Some(Value::String(name)) if allowed_blocks.iter().any(|a| a == name)
        );
        if !is_allowed {
            continue;
        }
        let nested_empty = inner_block.get(&key("innerBlocks")).is_none_or(php_empty);
        if nested_empty {
            output.extend_from_slice(&render_block(inner_block));
        } else {
            output.extend_from_slice(&excerpt_render_inner_blocks(
                inner_block,
                allowed_blocks,
                render_block,
            ));
        }
    }
    output
}

fn is_uri_attribute(name: &[u8]) -> bool {
    matches!(
        name.to_ascii_lowercase().as_slice(),
        b"action"
            | b"archive"
            | b"background"
            | b"cite"
            | b"classid"
            | b"codebase"
            | b"data"
            | b"formaction"
            | b"href"
            | b"icon"
            | b"longdesc"
            | b"manifest"
            | b"poster"
            | b"profile"
            | b"src"
            | b"usemap"
            | b"xmlns"
    )
}

fn sanitize_uri_value(raw: &[u8]) -> Vec<u8> {
    let trimmed: Vec<u8> = raw
        .iter()
        .copied()
        .filter(|b| !matches!(b, 0..=0x1f | 0x7f))
        .collect();
    let s = String::from_utf8_lossy(&trimmed);
    let s = s.trim();
    if s.is_empty() {
        return Vec::new();
    }
    if let Some(colon) = s.find(':') {
        let prefix = &s[..colon];
        if !prefix.contains(['/', '?', '#']) {
            let scheme = prefix
                .chars()
                .filter(|c| !c.is_ascii_whitespace())
                .collect::<String>()
                .to_ascii_lowercase();
            let allowed = matches!(
                scheme.as_str(),
                "http"
                    | "https"
                    | "ftp"
                    | "ftps"
                    | "mailto"
                    | "news"
                    | "irc"
                    | "irc6"
                    | "ircs"
                    | "gopher"
                    | "nntp"
                    | "feed"
                    | "telnet"
                    | "mms"
                    | "rtsp"
                    | "sms"
                    | "svn"
                    | "tel"
                    | "fax"
                    | "xmpp"
                    | "webcal"
                    | "urn"
            );
            if !allowed {
                return Vec::new();
            }
        }
    }
    s.as_bytes().to_vec()
}

fn sanitize_srcset_value(raw: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(raw);
    let mut out = Vec::new();
    for candidate in text.split(',') {
        let trimmed = candidate.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(url_part) = parts.next() else {
            continue;
        };
        let safe = sanitize_uri_value(url_part.as_bytes());
        if safe.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.extend_from_slice(b", ");
        }
        out.extend_from_slice(&safe);
        for desc in parts {
            out.push(b' ');
            out.extend_from_slice(desc.as_bytes());
        }
    }
    out
}

#[cfg(test)]
mod uri_tests {
    use super::*;

    #[test]
    fn sanitize_bound_uri_blocks_javascript_and_allows_safe_urls() {
        assert_eq!(sanitize_uri_value(b"javascript:alert(1)"), b"");
        assert_eq!(sanitize_uri_value(b"  JaVa\tScRiPt:alert(1)"), b"");
        assert_eq!(sanitize_uri_value(b"data:text/html,<script>"), b"");
        assert_eq!(
            sanitize_uri_value(b"https://example.com/x"),
            b"https://example.com/x"
        );
        assert_eq!(
            sanitize_uri_value(b"/relative/path?a=1"),
            b"/relative/path?a=1"
        );
        assert_eq!(
            sanitize_srcset_value(b"javascript:alert(1) 1x, https://example.com/img.png 2x"),
            b"https://example.com/img.png 2x"
        );
    }
}
