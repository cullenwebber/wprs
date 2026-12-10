//! blocks.php::render_block/do_blocks and class-wp-block.php::WP_Block::render
//! for static blocks, with the core default render-hook callbacks.
//!
//! Dynamic render callbacks, block bindings values (see `bindings`), the
//! Interactivity API directive processor, and block-support branches that generate styles (layout,
//! typography, position, dimensions, duotone, background, states, presets,
//! viewport visibility, style variations) are not ported. Reaching one is an
//! explicit [`RenderError::Unsupported`], never silently skipped output.
use crate::Block;
use crate::registry::{self, BlockType, block_has_support, should_skip_serialization};
use std::borrow::Cow;
use std::fmt;
use wprs_hooks::{Callback, HookContext, Registry, StateMap, apply_filters};
use wprs_html::tag_processor::TagProcessor;
use wprs_php::{Key, PhpArray, Value};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenderError {
    Unsupported(String),
}
impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(part) => write!(f, "Block rendering is not implemented: {part}"),
        }
    }
}
impl std::error::Error for RenderError {}
fn unsupported<T>(part: impl Into<String>) -> Result<T, RenderError> {
    Err(RenderError::Unsupported(part.into()))
}

/// Request-owned rendering state.
#[derive(Debug, Default)]
pub struct RenderState {
    /// First failure raised inside a hook callback.
    pub error: Option<RenderError>,
    /// wp_enqueue_style() requests from rendered blocks, in order.
    pub enqueued_styles: Vec<String>,
    /// WP_Block::$available_context provided by ancestor blocks
    /// (providesContext), excluding the postId/postType of the global post.
    pub context: PhpArray,
    /// Style handles removed from a block type's style_handles during the
    /// request (render_block_core_query), as (block name, handle).
    pub removed_styles: Vec<(&'static str, String)>,
    /// Names of the blocks that reached the render_block filters, in first
    /// render order (wp_enqueue_block_style() callbacks key on them).
    pub rendered_blocks: Vec<String>,
    /// WP_Block::render's static $root_interactive_block is set: only the
    /// outermost interactive block processes directives.
    pub interactive_root: bool,
    /// Request state owned by one feature module (see [`StateMap`]): add
    /// new block-rendering state there, not as a field here.
    pub features: StateMap,
}

pub trait RenderContext: HookContext {
    fn render_state(&mut self) -> &mut RenderState;
    /// functions.php::wp_unique_id( $prefix ) with the request's counter.
    fn wp_unique_id(&mut self, _prefix: &[u8]) -> Result<Vec<u8>, RenderError> {
        unsupported("wp_unique_id without a request counter")
    }
    fn process_interactivity(
        &mut self,
        _block: &Block,
        _content: &[u8],
    ) -> Result<Option<Vec<u8>>, RenderError> {
        Ok(None)
    }
    /// The `render_block_core/image` filter at priority 15
    /// (block_core_image_render_lightbox), when an image's render callback
    /// registered it. None leaves the content unchanged.
    fn image_lightbox(
        &mut self,
        _block: &Block,
        _content: &[u8],
    ) -> Result<Option<Vec<u8>>, RenderError> {
        Ok(None)
    }
    /// Whether an active compiled-in plugin registered this block bindings source.
    fn plugin_block_bindings_source(&mut self, _name: &[u8]) -> Result<bool, RenderError> {
        Ok(false)
    }
    /// The get_value_callback of a source an active plugin registers
    /// (`plugin_block_bindings_source` returned true for `name`), called with
    /// the binding's args, block context (`postId`/`postType`), and bound attribute.
    fn plugin_block_bindings_value(
        &mut self,
        _name: &[u8],
        _args: &PhpArray,
        _context: &PhpArray,
        _attribute: &str,
    ) -> Result<Option<Value>, RenderError> {
        Ok(None)
    }
    /// Whether the active theme's functions.php registers this block
    /// bindings source (core's four are registered by core).
    fn theme_block_bindings_source(&mut self, _name: &[u8]) -> Result<bool, RenderError> {
        unsupported("block bindings sources of the active theme")
    }
    /// The get_value_callback of a source the active theme registers
    /// (`theme_block_bindings_source` returned true for `name`), called with
    /// the binding's args and the bound attribute. None is a null value.
    fn theme_block_bindings_value(
        &mut self,
        name: &[u8],
        _args: &PhpArray,
        _attribute: &str,
    ) -> Result<Option<Value>, RenderError> {
        unsupported(format!(
            "block bindings: {} values",
            String::from_utf8_lossy(name)
        ))
    }
    /// _block_bindings_post_data_get_value after its field and post ID
    /// checks: the date, modified date or permalink of `post_id`, or None
    /// when the post is not readable or password protected.
    fn post_data_value(
        &mut self,
        _post_id: &Value,
        _field: &[u8],
    ) -> Result<Option<Value>, RenderError> {
        unsupported("block bindings: core/post-data values")
    }
    /// _block_bindings_post_meta_get_value after its key, post ID,
    /// protected and registered-key checks: get_post_meta( $post_id, $key,
    /// true ), or None when the post is not readable or password protected.
    fn post_meta_value(
        &mut self,
        _post_id: &Value,
        _meta_key: &[u8],
    ) -> Result<Option<Value>, RenderError> {
        unsupported("block bindings: core/post-meta values")
    }
    /// _block_bindings_term_data_get_value after its field and identifier
    /// checks: the escaped field of get_term( $term_id, $taxonomy ), or None
    /// when the term is missing or not readable.
    fn term_data_value(
        &mut self,
        _term_id: &Value,
        _taxonomy: &Value,
        _field: &[u8],
    ) -> Result<Option<Value>, RenderError> {
        unsupported("block bindings: core/term-data values")
    }
    /// wp_kses_post( $data ).
    fn kses_post(&mut self, _data: &[u8]) -> Result<Vec<u8>, RenderError> {
        unsupported("wp_kses_post")
    }
    /// WP_HTML_Tag_Processor::set_attribute, with esc_url for URI attributes.
    fn set_html_attribute(
        &mut self,
        _processor: &mut wprs_html::tag_processor::TagProcessor,
        _name: &[u8],
        _value: wprs_html::tag_processor::AttributeValue,
    ) -> Result<bool, RenderError> {
        unsupported("WP_HTML_Tag_Processor::set_attribute with esc_url")
    }
    /// `global $post` (ID, post_type) for the top-level block context.
    fn current_post(&self) -> Option<(i64, Vec<u8>)> {
        None
    }
    /// Whether WP_Duotone::get_all_global_style_block_names() holds the
    /// block. None means the theme integration has not ported this query.
    fn global_duotone_enabled(&mut self, _block_name: &[u8]) -> Result<Option<bool>, RenderError> {
        Ok(None)
    }
    /// WP_Duotone::render_duotone_support for a block with a duotone
    /// attribute or a global-styles duotone preset. Returns `Ok(None)` when
    /// `content` is unchanged (zero-copy no-op).
    fn render_duotone_support(
        &mut self,
        _block: &Value,
        _content: &[u8],
    ) -> Result<Option<Vec<u8>>, RenderError> {
        unsupported("duotone block support")
    }
    /// Theme-aware layout support. Returns `Ok(None)` when `content` is
    /// unchanged (zero-copy no-op).
    fn render_layout_support(
        &mut self,
        _block: &Value,
        _content: &[u8],
    ) -> Result<Option<Vec<u8>>, RenderError> {
        unsupported("layout block support")
    }
    /// wp_render_block_states_support. Returns `Ok(None)` when `content` is
    /// unchanged (zero-copy no-op).
    fn render_states_support(
        &mut self,
        _block: &Value,
        _content: &[u8],
    ) -> Result<Option<Vec<u8>>, RenderError> {
        unsupported("block pseudo-state and responsive styles")
    }
    /// wp_render_block_visibility_support for a non-empty
    /// `metadata.blockVisibility.viewport` array. None keeps it explicit.
    fn render_block_visibility(
        &mut self,
        _viewport: &Value,
        _content: &[u8],
    ) -> Result<Option<Vec<u8>>, RenderError> {
        Ok(None)
    }
    /// navigation.php::block_core_navigation_add_support_classes_to_container
    /// for a non-empty core/navigation block. Returns `Ok(None)` when `content`
    /// is unchanged (zero-copy no-op).
    fn navigation_container_classes(
        &mut self,
        _block: &Value,
        _content: &[u8],
    ) -> Result<Option<Vec<u8>>, RenderError> {
        unsupported("navigation container support classes")
    }
    /// wp_render_block_style_variation_support_styles for a parsed block whose
    /// className names a style variation.
    fn block_style_variation(&mut self, _block: Value) -> Result<Value, RenderError> {
        unsupported("block style variation styles")
    }
    /// wp_render_typography_support for a block with a custom
    /// `style.typography.fontSize`. None keeps the branch explicit.
    fn render_typography_support(
        &mut self,
        _block: &Value,
        _content: &[u8],
    ) -> Result<Option<Vec<u8>>, RenderError> {
        Ok(None)
    }
    /// wp_theme_has_theme_json() for the active theme. The bundled block
    /// themes have one; a classic theme without theme.json does not.
    fn theme_has_theme_json(&mut self) -> bool {
        true
    }
    /// wp_render_background_support once the block has a serialized
    /// background image or gradient. None keeps the branch explicit.
    fn render_background_support(
        &mut self,
        _block: &Value,
        _content: &[u8],
    ) -> Result<Option<Vec<u8>>, RenderError> {
        Ok(None)
    }
    /// wp_render_position_support for a block with a non-empty
    /// `style.position`. None keeps the branch explicit.
    fn render_position_support(
        &mut self,
        _block: &Value,
        _content: &[u8],
    ) -> Result<Option<Vec<u8>>, RenderError> {
        Ok(None)
    }
    /// wp_render_elements_support_styles for a registered block with
    /// non-empty `style.elements`.
    fn elements_support_styles(&mut self, _block: Value) -> Result<Value, RenderError> {
        unsupported("element styles")
    }
    /// wp_render_custom_css_support_styles for a registered block with a
    /// non-blank string `style.css` and customCSS support.
    fn custom_css_support_styles(&mut self, _block: Value) -> Result<Value, RenderError> {
        unsupported("custom CSS block support")
    }
    /// _wp_add_block_level_preset_styles for a block with
    /// `__experimentalSettings` support and non-empty `settings`: the scoped
    /// preset variables and classes, queued with
    /// wp_enqueue_block_support_styles. `class_name` has no leading dot.
    fn block_level_preset_styles(
        &mut self,
        _block: &Value,
        _class_name: &[u8],
    ) -> Result<(), RenderError> {
        unsupported("block-level preset styles")
    }
    /// A registered Rust dynamic callback. None means the callback is unported.
    fn render_dynamic_block(
        &mut self,
        _block: &Block,
        _content: &[u8],
    ) -> Result<Option<Vec<u8>>, RenderError> {
        Ok(None)
    }

    /// Whether an active compiled-in plugin registered a dynamic block for `name`.
    fn has_plugin_dynamic_block(&self, _name: &[u8]) -> bool {
        false
    }

    /// Render a plugin-registered dynamic Gutenberg block.
    fn render_plugin_dynamic_block(
        &mut self,
        _name: &[u8],
        _attrs: &PhpArray,
        _inner_html: &[u8],
    ) -> Option<Vec<u8>> {
        None
    }
}

fn key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}
fn list_with_len(len: usize, values: impl IntoIterator<Item = Value>) -> Value {
    let mut array = PhpArray::with_capacity(len);
    for (i, value) in values.into_iter().enumerate() {
        array.insert(Key::Int(i as i64), value);
    }
    Value::Array(array)
}

/// The PHP parsed-block array.
pub fn block_value(block: &Block) -> Value {
    stacker::maybe_grow(64 * 1024, 2 * 1024 * 1024, || {
        let mut fields = PhpArray::with_capacity(5);
        fields.insert(
            key("blockName"),
            block.name.clone().map_or(Value::Null, Value::String),
        );
        fields.insert(key("attrs"), block.attrs.clone());
        fields.insert(
            key("innerBlocks"),
            list_with_len(
                block.inner_blocks.len(),
                block.inner_blocks.iter().map(block_value),
            ),
        );
        fields.insert(key("innerHTML"), Value::String(block.inner_html.clone()));
        fields.insert(
            key("innerContent"),
            list_with_len(
                block.inner_content.len(),
                block
                    .inner_content
                    .iter()
                    .map(|s| s.clone().map_or(Value::Null, Value::String)),
            ),
        );
        Value::Array(fields)
    })
}

/// Back from a (possibly filtered) parsed-block array.
pub fn block_from_value(value: &Value) -> Result<Block, RenderError> {
    let Value::Array(fields) = value else {
        return unsupported("non-array parsed block from render_block_data");
    };
    let name = match fields.get_bytes(b"blockName") {
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Null) | None => None,
        _ => return unsupported("non-string blockName"),
    };
    let attrs = fields
        .get_bytes(b"attrs")
        .cloned()
        .unwrap_or(Value::Array(PhpArray::new()));
    let mut block = Block::freeform(b"");
    block.name = name;
    block.attrs = attrs;
    block.inner_html = match fields.get_bytes(b"innerHTML") {
        Some(Value::String(s)) => s.clone(),
        _ => Vec::new(),
    };
    block.inner_content = match fields.get_bytes(b"innerContent") {
        Some(Value::Array(list)) => list
            .iter()
            .map(|(_, v)| match v {
                Value::String(s) => Ok(Some(s.clone())),
                Value::Null => Ok(None),
                _ => unsupported("non-string innerContent chunk"),
            })
            .collect::<Result<_, _>>()?,
        _ => Vec::new(),
    };
    block.inner_blocks = match fields.get_bytes(b"innerBlocks") {
        Some(Value::Array(list)) => list
            .iter()
            .map(|(_, v)| block_from_value(v))
            .collect::<Result<_, _>>()?,
        _ => Vec::new(),
    };
    Ok(block)
}

/// Shallow read of `blockName` from a parsed-block `Value` without deserializing
/// `innerBlocks`.
pub fn shallow_block_name(value: &Value) -> Result<Option<&[u8]>, RenderError> {
    let Value::Array(fields) = value else {
        return unsupported("non-array parsed block from render_block_data");
    };
    match fields.get_bytes(b"blockName") {
        Some(Value::String(s)) => Ok(Some(s.as_slice())),
        Some(Value::Null) | None => Ok(None),
        _ => unsupported("non-string blockName"),
    }
}

/// Shallow read of `attrs` from a parsed-block `Value` without deserializing
/// `innerBlocks`.
pub fn shallow_block_attrs(value: &Value) -> Option<&PhpArray> {
    match value {
        Value::Array(fields) => match fields.get_bytes(b"attrs") {
            Some(Value::Array(attrs)) => Some(attrs),
            _ => None,
        },
        _ => None,
    }
}

#[inline]
fn opt_same_arc(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => x.same_arc(y),
        (None, None) => true,
        _ => false,
    }
}

/// Returns true when the five `Block` fields of `filtered` are identical in O(1)
/// to those of `original` (ignoring extra keys such as `parentLayout`).
fn same_block_fields(filtered: &Value, original: &Value) -> bool {
    if filtered.same_arc(original) {
        return true;
    }
    let (Value::Array(fa), Value::Array(fb)) = (filtered, original) else {
        return false;
    };
    opt_same_arc(fa.get_bytes(b"blockName"), fb.get_bytes(b"blockName"))
        && opt_same_arc(fa.get_bytes(b"attrs"), fb.get_bytes(b"attrs"))
        && opt_same_arc(fa.get_bytes(b"innerBlocks"), fb.get_bytes(b"innerBlocks"))
        && opt_same_arc(fa.get_bytes(b"innerHTML"), fb.get_bytes(b"innerHTML"))
        && opt_same_arc(fa.get_bytes(b"innerContent"), fb.get_bytes(b"innerContent"))
}

