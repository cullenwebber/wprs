#![forbid(unsafe_code)]
//! Source-backed block serialization parser. HTML and offsets are byte-oriented;
//! parsing does not render blocks or consult a PHP installation.
mod bindings;
#[path = "blocks/functions.rs"]
pub mod block_functions;
pub mod block_objects;
#[path = "wp_block_processor.rs"]
pub mod block_processor;
pub mod blocks_compat;
mod core_blocks;
pub mod editor_data;
#[path = "blocks/hooked.rs"]
pub mod hooked_blocks;
#[path = "wp_block_parser.rs"]
pub mod parser;
pub mod registries;
#[path = "wp_block_type_registry.rs"]
pub mod registry;
pub mod render;
#[path = "blocks/serialize.rs"]
pub mod serialize;
pub use core_blocks::CORE_BLOCK_JSON;
pub use parser::{Block, Frame, Parser, Token, TokenKind};

use std::sync::{Arc, OnceLock, RwLock};
use wprs_hooks::{HookContext, apply_filters};
use wprs_php::Value;

const PARSE_CACHE_SHARDS: usize = 16;
const PARSE_CACHE_MAX_PER_SHARD: usize = 64;
const PARSE_CACHE_MAX_DOC_BYTES: usize = 256 * 1024;

struct CachedParsedBlocks {
    hash: u64,
    doc: Box<[u8]>,
    blocks: Arc<Vec<Block>>,
}

struct ParseShard {
    entries: Vec<CachedParsedBlocks>,
    next_evict: usize,
}

#[inline]
fn hash_bytes(bytes: &[u8]) -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = wprs_php::FastBuildHasher.build_hasher();
    h.write_usize(bytes.len());
    h.write(bytes);
    h.finish()
}

fn parse_cache() -> &'static [RwLock<ParseShard>; PARSE_CACHE_SHARDS] {
    static CACHE: OnceLock<[RwLock<ParseShard>; PARSE_CACHE_SHARDS]> = OnceLock::new();
    CACHE.get_or_init(|| {
        std::array::from_fn(|_| {
            RwLock::new(ParseShard {
                entries: Vec::new(),
                next_evict: 0,
            })
        })
    })
}

/// Cached variant of [`parse_blocks`] returning a shared `Arc<Vec<Block>>`.
/// Safe because `WP_Block_Parser::parse` is a pure deterministic function of
/// `document`; bypasses the cache whenever a custom `block_parser_class` is selected.
pub fn parse_blocks_cached<C: HookContext>(
    ctx: &mut C,
    document: &[u8],
) -> Result<Arc<Vec<Block>>, &'static str> {
    if !ctx.hooks().observes_filter("block_parser_class") {
        ctx.hooks().record_unobserved_filter("block_parser_class");
    } else {
        let selected = apply_filters(
            ctx,
            "block_parser_class",
            Value::String(b"WP_Block_Parser".to_vec()),
            &[],
        );
        if selected != Value::String(b"WP_Block_Parser".to_vec()) {
            return Err("replacement block parser factory is not registered");
        }
    }
    if document.len() > PARSE_CACHE_MAX_DOC_BYTES {
        return Ok(Arc::new(Parser::new(document).parse()));
    }
    let hash = hash_bytes(document);
    let shard = &parse_cache()[(hash as usize) & (PARSE_CACHE_SHARDS - 1)];
    if let Ok(guard) = shard.read()
        && let Some(entry) = guard
            .entries
            .iter()
            .find(|e| e.hash == hash && e.doc.as_ref() == document)
    {
        return Ok(Arc::clone(&entry.blocks));
    }
    let blocks = Arc::new(Parser::new(document).parse());
    if let Ok(mut guard) = shard.write() {
        if let Some(existing) = guard
            .entries
            .iter()
            .find(|e| e.hash == hash && e.doc.as_ref() == document)
        {
            return Ok(Arc::clone(&existing.blocks));
        }
        let item = CachedParsedBlocks {
            hash,
            doc: document.to_vec().into_boxed_slice(),
            blocks: Arc::clone(&blocks),
        };
        if guard.entries.len() < PARSE_CACHE_MAX_PER_SHARD {
            guard.entries.push(item);
        } else {
            let idx = guard.next_evict % PARSE_CACHE_MAX_PER_SHARD;
            guard.entries[idx] = item;
            guard.next_evict = guard.next_evict.wrapping_add(1);
        }
    }
    Ok(blocks)
}

/// blocks.php::parse_blocks. Replacement parser factories need a Rust registry;
/// do not silently run the core parser after a plugin selects another parser.
pub fn parse_blocks<C: HookContext>(
    ctx: &mut C,
    document: &[u8],
) -> Result<Vec<Block>, &'static str> {
    parse_blocks_cached(ctx, document).map(|arc| (*arc).clone())
}

/// blocks.php::has_block( $block_name, $content ) for a content string.
pub fn has_block_in_content(block_name: &[u8], content: &[u8]) -> bool {
    if !content.windows(8).any(|w| w == b"<!-- wp:") {
        return false;
    }
    let name = if block_name.contains(&b'/') {
        block_name.to_vec()
    } else {
        [b"core/".as_slice(), block_name].concat()
    };
    let contains = |name: &[u8]| {
        let needle = [b"<!-- wp:".as_slice(), name, b" "].concat();
        content
            .windows(needle.len())
            .any(|w| w == needle.as_slice())
    };
    if contains(&name) {
        return true;
    }
    match name.strip_prefix(b"core/") {
        Some(short) => contains(short),
        None => false,
    }
}