/// Reconstruct a `Block` from `filtered`, borrowing `original` without copying
/// when the five `Block` fields are unchanged, and reusing `original.inner_blocks`
/// when `innerBlocks` was untouched.
fn block_from_value_or_reuse<'a>(
    filtered: &Value,
    original: &'a Block,
    original_value: &Value,
) -> Result<(Cow<'a, Block>, bool), RenderError> {
    if same_block_fields(filtered, original_value) {
        return Ok((Cow::Borrowed(original), false));
    }
    let Value::Array(fields) = filtered else {
        return unsupported("non-array parsed block from render_block_data");
    };
    let same_inner = matches!(
        original_value,
        Value::Array(orig_fields)
            if opt_same_arc(
                fields.get_bytes(b"innerBlocks"),
                orig_fields.get_bytes(b"innerBlocks"),
            )
    );
    if same_inner {
        let name = match fields.get_bytes(b"blockName") {
            Some(Value::String(s)) => Some(s.clone()),
            Some(Value::Null) | None => None,
            _ => return unsupported("non-string blockName"),
        };
        let attrs = fields
            .get_bytes(b"attrs")
            .cloned()
            .unwrap_or(Value::Array(PhpArray::new()));
        let inner_html = match fields.get_bytes(b"innerHTML") {
            Some(Value::String(s)) => s.clone(),
            _ => Vec::new(),
        };
        let inner_content = match fields.get_bytes(b"innerContent") {
            Some(Value::Array(list)) => list
                .iter()
                .map(|(_, v)| match v {
                    Value::String(s) => Ok(Some(s.clone())),
                    Value::Null => Ok(None),
                    _ => unsupported("non-string innerContent chunk"),
                })
                .collect::<Result<_, _>>()?,
            _ => Vec::new(),
        };
        return Ok((
            Cow::Owned(Block::from_parts(
                name,
                attrs,
                original.inner_blocks.clone(),
                inner_html,
                inner_content,
            )),
            true,
        ));
    }
    Ok((Cow::Owned(block_from_value(filtered)?), true))
}

/// Produce the canonical 5-field parsed-block `Value` for `render_block_context`
/// without recursively rebuilding `innerBlocks` when unchanged.
fn context_block_value(filtered: &Value, original_value: &Value, block: &Block) -> Value {
    if same_block_fields(filtered, original_value) {
        return original_value.clone();
    }
    if let (Value::Array(fields), Value::Array(orig_fields)) = (filtered, original_value)
        && opt_same_arc(
            fields.get_bytes(b"innerBlocks"),
            orig_fields.get_bytes(b"innerBlocks"),
        )
        && opt_same_arc(
            fields.get_bytes(b"innerHTML"),
            orig_fields.get_bytes(b"innerHTML"),
        )
        && opt_same_arc(
            fields.get_bytes(b"innerContent"),
            orig_fields.get_bytes(b"innerContent"),
        )
    {
        let mut copy = PhpArray::with_capacity(5);
        copy.insert(
            key("blockName"),
            block.name.clone().map_or(Value::Null, Value::String),
        );
        copy.insert(key("attrs"), block.attrs.clone());
        copy.insert(
            key("innerBlocks"),
            orig_fields
                .get_bytes(b"innerBlocks")
                .cloned()
                .unwrap_or_else(|| Value::Array(PhpArray::new())),
        );
        copy.insert(
            key("innerHTML"),
            orig_fields
                .get_bytes(b"innerHTML")
                .cloned()
                .unwrap_or_else(|| Value::String(Vec::new())),
        );
        copy.insert(
            key("innerContent"),
            orig_fields
                .get_bytes(b"innerContent")
                .cloned()
                .unwrap_or_else(|| Value::Array(PhpArray::new())),
        );
        return Value::Array(copy);
    }
    block_value(block)
}

fn attr<'a>(block: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let Value::Array(fields) = block else {
        return None;
    };
    let Some(Value::Array(attrs)) = fields.get_bytes(b"attrs") else {
        return None;
    };
    registry::array_get(attrs, path)
}
fn block_name_ref(block: &Value) -> Option<&[u8]> {
    match block {
        Value::Array(fields) => match fields.get_bytes(b"blockName") {
            Some(Value::String(s)) => Some(s.as_slice()),
            _ => None,
        },
        _ => None,
    }
}
fn block_type_of(block: &Value) -> Option<&'static BlockType> {
    block_name_ref(block).and_then(registry::get_registered)
}
/// PHP empty().
fn empty(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => s.is_empty() || s == b"0",
        Some(v) => !v.to_bool(),
    }
}
fn bytes(value: &Value) -> Vec<u8> {
    match value {
        Value::String(s) => s.clone(),
        _ => Vec::new(),
    }
}

fn block_attr<'a>(block: &'a Block, path: &[&str]) -> Option<&'a Value> {
    let Value::Array(attrs) = &block.attrs else {
        return None;
    };
    registry::array_get(attrs, path)
}

fn attrs_class_with_prefix<'a>(block: &'a Block, prefix: &[u8]) -> Option<&'a [u8]> {
    let Some(Value::String(class)) = block_attr(block, &["className"]) else {
        return None;
    };
    if !wprs_php::contains_bytes(class, prefix) {
        return None;
    }
    class
        .split(|c| b" \t\x0c\r\n".contains(c))
        .filter(|t| !t.is_empty())
        .find(|t| t.starts_with(prefix))
}

#[inline]
fn contains_ascii_icase(haystack: &[u8], needle_lower: &[u8]) -> bool {
    wprs_php::contains_ascii_icase(haystack, needle_lower)
}

/// Build a lightweight `Value` holding `blockName`, `attrs`, optional `parentLayout`,
/// and (when `include_inner_content_head` is true and `inner_content.len() > 1`)
/// `innerContent` with its first chunk — avoiding recursive `innerBlocks` cloning
/// for block-support trait methods that never inspect `innerBlocks`.
fn shallow_block_value(
    block: &Block,
    parent_layout: Option<&Value>,
    include_inner_content_head: bool,
) -> Value {
    let mut fields = PhpArray::with_capacity(4);
    fields.insert(
        key("blockName"),
        block.name.clone().map_or(Value::Null, Value::String),
    );
    fields.insert(key("attrs"), block.attrs.clone());
    if let Some(layout) = parent_layout {
        fields.insert(key("parentLayout"), layout.clone());
    }
    if include_inner_content_head && block.inner_content.len() > 1 {
        let mut ic = PhpArray::with_capacity(2);
        ic.insert(
            Key::Int(0),
            block.inner_content[0]
                .clone()
                .map_or(Value::Null, Value::String),
        );
        ic.insert(Key::Int(1), Value::Null);
        fields.insert(key("innerContent"), Value::Array(ic));
    }
    Value::Array(fields)
}

fn add_first_class_owned(content: Vec<u8>, class: &[u8]) -> Vec<u8> {
    let mut tags = TagProcessor::new(content);
    if tags.next_tag(None) {
        tags.add_class(class);
    }
    tags.get_updated_html()
}

fn with_render_block_hook_name<R>(name: Option<&[u8]>, f: impl FnOnce(&str) -> R) -> R {
    const PREFIX: &[u8] = b"render_block_";
    let Some(name_bytes) = name else {
        return f("render_block_");
    };
    if let Ok(name_str) = std::str::from_utf8(name_bytes) {
        let total = PREFIX.len() + name_str.len();
        if total <= 128 {
            let mut buf = [0u8; 128];
            buf[..PREFIX.len()].copy_from_slice(PREFIX);
            buf[PREFIX.len()..total].copy_from_slice(name_str.as_bytes());
            let hook = std::str::from_utf8(&buf[..total]).expect("valid UTF-8");
            return f(hook);
        }
        let hook = format!("render_block_{name_str}");
        return f(&hook);
    }
    let hook = format!("render_block_{}", String::from_utf8_lossy(name_bytes));
    f(&hook)
}

const PRE_RENDER_BLOCK_DEFAULTS: &[(&str, i64)] = &[("_wp_add_block_level_preset_styles", 10)];

const RENDER_BLOCK_DATA_DEFAULTS: &[(&str, i64)] = &[
    ("block_core_gallery_data_id_backcompatibility", 10),
    ("block_core_latest_posts_migrate_categories", 10),
    (
        "block_core_navigation_typographic_presets_backcompatibility",
        10,
    ),
    ("block_core_query_disable_enhanced_pagination", 10),
    ("wp_render_elements_support_styles", 10),
    ("wp_add_parent_layout_to_parsed_block", 10),
    ("wp_render_block_style_variation_support_styles", 10),
    ("wp_render_custom_css_support_styles", 10),
];

const RENDER_BLOCK_CONTEXT_DEFAULTS: &[(&str, i64)] = &[
    ("_block_template_render_without_post_block_context", 10),
    ("block_core_gallery_render_context", 10),
    ("block_core_tabs_provide_context", 10),
];

const RENDER_BLOCK_DEFAULTS: &[(&str, i64)] = &[
    ("wp_render_typography_support", 10),
    ("wp_strip_inline_note_markers", 10),
    ("_wp_add_block_level_presets_class", 10),
    ("wp_render_elements_class_name", 10),
    ("wp_render_layout_support_flag", 10),
    ("wp_render_position_support", 10),
    ("wp_render_dimensions_support", 10),
    ("WP_Duotone::render_duotone_support", 10),
    ("wp_render_background_support", 10),
    ("wp_render_block_style_variation_class_name", 10),
    ("wp_render_block_visibility_support", 10),
    ("wp_render_custom_css_class_name", 10),
    ("wp_render_block_states_support", 10),
    ("block_core_navigation_add_support_classes_to_container", 11),
];

const RENDER_BLOCK_GROUP_DEFAULTS: &[(&str, i64)] = &[("wp_restore_group_inner_container", 10)];
const RENDER_BLOCK_IMAGE_DEFAULTS: &[(&str, i64)] = &[
    ("wp_restore_image_outer_container", 10),
    ("WP_Duotone::restore_image_outer_container", 10),
];
const RENDER_BLOCK_PARAGRAPH_DEFAULTS: &[(&str, i64)] = &[("block_core_paragraph_add_class", 10)];
const RENDER_BLOCK_DETAILS_DEFAULTS: &[(&str, i64)] =
    &[("block_core_details_set_img_fetchpriority_low", 10)];

fn hook_matches_exact<C: RenderContext>(ctx: &mut C, hook: &str, expected: &[(&str, i64)]) -> bool {
    if ctx.hooks().callback_count(hook) != expected.len() {
        return false;
    }
    expected
        .iter()
        .all(|(cb, prio)| ctx.hooks().has(hook, Some(cb), Some(*prio)) == Value::Bool(true))
}

#[derive(Debug, Clone, Copy)]
struct FastHooks {
    all_default: bool,
    group_default: bool,
    image_default: bool,
    paragraph_default: bool,
    details_default: bool,
}

#[derive(Debug, Default)]
struct ActiveFastHooks {
    cached: Option<(u64, FastHooks)>,
}

impl FastHooks {
    fn detect<C: RenderContext>(ctx: &mut C) -> Self {
        let hook_gen = ctx.hooks().mutation_gen();
        if let Some((cached_gen, cached)) = ctx
            .render_state()
            .features
            .get_mut::<ActiveFastHooks>()
            .cached
            && cached_gen == hook_gen
        {
            return cached;
        }
        let detected = if ctx.hooks().observes_filter("all") {
            Self {
                all_default: false,
                group_default: false,
                image_default: false,
                paragraph_default: false,
                details_default: false,
            }
        } else {
            let all_default =
                hook_matches_exact(ctx, "pre_render_block", PRE_RENDER_BLOCK_DEFAULTS)
                    && hook_matches_exact(ctx, "render_block_data", RENDER_BLOCK_DATA_DEFAULTS)
                    && hook_matches_exact(
                        ctx,
                        "render_block_context",
                        RENDER_BLOCK_CONTEXT_DEFAULTS,
                    )
                    && hook_matches_exact(ctx, "render_block", RENDER_BLOCK_DEFAULTS);
            if !all_default {
                Self {
                    all_default: false,
                    group_default: false,
                    image_default: false,
                    paragraph_default: false,
                    details_default: false,
                }
            } else {
                Self {
                    all_default: true,
                    group_default: hook_matches_exact(
                        ctx,
                        "render_block_core/group",
                        RENDER_BLOCK_GROUP_DEFAULTS,
                    ),
                    image_default: hook_matches_exact(
                        ctx,
                        "render_block_core/image",
                        RENDER_BLOCK_IMAGE_DEFAULTS,
                    ),
                    paragraph_default: hook_matches_exact(
                        ctx,
                        "render_block_core/paragraph",
                        RENDER_BLOCK_PARAGRAPH_DEFAULTS,
                    ),
                    details_default: hook_matches_exact(
                        ctx,
                        "render_block_core/details",
                        RENDER_BLOCK_DETAILS_DEFAULTS,
                    ),
                }
            }
        };
        ctx.render_state()
            .features
            .get_mut::<ActiveFastHooks>()
            .cached = Some((hook_gen, detected));
        detected
    }
}

fn with_fast_hooks<C: RenderContext, T>(ctx: &mut C, f: impl FnOnce(&mut C, FastHooks) -> T) -> T {
    let fast = FastHooks::detect(ctx);
    f(ctx, fast)
}

fn next_gallery_uniqid() -> Vec<u8> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros() as u64;
    static LAST_UNIQID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut micros = now;
    loop {
        let prev = LAST_UNIQID.load(std::sync::atomic::Ordering::Relaxed);
        if micros <= prev {
            micros = prev + 1;
        }
        if LAST_UNIQID
            .compare_exchange(
                prev,
                micros,
                std::sync::atomic::Ordering::Relaxed,
                std::sync::atomic::Ordering::Relaxed,
            )
            .is_ok()
        {
            break;
        }
    }
    format!("{:08x}{:05x}", micros / 1_000_000, micros % 1_000_000).into_bytes()
}

/// Checks whether a block `style` value (or any nested `:`/`@` state) contains
/// a non-blank `css` string (WordPress 7.2 `custom-css.php`).
fn style_has_custom_css(style: &Value) -> bool {
    let Value::Array(arr) = style else {
        return false;
    };
    if let Some(Value::String(css)) = arr.get_bytes(b"css")
        && css.iter().any(|c| !b" \t\n\r\0\x0b".contains(c))
    {
        return true;
    }
    arr.iter().any(|(k, v)| {
        matches!(k, Key::String(bytes) if bytes.starts_with(b":") || bytes.starts_with(b"@"))
            && style_has_custom_css(v)
    })
}

fn apply_default_render_block_data<'a, C: RenderContext>(
    ctx: &mut C,
    parsed: &'a Block,
    block_type: Option<&'static BlockType>,
    parent_layout: Option<&Value>,
) -> Result<(Cow<'a, Block>, bool), RenderError> {
    let mut block = Cow::Borrowed(parsed);
    // 1. block_core_gallery_data_id_backcompatibility
    if block.name.as_deref() == Some(b"core/gallery") && !block.inner_blocks.is_empty() {
        let mut updates: Vec<(usize, Vec<u8>)> = Vec::new();
        for (i, child) in block.inner_blocks.iter().enumerate() {
            if child.name.as_deref() != Some(b"core/image")
                || block_attr(child, &["data-id"]).is_some_and(|v| !matches!(v, Value::Null))
            {
                continue;
            }
            let id = match block_attr(child, &["id"]) {
                None | Some(Value::Null) => continue,
                Some(Value::Int(id)) => id.to_string().into_bytes(),
                Some(Value::String(id))
                    if !id.iter().any(|c| b"<>&\"'".contains(c)) && id.is_ascii() =>
                {
                    id.clone()
                }
                Some(_) => return unsupported("gallery image data-id escaping"),
            };
            updates.push((i, id));
        }
        if !updates.is_empty() {
            let owned = block.to_mut();
            for (i, id) in updates {
                match &mut owned.inner_blocks[i].attrs {
                    Value::Array(attrs) => attrs.insert(key("data-id"), Value::String(id)),
                    _ => return unsupported("gallery image without an attrs array"),
                }
            }
        }
    }
    // 2. block_core_latest_posts_migrate_categories
    if block.name.as_deref() == Some(b"core/latest-posts")
        && let Some(Value::String(s)) = block_attr(&block, &["categories"])
        && !s.is_empty()
        && s != b"0"
    {
        let id = Value::String(s.clone()).to_int().unsigned_abs() as i64;
        let mut item = PhpArray::with_capacity(1);
        item.insert(key("id"), Value::Int(id));
        let mut list = PhpArray::with_capacity(1);
        list.insert(Key::Int(0), Value::Array(item));
        if let Value::Array(attrs) = &mut block.to_mut().attrs {
            attrs.insert(key("categories"), Value::Array(list));
        }
    }
    // 3. block_core_navigation_typographic_presets_backcompatibility
    if block.name.as_deref() == Some(b"core/navigation")
        && block_attr(&block, &["style", "typography"]).is_some()
    {
        for (property, prefix) in [
            ("fontStyle", b"var:preset|font-style|".as_slice()),
            ("fontWeight", b"var:preset|font-weight|"),
            ("textDecoration", b"var:preset|text-decoration|"),
            ("textTransform", b"var:preset|text-transform|"),
        ] {
            let value = block_attr(&block, &["style", "typography", property]);
            if empty(value) {
                continue;
            }
            let updated = match value {
                Some(Value::String(v)) => {
                    let stripped = v.strip_prefix(prefix).unwrap_or(v.as_slice());
                    let final_val = if property == "textDecoration" && stripped == b"strikethrough"
                    {
                        b"line-through".as_slice()
                    } else {
                        stripped
                    };
                    (final_val != v.as_slice()).then(|| final_val.to_vec())
                }
                _ => return unsupported("navigation typographic preset migration"),
            };
            if let Some(new_val) = updated
                && let Value::Array(attrs) = &mut block.to_mut().attrs
                && let Some(Value::Array(style)) = attrs.get_mut_bytes(b"style")
                && let Some(Value::Array(typography)) = style.get_mut_bytes(b"typography")
            {
                typography.insert(key(property), Value::String(new_val));
            }
        }
    }
    // 4. block_core_query_disable_enhanced_pagination
    if block.name.as_deref() == Some(b"core/query")
        && matches!(
            block_attr(&block, &["enhancedPagination"]),
            Some(Value::Bool(true))
        )
        && block_attr(&block, &["queryId"]).is_some_and(|v| !matches!(v, Value::Null))
    {
        return unsupported("query enhanced pagination");
    }
    // 5. wp_render_elements_support_styles
    if block_type.is_some() && !empty(block_attr(&block, &["style", "elements"])) {
        let v = shallow_block_value(&block, None, false);
        let updated = ctx.elements_support_styles(v)?;
        if let Value::Array(fields) = updated
            && let Some(new_attrs) = fields.get_bytes(b"attrs")
            && !new_attrs.same_arc(&block.attrs)
        {
            block.to_mut().attrs = new_attrs.clone();
        }
    }
    // 6. wp_add_parent_layout_to_parsed_block is carried as `parent_layout`.
    // 7. wp_render_block_style_variation_support_styles
    if let Some(Value::String(class)) = block_attr(&block, &["className"])
        && wprs_php::contains_bytes(class, b"is-style-")
    {
        let v = shallow_block_value(&block, parent_layout, false);
        let updated = ctx.block_style_variation(v)?;
        if let Value::Array(fields) = updated
            && let Some(new_attrs) = fields.get_bytes(b"attrs")
            && !new_attrs.same_arc(&block.attrs)
        {
            block.to_mut().attrs = new_attrs.clone();
        }
    }
    // 8. wp_render_custom_css_support_styles
    if block_type.is_none_or(|t| t.flags.custom_css)
        && block_attr(&block, &["style"]).is_some_and(style_has_custom_css)
    {
        let mut v = block_value(&block);
        if let Some(layout) = parent_layout
            && let Value::Array(fields) = &mut v
        {
            fields.insert(key("parentLayout"), layout.clone());
        }
        let updated = ctx.custom_css_support_styles(v)?;
        if let Value::Array(fields) = updated
            && let Some(new_attrs) = fields.get_bytes(b"attrs")
            && !new_attrs.same_arc(&block.attrs)
        {
            block.to_mut().attrs = new_attrs.clone();
        }
    }
    let changed = matches!(block, Cow::Owned(_));
    Ok((block, changed))
}

fn apply_default_render_block_context<C: RenderContext>(
    ctx: &mut C,
    block: &Block,
) -> Result<ProvidedContext, RenderError> {
    let mut provided = Vec::new();
    if block.name.as_deref() == Some(b"core/gallery") {
        provided.push((key("galleryId"), Value::String(next_gallery_uniqid())));
    }
    if block.name.as_deref() == Some(b"core/tabs") {
        let tabs_id = match block_attr(block, &["anchor"]) {
            None | Some(Value::Null) => ctx.wp_unique_id(b"tabs_")?,
            Some(Value::String(anchor)) => anchor.clone(),
            Some(_) => return unsupported("non-string tabs anchor"),
        };
        let mut list = PhpArray::new();
        for panels in &block.inner_blocks {
            if panels.name.as_deref() != Some(b"core/tab-panels") {
                continue;
            }
            let mut index = 0;
            for tab in &panels.inner_blocks {
                if tab.name.as_deref() != Some(b"core/tab-panel") {
                    continue;
                }
                let anchor = block_attr(tab, &["anchor"]).filter(|v| v.to_bool());
                let id = match anchor {
                    Some(Value::String(a)) => a.clone(),
                    Some(_) => return unsupported("non-string tab panel anchor"),
                    None if !tabs_id.is_empty() && tabs_id != b"0" => {
                        [tabs_id.as_slice(), format!("-tab-{index}").as_bytes()].concat()
                    }
                    None => format!("tab-{index}").into_bytes(),
                };
                if id.iter().any(|c| b"&<>\"'".contains(c)) {
                    return unsupported("tab ids changed by esc_attr");
                }
                list.insert(Key::Int(index), Value::String(id));
                index += 1;
            }
            break;
        }
        provided.push((key("core/tabs-list"), Value::Array(list)));
        provided.push((key("core/tabs-id"), Value::String(tabs_id)));
    }
    Ok(provided)
}

fn style_has_state_or_viewport(style: &PhpArray) -> bool {
    style.iter().any(|(k, v)| {
        matches!(k, Key::String(bytes) if bytes.starts_with(b":") || bytes.starts_with(b"@"))
            && matches!(v, Value::Array(arr) if !arr.is_empty())
    })
}

fn apply_default_render_block_filters<C: RenderContext>(
    ctx: &mut C,
    block: &Block,
    block_type: Option<&'static BlockType>,
    parent_layout: Option<&Value>,
    mut content: Vec<u8>,
) -> Result<Vec<u8>, RenderError> {
    let supports_layout = block_type.is_some_and(|t| t.flags.layout);
    let mut shallow_cache: Option<Value> = None;
    let shallow_for = |cache: &mut Option<Value>| {
        if cache.is_none() {
            *cache = Some(shallow_block_value(block, parent_layout, supports_layout));
        }
    };

    let attrs_arr = match &block.attrs {
        Value::Array(a) if !a.is_empty() => Some(a),
        _ => None,
    };
    let style_arr = attrs_arr.and_then(|a| match a.get_bytes(b"style") {
        Some(Value::Array(s)) if !s.is_empty() => Some(s),
        _ => None,
    });

    // 1. wp_render_typography_support
    if attrs_arr.is_some_and(|a| !empty(a.get_bytes(b"fitText")))
        || style_arr
            .and_then(|s| registry::array_get(s, &["typography", "fontSize"]))
            .is_some_and(|v| !matches!(v, Value::Null))
    {
        shallow_for(&mut shallow_cache);
        let v = shallow_cache.as_ref().expect("just set");
        if let Some(updated) = ctx.render_typography_support(v, &content)? {
            content = updated;
        } else {
            return unsupported("typography font size support");
        }
    }
    // 2. wp_strip_inline_note_markers
    if wprs_php::contains_bytes(&content, b"wp-note") {
        content = wp_strip_inline_note_markers(content);
    }
    // 3. _wp_add_block_level_presets_class
    if !content.is_empty()
        && content != b"0"
        && block_type.is_some_and(|t| t.flags.experimental_settings)
        && !empty(attrs_arr.and_then(|a| a.get_bytes(b"settings")))
    {
        let mut full = block_value(block);
        if let Some(layout) = parent_layout
            && let Value::Array(fields) = &mut full
        {
            fields.insert(key("parentLayout"), layout.clone());
        }
        let class_name = presets_class_name(&full)?;
        content = add_first_class_owned(content, &class_name);
    }
    // 4. wp_render_elements_class_name
    if attrs_arr.is_some()
        && let Some(class) = attrs_class_with_prefix(block, b"wp-elements-")
    {
        content = add_first_class_owned(content, class);
    }
    // 5. wp_render_layout_support_flag
    let has_child_or_viewport_layout = !supports_layout
        && style_arr.is_some_and(|s| {
            s.get_bytes(b"layout")
                .is_some_and(|v| !matches!(v, Value::Null))
                || s.get_bytes(b"@mobile")
                    .is_some_and(|v| !matches!(v, Value::Null))
                || s.get_bytes(b"@tablet")
                    .is_some_and(|v| !matches!(v, Value::Null))
        });
    if supports_layout || has_child_or_viewport_layout {
        shallow_for(&mut shallow_cache);
        let v = shallow_cache.as_ref().expect("just set");
        if let Some(updated) = ctx.render_layout_support(v, &content)? {
            content = updated;
        }
    }
    // 6. wp_render_position_support
    let has_position_style = style_arr.is_some_and(|s| {
        !empty(s.get_bytes(b"position"))
            || s.iter().any(|(k, v)| {
                matches!(k, Key::String(bytes) if bytes.starts_with(b"@"))
                    && matches!(v, Value::Array(inner) if !empty(inner.get_bytes(b"position")))
            })
    });
    if block_type.is_some_and(|t| t.flags.position) && has_position_style {
        shallow_for(&mut shallow_cache);
        let v = shallow_cache.as_ref().expect("just set");
        if let Some(updated) = ctx.render_position_support(v, &content)? {
            content = updated;
        } else {
            return unsupported("position block support");
        }
    }
    // 7. wp_render_dimensions_support
    if block_type.is_some_and(|t| t.flags.dimensions_aspect_ratio) {
        let has_dim = style_arr
            .and_then(|s| match s.get_bytes(b"dimensions") {
                Some(Value::Array(d)) => Some(d),
                _ => None,
            })
            .is_some_and(|d| {
                d.get_bytes(b"aspectRatio")
                    .is_some_and(|v| !matches!(v, Value::Null))
                    || d.get_bytes(b"minHeight")
                        .is_some_and(|v| !matches!(v, Value::Null))
            })
            || attrs_arr
                .and_then(|a| a.get_bytes(b"minHeight"))
                .is_some_and(|v| !matches!(v, Value::Null));
        if has_dim {
            shallow_for(&mut shallow_cache);
            let v = shallow_cache.as_ref().expect("just set");
            if let Value::String(updated) = dimensions_support(v, content)? {
                content = updated;
            } else {
                content = Vec::new();
            }
        }
    }
    // 8. WP_Duotone::render_duotone_support
    if let Some(name) = block.name.as_deref()
        && block_type.is_some_and(|t| t.flags.duotone)
    {
        let has_attribute = style_arr
            .and_then(|s| registry::array_get(s, &["color", "duotone"]))
            .is_some_and(|v| !matches!(v, Value::Null));
        if has_attribute || ctx.global_duotone_enabled(name)? != Some(false) {
            shallow_for(&mut shallow_cache);
            let v = shallow_cache.as_ref().expect("just set");
            if let Some(updated) = ctx.render_duotone_support(v, &content)? {
                content = updated;
            }
        }
    }
    // 9. wp_render_background_support
    if let Some(t) = block_type
        && (t.flags.background_image || t.flags.background_gradient || t.flags.background_clip)
        && style_arr
            .and_then(|s| s.get_bytes(b"background"))
            .is_some_and(|v| !matches!(v, Value::Null))
    {
        let skip_image = !t.flags.background_image
            || should_skip_serialization(Some(t), "background", Some("backgroundImage"));
        let skip_gradient = !t.flags.background_gradient
            || should_skip_serialization(Some(t), "background", Some("gradient"));
        let skip_clip = !t.flags.background_clip
            || should_skip_serialization(Some(t), "background", Some("backgroundClip"));
        if !(skip_image && skip_gradient && skip_clip) {
            shallow_for(&mut shallow_cache);
            let v = shallow_cache.as_ref().expect("just set");
            if let Some(updated) = ctx.render_background_support(v, &content)? {
                content = updated;
            } else {
                return unsupported("background block support");
            }
        }
    }
    // 10. wp_render_block_style_variation_class_name
    if !content.is_empty()
        && content != b"0"
        && let Some(Value::String(class)) = attrs_arr.and_then(|a| a.get_bytes(b"className"))
        && !class.is_empty()
        && class != b"0"
        && wprs_php::contains_bytes(class, b"is-style-")
    {
        let found = wprs_php::pcre::preg_match(b"/\\bis-style-(\\S+?--\\d+)\\b/", class)
            .map_err(|e| RenderError::Unsupported(format!("{e:?}")))?;
        if let Some(Some((start, end))) = found.and_then(|groups| groups.first().copied()) {
            content = add_first_class_owned(content, &class[start..end]);
        }
    }
    // 11. wp_render_block_visibility_support
    if let Some(t) = block_type
        && let Some(attrs) = attrs_arr
    {
        let visibility = registry::array_get(attrs, &["metadata", "blockVisibility"]);
        if matches!(visibility, Some(Value::Bool(false))) {
            content.clear();
        } else if t.flags.visibility
            && let Some(Value::Array(config)) = visibility
            && !config.is_empty()
            && let Some(viewport @ Value::Array(v)) = registry::array_get(config, &["viewport"])
            && !v.is_empty()
        {
            if let Some(updated) = ctx.render_block_visibility(viewport, &content)? {
                content = updated;
            } else {
                return unsupported("viewport block visibility");
            }
        }
    }
    // 12. wp_render_custom_css_class_name
    if attrs_arr.is_some()
        && let Some(class) = attrs_class_with_prefix(block, b"wp-custom-css-")
    {
        let mut tags = TagProcessor::new(content);
        if tags.next_tag(None) {
            tags.add_class(b"has-custom-css");
            tags.add_class(class);
        }
        content = tags.get_updated_html();
    }
    // 13. wp_render_block_states_support
    if block_type.is_some()
        && !content.is_empty()
        && content != b"0"
        && style_arr.is_some_and(style_has_state_or_viewport)
    {
        shallow_for(&mut shallow_cache);
        let v = shallow_cache.as_ref().expect("just set");
        if let Some(updated) = ctx.render_states_support(v, &content)? {
            content = updated;
        }
    }
    // 14. block_core_navigation_add_support_classes_to_container (priority 11)
    if block.name.as_deref() == Some(b"core/navigation") && !content.is_empty() && content != b"0" {
        let needs_nav_container = wprs_php::contains_bytes(&content, b"wp-states-")
            || !empty(style_arr.and_then(|s| registry::array_get(s, &["@mobile", "layout"])))
            || !empty(style_arr.and_then(|s| registry::array_get(s, &["@tablet", "layout"])));
        if needs_nav_container {
            shallow_for(&mut shallow_cache);
            let v = shallow_cache.as_ref().expect("just set");
            if let Some(updated) = ctx.navigation_container_classes(v, &content)? {
                content = updated;
            }
        }
    }
    Ok(content)
}

fn render_block_fast<C: RenderContext>(
    ctx: &mut C,
    parsed: &Block,
    parent_layout: Option<&Value>,
    fast: FastHooks,
) -> Result<(Vec<u8>, Option<Block>, ProvidedContext), RenderError> {
    let block_type = parsed.name.as_deref().and_then(registry::get_registered);
    // 1. pre_render_block (_wp_add_block_level_preset_styles)
    if block_type.is_some_and(|t| t.flags.experimental_settings)
        && !empty(block_attr(parsed, &["settings"]))
    {
        let val = block_value(parsed);
        let class_name = presets_class_name(&val)?;
        ctx.block_level_preset_styles(&val, &class_name)?;
    }
    // 2. render_block_data
    let (block_cow, changed) =
        apply_default_render_block_data(ctx, parsed, block_type, parent_layout)?;
    // 3. render_block_context
    let provided = apply_default_render_block_context(ctx, &block_cow)?;
    let provided_for_caller = provided.clone();
    let html = with_provided_context(ctx, provided, |ctx| {
        stacker::maybe_grow(64 * 1024, 2 * 1024 * 1024, || {
            render_inner_fast(ctx, &block_cow, parent_layout, true, fast)
        })
    })?;
    let updated_block = changed.then(|| block_cow.into_owned());
    Ok((html, updated_block, provided_for_caller))
}

fn render_children_fast<C: RenderContext>(
    ctx: &mut C,
    block: &Block,
    offsets: &mut Vec<usize>,
    fast: FastHooks,
) -> Result<ChildrenResult, RenderError> {
    let mut content = Vec::with_capacity(block.inner_html.len());
    let mut updated_blocks = Vec::new();
    let mut inner_contexts = Vec::new();
    let mut index = 0;
    let child_parent_layout = block_attr(block, &["layout"]).filter(|v| !matches!(v, Value::Null));
    for chunk in &block.inner_content {
        match chunk {
            Some(text) => content.extend_from_slice(text),
            None => {
                offsets.push(content.len());
                let Some(inner) = block.inner_blocks.get(index) else {
                    return unsupported("innerContent without a matching inner block");
                };
                let (child_html, updated, provided) =
                    render_block_fast(ctx, inner, child_parent_layout, fast)?;
                if let Some(updated) = updated {
                    updated_blocks.push((index, updated));
                }
                if !provided.is_empty() {
                    inner_contexts.push((index, provided));
                }
                content.extend_from_slice(&child_html);
                index += 1;
            }
        }
    }
    Ok((content, updated_blocks, inner_contexts))
}

fn render_inner_fast<C: RenderContext>(
    ctx: &mut C,
    block: &Block,
    parent_layout: Option<&Value>,
    dynamic: bool,
    fast: FastHooks,
) -> Result<Vec<u8>, RenderError> {
    let block_type = block.name.as_deref().and_then(registry::get_registered);
    let interactive = block_type.is_some_and(|t| t.flags.interactive);
    let mut computed = None;
    if let Value::Array(attrs) = &block.attrs
        && registry::array_get(attrs, &["metadata", "bindings"]).is_some()
    {
        let mut context = ctx.render_state().context.clone();
        if let Some((id, post_type)) = ctx.current_post() {
            if context.get_bytes(b"postId").is_none() {
                context.insert(key("postId"), Value::Int(id));
            }
            if context.get_bytes(b"postType").is_none() {
                context.insert(key("postType"), Value::String(post_type));
            }
        }
        computed = Some(crate::bindings::process(ctx, block_type, attrs, &context)?);
        let computed = computed.as_ref().expect("just set");
        if computed.metadata.is_some()
            && dynamic
            && block_type.is_some_and(|t| {
                t.dynamic
                    && !matches!(
                        t.name,
                        "core/paragraph" | "core/heading" | "core/button" | "core/image"
                    )
            })
        {
            return unsupported(
                "block bindings: expanded pattern overrides metadata for dynamic blocks",
            );
        }
    }
    let directives_enabled = if !ctx
        .hooks()
        .observes_filter("interactivity_process_directives")
    {
        ctx.hooks()
            .record_unobserved_filter("interactivity_process_directives");
        true
    } else {
        apply_filters(
            ctx,
            "interactivity_process_directives",
            Value::Bool(true),
            &[],
        )
        .to_bool()
    };
    let root = directives_enabled && interactive && !ctx.render_state().interactive_root;
    if root {
        ctx.render_state().interactive_root = true;
    }
    let result = render_rest_fast(
        ctx,
        block,
        parent_layout,
        dynamic,
        block_type,
        root,
        computed,
        fast,
    );
    if root {
        ctx.render_state().interactive_root = false;
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn render_rest_fast<C: RenderContext>(
    ctx: &mut C,
    block: &Block,
    parent_layout: Option<&Value>,
    dynamic: bool,
    block_type: Option<&'static registry::BlockType>,
    interactive: bool,
    computed: Option<crate::bindings::Computed>,
    fast: FastHooks,
) -> Result<Vec<u8>, RenderError> {
    let saved_context = match block_type {
        Some(t) if !t.provides_context.is_empty() => {
            let mut child = ctx.render_state().context.clone();
            for (name, attribute) in &t.provides_context {
                let given = match &block.attrs {
                    Value::Array(attrs) => attrs.get_bytes(attribute.as_bytes()).cloned(),
                    _ => None,
                };
                if let Some(value) = given.or_else(|| {
                    t.attribute_defaults
                        .get_bytes(attribute.as_bytes())
                        .cloned()
                }) {
                    child.insert(key(name), value);
                }
            }
            Some(std::mem::replace(&mut ctx.render_state().context, child))
        }
        _ => None,
    };
    let before = ctx.render_state().enqueued_styles.len();
    let skip_inner = dynamic
        && block_type.is_some_and(|t| {
            t.dynamic
                && matches!(
                    t.name,
                    "core/post-template"
                        | "core/comment-template"
                        | "core/comments"
                        | "core/post-comments"
                )
        });
    let mut offsets = Vec::new();
    let (children, updated_blocks, inner_contexts) = if skip_inner {
        (Ok(Vec::new()), Vec::new(), Vec::new())
    } else {
        match render_children_fast(ctx, block, &mut offsets, fast) {
            Ok((html, updated, contexts)) => (Ok(html), updated, contexts),
            Err(error) => (Err(error), Vec::new(), Vec::new()),
        }
    };
    if let Some(saved) = saved_context {
        ctx.render_state().context = saved;
    }
    let mut content = children?;
    let mut callback_block = None;
    if let Some(computed) = computed.as_ref().filter(|c| !c.is_empty()) {
        let mut merged = match &block.attrs {
            Value::Array(attrs) => attrs.clone(),
            _ => PhpArray::new(),
        };
        if let Some(metadata) = &computed.metadata {
            merged.insert(key("metadata"), metadata.clone());
        }
        for (attribute, value) in &computed.values {
            merged.insert(key(attribute), value.clone());
        }
        let mut bound = block.clone();
        bound.attrs = Value::Array(merged);
        callback_block = Some(bound);
    }
    if !updated_blocks.is_empty() {
        let bound = callback_block.get_or_insert_with(|| block.clone());
        for (index, updated) in updated_blocks {
            if let Some(slot) = bound.inner_blocks.get_mut(index) {
                *slot = updated;
            }
        }
    }
    if let Some(t) = block_type
        && let Some(computed) = computed.as_ref().filter(|c| !c.is_empty())
        && !content.is_empty()
    {
        for (attribute, source_value) in &computed.values {
            let updated =
                crate::bindings::replace_html(ctx, t, &content, attribute, source_value, &offsets)?;
            if updated != content {
                offsets.clear();
            }
            content = updated;
        }
    }
    let mut ran_dynamic = false;
    if dynamic
        && let Some(t) = block_type
        && t.dynamic
    {
        ran_dynamic = true;
        let callback_block = callback_block.as_ref().unwrap_or(block);
        ctx.render_state()
            .features
            .get_mut::<InnerContextStack>()
            .0
            .push(inner_contexts);
        let rendered = ctx.render_dynamic_block(callback_block, &content);
        ctx.render_state()
            .features
            .get_mut::<InnerContextStack>()
            .0
            .pop();
        content = rendered?.ok_or_else(|| {
            RenderError::Unsupported(format!("dynamic render callback for {}", t.name))
        })?;
    } else if dynamic
        && block_type.is_none()
        && let Some(name) = block.name.as_deref()
        && ctx.has_plugin_dynamic_block(name)
    {
        ran_dynamic = true;
        let callback_block = callback_block.as_ref().unwrap_or(block);
        let attrs = match &callback_block.attrs {
            Value::Array(arr) => arr.clone(),
            _ => PhpArray::new(),
        };
        if let Some(rendered) = ctx.render_plugin_dynamic_block(name, &attrs, &content) {
            content = rendered;
        }
    }
    if let Some(t) = block_type {
        for handle in &t.style_handles {
            let removed = ctx
                .render_state()
                .removed_styles
                .iter()
                .any(|(name, h)| *name == t.name && h == handle);
            if !removed && !ctx.render_state().enqueued_styles.contains(handle) {
                ctx.render_state().enqueued_styles.push(handle.clone());
            }
        }
    }
    if let Some(name) = block.name.as_deref() {
        let already = ctx
            .render_state()
            .rendered_blocks
            .iter()
            .any(|b| b.as_bytes() == name);
        if !already {
            ctx.render_state()
                .rendered_blocks
                .push(String::from_utf8_lossy(name).into_owned());
        }
    }
    // Check that dynamic callback did not alter `render_block` / `all` hooks.
    let render_hooks_intact = !ran_dynamic
        || (!ctx.hooks().observes_filter("all")
            && ctx.hooks().callback_count("render_block") == RENDER_BLOCK_DEFAULTS.len());
    if render_hooks_intact {
        content =
            apply_default_render_block_filters(ctx, block, block_type, parent_layout, content)?;
        // Per-block `render_block_<name>` fast path.
        let handled = match block.name.as_deref() {
            Some(b"core/group") if fast.group_default && ctx.theme_has_theme_json() => true,
            Some(b"core/image") if fast.image_default && ctx.theme_has_theme_json() => true,
            Some(b"core/paragraph") if fast.paragraph_default => {
                if !content.is_empty() && content != b"0" {
                    let ws = content
                        .iter()
                        .position(|&b| !b.is_ascii_whitespace())
                        .unwrap_or(content.len());
                    if content[ws..].starts_with(b"<p>") {
                        let mut out = Vec::with_capacity(content.len() + 27);
                        out.extend_from_slice(&content[..ws]);
                        out.extend_from_slice(b"<p class=\"wp-block-paragraph\">");
                        out.extend_from_slice(&content[ws + 3..]);
                        content = out;
                    } else {
                        let mut processor = TagProcessor::new(content);
                        let query = wprs_html::tag_processor::Query {
                            tag_name: Some(b"p".to_vec()),
                            ..Default::default()
                        };
                        if processor.next_tag(Some(&query)) {
                            processor.add_class(b"wp-block-paragraph");
                        }
                        content = processor.get_updated_html();
                    }
                }
                true
            }
            Some(b"core/details") if fast.details_default => {
                if !block_attr(block, &["showContent"]).is_some_and(Value::to_bool) {
                    let mut tags = TagProcessor::new(content);
                    let query = wprs_html::tag_processor::Query {
                        tag_name: Some(b"IMG".to_vec()),
                        ..Default::default()
                    };
                    while tags.next_tag(Some(&query)) {
                        tags.set_attribute(
                            b"fetchpriority",
                            wprs_html::tag_processor::AttributeValue::Text(b"low".to_vec()),
                        );
                    }
                    content = tags.get_updated_html();
                }
                true
            }
            _ => false,
        };
        if !handled {
            content = with_render_block_hook_name(block.name.as_deref(), |hook| {
                if !ctx.hooks().observes_filter(hook) {
                    ctx.hooks().record_unobserved_filter(hook);
                    Ok(content)
                } else {
                    let mut val = block_value(block);
                    if let Some(layout) = parent_layout
                        && let Value::Array(fields) = &mut val
                    {
                        fields.insert(key("parentLayout"), layout.clone());
                    }
                    let wp_block = Value::Object {
                        class: "WP_Block".into(),
                        properties: {
                            let mut p = PhpArray::with_capacity(1);
                            p.insert(
                                key("name"),
                                block.name.clone().map_or(Value::Null, Value::String),
                            );
                            p
                        },
                    };
                    let out = apply_filters(ctx, hook, Value::String(content), &[val, wp_block]);
                    take_error(ctx)?;
                    match out {
                        Value::String(s) => Ok(s),
                        Value::Null | Value::Bool(false) => Ok(Vec::new()),
                        _ => unsupported("non-string render_block result"),
                    }
                }
            })?;
        }
    } else {
        let mut val = block_value(block);
        if let Some(layout) = parent_layout
            && let Value::Array(fields) = &mut val
        {
            fields.insert(key("parentLayout"), layout.clone());
        }
        let wp_block = Value::Object {
            class: "WP_Block".into(),
            properties: {
                let mut p = PhpArray::with_capacity(1);
                p.insert(
                    key("name"),
                    block.name.clone().map_or(Value::Null, Value::String),
                );
                p
            },
        };
        let out = apply_filters(
            ctx,
            "render_block",
            Value::String(content),
            &[val.clone(), wp_block.clone()],
        );
        take_error(ctx)?;
        let out = with_render_block_hook_name(block.name.as_deref(), |hook| {
            apply_filters(ctx, hook, out, &[val, wp_block])
        });
        take_error(ctx)?;
        content = match out {
            Value::String(s) => s,
            Value::Null | Value::Bool(false) => Vec::new(),
            _ => return unsupported("non-string render_block result"),
        };
    }

    if block.name.as_deref() == Some(b"core/image")
        && let Some(lightbox) = ctx.image_lightbox(block, &content)?
    {
        content = lightbox;
    }
    let state = ctx.render_state();
    if state.enqueued_styles.len() > before && content.iter().all(|c| b" \t\n\r\0\x0b".contains(c))
    {
        let dequeue = if !ctx
            .hooks()
            .observes_filter("enqueue_empty_block_content_assets")
        {
            ctx.hooks()
                .record_unobserved_filter("enqueue_empty_block_content_assets");
            true
        } else {
            let block_name = block
                .name
                .as_deref()
                .map(|n| Value::String(n.to_vec()))
                .unwrap_or(Value::Null);
            !apply_filters(
                ctx,
                "enqueue_empty_block_content_assets",
                Value::Bool(false),
                &[block_name],
            )
            .to_bool()
        };
        if dequeue {
            ctx.render_state().enqueued_styles.truncate(before);
        }
    }
    if interactive && contains_ascii_icase(&content, b"data-wp-") {
        let mut tags = TagProcessor::new(content.as_slice());
        let mut directives = false;
        while tags.next_tag(None) {
            if tags
                .get_attribute_names_with_prefix(b"data-wp-")
                .is_some_and(|attributes| !attributes.is_empty())
            {
                directives = true;
                break;
            }
        }
        if directives {
            content = ctx.process_interactivity(block, &content)?.ok_or_else(|| {
                RenderError::Unsupported(format!(
                    "Interactivity API directives ({})",
                    String::from_utf8_lossy(block.name.as_deref().unwrap_or_default())
                ))
            })?;
        }
    }
    Ok(content)
}

/// blocks.php::render_block.
pub fn render_block<C: RenderContext>(ctx: &mut C, parsed: &Block) -> Result<Vec<u8>, RenderError> {
    with_fast_hooks(ctx, |ctx, fast| {
        if fast.all_default {
            return render_block_fast(ctx, parsed, None, fast).map(|(html, _, _)| html);
        }
        render_block_slow(ctx, parsed)
    })
}

fn render_block_slow<C: RenderContext>(
    ctx: &mut C,
    parsed: &Block,
) -> Result<Vec<u8>, RenderError> {
    let value = block_value(parsed);
    let pre = apply_filters(
        ctx,
        "pre_render_block",
        Value::Null,
        &[value.clone(), Value::Null],
    );
    take_error(ctx)?;
    if !matches!(pre, Value::Null) {
        return Ok(bytes(&pre));
    }
    let filtered = apply_filters(
        ctx,
        "render_block_data",
        value.clone(),
        &[value.clone(), Value::Null],
    );
    take_error(ctx)?;
    let (parsed, _) = block_from_value_or_reuse(&filtered, parsed, &value)?;
    let mut context = PhpArray::with_capacity(2);
    if let Some((id, post_type)) = ctx.current_post() {
        context.insert(key("postId"), Value::Int(id));
        context.insert(key("postType"), Value::String(post_type));
    }
    let ctx_block = context_block_value(&filtered, &value, &parsed);
    let context = apply_filters(
        ctx,
        "render_block_context",
        Value::Array(context),
        &[ctx_block, Value::Null],
    );
    take_error(ctx)?;
    let Value::Array(context) = context else {
        return unsupported("block context providers");
    };
    let provided = provided_context(&context, &[b"postId", b"postType"])?;
    with_provided_context(ctx, provided, |ctx| {
        render_with_value(ctx, &parsed, filtered)
    })
}

/// Context keys a render_block_context callback added beyond `ignored`. Only
/// block_core_tabs_provide_context's keys are ported.
fn provided_context(
    context: &PhpArray,
    ignored: &[&[u8]],
) -> Result<Vec<(Key, Value)>, RenderError> {
    let mut provided = Vec::new();
    for (name, value) in context.iter() {
        match name {
            Key::String(n) if ignored.contains(&n.as_slice()) => {}
            Key::String(n)
                if n == b"core/tabs-list" || n == b"core/tabs-id" || n == b"galleryId" =>
            {
                provided.push((name.clone(), value.clone()));
            }
            _ => return unsupported("block context providers"),
        }
    }
    Ok(provided)
}

/// Renders with the filtered context visible to the block itself.
fn with_provided_context<C: RenderContext>(
    ctx: &mut C,
    provided: Vec<(Key, Value)>,
    render: impl FnOnce(&mut C) -> Result<Vec<u8>, RenderError>,
) -> Result<Vec<u8>, RenderError> {
    if provided.is_empty() {
        return render(ctx);
    }
    let saved = ctx.render_state().context.clone();
    for (name, value) in provided {
        ctx.render_state().context.insert(name, value);
    }
    let result = render(ctx);
    ctx.render_state().context = saved;
    result
}

fn take_error<C: RenderContext>(ctx: &mut C) -> Result<(), RenderError> {
    match ctx.render_state().error.take() {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

type ProvidedContext = Vec<(Key, Value)>;
type InnerContexts = Vec<(usize, ProvidedContext)>;

/// Per-parent stack of inner-block `render_block_context` additions captured
/// during `render_children`, so a dynamic block callback that re-renders
/// `$block->inner_blocks` (such as `core/widget-group`) preserves each inner
/// block's filtered context without re-running `render_block_context`.
#[derive(Debug, Default)]
struct InnerContextStack(Vec<InnerContexts>);

/// WP_Block::render with the default `dynamic => true` option.
pub fn render<C: RenderContext>(ctx: &mut C, block: &Block) -> Result<Vec<u8>, RenderError> {
    with_fast_hooks(ctx, |ctx, fast| {
        if fast.all_default {
            return stacker::maybe_grow(64 * 1024, 2 * 1024 * 1024, || {
                render_inner_fast(ctx, block, None, true, fast)
            });
        }
        render_with_value(ctx, block, block_value(block))
    })
}

/// Re-renders an inner block from a dynamic block's `render_callback` (e.g.
/// `foreach ( $block->inner_blocks as $inner_block ) { $inner_block->render(); }`),
/// preserving any context added for that child by `render_block_context` on the
/// parent's first pass.
pub fn render_inner_block<C: RenderContext>(
    ctx: &mut C,
    index: usize,
    block: &Block,
) -> Result<Vec<u8>, RenderError> {
    let provided = ctx
        .render_state()
        .features
        .get_mut::<InnerContextStack>()
        .0
        .last()
        .and_then(|frame| {
            frame
                .iter()
                .find(|(i, _)| *i == index)
                .map(|(_, ctxs)| ctxs.clone())
        })
        .unwrap_or_default();
    with_provided_context(ctx, provided, |ctx| render(ctx, block))
}

/// WP_Block::render( array( 'dynamic' => false ) ): inner blocks render
/// (even for skip_inner_blocks types) and the render callback is not called;
/// style enqueueing and the render_block filters still run.
pub fn render_static<C: RenderContext>(ctx: &mut C, block: &Block) -> Result<Vec<u8>, RenderError> {
    with_fast_hooks(ctx, |ctx, fast| {
        if fast.all_default {
            return stacker::maybe_grow(64 * 1024, 2 * 1024 * 1024, || {
                render_inner_fast(ctx, block, None, false, fast)
            });
        }
        let value = block_value(block);
        stacker::maybe_grow(64 * 1024, 2 * 1024 * 1024, || {
            render_inner(ctx, block, value, false)
        })
    })
}

fn render_with_value<C: RenderContext>(
    ctx: &mut C,
    block: &Block,
    value: Value,
) -> Result<Vec<u8>, RenderError> {
    stacker::maybe_grow(64 * 1024, 2 * 1024 * 1024, || {
        render_inner(ctx, block, value, true)
    })
}

type ChildrenResult = (Vec<u8>, Vec<(usize, Block)>, InnerContexts);

/// The inner-block loop of WP_Block::render.
/// Renders the inner content; `offsets` receives the byte offset in it at
/// which each inner block's output begins ($inner_block_offsets). Also returns
/// inner blocks modified by `render_block_data` and context additions from
/// `render_block_context` so `$this->inner_blocks` mutations persist into
/// `render_callback`.
fn render_children<C: RenderContext>(
    ctx: &mut C,
    block: &Block,
    value: &Value,
    offsets: &mut Vec<usize>,
) -> Result<ChildrenResult, RenderError> {
    let mut content = Vec::with_capacity(block.inner_html.len());
    let mut updated_blocks = Vec::new();
    let mut inner_contexts = Vec::new();
    let mut index = 0;
    let value_inner_blocks = match value {
        Value::Array(fields) => match fields.get_bytes(b"innerBlocks") {
            Some(Value::Array(arr)) => Some(arr),
            _ => None,
        },
        _ => None,
    };
    let mut parent_cache: Option<Value> = None;
    for chunk in &block.inner_content {
        match chunk {
            Some(text) => content.extend_from_slice(text),
            None => {
                offsets.push(content.len());
                let Some(inner) = block.inner_blocks.get(index) else {
                    return unsupported("innerContent without a matching inner block");
                };
                let inner_value = value_inner_blocks
                    .and_then(|arr| arr.get(&Key::Int(index as i64)))
                    .cloned()
                    .unwrap_or_else(|| block_value(inner));
                let parent = parent_cache.get_or_insert_with(|| Value::Object {
                    class: "WP_Block".into(),
                    properties: {
                        let mut p = PhpArray::with_capacity(2);
                        p.insert(
                            key("name"),
                            block.name.clone().map_or(Value::Null, Value::String),
                        );
                        p.insert(key("parsed_block"), value.clone());
                        p
                    },
                });
                let pre = apply_filters(
                    ctx,
                    "pre_render_block",
                    Value::Null,
                    &[inner_value.clone(), parent.clone()],
                );
                take_error(ctx)?;
                if !matches!(pre, Value::Null) {
                    content.extend_from_slice(&bytes(&pre));
                } else {
                    let filtered = apply_filters(
                        ctx,
                        "render_block_data",
                        inner_value.clone(),
                        &[inner_value.clone(), parent.clone()],
                    );
                    take_error(ctx)?;
                    let (inner_cow, changed) =
                        block_from_value_or_reuse(&filtered, inner, &inner_value)?;
                    if changed {
                        updated_blocks.push((index, inner_cow.as_ref().clone()));
                    }
                    let ctx_block = context_block_value(&filtered, &inner_value, &inner_cow);
                    let context = apply_filters(
                        ctx,
                        "render_block_context",
                        Value::Array(PhpArray::new()),
                        &[ctx_block, parent.clone()],
                    );
                    take_error(ctx)?;
                    let Value::Array(context) = context else {
                        return unsupported("block context providers");
                    };
                    let provided = provided_context(&context, &[])?;
                    if !provided.is_empty() {
                        inner_contexts.push((index, provided.clone()));
                    }
                    content.extend(with_provided_context(ctx, provided, |ctx| {
                        render_with_value(ctx, &inner_cow, filtered)
                    })?);
                }
                index += 1;
            }
        }
    }
    Ok((content, updated_blocks, inner_contexts))
}

fn render_inner<C: RenderContext>(
    ctx: &mut C,
    block: &Block,
    value: Value,
    dynamic: bool,
) -> Result<Vec<u8>, RenderError> {
    let block_type = block.name.as_deref().and_then(registry::get_registered);
    let interactive = block_type.is_some_and(|t| t.flags.interactive);
    let mut computed = None;
    if let Some(Value::Array(attrs)) = match &value {
        Value::Array(fields) => fields.get_bytes(b"attrs"),
        _ => None,
    } && registry::array_get(attrs, &["metadata", "bindings"]).is_some()
    {
        // WP_Block::$available_context: ancestors' provided context over
        // the global post's postId/postType.
        let mut context = ctx.render_state().context.clone();
        if let Some((id, post_type)) = ctx.current_post() {
            if context.get_bytes(b"postId").is_none() {
                context.insert(key("postId"), Value::Int(id));
            }
            if context.get_bytes(b"postType").is_none() {
                context.insert(key("postType"), Value::String(post_type));
            }
        }
        computed = Some(crate::bindings::process(ctx, block_type, attrs, &context)?);
        let computed = computed.as_ref().expect("just set");
        // The expanded metadata only reaches $this->attributes, which a
        // static block's markup never reads; of the dynamic blocks, the
        // core/paragraph, core/heading and core/button callbacks read no
        // bindings and render_block_core_image reads the expanded `id`
        // binding.
        if computed.metadata.is_some()
            && dynamic
            && block_type.is_some_and(|t| {
                t.dynamic
                    && !matches!(
                        t.name,
                        "core/paragraph" | "core/heading" | "core/button" | "core/image"
                    )
            })
        {
            return unsupported(
                "block bindings: expanded pattern overrides metadata for dynamic blocks",
            );
        }
    }
    let directives_enabled = apply_filters(
        ctx,
        "interactivity_process_directives",
        Value::Bool(true),
        &[],
    )
    .to_bool();
    let root = directives_enabled && interactive && !ctx.render_state().interactive_root;
    if root {
        ctx.render_state().interactive_root = true;
    }
    let result = render_rest(ctx, block, value, dynamic, block_type, root, computed);
    if root {
        ctx.render_state().interactive_root = false;
    }
    result
}

fn render_rest<C: RenderContext>(
    ctx: &mut C,
    block: &Block,
    value: Value,
    dynamic: bool,
    block_type: Option<&'static registry::BlockType>,
    interactive: bool,
    computed: Option<crate::bindings::Computed>,
) -> Result<Vec<u8>, RenderError> {
    // WP_Block::__construct: children see the available context plus the
    // attributes (with block.json defaults) this block type provides.
    let saved_context = match block_type {
        Some(t) if !t.provides_context.is_empty() => {
            let mut child = ctx.render_state().context.clone();
            for (name, attribute) in &t.provides_context {
                let given = match &block.attrs {
                    Value::Array(attrs) => attrs.get_bytes(attribute.as_bytes()).cloned(),
                    _ => None,
                };
                if let Some(value) = given.or_else(|| {
                    t.attribute_defaults
                        .get_bytes(attribute.as_bytes())
                        .cloned()
                }) {
                    child.insert(key(name), value);
                }
            }
            Some(std::mem::replace(&mut ctx.render_state().context, child))
        }
        _ => None,
    };
    // WP_Block::render captures the style queue before inner blocks render.
    let before = ctx.render_state().enqueued_styles.len();
    // Dynamic blocks registered with skip_inner_blocks render their own inner
    // blocks from the render callback.
    let skip_inner = dynamic
        && block_type.is_some_and(|t| {
            t.dynamic
                && matches!(
                    t.name,
                    "core/post-template"
                        | "core/comment-template"
                        | "core/comments"
                        | "core/post-comments"
                )
        });
    let mut offsets = Vec::new();
    let (children, updated_blocks, inner_contexts) = if skip_inner {
        (Ok(Vec::new()), Vec::new(), Vec::new())
    } else {
        match render_children(ctx, block, &value, &mut offsets) {
            Ok((html, updated, contexts)) => (Ok(html), updated, contexts),
            Err(error) => (Err(error), Vec::new(), Vec::new()),
        }
    };
    if let Some(saved) = saved_context {
        ctx.render_state().context = saved;
    }
    let mut content = children?;
    // WP_Block::render: $this->attributes = array_merge( $this->attributes,
    // $computed_attributes ) (the expanded `metadata` first, then the
    // values), which only the render callback reads.
    let mut callback_block = None;
    if let Some(computed) = computed.as_ref().filter(|c| !c.is_empty()) {
        let mut merged = match &block.attrs {
            Value::Array(attrs) => attrs.clone(),
            _ => PhpArray::new(),
        };
        if let Some(metadata) = &computed.metadata {
            merged.insert(key("metadata"), metadata.clone());
        }
        for (attribute, value) in &computed.values {
            merged.insert(key(attribute), value.clone());
        }
        let mut bound = block.clone();
        bound.attrs = Value::Array(merged);
        callback_block = Some(bound);
    }
    if !updated_blocks.is_empty() {
        let bound = callback_block.get_or_insert_with(|| block.clone());
        for (index, updated) in updated_blocks {
            if let Some(slot) = bound.inner_blocks.get_mut(index) {
                *slot = updated;
            }
        }
    }
    if let Some(t) = block_type
        && let Some(computed) = computed.as_ref().filter(|c| !c.is_empty())
        && !content.is_empty()
    {
        // The computed `metadata` attribute has no HTML source, so it leaves
        // the content (and the offsets) as they are.
        for (attribute, source_value) in &computed.values {
            let updated =
                crate::bindings::replace_html(ctx, t, &content, attribute, source_value, &offsets)?;
            if updated != content {
                offsets.clear();
            }
            content = updated;
        }
    }
    if dynamic
        && let Some(t) = block_type
        && t.dynamic
    {
        let callback_block = callback_block.as_ref().unwrap_or(block);
        ctx.render_state()
            .features
            .get_mut::<InnerContextStack>()
            .0
            .push(inner_contexts);
        let rendered = ctx.render_dynamic_block(callback_block, &content);
        ctx.render_state()
            .features
            .get_mut::<InnerContextStack>()
            .0
            .pop();
        content = rendered?.ok_or_else(|| {
            RenderError::Unsupported(format!("dynamic render callback for {}", t.name))
        })?;
    } else if dynamic
        && block_type.is_none()
        && let Some(name) = block.name.as_deref()
        && ctx.has_plugin_dynamic_block(name)
    {
        let callback_block = callback_block.as_ref().unwrap_or(block);
        let attrs = match &callback_block.attrs {
            Value::Array(arr) => arr.clone(),
            _ => PhpArray::new(),
        };
        if let Some(rendered) = ctx.render_plugin_dynamic_block(name, &attrs, &content) {
            content = rendered;
        }
    }
    if let Some(t) = block_type {
        for handle in &t.style_handles {
            let removed = ctx
                .render_state()
                .removed_styles
                .iter()
                .any(|(name, h)| *name == t.name && h == handle);
            if !removed && !ctx.render_state().enqueued_styles.contains(handle) {
                ctx.render_state().enqueued_styles.push(handle.clone());
            }
        }
    }
    let wp_block = Value::Object {
        class: "WP_Block".into(),
        properties: {
            let mut p = PhpArray::with_capacity(1);
            p.insert(
                key("name"),
                block.name.clone().map_or(Value::Null, Value::String),
            );
            p
        },
    };
    if let Some(name) = block.name.as_deref() {
        let already = ctx
            .render_state()
            .rendered_blocks
            .iter()
            .any(|b| b.as_bytes() == name);
        if !already {
            ctx.render_state()
                .rendered_blocks
                .push(String::from_utf8_lossy(name).into_owned());
        }
    }
    let content = apply_filters(
        ctx,
        "render_block",
        Value::String(content),
        &[value.clone(), wp_block.clone()],
    );
    take_error(ctx)?;
    let hook: Cow<'static, str> = match block.name.as_deref() {
        None => Cow::Borrowed("render_block_"),
        Some(name) => Cow::Owned(format!("render_block_{}", String::from_utf8_lossy(name))),
    };
    let content = apply_filters(ctx, &hook, content, &[value, wp_block]);
    take_error(ctx)?;
    let mut content = match content {
        Value::String(s) => s,
        Value::Null | Value::Bool(false) => Vec::new(),
        _ => return unsupported("non-string render_block result"),
    };
    if block.name.as_deref() == Some(b"core/image")
        && let Some(lightbox) = ctx.image_lightbox(block, &content)?
    {
        content = lightbox;
    }
    // Assets enqueued for blocks that rendered nothing are dequeued again.
    let state = ctx.render_state();
    if state.enqueued_styles.len() > before && content.iter().all(|c| b" \t\n\r\0\x0b".contains(c))
    {
        let block_name = block
            .name
            .as_deref()
            .map(|n| Value::String(n.to_vec()))
            .unwrap_or(Value::Null);
        let dequeue = !apply_filters(
            ctx,
            "enqueue_empty_block_content_assets",
            Value::Bool(false),
            &[block_name],
        )
        .to_bool();
        if dequeue {
            ctx.render_state().enqueued_styles.truncate(before);
        }
    }
    if interactive {
        let mut tags = TagProcessor::new(content.as_slice());
        let mut directives = false;
        while tags.next_tag(None) {
            if tags
                .get_attribute_names_with_prefix(b"data-wp-")
                .is_some_and(|attributes| !attributes.is_empty())
            {
                directives = true;
                break;
            }
        }
        if directives {
            content = ctx.process_interactivity(block, &content)?.ok_or_else(|| {
                RenderError::Unsupported(format!(
                    "Interactivity API directives ({})",
                    String::from_utf8_lossy(block.name.as_deref().unwrap_or_default())
                ))
            })?;
        }
    }
    Ok(content)
}

/// blocks.php::do_blocks. The caller restores wpautop when it reports that
/// blocks were present (`_restore_wpautop_hook`).
pub fn do_blocks<C: RenderContext>(
    ctx: &mut C,
    content: &[u8],
) -> Result<(Vec<u8>, bool), RenderError> {
    let blocks =
        crate::parse_blocks_cached(ctx, content).map_err(|e| RenderError::Unsupported(e.into()))?;
    let mut output = Vec::with_capacity(content.len());
    with_fast_hooks(ctx, |ctx, fast| {
        if fast.all_default {
            for block in blocks.iter() {
                let (html, _, _) = render_block_fast(ctx, block, None, fast)?;
                output.extend_from_slice(&html);
            }
        } else {
            for block in blocks.iter() {
                output.extend(render_block(ctx, block)?);
            }
        }
        Ok::<(), RenderError>(())
    })?;
    Ok((output, has_blocks(content)))
}

/// blocks.php::has_blocks for a content string.
pub fn has_blocks(content: &[u8]) -> bool {
    wprs_php::contains_bytes(content, b"<!-- wp:")
}

type Hook<C> = fn(&mut C, &[Value]) -> Result<Value, RenderError>;
fn add<C: RenderContext + 'static>(
    registry: &mut Registry<C>,
    hook: &str,
    id: &str,
    priority: i64,
    args: i64,
    f: Hook<C>,
) {
    registry.add(
        hook,
        id,
        priority,
        Callback {
            accepted_args: args,
            function: std::sync::Arc::new(move |ctx: &mut C, values| match f(ctx, values) {
                Ok(value) => value,
                Err(error) => {
                    ctx.render_state().error.get_or_insert(error);
                    values.first().cloned().unwrap_or(Value::Null)
                }
            }),
        },
    );
}

/// block-supports/layout.php::wp_restore_image_outer_container.
fn restore_image_outer_container<C: RenderContext>(
    ctx: &mut C,
    a: &[Value],
) -> Result<Value, RenderError> {
    let content = content_of(a);
    if ctx.theme_has_theme_json() {
        return Ok(Value::String(content));
    }
    let mut figure = TagProcessor::new(content.clone());
    let query = wprs_html::tag_processor::Query {
        tag_name: Some(b"FIGURE".to_vec()),
        match_offset: 1,
        ..Default::default()
    };
    let aligned = |figure: &mut TagProcessor| {
        [b"alignleft".as_slice(), b"aligncenter", b"alignright"]
            .iter()
            .any(|class| figure.has_class(class) == Some(true))
    };
    if !figure.next_tag(Some(&query))
        || figure.has_class(b"wp-block-image") != Some(true)
        || !aligned(&mut figure)
    {
        return Ok(Value::String(content));
    }
    let class = match attr(block_of(a), &["className"]) {
        Some(Value::String(extra)) => [b"wp-block-image ".as_slice(), extra].concat(),
        _ => b"wp-block-image".to_vec(),
    };
    let mut wrapper = TagProcessor::new(b"<div>".to_vec());
    wrapper.next_token();
    wrapper.set_attribute(
        b"class",
        wprs_html::tag_processor::AttributeValue::Text(class.clone()),
    );
    figure.remove_class(b"wp-block-image");
    // $wrapper_processor->class_list(): the classes just set.
    for class_name in class
        .split(|c| b" \t\x0c\r\n".contains(c))
        .filter(|c| !c.is_empty())
    {
        if class_name.contains(&b'&') {
            return unsupported("image className with character references");
        }
        figure.remove_class(class_name);
    }
    Ok(Value::String(
        [
            wrapper.get_updated_html(),
            figure.get_updated_html(),
            b"</div>".to_vec(),
        ]
        .concat(),
    ))
}

/// class-wp-duotone.php::WP_Duotone::restore_image_outer_container: in a
/// classic theme, moves the first wp-duotone class of the tag after the
/// restored `div.wp-block-image` wrapper up to that wrapper.
fn restore_duotone_image_outer_container<C: RenderContext>(
    ctx: &mut C,
    a: &[Value],
) -> Result<Value, RenderError> {
    let content = content_of(a);
    if ctx.theme_has_theme_json() {
        return Ok(Value::String(content));
    }
    let mut tags = TagProcessor::new(content.clone());
    let wrapper_query = wprs_html::tag_processor::Query {
        tag_name: Some(b"div".to_vec()),
        class_name: Some(b"wp-block-image".to_vec()),
        match_offset: 1,
        ..Default::default()
    };
    if !tags.next_tag(Some(&wrapper_query)) {
        return Ok(Value::String(content));
    }
    tags.set_bookmark(b"wrapper-div");
    tags.next_tag(None);
    for class_name in tags.class_list() {
        if class_name.starts_with(b"wp-duotone") {
            tags.remove_class(&class_name);
            tags.seek(b"wrapper-div");
            tags.add_class(&class_name);
            break;
        }
    }
    Ok(Value::String(tags.get_updated_html()))
}

/// block-supports/layout.php::wp_restore_group_inner_container.
fn restore_group_inner_container<C: RenderContext>(
    ctx: &mut C,
    a: &[Value],
) -> Result<Value, RenderError> {
    if ctx.theme_has_theme_json() {
        return Ok(Value::String(content_of(a)));
    }
    let content = content_of(a);
    let block = block_of(a);
    let layout = attr(block, &["layout", "type"]);
    if matches!(layout, Some(Value::String(t)) if t == b"flex" || t == b"grid") {
        return Ok(Value::String(content));
    }
    let tag_name = match attr(block, &["tagName"]) {
        Some(Value::String(tag)) => tag.clone(),
        Some(Value::Null) | None => b"div".to_vec(),
        Some(_) => return unsupported("non-string group tagName"),
    };
    let tag = wprs_php::pcre::preg_quote(&tag_name, Some(b'/'));
    let with_inner_container = [
        b"/(^\\s*<".as_slice(),
        &tag,
        b"\\b[^>]*wp-block-group(\\s|\")[^>]*>)(\\s*<div\\b[^>]*wp-block-group__inner-container(\\s|\")[^>]*>)((.|\\S|\\s)*)/U",
    ]
    .concat();
    if wprs_php::pcre::preg_match(&with_inner_container, &content)
        .map_err(|e| RenderError::Unsupported(format!("{e:?}")))?
        .is_some()
    {
        return Ok(Value::String(content));
    }
    let mut layout_classes = Vec::new();
    let mut processor = TagProcessor::new(content.clone());
    let query = wprs_html::tag_processor::Query {
        class_name: Some(b"wp-block-group".to_vec()),
        match_offset: 1,
        ..Default::default()
    };
    if processor.next_tag(Some(&query)) {
        for class_name in processor.class_list() {
            if wprs_php::contains_bytes(&class_name, b"is-layout-") {
                processor.remove_class(&class_name);
                layout_classes.push(class_name);
            }
        }
    }
    let without_layout_classes = processor.get_updated_html();
    let replace = [
        b"/(^\\s*<".as_slice(),
        &tag,
        b"\\b[^>]*wp-block-group[^>]*>)(.*)(<\\/",
        &tag,
        b">\\s*$)/ms",
    ]
    .concat();
    let (mut updated, _) = wprs_php::pcre::preg_replace_callback(
        &replace,
        &without_layout_classes,
        None,
        |subject, groups, out| {
            let group = |i: usize| groups[i].map_or(&[][..], |(s, e)| &subject[s..e]);
            out.extend_from_slice(group(1));
            out.extend_from_slice(b"<div class=\"wp-block-group__inner-container\">");
            out.extend_from_slice(group(2));
            out.extend_from_slice(b"</div>");
            out.extend_from_slice(group(3));
        },
    )
    .map_err(|e| RenderError::Unsupported(format!("{e:?}")))?;
    if !layout_classes.is_empty() {
        let mut processor = TagProcessor::new(updated);
        let query = wprs_html::tag_processor::Query {
            class_name: Some(b"wp-block-group__inner-container".to_vec()),
            match_offset: 1,
            ..Default::default()
        };
        if processor.next_tag(Some(&query)) {
            for class_name in &layout_classes {
                processor.add_class(class_name);
            }
        }
        updated = processor.get_updated_html();
    }
    Ok(Value::String(updated))
}

fn content_slice(args: &[Value]) -> &[u8] {
    match args.first() {
        Some(Value::String(s)) => s.as_slice(),
        _ => b"",
    }
}
fn content_of(args: &[Value]) -> Vec<u8> {
    content_slice(args).to_vec()
}
/// settings.php::_wp_get_presets_class_name: md5( serialize( $block ) ).
fn presets_class_name(block: &Value) -> Result<Vec<u8>, RenderError> {
    let serialized = wprs_php::storage::php_serialize(block)
        .map_err(|error| RenderError::Unsupported(format!("serialize: {error:?}")))?;
    Ok(format!("wp-settings-{}", wprs_php::functions::md5_hex(&serialized)).into_bytes())
}

fn block_of(args: &[Value]) -> &Value {
    args.get(1).unwrap_or(&Value::Null)
}
/// Add a class to the first tag (the processor's next_tag()/add_class).
fn add_first_class(content: &[u8], class: &[u8]) -> Value {
    let mut tags = TagProcessor::new(content.to_vec());
    if tags.next_tag(None) {
        tags.add_class(class);
    }
    Value::String(tags.get_updated_html())
}
/// strtok over " \t\f\r\n" for the first class token with a prefix.
fn class_with_prefix<'a>(block: &'a Value, prefix: &[u8]) -> Option<&'a [u8]> {
    let Some(Value::String(class)) = attr(block, &["className"]) else {
        return None;
    };
    if !wprs_php::contains_bytes(class, prefix) {
        return None;
    }
    class
        .split(|c| b" \t\x0c\r\n".contains(c))
        .filter(|t| !t.is_empty())
        .find(|t| t.starts_with(prefix))
}

/// default-filters.php / block-supports registrations on the render hooks,
/// in the pinned order (priority, then registration).
pub fn register_defaults<C: RenderContext + 'static>(registry: &mut Registry<C>) {
    add(
        registry,
        "render_block_core/group",
        "wp_restore_group_inner_container",
        10,
        2,
        restore_group_inner_container,
    );
    add(
        registry,
        "render_block_core/image",
        "wp_restore_image_outer_container",
        10,
        2,
        restore_image_outer_container,
    );
    // blocks/details.php: closed Details blocks load their images late.
    add(
        registry,
        "render_block_core/details",
        "block_core_details_set_img_fetchpriority_low",
        10,
        2,
        |_, a| {
            let content = match a.first() {
                Some(Value::String(content)) => content.clone(),
                _ => return Ok(Value::String(Vec::new())),
            };
            if attr(block_of(a), &["showContent"]).is_some_and(Value::to_bool) {
                return Ok(Value::String(content));
            }
            let mut tags = TagProcessor::new(content);
            let query = wprs_html::tag_processor::Query {
                tag_name: Some(b"IMG".to_vec()),
                ..Default::default()
            };
            while tags.next_tag(Some(&query)) {
                tags.set_attribute(
                    b"fetchpriority",
                    wprs_html::tag_processor::AttributeValue::Text(b"low".to_vec()),
                );
            }
            Ok(Value::String(tags.get_updated_html()))
        },
    );
    // block-supports/duotone.php, loaded after layout.php.
    add(
        registry,
        "render_block_core/image",
        "WP_Duotone::restore_image_outer_container",
        10,
        1,
        restore_duotone_image_outer_container,
    );
    add(
        registry,
        "render_block",
        "wp_render_typography_support",
        10,
        2,
        |ctx, a| {
            let block = block_of(a);
            if !empty(attr(block, &["fitText"]))
                || attr(block, &["style", "typography", "fontSize"])
                    .is_some_and(|v| !matches!(v, Value::Null))
            {
                let block = block.clone();
                if let Some(content) = ctx.render_typography_support(&block, content_slice(a))? {
                    return Ok(Value::String(content));
                }
                return unsupported("typography font size support");
            }
            Ok(Value::String(content_of(a)))
        },
    );
    add(
        registry,
        "render_block",
        "wp_strip_inline_note_markers",
        10,
        1,
        |_, a| {
            let slice = content_slice(a);
            if !wprs_php::contains_bytes(slice, b"wp-note") {
                return Ok(Value::String(slice.to_vec()));
            }
            Ok(Value::String(wp_strip_inline_note_markers(slice.to_vec())))
        },
    );
    add(
        registry,
        "render_block",
        "_wp_add_block_level_presets_class",
        10,
        2,
        |_, a| {
            let slice = content_slice(a);
            let block = block_of(a);
            if slice.is_empty()
                || slice == b"0"
                || !block_has_support(block_type_of(block), &["__experimentalSettings"], false)
                || empty(attr(block, &["settings"]))
            {
                return Ok(Value::String(slice.to_vec()));
            }
            Ok(add_first_class(slice, &presets_class_name(block)?))
        },
    );
    add(
        registry,
        "render_block",
        "wp_render_elements_class_name",
        10,
        2,
        |_, a| match class_with_prefix(block_of(a), b"wp-elements-") {
            None => Ok(Value::String(content_of(a))),
            Some(class) => Ok(add_first_class(content_slice(a), class)),
        },
    );
    add(
        registry,
        "render_block",
        "wp_render_layout_support_flag",
        10,
        2,
        |ctx, a| {
            let block = block_of(a);
            let t = block_type_of(block);
            let supports = block_has_support(t, &["layout"], false)
                || block_has_support(t, &["__experimentalLayout"], false);
            let has_child_or_viewport_layout = !supports
                && matches!(attr(block, &["style"]), Some(Value::Array(s)) if !s.is_empty()
                    && (s.get_bytes(b"layout").is_some_and(|v| !matches!(v, Value::Null))
                        || s.get_bytes(b"@mobile").is_some_and(|v| !matches!(v, Value::Null))
                        || s.get_bytes(b"@tablet").is_some_and(|v| !matches!(v, Value::Null))));
            if !supports && !has_child_or_viewport_layout {
                return Ok(Value::String(content_of(a)));
            }
            if let Some(content) = ctx.render_layout_support(block, content_slice(a))? {
                return Ok(Value::String(content));
            }
            Ok(Value::String(content_of(a)))
        },
    );
    add(
        registry,
        "render_block",
        "wp_render_position_support",
        10,
        2,
        |ctx, a| {
            let block = block_of(a);
            if !block_has_support(block_type_of(block), &["position"], false)
                || empty(attr(block, &["style", "position"]))
            {
                return Ok(Value::String(content_of(a)));
            }
            let block = block.clone();
            if let Some(content) = ctx.render_position_support(&block, content_slice(a))? {
                return Ok(Value::String(content));
            }
            unsupported("position block support")
        },
    );
    add(
        registry,
        "render_block",
        "wp_render_dimensions_support",
        10,
        2,
        |_, a| {
            let t = block_type_of(block_of(a));
            if !block_has_support(t, &["dimensions", "aspectRatio"], false)
                || should_skip_serialization(t, "dimensions", Some("aspectRatio"))
            {
                return Ok(Value::String(content_of(a)));
            }
            dimensions_support(block_of(a), content_of(a))
        },
    );
    add(
        registry,
        "render_block",
        "WP_Duotone::render_duotone_support",
        10,
        3,
        |ctx, a| {
            let block = block_of(a);
            let Some(name) = block_name_ref(block) else {
                return Ok(Value::String(content_of(a)));
            };
            if !block_has_support(
                registry::get_registered(name),
                &["filter", "duotone"],
                false,
            ) {
                return Ok(Value::String(content_of(a)));
            }
            let has_attribute = attr(block, &["style", "color", "duotone"])
                .is_some_and(|v| !matches!(v, Value::Null));
            if !has_attribute && ctx.global_duotone_enabled(name)? == Some(false) {
                return Ok(Value::String(content_of(a)));
            }
            if let Some(output) = ctx.render_duotone_support(block, content_slice(a))? {
                return Ok(Value::String(output));
            }
            Ok(Value::String(content_of(a)))
        },
    );
    add(
        registry,
        "render_block",
        "wp_render_background_support",
        10,
        2,
        |ctx, a| {
            let block = block_of(a);
            let t = block_type_of(block);
            let image = block_has_support(t, &["background", "backgroundImage"], false);
            let gradient = block_has_support(t, &["background", "gradient"], false);
            if (!image && !gradient)
                || attr(block, &["style", "background"]).is_none_or(|v| matches!(v, Value::Null))
            {
                return Ok(Value::String(content_of(a)));
            }
            let skip_image =
                !image || should_skip_serialization(t, "background", Some("backgroundImage"));
            let skip_gradient =
                !gradient || should_skip_serialization(t, "background", Some("gradient"));
            if skip_image && skip_gradient {
                return Ok(Value::String(content_of(a)));
            }
            let block = block.clone();
            if let Some(content) = ctx.render_background_support(&block, content_slice(a))? {
                return Ok(Value::String(content));
            }
            unsupported("background block support")
        },
    );
    add(
        registry,
        "render_block",
        "wp_render_block_style_variation_class_name",
        10,
        2,
        |_, a| {
            let slice = content_slice(a);
            let block = block_of(a);
            if slice.is_empty() || slice == b"0" {
                return Ok(Value::String(slice.to_vec()));
            }
            let Some(Value::String(class)) = attr(block, &["className"]) else {
                return Ok(Value::String(slice.to_vec()));
            };
            if class.is_empty() || class == b"0" || !wprs_php::contains_bytes(class, b"is-style-") {
                return Ok(Value::String(slice.to_vec()));
            }
            let found = wprs_php::pcre::preg_match(b"/\\bis-style-(\\S+?--\\d+)\\b/", class)
                .map_err(|e| RenderError::Unsupported(format!("{e:?}")))?;
            let Some(Some((start, end))) = found.and_then(|groups| groups.first().copied()) else {
                return Ok(Value::String(slice.to_vec()));
            };
            let mut tags = wprs_html::tag_processor::TagProcessor::new(slice.to_vec());
            if tags.next_tag(None) {
                tags.add_class(&class[start..end]);
            }
            Ok(Value::String(tags.get_updated_html()))
        },
    );
    add(
        registry,
        "render_block",
        "wp_render_block_visibility_support",
        10,
        2,
        |ctx, a| {
            let block = block_of(a);
            let Some(t) = block_type_of(block) else {
                return Ok(Value::String(content_of(a)));
            };
            let visibility = attr(block, &["metadata", "blockVisibility"]);
            if matches!(visibility, Some(Value::Bool(false))) {
                return Ok(Value::String(Vec::new()));
            }
            if !block_has_support(Some(t), &["visibility"], true) {
                return Ok(Value::String(content_of(a)));
            }
            if let Some(Value::Array(config)) = visibility
                && !config.is_empty()
            {
                let viewport = registry::array_get(config, &["viewport"]);
                let Some(viewport @ Value::Array(v)) = viewport else {
                    return Ok(Value::String(content_of(a)));
                };
                if v.is_empty() {
                    return Ok(Value::String(content_of(a)));
                }
                if let Some(content) = ctx.render_block_visibility(viewport, content_slice(a))? {
                    return Ok(Value::String(content));
                }
                return unsupported("viewport block visibility");
            }
            Ok(Value::String(content_of(a)))
        },
    );
    add(
        registry,
        "render_block",
        "wp_render_custom_css_class_name",
        10,
        2,
        |_, a| match class_with_prefix(block_of(a), b"wp-custom-css-") {
            None => Ok(Value::String(content_of(a))),
            Some(class) => {
                let mut tags = TagProcessor::new(content_of(a));
                if tags.next_tag(None) {
                    tags.add_class(b"has-custom-css");
                    tags.add_class(class);
                }
                Ok(Value::String(tags.get_updated_html()))
            }
        },
    );
    add(
        registry,
        "render_block",
        "wp_render_block_states_support",
        10,
        2,
        |ctx, a| {
            let slice = content_slice(a);
            let block = block_of(a);
            if block_name_ref(block).is_none() || slice.is_empty() || slice == b"0" {
                return Ok(Value::String(slice.to_vec()));
            }
            let Some(Value::Array(style)) = attr(block, &["style"]) else {
                return Ok(Value::String(slice.to_vec()));
            };
            if style.is_empty()
                || !style_has_state_or_viewport(style)
                || block_type_of(block).is_none()
            {
                return Ok(Value::String(slice.to_vec()));
            }
            if let Some(content) = ctx.render_states_support(block, slice)? {
                return Ok(Value::String(content));
            }
            Ok(Value::String(slice.to_vec()))
        },
    );
    add(
        registry,
        "render_block",
        "block_core_navigation_add_support_classes_to_container",
        11,
        2,
        |ctx, a| {
            let block = block_of(a);
            if block_name_ref(block) != Some(b"core/navigation") || empty(a.first()) {
                return Ok(Value::String(content_of(a)));
            }
            let slice = content_slice(a);
            if !wprs_php::contains_bytes(slice, b"wp-states-")
                && empty(attr(block, &["style", "@mobile", "layout"]))
                && empty(attr(block, &["style", "@tablet", "layout"]))
            {
                return Ok(Value::String(slice.to_vec()));
            }
            if let Some(content) = ctx.navigation_container_classes(block, slice)? {
                return Ok(Value::String(content));
            }
            Ok(Value::String(slice.to_vec()))
        },
    );
    add(
        registry,
        "render_block_core/paragraph",
        "block_core_paragraph_add_class",
        10,
        1,
        |_, a| {
            let slice = content_slice(a);
            if slice.is_empty() || slice == b"0" {
                return Ok(a.first().cloned().unwrap_or(Value::Null));
            }
            let mut processor = TagProcessor::new(slice.to_vec());
            let query = wprs_html::tag_processor::Query {
                tag_name: Some(b"p".to_vec()),
                ..Default::default()
            };
            if processor.next_tag(Some(&query)) {
                processor.add_class(b"wp-block-paragraph");
            }
            Ok(Value::String(processor.get_updated_html()))
        },
    );

    // render_block_data.
    add(
        registry,
        "render_block_data",
        "block_core_gallery_data_id_backcompatibility",
        10,
        1,
        |_, a| {
            let first = a.first().unwrap_or(&Value::Null);
            if block_name_ref(first) != Some(b"core/gallery") {
                return Ok(first.clone());
            }
            let mut block = first.clone();
            if let Value::Array(fields) = &mut block
                && let Some(Value::Array(inner)) = fields.get_mut_bytes(b"innerBlocks")
            {
                let children: Vec<(Key, Value)> =
                    inner.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
                for (index, mut child) in children {
                    let child = &mut child;
                    if block_name_ref(child) != Some(b"core/image")
                        || attr(child, &["data-id"]).is_some_and(|v| !matches!(v, Value::Null))
                    {
                        continue;
                    }
                    // esc_attr( $inner_block['attrs']['id'] ).
                    let id = match attr(child, &["id"]) {
                        None | Some(Value::Null) => continue,
                        Some(Value::Int(id)) => id.to_string().into_bytes(),
                        Some(Value::String(id))
                            if !id.iter().any(|c| b"<>&\"'".contains(c)) && id.is_ascii() =>
                        {
                            id.clone()
                        }
                        Some(_) => return unsupported("gallery image data-id escaping"),
                    };
                    if let Value::Array(fields) = child {
                        match fields.get_mut_bytes(b"attrs") {
                            Some(Value::Array(attrs)) => {
                                attrs.insert(key("data-id"), Value::String(id));
                            }
                            _ => return unsupported("gallery image without an attrs array"),
                        }
                    }
                    inner.insert(index, child.clone());
                }
            }
            Ok(block)
        },
    );
    add(
        registry,
        "render_block_data",
        "block_core_latest_posts_migrate_categories",
        10,
        1,
        |_, a| {
            let first = a.first().unwrap_or(&Value::Null);
            if block_name_ref(first) == Some(b"core/latest-posts")
                && !empty(attr(first, &["categories"]))
                && matches!(attr(first, &["categories"]), Some(Value::String(_)))
            {
                // array( array( 'id' => absint( $categories ) ) ).
                let mut block = first.clone();
                if let Value::Array(fields) = &mut block
                    && let Some(Value::Array(attrs)) = fields.get_bytes(b"attrs").cloned()
                {
                    let id = attrs
                        .get_bytes(b"categories")
                        .map_or(0, Value::to_int)
                        .unsigned_abs() as i64;
                    let mut item = PhpArray::with_capacity(1);
                    item.insert(key("id"), Value::Int(id));
                    let mut list = PhpArray::with_capacity(1);
                    list.insert(Key::Int(0), Value::Array(item));
                    let mut attrs = attrs;
                    attrs.insert(key("categories"), Value::Array(list));
                    fields.insert(key("attrs"), Value::Array(attrs));
                }
                return Ok(block);
            }
            Ok(first.clone())
        },
    );
    add(
        registry,
        "render_block_data",
        "block_core_navigation_typographic_presets_backcompatibility",
        10,
        1,
        |_, a| {
            let first = a.first().unwrap_or(&Value::Null);
            if block_name_ref(first) != Some(b"core/navigation") {
                return Ok(first.clone());
            }
            let mut block = first.clone();
            for (property, prefix) in [
                ("fontStyle", b"var:preset|font-style|".as_slice()),
                ("fontWeight", b"var:preset|font-weight|"),
                ("textDecoration", b"var:preset|text-decoration|"),
                ("textTransform", b"var:preset|text-transform|"),
            ] {
                let value = attr(&block, &["style", "typography", property]);
                if empty(value) {
                    continue;
                }
                let updated = match value {
                    Some(Value::String(v)) => {
                        let stripped = v.strip_prefix(prefix).unwrap_or(v.as_slice());
                        let final_val =
                            if property == "textDecoration" && stripped == b"strikethrough" {
                                b"line-through".as_slice()
                            } else {
                                stripped
                            };
                        (final_val != v.as_slice()).then(|| final_val.to_vec())
                    }
                    _ => return unsupported("navigation typographic preset migration"),
                };
                if let Some(new_val) = updated
                    && let Value::Array(fields) = &mut block
                    && let Some(Value::Array(attrs)) = fields.get_mut_bytes(b"attrs")
                    && let Some(Value::Array(style)) = attrs.get_mut_bytes(b"style")
                    && let Some(Value::Array(typography)) = style.get_mut_bytes(b"typography")
                {
                    typography.insert(key(property), Value::String(new_val));
                }
            }
            Ok(block)
        },
    );
    add(
        registry,
        "render_block_data",
        "block_core_query_disable_enhanced_pagination",
        10,
        1,
        |_, a| {
            let first = a.first().unwrap_or(&Value::Null);
            if block_name_ref(first) == Some(b"core/query")
                && matches!(
                    attr(first, &["enhancedPagination"]),
                    Some(Value::Bool(true))
                )
                && attr(first, &["queryId"]).is_some_and(|v| !matches!(v, Value::Null))
            {
                return unsupported("query enhanced pagination");
            }
            Ok(first.clone())
        },
    );
    add(
        registry,
        "render_block_data",
        "wp_render_elements_support_styles",
        10,
        1,
        |ctx, a| {
            let first = a.first().unwrap_or(&Value::Null);
            if block_type_of(first).is_none() || empty(attr(first, &["style", "elements"])) {
                return Ok(first.clone());
            }
            ctx.elements_support_styles(first.clone())
        },
    );
    add(
        registry,
        "render_block_data",
        "wp_add_parent_layout_to_parsed_block",
        10,
        3,
        |_, a| {
            let first = a.first().unwrap_or(&Value::Null);
            if let Some(Value::Object { properties, .. }) = a.get(2)
                && let Some(parent) = properties.get_bytes(b"parsed_block")
                && let Some(layout) =
                    attr(parent, &["layout"]).filter(|v| !matches!(v, Value::Null))
            {
                let mut block = first.clone();
                if let Value::Array(fields) = &mut block {
                    fields.insert(key("parentLayout"), layout.clone());
                }
                return Ok(block);
            }
            Ok(first.clone())
        },
    );
    add(
        registry,
        "render_block_data",
        "wp_render_block_style_variation_support_styles",
        10,
        1,
        |ctx, a| {
            let first = a.first().unwrap_or(&Value::Null);
            if let Some(Value::String(class)) = attr(first, &["className"])
                && wprs_php::contains_bytes(class, b"is-style-")
            {
                return ctx.block_style_variation(first.clone());
            }
            Ok(first.clone())
        },
    );
    add(
        registry,
        "render_block_data",
        "wp_render_custom_css_support_styles",
        10,
        1,
        |ctx, a| {
            let first = a.first().unwrap_or(&Value::Null);
            if let Some(Value::String(css)) = attr(first, &["style", "css"])
                && css.iter().any(|c| !b" \t\n\r\0\x0b".contains(c))
                && block_has_support(block_type_of(first), &["customCSS"], true)
            {
                return ctx.custom_css_support_styles(first.clone());
            }
            Ok(first.clone())
        },
    );

    // pre_render_block and render_block_context.
    add(
        registry,
        "pre_render_block",
        "_wp_add_block_level_preset_styles",
        10,
        2,
        |ctx, a| {
            let block = block_of(a);
            if !block_has_support(block_type_of(block), &["__experimentalSettings"], false)
                || empty(attr(block, &["settings"]))
            {
                return Ok(Value::Null);
            }
            let class_name = presets_class_name(block)?;
            ctx.block_level_preset_styles(block, &class_name)?;
            Ok(Value::Null)
        },
    );
    add(
        registry,
        "render_block_context",
        "_block_template_render_without_post_block_context",
        10,
        1,
        |_, a| {
            let Some(Value::Array(c)) = a.first() else {
                return Ok(Value::Array(PhpArray::new()));
            };
            if matches!(c.get_bytes(b"postType"), Some(Value::String(t)) if t == b"wp_template") {
                let mut context = c.clone();
                context.remove_bytes(b"postId");
                context.remove_bytes(b"postType");
                return Ok(Value::Array(context));
            }
            Ok(Value::Array(c.clone()))
        },
    );
    add(
        registry,
        "render_block_context",
        "block_core_gallery_render_context",
        10,
        2,
        |_, a| {
            let context = a.first().unwrap_or(&Value::Null);
            let parsed_block = a.get(1).unwrap_or(&Value::Null);
            Ok(block_core_gallery_render_context(context, parsed_block))
        },
    );
    add(
        registry,
        "render_block_context",
        "block_core_tabs_provide_context",
        10,
        2,
        |ctx, a| {
            let block = block_of(a);
            if block_name_ref(block) != Some(b"core/tabs") {
                return Ok(a.first().cloned().unwrap_or(Value::Null));
            }
            let tabs_id = match attr(block, &["anchor"]) {
                None | Some(Value::Null) => ctx.wp_unique_id(b"tabs_")?,
                Some(Value::String(anchor)) => anchor.clone(),
                Some(_) => return unsupported("non-string tabs anchor"),
            };
            // block_core_tabs_generate_tabs_list(): the first tab-panels
            // block's tab-panel children, by anchor or position.
            let mut list = PhpArray::new();
            let inner = match block {
                Value::Array(fields) => match fields.get_bytes(b"innerBlocks") {
                    Some(Value::Array(inner)) => inner.clone(),
                    _ => PhpArray::new(),
                },
                _ => PhpArray::new(),
            };
            for (_, panels) in inner.iter() {
                if block_name_ref(panels) != Some(b"core/tab-panels") {
                    continue;
                }
                let tabs = match panels {
                    Value::Array(fields) => match fields.get_bytes(b"innerBlocks") {
                        Some(Value::Array(tabs)) => tabs.clone(),
                        _ => PhpArray::new(),
                    },
                    _ => PhpArray::new(),
                };
                let mut index = 0;
                for (_, tab) in tabs.iter() {
                    if block_name_ref(tab) != Some(b"core/tab-panel") {
                        continue;
                    }
                    let anchor = attr(tab, &["anchor"]).filter(|v| v.to_bool());
                    let id = match anchor {
                        Some(Value::String(a)) => a.clone(),
                        Some(_) => return unsupported("non-string tab panel anchor"),
                        None if !tabs_id.is_empty() && tabs_id != b"0" => {
                            [tabs_id.as_slice(), format!("-tab-{index}").as_bytes()].concat()
                        }
                        None => format!("tab-{index}").into_bytes(),
                    };
                    // esc_attr( $tab_id ).
                    if id.iter().any(|c| b"&<>\"'".contains(c)) {
                        return unsupported("tab ids changed by esc_attr");
                    }
                    list.insert(Key::Int(index), Value::String(id));
                    index += 1;
                }
                break;
            }
            let tabs_id = Value::String(tabs_id);
            let mut context = match a.first() {
                Some(Value::Array(c)) => c.clone(),
                _ => PhpArray::new(),
            };
            context.insert(key("core/tabs-list"), Value::Array(list));
            context.insert(key("core/tabs-id"), tabs_id);
            Ok(Value::Array(context))
        },
    );
}

/// dimensions.php::wp_is_explicit_aspect_ratio_value.
fn is_explicit_aspect_ratio(value: Option<&Value>) -> bool {
    let text = match value {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Int(n)) => n.to_string().into_bytes(),
        // A float's string form is never empty or "auto".
        Some(Value::Float(_)) => return true,
        _ => return false,
    };
    let trimmed = String::from_utf8_lossy(&text)
        .trim_matches([' ', '\t', '\n', '\r', '\0', '\x0b'])
        .to_ascii_lowercase();
    !trimmed.is_empty() && trimmed != "auto"
}

/// dimensions.php::wp_render_dimensions_support for blocks with aspect-ratio
/// support. Values outside a plain CSS token set refuse explicitly rather
/// than guessing the style engine's sanitization.
fn dimensions_support(block: &Value, content: Vec<u8>) -> Result<Value, RenderError> {
    let ratio = attr(block, &["style", "dimensions", "aspectRatio"])
        .filter(|v| !matches!(v, Value::Null))
        .cloned();
    let mut declarations: Vec<(&str, Vec<u8>)> = Vec::new();
    let mut ratio_value = match &ratio {
        None => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => return unsupported("non-string aspect ratio"),
    };
    let explicit = is_explicit_aspect_ratio(ratio.as_ref());
    let (mut min_height, mut height) = (None, None);
    if explicit {
        min_height = Some(b"unset".to_vec());
        height = Some(b"unset".to_vec());
    } else if attr(block, &["style", "dimensions", "minHeight"])
        .is_some_and(|v| !matches!(v, Value::Null))
        || attr(block, &["minHeight"]).is_some_and(|v| !matches!(v, Value::Null))
    {
        ratio_value = Some(b"unset".to_vec());
    }
    // WP_Style_Engine definition order: aspectRatio, height, minHeight.
    for (property, value) in [
        ("aspect-ratio", &ratio_value),
        ("height", &height),
        ("min-height", &min_height),
    ] {
        if let Some(value) = value {
            if value.is_empty() {
                continue;
            }
            if !value
                .iter()
                .all(|c| c.is_ascii_alphanumeric() || b" ./%-".contains(c))
            {
                return unsupported("aspect-ratio values outside plain CSS tokens");
            }
            declarations.push((property, value.clone()));
        }
    }
    if declarations.is_empty() {
        return Ok(Value::String(content));
    }
    let css: Vec<u8> = declarations
        .iter()
        .flat_map(|(p, v)| [p.as_bytes(), b":", v, b";"].concat())
        .collect();
    let mut tags = TagProcessor::new(content);
    if tags.next_tag(None) {
        let mut style = match tags.get_attribute(b"style") {
            Some(wprs_html::tag_processor::Attribute::Value(existing))
                if !existing.is_empty() && existing != b"0" =>
            {
                let mut existing = existing;
                if !existing.ends_with(b";") {
                    existing.push(b';');
                }
                existing
            }
            _ => Vec::new(),
        };
        style.extend(css);
        tags.set_attribute(
            b"style",
            wprs_html::tag_processor::AttributeValue::Text(style),
        );
        if ratio_value.as_ref().is_some_and(|v| !v.is_empty()) && explicit {
            tags.add_class(b"has-aspect-ratio");
        }
    }
    Ok(Value::String(tags.get_updated_html()))
}

/// comment.php::wp_strip_inline_note_markers( $block_content ): unwraps the
/// `<mark class="wp-note">` markers (opener and matching closer), keeping the
/// text they wrap.
pub fn wp_strip_inline_note_markers(content: Vec<u8>) -> Vec<u8> {
    if !wprs_php::contains_bytes(&content, b"wp-note") {
        return content;
    }
    let mut processor = TagProcessor::new(content);
    let query = wprs_html::tag_processor::Query {
        tag_name: Some(b"MARK".to_vec()),
        visit_closers: true,
        ..Default::default()
    };
    let mut stack: Vec<bool> = Vec::new();
    while processor.next_tag(Some(&query)) {
        let is_note = if processor.is_tag_closer() {
            stack.pop().unwrap_or(false)
        } else {
            let is_note = processor.has_class(b"wp-note") == Some(true);
            stack.push(is_note);
            is_note
        };
        if is_note {
            processor.remove_current_token();
        }
    }
    processor.get_updated_html()
}

/// `wp-includes/blocks/gallery.php::block_core_gallery_render_context( $context, $parsed_block )`:
/// adds a unique `galleryId` (PHP `uniqid()` format: 8 hex seconds + 5 hex microseconds)
/// to the block context when rendering a `core/gallery` block.
pub fn block_core_gallery_render_context(context: &Value, parsed_block: &Value) -> Value {
    if block_name_ref(parsed_block) == Some(b"core/gallery") {
        let mut out = match context {
            Value::Array(c) => c.clone(),
            _ => PhpArray::new(),
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_micros() as u64;
        static LAST_UNIQID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let mut micros = now;
        loop {
            let prev = LAST_UNIQID.load(std::sync::atomic::Ordering::Relaxed);
            if micros <= prev {
                micros = prev + 1;
            }
            if LAST_UNIQID
                .compare_exchange(
                    prev,
                    micros,
                    std::sync::atomic::Ordering::Relaxed,
                    std::sync::atomic::Ordering::Relaxed,
                )
                .is_ok()
            {
                break;
            }
        }
        let id = format!("{:08x}{:05x}", micros / 1_000_000, micros % 1_000_000);
        out.insert(key("galleryId"), Value::String(id.into_bytes()));
        return Value::Array(out);
    }
    context.clone()
}

#[cfg(test)]
mod fast_hooks_tests {
    use super::*;
    use std::sync::Arc;
    use wprs_hooks::Hooks;

    struct DummyCtx {
        hooks: Hooks<Self>,
        render: RenderState,
    }
    impl HookContext for DummyCtx {
        fn hooks(&mut self) -> &mut Hooks<Self> {
            &mut self.hooks
        }
    }
    impl RenderContext for DummyCtx {
        fn render_state(&mut self) -> &mut RenderState {
            &mut self.render
        }
    }

    fn dummy_ctx() -> DummyCtx {
        let mut reg = Registry::<DummyCtx>::default();
        register_defaults(&mut reg);
        DummyCtx {
            hooks: Hooks::new(Arc::new(reg)),
            render: RenderState::default(),
        }
    }

    #[test]
    fn fast_hooks_matches_default_registry() {
        let mut ctx = dummy_ctx();
        let fast = FastHooks::detect(&mut ctx);
        assert!(fast.all_default, "default registry must activate FastHooks");
    }

    #[test]
    fn fast_hooks_disables_on_custom_or_removed_or_all_hook() {
        let noop = Callback {
            accepted_args: 1,
            function: Arc::new(|_: &mut DummyCtx, args: &[Value]| {
                args.first().cloned().unwrap_or(Value::Null)
            }),
        };

        let mut ctx = dummy_ctx();
        ctx.hooks.add("render_block", "custom_cb", 10, noop.clone());
        assert!(!FastHooks::detect(&mut ctx).all_default);

        let mut ctx = dummy_ctx();
        ctx.hooks.add("all", "observer", 10, noop);
        assert!(!FastHooks::detect(&mut ctx).all_default);

        let mut ctx = dummy_ctx();
        assert!(
            ctx.hooks
                .remove("render_block_data", "wp_render_elements_support_styles", 10)
        );
        assert!(!FastHooks::detect(&mut ctx).all_default);
    }

    #[test]
    fn states_support_skips_plain_styles_and_allows_zero_copy_noop() {
        struct TrackingCtx {
            hooks: Hooks<Self>,
            render: RenderState,
            states_calls: usize,
            layout_calls: usize,
        }
        impl HookContext for TrackingCtx {
            fn hooks(&mut self) -> &mut Hooks<Self> {
                &mut self.hooks
            }
        }
        impl RenderContext for TrackingCtx {
            fn render_state(&mut self) -> &mut RenderState {
                &mut self.render
            }
            fn render_layout_support(
                &mut self,
                _block: &Value,
                _content: &[u8],
            ) -> Result<Option<Vec<u8>>, RenderError> {
                self.layout_calls += 1;
                Ok(None)
            }
            fn render_states_support(
                &mut self,
                _block: &Value,
                _content: &[u8],
            ) -> Result<Option<Vec<u8>>, RenderError> {
                self.states_calls += 1;
                Ok(None)
            }
        }

        let mut reg = Registry::<TrackingCtx>::default();
        register_defaults(&mut reg);
        let mut ctx = TrackingCtx {
            hooks: Hooks::new(Arc::new(reg)),
            render: RenderState::default(),
            states_calls: 0,
            layout_calls: 0,
        };

        // Plain style (color/spacing only) must NOT invoke render_states_support or render_layout_support.
        let mut color = PhpArray::new();
        color.insert(key("text"), Value::String(b"#111".to_vec()));
        let mut plain_style = PhpArray::new();
        plain_style.insert(key("color"), Value::Array(color));
        let mut attrs = PhpArray::new();
        attrs.insert(key("style"), Value::Array(plain_style));
        let block = Block::from_parts(
            Some(b"core/paragraph".to_vec()),
            Value::Array(attrs),
            Vec::new(),
            b"<p>Hello</p>".to_vec(),
            vec![Some(b"<p>Hello</p>".to_vec())],
        );
        let out = render_block(&mut ctx, &block).unwrap();
        assert_eq!(out, b"<p class=\"wp-block-paragraph\">Hello</p>");
        assert_eq!(ctx.states_calls, 0);
        assert_eq!(ctx.layout_calls, 0);

        // Style with a `@mobile` key invokes both supports, and Ok(None) keeps content intact.
        let mut mobile = PhpArray::new();
        mobile.insert(key("text"), Value::String(b"#222".to_vec()));
        let mut state_style = PhpArray::new();
        state_style.insert(key("@mobile"), Value::Array(mobile));
        let mut attrs2 = PhpArray::new();
        attrs2.insert(key("style"), Value::Array(state_style));
        let block2 = Block::from_parts(
            Some(b"core/paragraph".to_vec()),
            Value::Array(attrs2),
            Vec::new(),
            b"<p>Go</p>".to_vec(),
            vec![Some(b"<p>Go</p>".to_vec())],
        );
        let out2 = render_block(&mut ctx, &block2).unwrap();
        assert_eq!(out2, b"<p class=\"wp-block-paragraph\">Go</p>");
        assert_eq!(ctx.states_calls, 1);
        assert_eq!(ctx.layout_calls, 1);
    }
}
