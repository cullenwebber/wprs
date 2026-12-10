#![forbid(unsafe_code)]
//! Request-owned implementation of wp-includes/plugin.php and class-wp-hook.php.
//! Callback tables can be frozen at boot. Counts, active iterations, stack and
//! registrations made by callbacks are always local to one request.

pub mod blocks_recovery_hooks;
pub mod class_json;
pub mod class_wp_atom_server;
pub mod class_wp_compat;
pub mod class_wp_connector_registry;
pub mod class_wp_error;
pub mod class_wp_exception;
pub mod class_wp_fatal_error_handler;
pub mod class_wp_filter_sentinel;
pub mod class_wp_hook_compat;
pub mod class_wp_object_cache_compat;
pub mod class_wp_plugin_dependencies;
pub mod class_wp_speculation_rules;
pub mod class_wp_text_diff_renderer_table;
pub mod class_wp_url_pattern_prefixer;
pub mod class_wp_view_config_data;
pub mod connectors;
pub mod core_apis_compat;
pub mod core_misc_hooks;
pub mod core_runtime_compat;
pub mod deprecated_part1;
pub mod deprecated_part2;
pub mod deprecated_part3;
pub mod functions_php;
pub mod load_compat;
pub mod load_php;
mod state_map;
pub mod text_diff;

pub use state_map::StateMap;

use indexmap::IndexMap;
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};
use wprs_php::{FastBuildHasher, Value};

type FastMap<K, V> = HashMap<K, V, FastBuildHasher>;

/// Inline-optimized hook name key (<= 31 bytes stored inline with zero heap
/// allocations) for per-request `did_filter` / `did_action` counters.
#[derive(Clone)]
enum HookName {
    Inline { len: u8, buf: [u8; 31] },
    Heap(Box<[u8]>),
}

impl HookName {
    #[inline]
    fn from_bytes(bytes: &[u8]) -> Self {
        if bytes.len() <= 31 {
            let mut buf = [0u8; 31];
            buf[..bytes.len()].copy_from_slice(bytes);
            Self::Inline {
                len: bytes.len() as u8,
                buf,
            }
        } else {
            Self::Heap(bytes.into())
        }
    }

    #[inline]
    fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Inline { len, buf } => &buf[..*len as usize],
            Self::Heap(b) => b,
        }
    }
}

impl std::borrow::Borrow<[u8]> for HookName {
    #[inline]
    fn borrow(&self) -> &[u8] {
        self.as_bytes()
    }
}

impl PartialEq for HookName {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

impl Eq for HookName {}

impl std::hash::Hash for HookName {
    #[inline]
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.as_bytes().hash(state);
    }
}

pub type CallbackFn<C> = Arc<dyn Fn(&mut C, &[Value]) -> Value + Send + Sync>;
type Table<C> = BTreeMap<i64, IndexMap<String, Callback<C>, FastBuildHasher>>;

pub struct Callback<C> {
    pub function: CallbackFn<C>,
    pub accepted_args: i64,
}
impl<C> Clone for Callback<C> {
    fn clone(&self) -> Self {
        Self {
            function: Arc::clone(&self.function),
            accepted_args: self.accepted_args,
        }
    }
}

#[inline]
fn bloom_bits(name: &str) -> (usize, u64, usize, u64) {
    use std::hash::{BuildHasher, Hasher};
    let mut h = FastBuildHasher.build_hasher();
    h.write(name.as_bytes());
    let v = h.finish();
    let b1 = (v & 255) as usize;
    let b2 = ((v >> 8) & 255) as usize;
    (b1 >> 6, 1u64 << (b1 & 63), b2 >> 6, 1u64 << (b2 & 63))
}

/// A frozen registry has no request state and can be shared by all workers.
pub struct Registry<C> {
    tables: FastMap<String, Arc<Table<C>>>,
    bloom: [u64; 4],
    has_all: bool,
}
impl<C> Default for Registry<C> {
    fn default() -> Self {
        Self {
            tables: FastMap::default(),
            bloom: [0; 4],
            has_all: false,
        }
    }
}
impl<C> Clone for Registry<C> {
    fn clone(&self) -> Self {
        Self {
            tables: self.tables.clone(),
            bloom: self.bloom,
            has_all: self.has_all,
        }
    }
}
impl<C> Registry<C> {
    #[inline]
    fn may_contain(&self, name: &str) -> bool {
        let (w1, m1, w2, m2) = bloom_bits(name);
        (self.bloom[w1] & m1) != 0 && (self.bloom[w2] & m2) != 0
    }

    /// wp-includes/plugin.php::add_filter / WP_Hook::add_filter at boot.
    /// Callback IDs are explicit stable Rust tokens; duplicate IDs replace in place.
    pub fn add(&mut self, name: &str, id: &str, priority: i64, callback: Callback<C>) {
        if name == "all" {
            self.has_all = true;
        }
        let (w1, m1, w2, m2) = bloom_bits(name);
        self.bloom[w1] |= m1;
        self.bloom[w2] |= m2;
        Arc::make_mut(self.tables.entry(name.into()).or_default())
            .entry(priority)
            .or_insert_with(|| IndexMap::with_hasher(FastBuildHasher))
            .insert(id.into(), callback);
    }
}

struct Iteration {
    priorities: Vec<i64>,
    index: usize,
    current_priority: Option<i64>,
}
struct Hook<C> {
    callbacks: Arc<Table<C>>,
    iterations: Vec<Iteration>,
    doing_action: bool,
}
impl<C> Hook<C> {
    fn new(callbacks: Arc<Table<C>>) -> Self {
        Self {
            callbacks,
            iterations: Vec::new(),
            doing_action: false,
        }
    }

    /// Port of class-wp-hook.php::resort_active_iterations, including the pointer
    /// adjustment when a removed current priority is reintroduced mid-dispatch.
    fn resort(&mut self, new_priority: Option<i64>, priority_existed: bool) {
        let priorities: Vec<i64> = self.callbacks.keys().copied().collect();
        for iteration in &mut self.iterations {
            if priorities.is_empty() {
                iteration.priorities.clear();
                iteration.index = 0;
                continue;
            }
            let Some(current) = iteration.priorities.get(iteration.index).copied() else {
                continue;
            };
            let mut next = priorities.clone();
            if current < next[0] {
                next.insert(0, current);
                iteration.priorities = next;
                iteration.index = 0;
                continue;
            }
            let mut index = next
                .iter()
                .position(|priority| *priority >= current)
                .unwrap_or(next.len());
            if new_priority.is_some()
                && new_priority == iteration.current_priority
                && !priority_existed
            {
                let previous = if index == next.len() {
                    next.len().checked_sub(1)
                } else {
                    index.checked_sub(1)
                };
                match previous {
                    None => index = 0,
                    Some(previous) if Some(next[previous]) == new_priority => index = previous,
                    _ => {}
                }
            }
            iteration.priorities = next;
            iteration.index = index;
        }
    }
}

/// Implement on a request's owned Ctx. Callbacks can freely reenter hooks or
/// register/remove callbacks because no registry borrow is held across a call.
pub trait HookContext: Sized {
    fn hooks(&mut self) -> &mut Hooks<Self>;
}

pub struct Hooks<C> {
    base: Arc<Registry<C>>,
    // None is a tombstone masking a boot registration. Detached active Hook
    // instances survive removal, just as a running PHP WP_Hook object does.
    overlay: FastMap<String, Option<usize>>,
    instances: Vec<Hook<C>>,
    stack: Vec<String>,
    action_counts: FastMap<HookName, u64>,
    filter_counts: FastMap<HookName, u64>,
    features: StateMap,
    has_all: bool,
    aborted: bool,
    mutation_gen: u64,
}
impl<C> Default for Hooks<C> {
    fn default() -> Self {
        Self::new(Arc::new(Registry::default()))
    }
}
impl<C> Hooks<C> {
    pub fn new(base: Arc<Registry<C>>) -> Self {
        let has_all = base.has_all;
        Self {
            base,
            overlay: FastMap::default(),
            instances: Vec::new(),
            stack: Vec::new(),
            action_counts: FastMap::default(),
            filter_counts: FastMap::default(),
            features: StateMap::default(),
            has_all,
            aborted: false,
            mutation_gen: 0,
        }
    }
    /// Monotonic counter incremented whenever hooks are added or removed in this request.
    #[inline]
    pub fn mutation_gen(&self) -> u64 {
        self.mutation_gen
    }
    /// Stop callbacks while a request-owned subsystem carries a typed failure.
    /// Active dispatch frames still unwind normally; the subsystem boundary
    /// resumes dispatch after taking its error.
    pub fn abort(&mut self) {
        self.aborted = true;
    }
    pub fn is_aborted(&self) -> bool {
        self.aborted
    }
    pub fn resume(&mut self) {
        self.aborted = false;
    }
    /// Whether a named filter or the global `all` hook can observe a filter call.
    #[inline]
    pub fn observes_filter(&self, name: &str) -> bool {
        !self.aborted && (self.has_all || self.exists(name))
    }
    /// Preserve `did_filter` when an unobserved value need not be materialized.
    pub fn record_unobserved_filter(&mut self, name: &str) {
        debug_assert!(!self.observes_filter(name));
        if !self.aborted {
            self.count_filter(name);
        }
    }
    #[inline]
    fn count_filter(&mut self, name: &str) {
        let bytes = name.as_bytes();
        if let Some(count) = self.filter_counts.get_mut(bytes) {
            *count += 1;
        } else {
            self.filter_counts.insert(HookName::from_bytes(bytes), 1);
        }
    }
    #[inline]
    fn count_action(&mut self, name: &str) {
        let bytes = name.as_bytes();
        if let Some(count) = self.action_counts.get_mut(bytes) {
            *count += 1;
        } else {
            self.action_counts.insert(HookName::from_bytes(bytes), 1);
        }
    }
    #[inline]
    fn exists(&self, name: &str) -> bool {
        if !self.overlay.is_empty()
            && let Some(id) = self.overlay.get(name)
        {
            return id.is_some();
        }
        self.base.may_contain(name) && self.base.tables.contains_key(name)
    }
    #[inline]
    fn table_ref(&self, name: &str) -> Option<&Table<C>> {
        if !self.overlay.is_empty()
            && let Some(entry) = self.overlay.get(name)
        {
            return entry.map(|id| self.instances[id].callbacks.as_ref());
        }
        if !self.base.may_contain(name) {
            return None;
        }
        self.base.tables.get(name).map(Arc::as_ref)
    }
    fn lookup(&mut self, name: &str) -> Option<usize> {
        if !self.overlay.is_empty()
            && let Some(id) = self.overlay.get(name)
        {
            return *id;
        }
        if !self.base.may_contain(name) {
            return None;
        }
        let callbacks = self.base.tables.get(name)?.clone();
        let id = self.instances.len();
        self.instances.push(Hook::new(callbacks));
        self.overlay.insert(name.into(), Some(id));
        Some(id)
    }
    fn ensure(&mut self, name: &str) -> usize {
        if let Some(id) = self.lookup(name) {
            return id;
        }
        let id = self.instances.len();
        self.instances.push(Hook::new(Arc::new(Table::new())));
        self.overlay.insert(name.into(), Some(id));
        id
    }

    /// wp-includes/plugin.php::add_filter / add_action; the callback ID identifies
    /// the same Rust callable across add/remove/has operations.
    pub fn add(
        &mut self,
        name: &str,
        callback_id: &str,
        priority: i64,
        callback: Callback<C>,
    ) -> bool {
        self.mutation_gen = self.mutation_gen.wrapping_add(1);
        let id = self.ensure(name);
        let hook = &mut self.instances[id];
        let existed = hook.callbacks.contains_key(&priority);
        Arc::make_mut(&mut hook.callbacks)
            .entry(priority)
            .or_insert_with(|| IndexMap::with_hasher(FastBuildHasher))
            .insert(callback_id.into(), callback);
        hook.resort(Some(priority), existed);
        if name == "all" {
            self.has_all = true;
        }
        true
    }

    /// wp-includes/plugin.php::remove_filter / remove_action and WP_Hook::remove_filter.
    pub fn remove(&mut self, name: &str, callback_id: &str, priority: i64) -> bool {
        let Some(id) = self.lookup(name) else {
            return false;
        };
        let hook = &mut self.instances[id];
        let Some(callbacks) = Arc::make_mut(&mut hook.callbacks).get_mut(&priority) else {
            return false;
        };
        let existed = callbacks.shift_remove(callback_id).is_some();
        if existed {
            self.mutation_gen = self.mutation_gen.wrapping_add(1);
        }
        if existed && callbacks.is_empty() {
            Arc::make_mut(&mut hook.callbacks).remove(&priority);
            hook.resort(None, false);
        }
        if hook.callbacks.is_empty() {
            self.overlay.insert(name.into(), None);
            if name == "all" {
                self.has_all = false;
            }
        }
        existed
    }

    /// wp-includes/plugin.php::remove_all_filters / remove_all_actions.
    pub fn remove_all(&mut self, name: &str, priority: Option<i64>) -> bool {
        if let Some(id) = self.lookup(name) {
            self.mutation_gen = self.mutation_gen.wrapping_add(1);
            let hook = &mut self.instances[id];
            if let Some(priority) = priority {
                Arc::make_mut(&mut hook.callbacks).remove(&priority);
            } else {
                Arc::make_mut(&mut hook.callbacks).clear();
            }
            hook.resort(None, false);
            if hook.callbacks.is_empty() {
                self.overlay.insert(name.into(), None);
                if name == "all" {
                    self.has_all = false;
                }
            }
        }
        true
    }

    /// wp-includes/plugin.php::has_filter / has_action and WP_Hook::has_filter.
    /// A callback-only lookup returns its first priority (including zero).
    pub fn has(&mut self, name: &str, callback: Option<&str>, priority: Option<i64>) -> Value {
        let Some(table) = self.table_ref(name) else {
            return Value::Bool(false);
        };
        let Some(callback) = callback else {
            return Value::Bool(table.values().any(|group| !group.is_empty()));
        };
        if let Some(priority) = priority {
            return Value::Bool(
                table
                    .get(&priority)
                    .is_some_and(|group| group.contains_key(callback)),
            );
        }
        table
            .iter()
            .find(|(_, group)| group.contains_key(callback))
            .map_or(Value::Bool(false), |(priority, _)| Value::Int(*priority))
    }

    /// The lowest priority a callback is attached at, if any.
    pub fn lowest_priority(&mut self, name: &str) -> Option<i64> {
        self.table_ref(name)?
            .iter()
            .filter(|(_, group)| !group.is_empty())
            .map(|(priority, _)| *priority)
            .min()
    }

    /// The number of callbacks attached to a hook, over all priorities.
    pub fn callback_count(&mut self, name: &str) -> usize {
        let Some(table) = self.table_ref(name) else {
            return 0;
        };
        table.values().map(|group| group.len()).sum()
    }

    /// Request-scoped typed state for modules outside this crate, such as
    /// compiled plugins porting PHP globals and statics (one entry per type).
    pub fn state(&mut self) -> &mut StateMap {
        &mut self.features
    }
    /// wp-includes/plugin.php::current_filter / current_action.
    pub fn current(&self) -> Option<&str> {
        self.stack.last().map(String::as_str)
    }
    /// Push a filter name onto the active filter stack (used by default fast paths).
    pub fn push_current(&mut self, name: &str) {
        self.stack.push(name.to_owned());
    }
    /// Pop the top filter name from the active filter stack.
    pub fn pop_current(&mut self) {
        self.stack.pop();
    }
    /// wp-includes/plugin.php::doing_filter / doing_action (these are aliases).
    pub fn doing(&self, name: Option<&str>) -> bool {
        name.map_or(!self.stack.is_empty(), |name| {
            self.stack.iter().any(|current| current == name)
        })
    }
    /// wp-includes/plugin.php::add_action (alias of add_filter).
    pub fn add_action(
        &mut self,
        name: &str,
        callback_id: &str,
        priority: i64,
        callback: Callback<C>,
    ) -> bool {
        self.add(name, callback_id, priority, callback)
    }
    /// wp-includes/plugin.php::remove_action (alias of remove_filter).
    pub fn remove_action(&mut self, name: &str, callback_id: &str, priority: i64) -> bool {
        self.remove(name, callback_id, priority)
    }
    /// wp-includes/plugin.php::remove_all_actions (alias of remove_all_filters).
    pub fn remove_all_actions(&mut self, name: &str, priority: Option<i64>) -> bool {
        self.remove_all(name, priority)
    }
    /// wp-includes/plugin.php::has_action (alias of has_filter).
    pub fn has_action(
        &mut self,
        name: &str,
        callback: Option<&str>,
        priority: Option<i64>,
    ) -> Value {
        self.has(name, callback, priority)
    }
    /// wp-includes/plugin.php::current_action (alias of current_filter).
    pub fn current_action(&self) -> Option<&str> {
        self.current()
    }
    /// wp-includes/plugin.php::doing_action (alias of doing_filter).
    pub fn doing_action(&self, name: Option<&str>) -> bool {
        self.doing(name)
    }
    /// wp-includes/plugin.php::did_action.
    pub fn did_action(&self, name: &str) -> u64 {
        self.action_counts
            .get(name.as_bytes())
            .copied()
            .unwrap_or(0)
    }
    /// wp-includes/plugin.php::did_filter.
    pub fn did_filter(&self, name: &str) -> u64 {
        self.filter_counts
            .get(name.as_bytes())
            .copied()
            .unwrap_or(0)
    }
    /// class-wp-hook.php::current_priority exposes the first active iteration.
    pub fn current_priority(&mut self, name: &str) -> Option<i64> {
        let id = self.lookup(name)?;
        let iteration = self.instances[id].iterations.first()?;
        iteration.priorities.get(iteration.index).copied()
    }
}

/// Port of wp-includes/plugin.php::_wp_call_all_hook.
pub fn call_all_hook<C: HookContext>(ctx: &mut C, args: Vec<Value>) {
    if ctx.hooks().is_aborted() {
        return;
    }
    if let Some(id) = ctx.hooks().lookup("all") {
        dispatch(ctx, id, Value::Null, args, Dispatch::All);
    }
}

fn slice_to_php_array(args: &[Value]) -> Value {
    let mut arr = wprs_php::PhpArray::new();
    for (i, v) in args.iter().enumerate() {
        arr.insert(wprs_php::Key::Int(i as i64), v.clone());
    }
    Value::Array(arr)
}

/// Port of wp-includes/plugin.php::apply_filters_ref_array.
pub fn apply_filters_ref_array<C: HookContext>(ctx: &mut C, name: &str, args: &[Value]) -> Value {
    let value = args.first().cloned().unwrap_or(Value::Null);
    if ctx.hooks().is_aborted() {
        return value;
    }
    ctx.hooks().count_filter(name);
    let all = if ctx.hooks().has_all && ctx.hooks().lookup("all").is_some() {
        ctx.hooks().stack.push(name.into());
        let all_args = vec![
            Value::String(name.as_bytes().to_vec()),
            slice_to_php_array(args),
        ];
        call_all_hook(ctx, all_args);
        ctx.hooks().has_all
    } else {
        false
    };
    let Some(id) = ctx.hooks().lookup(name) else {
        if all {
            ctx.hooks().stack.pop();
        }
        return value;
    };
    if !all {
        ctx.hooks().stack.push(name.into());
    }
    let result = dispatch(ctx, id, value, args.to_vec(), Dispatch::Filter);
    ctx.hooks().stack.pop();
    result
}

/// Port of wp-includes/plugin.php::do_action_ref_array.
pub fn do_action_ref_array<C: HookContext>(ctx: &mut C, name: &str, args: &[Value]) {
    if ctx.hooks().is_aborted() {
        return;
    }
    ctx.hooks().count_action(name);
    let all = if ctx.hooks().has_all {
        ctx.hooks().stack.push(name.into());
        let all_args = vec![
            Value::String(name.as_bytes().to_vec()),
            slice_to_php_array(args),
        ];
        call_all_hook(ctx, all_args);
        ctx.hooks().has_all
    } else {
        false
    };
    let Some(id) = ctx.hooks().lookup(name) else {
        if all {
            ctx.hooks().stack.pop();
        }
        return;
    };
    if !all {
        ctx.hooks().stack.push(name.into());
    }
    dispatch(
        ctx,
        id,
        Value::String(Vec::new()),
        args.to_vec(),
        Dispatch::Action,
    );
    ctx.hooks().stack.pop();
}

/// Port of wp-includes/functions.php::_deprecated_function.
pub fn deprecated_function<C: HookContext>(
    ctx: &mut C,
    function_name: &[u8],
    version: &[u8],
    replacement: &[u8],
    wp_debug: bool,
) {
    do_action(
        ctx,
        "deprecated_function_run",
        &[
            Value::String(function_name.to_vec()),
            Value::String(replacement.to_vec()),
            Value::String(version.to_vec()),
        ],
    );
    if wp_debug {
        let _ = apply_filters(
            ctx,
            "deprecated_function_trigger_error",
            Value::Bool(true),
            &[],
        );
    }
}

/// Port of wp-includes/functions.php::_deprecated_constructor.
pub fn deprecated_constructor<C: HookContext>(
    ctx: &mut C,
    class_name: &[u8],
    version: &[u8],
    parent_class: &[u8],
    wp_debug: bool,
) {
    do_action(
        ctx,
        "deprecated_constructor_run",
        &[
            Value::String(class_name.to_vec()),
            Value::String(version.to_vec()),
            Value::String(parent_class.to_vec()),
        ],
    );
    if wp_debug {
        let _ = apply_filters(
            ctx,
            "deprecated_constructor_trigger_error",
            Value::Bool(true),
            &[],
        );
    }
}

/// Port of wp-includes/functions.php::_deprecated_class.
pub fn deprecated_class<C: HookContext>(
    ctx: &mut C,
    class_name: &[u8],
    version: &[u8],
    replacement: &[u8],
    wp_debug: bool,
) {
    do_action(
        ctx,
        "deprecated_class_run",
        &[
            Value::String(class_name.to_vec()),
            Value::String(replacement.to_vec()),
            Value::String(version.to_vec()),
        ],
    );
    if wp_debug {
        let _ = apply_filters(
            ctx,
            "deprecated_class_trigger_error",
            Value::Bool(true),
            &[],
        );
    }
}

/// Port of wp-includes/functions.php::_deprecated_file.
pub fn deprecated_file<C: HookContext>(
    ctx: &mut C,
    file: &[u8],
    version: &[u8],
    replacement: &[u8],
    message: &[u8],
    wp_debug: bool,
) {
    do_action(
        ctx,
        "deprecated_file_included",
        &[
            Value::String(file.to_vec()),
            Value::String(replacement.to_vec()),
            Value::String(version.to_vec()),
            Value::String(message.to_vec()),
        ],
    );
    if wp_debug {
        let _ = apply_filters(ctx, "deprecated_file_trigger_error", Value::Bool(true), &[]);
    }
}

/// Port of wp-includes/functions.php::_deprecated_argument.
pub fn deprecated_argument<C: HookContext>(
    ctx: &mut C,
    function_name: &[u8],
    version: &[u8],
    message: &[u8],
    wp_debug: bool,
) {
    do_action(
        ctx,
        "deprecated_argument_run",
        &[
            Value::String(function_name.to_vec()),
            Value::String(message.to_vec()),
            Value::String(version.to_vec()),
        ],
    );
    if wp_debug {
        let _ = apply_filters(
            ctx,
            "deprecated_argument_trigger_error",
            Value::Bool(true),
            &[],
        );
    }
}

/// Port of wp-includes/functions.php::_deprecated_hook.
pub fn deprecated_hook<C: HookContext>(
    ctx: &mut C,
    hook: &[u8],
    version: &[u8],
    replacement: &[u8],
    message: &[u8],
    wp_debug: bool,
) {
    do_action(
        ctx,
        "deprecated_hook_run",
        &[
            Value::String(hook.to_vec()),
            Value::String(replacement.to_vec()),
            Value::String(version.to_vec()),
            Value::String(message.to_vec()),
        ],
    );
    if wp_debug {
        let _ = apply_filters(ctx, "deprecated_hook_trigger_error", Value::Bool(true), &[]);
    }
}

/// Port of wp-includes/functions.php::_doing_it_wrong.
pub fn doing_it_wrong<C: HookContext>(
    ctx: &mut C,
    function_name: &[u8],
    message: &[u8],
    version: &[u8],
    wp_debug: bool,
) {
    let args = [
        Value::String(function_name.to_vec()),
        Value::String(message.to_vec()),
        Value::String(version.to_vec()),
    ];
    do_action(ctx, "doing_it_wrong_run", &args);
    if wp_debug {
        let _ = apply_filters(
            ctx,
            "doing_it_wrong_trigger_error",
            Value::Bool(true),
            &args,
        );
    }
}

/// Port of wp-includes/plugin.php::apply_filters_deprecated.
pub fn apply_filters_deprecated<C: HookContext>(
    ctx: &mut C,
    name: &str,
    args: &[Value],
    version: &[u8],
    replacement: &[u8],
    message: &[u8],
    wp_debug: bool,
) -> Value {
    if !ctx.hooks().has(name, None, None).to_bool() {
        return args.first().cloned().unwrap_or(Value::Null);
    }
    deprecated_hook(
        ctx,
        name.as_bytes(),
        version,
        replacement,
        message,
        wp_debug,
    );
    apply_filters_ref_array(ctx, name, args)
}

/// Port of wp-includes/plugin.php::do_action_deprecated.
pub fn do_action_deprecated<C: HookContext>(
    ctx: &mut C,
    name: &str,
    args: &[Value],
    version: &[u8],
    replacement: &[u8],
    message: &[u8],
    wp_debug: bool,
) {
    if !ctx.hooks().has_action(name, None, None).to_bool() {
        return;
    }
    deprecated_hook(
        ctx,
        name.as_bytes(),
        version,
        replacement,
        message,
        wp_debug,
    );
    do_action_ref_array(ctx, name, args);
}

/// Port of wp-includes/plugin.php::_wp_filter_build_unique_id.
pub fn filter_build_unique_id(
    _hook_name: &[u8],
    callback: &Value,
    _priority: i64,
) -> Option<Vec<u8>> {
    match callback {
        Value::String(s) => Some(s.clone()),
        Value::Object { properties, .. } => {
            let id = match properties.get(&wprs_php::Key::from_bytes(b"__spl_object_id".to_vec())) {
                Some(Value::Int(id)) => *id,
                _ => 1,
            };
            Some(format!("spl_object_id:{id}").into_bytes())
        }
        Value::Array(arr) => {
            let Some(Value::String(method)) = arr.get(&wprs_php::Key::Int(1)) else {
                return None;
            };
            match arr.get(&wprs_php::Key::Int(0)) {
                Some(Value::Object { properties, .. }) => {
                    let id = match properties
                        .get(&wprs_php::Key::from_bytes(b"__spl_object_id".to_vec()))
                    {
                        Some(Value::Int(id)) => *id,
                        _ => 1,
                    };
                    let mut out = id.to_string().into_bytes();
                    out.extend_from_slice(method);
                    Some(out)
                }
                Some(Value::String(class)) => {
                    let mut out = class.clone();
                    out.extend_from_slice(b"::");
                    out.extend_from_slice(method);
                    Some(out)
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// POSIX PHP `dirname( $path )`.
pub fn php_dirname(path: &[u8]) -> Vec<u8> {
    if path.is_empty() {
        return Vec::new();
    }
    let end = path.iter().rposition(|&b| b != b'/').map_or(0, |i| i + 1);
    if end == 0 {
        return b"/".to_vec();
    }
    let trimmed = &path[..end];
    let Some(slash) = trimmed.iter().rposition(|&b| b == b'/') else {
        return b".".to_vec();
    };
    let dir_end = trimmed[..slash]
        .iter()
        .rposition(|&b| b != b'/')
        .map_or(0, |i| i + 1);
    if dir_end == 0 {
        b"/".to_vec()
    } else {
        trimmed[..dir_end].to_vec()
    }
}

fn trim_slashes(path: &[u8]) -> Vec<u8> {
    let start = path.iter().position(|&b| b != b'/').unwrap_or(path.len());
    let end = path
        .iter()
        .rposition(|&b| b != b'/')
        .map_or(start, |i| i + 1);
    path[start..end].to_vec()
}

/// Port of wp-includes/plugin.php::plugin_basename.
/// `plugin_paths` holds `$wp_plugin_paths` entries `(dir, realdir)`.
pub fn plugin_basename(
    file: &[u8],
    plugin_dir: &[u8],
    mu_plugin_dir: &[u8],
    plugin_paths: &[(Vec<u8>, Vec<u8>)],
) -> Vec<u8> {
    let mut file = wprs_php::functions_php::wp_normalize_path(file);
    let mut sorted = plugin_paths.to_vec();
    // arsort( $wp_plugin_paths ) sorts descending by value ($realdir).
    sorted.sort_by(|a, b| b.1.cmp(&a.1));
    for (dir, realdir) in &sorted {
        if file.starts_with(realdir) {
            let mut next = dir.clone();
            next.extend_from_slice(&file[realdir.len()..]);
            file = next;
        }
    }
    let plugin_dir = wprs_php::functions_php::wp_normalize_path(plugin_dir);
    let mu_plugin_dir = wprs_php::functions_php::wp_normalize_path(mu_plugin_dir);
    let mut p_prefix = plugin_dir;
    p_prefix.push(b'/');
    let mut mu_prefix = mu_plugin_dir;
    mu_prefix.push(b'/');
    // preg_replace( '#^' . preg_quote( $plugin_dir, '#' ) . '/|^' . preg_quote( $mu_plugin_dir, '#' ) . '/#', '', $file )
    if file.starts_with(&p_prefix) {
        file = file[p_prefix.len()..].to_vec();
    } else if file.starts_with(&mu_prefix) {
        file = file[mu_prefix.len()..].to_vec();
    }
    if file.starts_with(&mu_prefix) {
        file = file[mu_prefix.len()..].to_vec();
    }
    trim_slashes(&file)
}

/// Port of wp-includes/plugin.php::wp_register_plugin_realpath.
/// `resolved_realpath` is `realpath($file)` (`None` when `realpath` returns `false`).
pub fn register_plugin_realpath(
    file: &[u8],
    resolved_realpath: Option<&[u8]>,
    plugin_dir: &[u8],
    mu_plugin_dir: &[u8],
    plugin_paths: &mut Vec<(Vec<u8>, Vec<u8>)>,
) -> bool {
    let wp_plugin_path = wprs_php::functions_php::wp_normalize_path(plugin_dir);
    let wpmu_plugin_path = wprs_php::functions_php::wp_normalize_path(mu_plugin_dir);
    let plugin_path = wprs_php::functions_php::wp_normalize_path(&php_dirname(file));
    let real_dir = php_dirname(resolved_realpath.unwrap_or(b""));
    let plugin_realpath = wprs_php::functions_php::wp_normalize_path(&real_dir);

    if plugin_path == wp_plugin_path || plugin_path == wpmu_plugin_path {
        return false;
    }
    if plugin_path != plugin_realpath {
        if let Some(entry) = plugin_paths.iter_mut().find(|(k, _)| *k == plugin_path) {
            entry.1 = plugin_realpath;
        } else {
            plugin_paths.push((plugin_path, plugin_realpath));
        }
    }
    true
}

/// Port of wp-includes/plugin.php::plugin_dir_path: `trailingslashit( dirname( $file ) )`.
pub fn plugin_dir_path(file: &[u8]) -> Vec<u8> {
    let mut dir = php_dirname(file);
    while matches!(dir.last(), Some(b'/' | b'\\')) {
        dir.pop();
    }
    dir.push(b'/');
    dir
}

/// Port of wp-includes/link-template.php::plugins_url.
#[allow(clippy::too_many_arguments)]
pub fn plugins_url<C: HookContext>(
    ctx: &mut C,
    path: &[u8],
    plugin: &[u8],
    plugin_dir: &[u8],
    mu_plugin_dir: &[u8],
    plugin_url: &[u8],
    mu_plugin_url: &[u8],
    plugin_paths: &[(Vec<u8>, Vec<u8>)],
) -> Vec<u8> {
    let path = wprs_php::functions_php::wp_normalize_path(path);
    let plugin = wprs_php::functions_php::wp_normalize_path(plugin);
    let mu_dir_norm = wprs_php::functions_php::wp_normalize_path(mu_plugin_dir);

    let mut url = if !plugin.is_empty() && plugin != b"0" && plugin.starts_with(&mu_dir_norm) {
        mu_plugin_url.to_vec()
    } else {
        plugin_url.to_vec()
    };

    if !plugin.is_empty() && plugin != b"0" {
        let base = plugin_basename(&plugin, plugin_dir, mu_plugin_dir, plugin_paths);
        let folder = php_dirname(&base);
        if folder != b"." {
            let trimmed_start = folder
                .iter()
                .position(|&b| b != b'/')
                .unwrap_or(folder.len());
            url.push(b'/');
            url.extend_from_slice(&folder[trimmed_start..]);
        }
    }

    if !path.is_empty() && path != b"0" {
        let trimmed_start = path.iter().position(|&b| b != b'/').unwrap_or(path.len());
        url.push(b'/');
        url.extend_from_slice(&path[trimmed_start..]);
    }

    match apply_filters(
        ctx,
        "plugins_url",
        Value::String(url),
        &[Value::String(path), Value::String(plugin)],
    ) {
        Value::String(s) => s,
        other => wprs_php::encode_stored(&other).unwrap_or_default(),
    }
}

/// Port of wp-includes/plugin.php::plugin_dir_url: `trailingslashit( plugins_url( '', $file ) )`.
pub fn plugin_dir_url<C: HookContext>(
    ctx: &mut C,
    file: &[u8],
    plugin_dir: &[u8],
    mu_plugin_dir: &[u8],
    plugin_url: &[u8],
    mu_plugin_url: &[u8],
    plugin_paths: &[(Vec<u8>, Vec<u8>)],
) -> Vec<u8> {
    let mut url = plugins_url(
        ctx,
        b"",
        file,
        plugin_dir,
        mu_plugin_dir,
        plugin_url,
        mu_plugin_url,
        plugin_paths,
    );
    while matches!(url.last(), Some(b'/' | b'\\')) {
        url.pop();
    }
    url.push(b'/');
    url
}

/// Port of wp-includes/plugin.php::register_activation_hook.
pub fn register_activation_hook<C: HookContext>(
    ctx: &mut C,
    file: &[u8],
    callback_id: &str,
    callback: Callback<C>,
    plugin_dir: &[u8],
    mu_plugin_dir: &[u8],
    plugin_paths: &[(Vec<u8>, Vec<u8>)],
) -> String {
    let base = plugin_basename(file, plugin_dir, mu_plugin_dir, plugin_paths);
    let hook = format!("activate_{}", String::from_utf8_lossy(&base));
    ctx.hooks().add_action(&hook, callback_id, 10, callback);
    hook
}

/// Port of wp-includes/plugin.php::register_deactivation_hook.
pub fn register_deactivation_hook<C: HookContext>(
    ctx: &mut C,
    file: &[u8],
    callback_id: &str,
    callback: Callback<C>,
    plugin_dir: &[u8],
    mu_plugin_dir: &[u8],
    plugin_paths: &[(Vec<u8>, Vec<u8>)],
) -> String {
    let base = plugin_basename(file, plugin_dir, mu_plugin_dir, plugin_paths);
    let hook = format!("deactivate_{}", String::from_utf8_lossy(&base));
    ctx.hooks().add_action(&hook, callback_id, 10, callback);
    hook
}

/// Port of wp-includes/plugin.php::register_uninstall_hook.
/// Returns `true` when `uninstall_plugins` was updated (`update_option` called).
#[allow(clippy::too_many_arguments)]
pub fn register_uninstall_hook<C: HookContext>(
    ctx: &mut C,
    file: &[u8],
    callback: &Value,
    uninstallable_plugins: &mut wprs_php::PhpArray,
    plugin_dir: &[u8],
    mu_plugin_dir: &[u8],
    plugin_paths: &[(Vec<u8>, Vec<u8>)],
    wp_debug: bool,
) -> bool {
    if let Value::Array(arr) = callback
        && matches!(arr.get(&wprs_php::Key::Int(0)), Some(Value::Object { .. }))
    {
        doing_it_wrong(
            ctx,
            b"register_uninstall_hook",
            b"Only a static class method or function can be used in an uninstall hook.",
            b"3.1.0",
            wp_debug,
        );
        return false;
    }
    let base = plugin_basename(file, plugin_dir, mu_plugin_dir, plugin_paths);
    let key = wprs_php::Key::from_bytes(base);
    let needs_update = match uninstallable_plugins.get(&key) {
        None | Some(Value::Null) => true,
        Some(existing) => existing != callback,
    };
    if needs_update {
        uninstallable_plugins.insert(key, callback.clone());
    }
    needs_update
}

/// Port of wp-includes/plugin.php::apply_filters (value API).
pub fn apply_filters<C: HookContext>(
    ctx: &mut C,
    name: &str,
    value: Value,
    extra: &[Value],
) -> Value {
    if ctx.hooks().is_aborted() {
        return value;
    }
    ctx.hooks().count_filter(name);
    let all = if ctx.hooks().has_all
        && let Some(id) = ctx.hooks().lookup("all")
    {
        ctx.hooks().stack.push(name.into());
        let mut all_args = Vec::with_capacity(extra.len() + 2);
        all_args.push(Value::String(name.as_bytes().to_vec()));
        all_args.push(value.clone());
        all_args.extend_from_slice(extra);
        dispatch(ctx, id, Value::Null, all_args, Dispatch::All);
        ctx.hooks().has_all
    } else {
        false
    };
    let Some(id) = ctx.hooks().lookup(name) else {
        if all {
            ctx.hooks().stack.pop();
        }
        return value;
    };
    if !all {
        ctx.hooks().stack.push(name.into());
    }
    let mut args = Vec::with_capacity(extra.len() + 1);
    args.push(value.clone());
    args.extend_from_slice(extra);
    let result = dispatch(ctx, id, value, args, Dispatch::Filter);
    ctx.hooks().stack.pop();
    result
}

/// Port of wp-includes/plugin.php::do_action, including its PHP4-style
/// single-element array wrapping of the first object argument.
pub fn do_action<C: HookContext>(ctx: &mut C, name: &str, args: &[Value]) {
    if ctx.hooks().is_aborted() {
        return;
    }
    ctx.hooks().count_action(name);
    let all = if ctx.hooks().has_all
        && let Some(id) = ctx.hooks().lookup("all")
    {
        ctx.hooks().stack.push(name.into());
        let mut all_args = Vec::with_capacity(args.len() + 1);
        all_args.push(Value::String(name.as_bytes().to_vec()));
        all_args.extend_from_slice(args);
        dispatch(ctx, id, Value::Null, all_args, Dispatch::All);
        ctx.hooks().has_all
    } else {
        false
    };
    let Some(id) = ctx.hooks().lookup(name) else {
        if all {
            ctx.hooks().stack.pop();
        }
        return;
    };
    if !all {
        ctx.hooks().stack.push(name.into());
    }
    let mut args = if args.is_empty() {
        vec![Value::String(Vec::new())]
    } else {
        args.to_vec()
    };
    let wrapped = if let Some(Value::Array(array)) = args.first() {
        let mut entries = array.iter();
        match (entries.next(), entries.next()) {
            (Some((wprs_php::Key::Int(0), object @ Value::Object { .. })), None) => {
                Some(object.clone())
            }
            _ => None,
        }
    } else {
        None
    };
    if let Some(object) = wrapped {
        args[0] = object;
    }
    dispatch(ctx, id, Value::String(Vec::new()), args, Dispatch::Action);
    ctx.hooks().stack.pop();
}

#[derive(Clone, Copy, PartialEq)]
enum Dispatch {
    Filter,
    Action,
    All,
}

/// Port of wp-includes/class-wp-hook.php::WP_Hook::apply_filters,
/// WP_Hook::do_action and WP_Hook::do_all_hook. Take a priority's
/// callback snapshot before calling user code, mirroring PHP foreach/COW rules.
fn dispatch<C: HookContext>(
    ctx: &mut C,
    id: usize,
    mut value: Value,
    mut args: Vec<Value>,
    kind: Dispatch,
) -> Value {
    let hooks = ctx.hooks();
    let hook = &mut hooks.instances[id];
    if kind == Dispatch::Action {
        hook.doing_action = true;
    }
    if hook.callbacks.is_empty() || hooks.aborted {
        if kind == Dispatch::Action && hook.iterations.is_empty() {
            hook.doing_action = false;
        }
        return value;
    }
    let level = hook.iterations.len();
    let num_args = args.len();
    hook.iterations.push(Iteration {
        priorities: hook.callbacks.keys().copied().collect(),
        index: 0,
        current_priority: None,
    });
    loop {
        if ctx.hooks().is_aborted() {
            break;
        }
        let hooks = ctx.hooks();
        let hook = &mut hooks.instances[id];
        let frame = &mut hook.iterations[level];
        let Some(priority) = frame.priorities.get(frame.index).copied() else {
            break;
        };
        if kind != Dispatch::All {
            frame.current_priority = Some(priority);
        }
        let callbacks: Vec<Callback<C>> = hook
            .callbacks
            .get(&priority)
            .map(|group| group.values().cloned().collect())
            .unwrap_or_default();
        for callback in callbacks {
            if ctx.hooks().is_aborted() {
                break;
            }
            if kind != Dispatch::All && !ctx.hooks().instances[id].doing_action {
                if args.is_empty() {
                    args.push(value.clone());
                } else {
                    args[0] = value.clone();
                }
            }
            let count = if kind == Dispatch::All {
                args.len()
            } else if callback.accepted_args == 0 {
                0
            } else if callback.accepted_args >= num_args as i64 {
                args.len()
            } else if callback.accepted_args > 0 {
                (callback.accepted_args as usize).min(args.len())
            } else {
                // PHP array_slice(..., 0, negative_length) omits trailing arguments.
                args.len()
                    .saturating_sub(callback.accepted_args.unsigned_abs() as usize)
            };
            let result = (callback.function)(ctx, &args[..count]);
            if kind != Dispatch::All {
                value = result;
            }
        }
        let frame = &mut ctx.hooks().instances[id].iterations[level];
        frame.index = frame.index.saturating_add(1);
    }
    let hook = &mut ctx.hooks().instances[id];
    hook.iterations.pop();
    if kind == Dispatch::Action && hook.iterations.is_empty() {
        hook.doing_action = false;
    }
    value
}

/// wp-includes/functions.php::wp_removable_query_args().
pub fn wp_removable_query_args<C: HookContext>(ctx: &mut C) -> Value {
    const ARGS: &[&[u8]] = &[
        b"activate",
        b"activated",
        b"admin_email_remind_later",
        b"approved",
        b"core-major-auto-updates-saved",
        b"deactivate",
        b"delete_count",
        b"deleted",
        b"disabled",
        b"doing_wp_cron",
        b"enabled",
        b"error",
        b"hotkeys_highlight_first",
        b"hotkeys_highlight_last",
        b"ids",
        b"locked",
        b"message",
        b"same",
        b"saved",
        b"settings-updated",
        b"skipped",
        b"spammed",
        b"trashed",
        b"unspammed",
        b"untrashed",
        b"update",
        b"updated",
        b"wp-post-new-reload",
    ];
    let mut arr = wprs_php::PhpArray::new();
    for (idx, item) in ARGS.iter().enumerate() {
        arr.insert(wprs_php::Key::Int(idx as i64), Value::String(item.to_vec()));
    }
    apply_filters(ctx, "removable_query_args", Value::Array(arr), &[])
}

/// wp-includes/functions.php::_wp_json_prepare_data( $value ).
pub fn wp_json_prepare_data<C: HookContext>(ctx: &mut C, value: Value, wp_debug: bool) -> Value {
    deprecated_function(ctx, b"_wp_json_prepare_data", b"5.3.0", b"", wp_debug);
    value
}

/// PHP gettype( $value ) name.
fn php_gettype(value: &Value) -> &'static str {
    match value {
        Value::Null => "NULL",
        Value::Bool(_) => "boolean",
        Value::Int(_) => "integer",
        Value::Float(_) => "double",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object { .. } => "object",
    }
}

/// wp-includes/functions.php::_validate_cache_id( $object_id ).
pub fn validate_cache_id<C: HookContext>(ctx: &mut C, object_id: &Value, wp_debug: bool) -> bool {
    match object_id {
        Value::Int(_) => return true,
        Value::String(s) if object_id.to_int().to_string().as_bytes() == s.as_slice() => {
            return true;
        }
        _ => {}
    }
    let message = format!(
        "Object ID must be an integer, {} given.",
        php_gettype(object_id)
    );
    doing_it_wrong(
        ctx,
        b"_get_non_cached_ids",
        message.as_bytes(),
        b"6.3.0",
        wp_debug,
    );
    false
}

/// wp-includes/functions.php::wp_get_update_php_url().
pub fn wp_get_update_php_url<C: HookContext>(ctx: &mut C, env_url: Option<&[u8]>) -> Value {
    let default_url = wprs_php::functions_php::wp_get_default_update_php_url().as_bytes();
    let initial = env_url.unwrap_or(default_url);
    let filtered = apply_filters(
        ctx,
        "wp_update_php_url",
        Value::String(initial.to_vec()),
        &[],
    );
    if !filtered.to_bool() {
        Value::String(default_url.to_vec())
    } else {
        filtered
    }
}

/// wp-includes/functions.php::wp_get_update_https_url().
pub fn wp_get_update_https_url<C: HookContext>(ctx: &mut C, env_url: Option<&[u8]>) -> Value {
    let default_url = wprs_php::functions_php::wp_get_default_update_https_url().as_bytes();
    let initial = env_url.unwrap_or(default_url);
    let filtered = apply_filters(
        ctx,
        "wp_update_https_url",
        Value::String(initial.to_vec()),
        &[],
    );
    if !filtered.to_bool() {
        Value::String(default_url.to_vec())
    } else {
        filtered
    }
}

/// wp-includes/functions.php::wp_get_direct_php_update_url().
pub fn wp_get_direct_php_update_url<C: HookContext>(ctx: &mut C, env_url: Option<&[u8]>) -> Value {
    let initial = env_url.unwrap_or(b"");
    apply_filters(
        ctx,
        "wp_direct_php_update_url",
        Value::String(initial.to_vec()),
        &[],
    )
}

/// wp-includes/functions.php::wp_get_direct_update_https_url().
pub fn wp_get_direct_update_https_url<C: HookContext>(
    ctx: &mut C,
    env_url: Option<&[u8]>,
) -> Value {
    let initial = env_url.unwrap_or(b"");
    apply_filters(
        ctx,
        "wp_direct_update_https_url",
        Value::String(initial.to_vec()),
        &[],
    )
}

/// wp-includes/functions.php::iis7_supports_permalinks().
pub fn iis7_supports_permalinks<C: HookContext>(
    ctx: &mut C,
    is_iis7: bool,
    has_dom: bool,
    has_rewrite_module: bool,
    php_sapi: &[u8],
) -> Value {
    let supports = is_iis7 && has_dom && has_rewrite_module && php_sapi == b"cgi-fcgi";
    apply_filters(ctx, "iis7_supports_permalinks", Value::Bool(supports), &[])
}

fn is_numeric_value(value: &Value) -> bool {
    match value {
        Value::Int(_) | Value::Float(_) => true,
        Value::String(s) => {
            let trimmed = wprs_php::functions::trim_default(s);
            if trimmed.is_empty() {
                return false;
            }
            std::str::from_utf8(trimmed)
                .ok()
                .is_some_and(|t| t.parse::<f64>().is_ok_and(f64::is_finite))
        }
        _ => false,
    }
}

/// wp-includes/functions.php::wp_filesize( $path ).
pub fn wp_filesize<C: HookContext>(ctx: &mut C, path: &[u8]) -> i64 {
    let pre = apply_filters(
        ctx,
        "pre_wp_filesize",
        Value::Null,
        &[Value::String(path.to_vec())],
    );
    if is_numeric_value(&pre) {
        let size = pre.to_int();
        if size >= 0 {
            return size;
        }
    }
    let raw_size = std::str::from_utf8(path)
        .ok()
        .and_then(|p| std::fs::metadata(p).ok())
        .map_or(0, |m| m.len() as i64);
    let filtered = apply_filters(
        ctx,
        "wp_filesize",
        Value::Int(raw_size),
        &[Value::String(path.to_vec())],
    );
    let size = if is_numeric_value(&filtered) {
        filtered.to_int()
    } else {
        0
    };
    size.max(0)
}

/// wp-includes/functions.php::wp_delete_file( $file ).
pub fn wp_delete_file<C: HookContext>(ctx: &mut C, file: &[u8]) -> bool {
    let delete = apply_filters(ctx, "wp_delete_file", Value::String(file.to_vec()), &[]);
    if !delete.to_bool() {
        return false;
    }
    let path_bytes = match delete {
        Value::String(s) => s,
        _ => return false,
    };
    let Ok(path_str) = std::str::from_utf8(&path_bytes) else {
        return false;
    };
    std::fs::remove_file(path_str).is_ok()
}

/// wp-includes/functions.php::wp_delete_file_from_directory( $file, $directory ).
pub fn wp_delete_file_from_directory<C: HookContext>(
    ctx: &mut C,
    file: &[u8],
    directory: &[u8],
) -> bool {
    let (real_file, real_dir) = if wprs_php::functions_php::wp_is_stream(file) {
        (Some(file.to_vec()), Some(directory.to_vec()))
    } else {
        let norm_file = wprs_php::functions_php::wp_normalize_path(file);
        let norm_dir = wprs_php::functions_php::wp_normalize_path(directory);
        let rf = std::str::from_utf8(&norm_file)
            .ok()
            .and_then(|p| std::fs::canonicalize(p).ok())
            .and_then(|p| p.to_str().map(|s| s.as_bytes().to_vec()));
        let rd = std::str::from_utf8(&norm_dir)
            .ok()
            .and_then(|p| std::fs::canonicalize(p).ok())
            .and_then(|p| p.to_str().map(|s| s.as_bytes().to_vec()));
        (rf, rd)
    };
    let (Some(rf), Some(rd)) = (real_file, real_dir) else {
        return false;
    };
    let rf = wprs_php::functions_php::wp_normalize_path(&rf);
    let mut rd = wprs_php::functions_php::wp_normalize_path(&rd);
    while rd.last() == Some(&b'/') || rd.last() == Some(&b'\\') {
        rd.pop();
    }
    rd.push(b'/');
    if !rf.starts_with(&rd) {
        return false;
    }
    wp_delete_file(ctx, file)
}

/// wp-includes/functions.php::get_allowed_mime_types( $user = null ).
pub fn get_allowed_mime_types<C: HookContext>(
    ctx: &mut C,
    all_mimes: &[(&str, &str)],
    unfiltered_html: bool,
    user: Value,
) -> Value {
    let mut mimes = wprs_php::PhpArray::new();
    for &(ext, mime) in all_mimes {
        if ext == "swf" || ext == "exe" {
            continue;
        }
        if !unfiltered_html && (ext == "htm|html" || ext == "js") {
            continue;
        }
        mimes.insert(
            wprs_php::Key::from_bytes(ext.as_bytes().to_vec()),
            Value::String(mime.as_bytes().to_vec()),
        );
    }
    apply_filters(ctx, "upload_mimes", Value::Array(mimes), &[user])
}

/// wp-includes/functions.php::get_file_data( $file, $default_headers, $context = '' ).
pub fn get_file_data<C: HookContext>(
    ctx: &mut C,
    file: &[u8],
    default_headers: &wprs_php::PhpArray,
    context: &[u8],
) -> wprs_php::PhpArray {
    use std::io::Read;
    let mut file_data = Vec::new();
    if let Ok(path_str) = std::str::from_utf8(file)
        && let Ok(f) = std::fs::File::open(path_str)
    {
        let _ = f.take(8 * 1024).read_to_end(&mut file_data);
    }
    let extra_headers = if !context.is_empty() && context != b"0" {
        let hook = format!("extra_{}_headers", String::from_utf8_lossy(context));
        apply_filters(ctx, &hook, Value::Array(wprs_php::PhpArray::new()), &[])
    } else {
        Value::Array(wprs_php::PhpArray::new())
    };
    let all_headers = match extra_headers {
        Value::Array(extra) if !extra.is_empty() => {
            let mut merged = wprs_php::PhpArray::new();
            for (_, v) in extra.iter() {
                let s = match v {
                    Value::String(b) => b.clone(),
                    Value::Int(n) => n.to_string().into_bytes(),
                    _ => Vec::new(),
                };
                merged.insert(wprs_php::Key::from_bytes(s.clone()), Value::String(s));
            }
            for (k, v) in default_headers.iter() {
                merged.insert(k.clone(), v.clone());
            }
            merged
        }
        _ => default_headers.clone(),
    };
    wprs_php::functions_php::parse_file_data_headers(&file_data, &all_headers)
}

/// wp-includes/functions.php::wp_trigger_error( $function_name, $message, $error_level = E_USER_NOTICE ).
/// Returns `Some((sanitized_message, error_level))` if an error would be triggered, else `None`.
pub fn wp_trigger_error<C: HookContext>(
    ctx: &mut C,
    function_name: &[u8],
    message: &[u8],
    error_level: i64,
    wp_debug: bool,
    kses: impl FnOnce(&mut C, &[u8]) -> Vec<u8>,
) -> Option<(Vec<u8>, i64)> {
    let fn_val = Value::String(function_name.to_vec());
    let msg_val = Value::String(message.to_vec());
    let lvl_val = Value::Int(error_level);
    do_action(
        ctx,
        "wp_trigger_error_always_run",
        &[fn_val.clone(), msg_val.clone(), lvl_val.clone()],
    );
    let should_trigger = apply_filters(
        ctx,
        "wp_trigger_error_trigger_error",
        Value::Bool(true),
        &[fn_val.clone(), msg_val.clone(), lvl_val.clone()],
    );
    if !should_trigger.to_bool() {
        return None;
    }
    if !wp_debug {
        return None;
    }
    do_action(ctx, "wp_trigger_error_run", &[fn_val, msg_val, lvl_val]);
    let mut full = Vec::new();
    if !function_name.is_empty() && function_name != b"0" {
        full.extend_from_slice(function_name);
        full.extend_from_slice(b"(): ");
    }
    full.extend_from_slice(message);
    let sanitized = kses(ctx, &full);
    Some((sanitized, error_level))
}

/// wp-includes/functions.php::wp_json_file_decode( $filename, $options = array() ).
pub fn wp_json_file_decode<C: HookContext>(
    ctx: &mut C,
    filename: &[u8],
    associative: bool,
    wp_debug: bool,
    kses: impl FnOnce(&mut C, &[u8]) -> Vec<u8>,
) -> Value {
    const E_USER_NOTICE: i64 = 1024;
    let resolved = std::str::from_utf8(filename)
        .ok()
        .and_then(|p| std::fs::canonicalize(p).ok())
        .and_then(|p| p.to_str().map(|s| s.as_bytes().to_vec()))
        .map(|b| wprs_php::functions_php::wp_normalize_path(&b));
    let Some(real_path) = resolved else {
        wp_trigger_error(
            ctx,
            b"wp_json_file_decode",
            b"File  doesn't exist!",
            E_USER_NOTICE,
            wp_debug,
            kses,
        );
        return Value::Null;
    };
    let Ok(path_str) = std::str::from_utf8(&real_path) else {
        return Value::Null;
    };
    let Ok(bytes) = std::fs::read(path_str) else {
        return Value::Null;
    };
    match wprs_php::functions_php::json_decode_bytes(&bytes, associative) {
        Ok(val) => val,
        Err(err) => {
            let msg = format!(
                "Error when decoding a JSON file at path {}: {err}",
                String::from_utf8_lossy(&real_path)
            );
            wp_trigger_error(
                ctx,
                b"wp_json_file_decode",
                msg.as_bytes(),
                E_USER_NOTICE,
                wp_debug,
                kses,
            );
            Value::Null
        }
    }
}

/// wp-includes/functions.php::_get_non_cached_ids( $object_ids, $cache_group ).
pub fn _get_non_cached_ids<C: HookContext>(
    ctx: &mut C,
    object_ids: &[Value],
    cache_group: &[u8],
    wp_debug: bool,
    get_multiple: impl FnOnce(&[i64], &[u8]) -> Vec<(i64, bool)>,
) -> Vec<i64> {
    let mut unique = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for id in object_ids {
        if validate_cache_id(ctx, id, wp_debug) {
            let int_id = id.to_int();
            if seen.insert(int_id) {
                unique.push(int_id);
            }
        }
    }
    if unique.is_empty() {
        return Vec::new();
    }
    let cached = get_multiple(&unique, cache_group);
    cached
        .into_iter()
        .filter_map(|(id, found)| if !found { Some(id) } else { None })
        .collect()
}

/// wp-includes/functions.php::wp_cache_set_last_changed( $group ).
pub fn wp_cache_set_last_changed<C: HookContext>(
    ctx: &mut C,
    group: &[u8],
    time: Vec<u8>,
    get_prev: impl FnOnce(&[u8]) -> Value,
    set_val: impl FnOnce(&[u8], Value),
) -> Vec<u8> {
    let prev = get_prev(group);
    set_val(group, Value::String(time.clone()));
    do_action(
        ctx,
        "wp_cache_set_last_changed",
        &[
            Value::String(group.to_vec()),
            Value::String(time.clone()),
            prev,
        ],
    );
    time
}

/// wp-includes/functions.php::wp_cache_get_last_changed( $group ).
pub fn wp_cache_get_last_changed<C: HookContext>(
    ctx: &mut C,
    group: &[u8],
    microtime: impl FnOnce() -> Vec<u8>,
    mut get_val: impl FnMut(&[u8]) -> Value,
    set_val: impl FnOnce(&[u8], Value),
) -> Value {
    let existing = get_val(group);
    if existing.to_bool() {
        return existing;
    }
    let time = microtime();
    Value::String(wp_cache_set_last_changed(
        ctx,
        group,
        time,
        |g| get_val(g),
        set_val,
    ))
}

/// wp-includes/functions.php::wp_upload_dir( $time = null, $create_dir = true, $refresh_cache = false ).
#[allow(clippy::too_many_arguments)]
pub fn wp_upload_dir<C: HookContext>(
    ctx: &mut C,
    time: Option<&[u8]>,
    create_dir: bool,
    siteurl: &[u8],
    upload_path: &[u8],
    upload_url_path: &[u8],
    uploads_use_yearmonth_folders: bool,
    wp_content_dir: &[u8],
    wp_content_url: &[u8],
    abspath: &[u8],
    current_mysql_time: &[u8],
) -> wprs_php::PhpArray {
    let raw = wprs_php::functions_php::_wp_upload_dir(
        time,
        siteurl,
        upload_path,
        upload_url_path,
        uploads_use_yearmonth_folders,
        wp_content_dir,
        wp_content_url,
        abspath,
        current_mysql_time,
    );
    let filtered = apply_filters(ctx, "upload_dir", Value::Array(raw), &[]);
    let mut uploads = match filtered {
        Value::Array(a) => a,
        _ => wprs_php::PhpArray::new(),
    };
    if create_dir {
        let path = uploads
            .get(&wprs_php::Key::from_bytes(b"path".to_vec()))
            .map(Value::to_string_bytes)
            .unwrap_or_default();
        if !wprs_php::functions_php::wp_mkdir_p(&path) {
            let basedir = uploads
                .get(&wprs_php::Key::from_bytes(b"basedir".to_vec()))
                .map(Value::to_string_bytes)
                .unwrap_or_default();
            let subdir = uploads
                .get(&wprs_php::Key::from_bytes(b"subdir".to_vec()))
                .map(Value::to_string_bytes)
                .unwrap_or_default();
            let mut err_path = if basedir.starts_with(abspath) {
                basedir[abspath.len()..].to_vec()
            } else {
                basedir
                    .rsplit(|&b| b == b'/' || b == b'\\')
                    .next()
                    .unwrap_or(&[])
                    .to_vec()
            };
            err_path.extend_from_slice(&subdir);
            let mut msg = b"Unable to create directory ".to_vec();
            msg.extend_from_slice(&err_path);
            msg.extend_from_slice(b". Is its parent directory writable by the server?");
            uploads.insert(
                wprs_php::Key::from_bytes(b"error".to_vec()),
                Value::String(msg),
            );
        }
    }
    uploads
}

/// wp-includes/functions.php::wp_get_upload_dir().
#[allow(clippy::too_many_arguments)]
pub fn wp_get_upload_dir<C: HookContext>(
    ctx: &mut C,
    siteurl: &[u8],
    upload_path: &[u8],
    upload_url_path: &[u8],
    uploads_use_yearmonth_folders: bool,
    wp_content_dir: &[u8],
    wp_content_url: &[u8],
    abspath: &[u8],
    current_mysql_time: &[u8],
) -> wprs_php::PhpArray {
    wp_upload_dir(
        ctx,
        None,
        false,
        siteurl,
        upload_path,
        upload_url_path,
        uploads_use_yearmonth_folders,
        wp_content_dir,
        wp_content_url,
        abspath,
        current_mysql_time,
    )
}

fn php_str_replace_pair(haystack: &[u8], searches: &[Vec<u8>], replacement: &[u8]) -> Vec<u8> {
    let mut current = haystack.to_vec();
    for needle in searches {
        if needle.is_empty() {
            continue;
        }
        let mut next = Vec::with_capacity(current.len());
        let mut i = 0;
        while i < current.len() {
            if current[i..].starts_with(needle) {
                next.extend_from_slice(replacement);
                i += needle.len();
            } else {
                next.push(current[i]);
                i += 1;
            }
        }
        current = next;
    }
    current
}

fn pathinfo_parts(filename: &[u8]) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    // Returns (basename, filename_without_ext, extension_without_dot).
    let basename = match filename.iter().rposition(|&b| b == b'/') {
        Some(pos) => &filename[pos + 1..],
        None => filename,
    };
    match basename.iter().rposition(|&b| b == b'.') {
        Some(dot) => (
            basename.to_vec(),
            basename[..dot].to_vec(),
            basename[dot + 1..].to_vec(),
        ),
        None => (basename.to_vec(), basename.to_vec(), Vec::new()),
    }
}

/// wp-includes/functions.php::wp_unique_filename( $dir, $filename, $unique_filename_callback = null ).
#[allow(clippy::too_many_arguments)]
pub fn wp_unique_filename<C: HookContext>(
    ctx: &mut C,
    dir: &[u8],
    filename: &[u8],
    upload_basedir: &[u8],
    sanitize_fn: impl Fn(&mut C, &[u8]) -> Vec<u8>,
) -> Vec<u8> {
    let mut filename = sanitize_fn(ctx, filename);
    let mut number: Value = Value::String(Vec::new());
    let alt_filenames = wprs_php::PhpArray::new();

    let (mut name, fname, ext_raw) = pathinfo_parts(&filename);
    let ext = if ext_raw.is_empty() {
        Vec::new()
    } else {
        let mut e = b".".to_vec();
        e.extend_from_slice(&ext_raw);
        e
    };
    if name == ext {
        name.clear();
    }

    if !fname.is_empty()
        && wprs_php::pcre::preg_match(b"/-(?:\\d+x\\d+|scaled|rotated)$/", &fname)
            .ok()
            .flatten()
            .is_some()
    {
        number = Value::Int(1);
        let mut old = fname.clone();
        old.extend_from_slice(&ext);
        let mut repl = fname.clone();
        repl.extend_from_slice(b"-1");
        repl.extend_from_slice(&ext);
        filename = php_str_replace_pair(&filename, &[old], &repl);
    }

    let lc_ext: Vec<u8> = ext.iter().map(|b| b.to_ascii_lowercase()).collect();
    let dir_slash = wprs_php::functions_php::trailingslashit_pub(dir);

    let mut lc_filename: Option<Vec<u8>> = if !ext.is_empty() && lc_ext != ext {
        if filename.ends_with(&ext) {
            let mut lc = filename[..filename.len() - ext.len()].to_vec();
            lc.extend_from_slice(&lc_ext);
            Some(lc)
        } else {
            Some(filename.clone())
        }
    } else {
        None
    };

    let file_exists = |base: &[u8], name: &[u8]| -> bool {
        let mut full = base.to_vec();
        full.extend_from_slice(name);
        std::str::from_utf8(&full)
            .ok()
            .is_some_and(|s| std::path::Path::new(s).exists())
    };

    while file_exists(&dir_slash, &filename)
        || lc_filename
            .as_ref()
            .is_some_and(|lc| file_exists(&dir_slash, lc))
    {
        let new_number = number.to_int() + 1;
        let num_bytes = number.to_string_bytes();
        let new_num_str = format!("-{new_number}");

        if let Some(ref mut lc) = lc_filename {
            let mut s1 = b"-".to_vec();
            s1.extend_from_slice(&num_bytes);
            s1.extend_from_slice(&lc_ext);
            let mut s2 = num_bytes.clone();
            s2.extend_from_slice(&lc_ext);
            let mut repl = new_num_str.as_bytes().to_vec();
            repl.extend_from_slice(&lc_ext);
            *lc = php_str_replace_pair(lc, &[s1, s2], &repl);
        }

        let mut num_ext = num_bytes.clone();
        num_ext.extend_from_slice(&ext);
        if num_ext.is_empty() {
            filename.extend_from_slice(new_num_str.as_bytes());
        } else {
            let mut s1 = b"-".to_vec();
            s1.extend_from_slice(&num_bytes);
            s1.extend_from_slice(&ext);
            let mut repl = new_num_str.as_bytes().to_vec();
            repl.extend_from_slice(&ext);
            filename = php_str_replace_pair(&filename, &[s1, num_ext], &repl);
        }

        number = Value::Int(new_number);
    }

    if let Some(lc) = lc_filename {
        filename = lc;
    }

    let dir_is_dir = std::str::from_utf8(dir)
        .ok()
        .is_some_and(|s| std::path::Path::new(s).is_dir());
    let dir_in_uploads = !upload_basedir.is_empty()
        && dir
            .windows(upload_basedir.len())
            .any(|w| w == upload_basedir);
    if !name.is_empty() && !ext.is_empty() && dir_is_dir && dir_in_uploads {
        let filtered_files = apply_filters(
            ctx,
            "pre_wp_unique_filename_file_list",
            Value::Null,
            &[Value::String(dir.to_vec()), Value::String(filename.clone())],
        );
        let mut files: Vec<Vec<u8>> = match filtered_files {
            Value::Null => {
                let mut entries = Vec::new();
                if let Ok(dir_str) = std::str::from_utf8(dir)
                    && let Ok(rd) = std::fs::read_dir(dir_str)
                {
                    for entry in rd.flatten() {
                        if let Some(n) = entry.file_name().to_str() {
                            entries.push(n.as_bytes().to_vec());
                        }
                    }
                }
                entries.sort();
                entries
            }
            Value::Array(arr) => arr
                .iter()
                .map(|(_, v)| v.to_string_bytes())
                .filter(|b| b != b"." && b != b"..")
                .collect(),
            _ => Vec::new(),
        };
        files.retain(|b| b != b"." && b != b"..");
        if !files.is_empty() {
            let count = files.len();
            let mut i = 0;
            while i <= count
                && wprs_php::functions_php::_wp_check_existing_file_names(&filename, &files)
            {
                let new_number = number.to_int() + 1;
                let num_bytes = number.to_string_bytes();
                let mut s1 = b"-".to_vec();
                s1.extend_from_slice(&num_bytes);
                s1.extend_from_slice(&lc_ext);
                let mut s2 = num_bytes;
                s2.extend_from_slice(&lc_ext);
                let mut repl = format!("-{new_number}").into_bytes();
                repl.extend_from_slice(&lc_ext);
                filename = php_str_replace_pair(&filename, &[s1, s2], &repl);
                number = Value::Int(new_number);
                i += 1;
            }
        }
    }

    let out = apply_filters(
        ctx,
        "wp_unique_filename",
        Value::String(filename),
        &[
            Value::String(ext),
            Value::String(dir.to_vec()),
            Value::Null,
            Value::Array(alt_filenames),
            number,
        ],
    );
    out.to_string_bytes()
}

/// wp-includes/functions.php::wp_upload_bits( $name, $deprecated, $bits, $time = null ).
#[allow(clippy::too_many_arguments)]
pub fn wp_upload_bits<C: HookContext>(
    ctx: &mut C,
    name: &[u8],
    deprecated: &[u8],
    bits: &[u8],
    time: Option<&[u8]>,
    unfiltered_upload: bool,
    upload: wprs_php::PhpArray,
    check_filetype: impl Fn(&[u8]) -> (Option<Vec<u8>>, Option<Vec<u8>>),
    sanitize_fn: impl Fn(&mut C, &[u8]) -> Vec<u8>,
) -> wprs_php::PhpArray {
    if !deprecated.is_empty() {
        deprecated_argument(ctx, b"wp_upload_bits", b"2.0.0", b"", false);
    }
    if name.is_empty() {
        let mut out = wprs_php::PhpArray::new();
        out.insert(
            wprs_php::Key::from_bytes(b"error".to_vec()),
            Value::String(b"Empty filename".to_vec()),
        );
        return out;
    }
    let (ext, mime_type) = check_filetype(name);
    if ext.is_none() && !unfiltered_upload {
        let mut out = wprs_php::PhpArray::new();
        out.insert(
            wprs_php::Key::from_bytes(b"error".to_vec()),
            Value::String(b"Sorry, you are not allowed to upload this file type.".to_vec()),
        );
        return out;
    }
    if !matches!(
        upload.get(&wprs_php::Key::from_bytes(b"error".to_vec())),
        Some(Value::Bool(false))
    ) {
        return upload;
    }
    let mut filter_arg = wprs_php::PhpArray::new();
    filter_arg.insert(
        wprs_php::Key::from_bytes(b"name".to_vec()),
        Value::String(name.to_vec()),
    );
    filter_arg.insert(
        wprs_php::Key::from_bytes(b"bits".to_vec()),
        Value::String(bits.to_vec()),
    );
    filter_arg.insert(
        wprs_php::Key::from_bytes(b"time".to_vec()),
        match time {
            Some(t) => Value::String(t.to_vec()),
            None => Value::Null,
        },
    );
    let filtered = apply_filters(ctx, "wp_upload_bits", Value::Array(filter_arg), &[]);
    if !matches!(filtered, Value::Array(_)) {
        let mut out = upload;
        out.insert(wprs_php::Key::from_bytes(b"error".to_vec()), filtered);
        return out;
    }
    let upload_path = upload
        .get(&wprs_php::Key::from_bytes(b"path".to_vec()))
        .map(Value::to_string_bytes)
        .unwrap_or_default();
    let upload_basedir = upload
        .get(&wprs_php::Key::from_bytes(b"basedir".to_vec()))
        .map(Value::to_string_bytes)
        .unwrap_or_default();
    let upload_url = upload
        .get(&wprs_php::Key::from_bytes(b"url".to_vec()))
        .map(Value::to_string_bytes)
        .unwrap_or_default();
    let filename = wp_unique_filename(ctx, &upload_path, name, &upload_basedir, sanitize_fn);
    let mut new_file = upload_path.clone();
    new_file.push(b'/');
    new_file.extend_from_slice(&filename);
    if !wprs_php::functions_php::wp_mkdir_p(&upload_path) {
        let mut out = wprs_php::PhpArray::new();
        out.insert(
            wprs_php::Key::from_bytes(b"error".to_vec()),
            Value::String(b"Unable to create directory".to_vec()),
        );
        return out;
    }
    let Ok(new_file_str) = std::str::from_utf8(&new_file) else {
        let mut out = wprs_php::PhpArray::new();
        out.insert(
            wprs_php::Key::from_bytes(b"error".to_vec()),
            Value::String(b"Could not write file".to_vec()),
        );
        return out;
    };
    if std::fs::write(new_file_str, bits).is_err() {
        let mut msg = b"Could not write file ".to_vec();
        msg.extend_from_slice(&new_file);
        let mut out = wprs_php::PhpArray::new();
        out.insert(
            wprs_php::Key::from_bytes(b"error".to_vec()),
            Value::String(msg),
        );
        return out;
    }
    let mut url = upload_url;
    url.push(b'/');
    url.extend_from_slice(&filename);
    let mut res = wprs_php::PhpArray::new();
    res.insert(
        wprs_php::Key::from_bytes(b"file".to_vec()),
        Value::String(new_file),
    );
    res.insert(
        wprs_php::Key::from_bytes(b"url".to_vec()),
        Value::String(url),
    );
    res.insert(
        wprs_php::Key::from_bytes(b"type".to_vec()),
        match mime_type {
            Some(t) => Value::String(t),
            None => Value::Bool(false),
        },
    );
    res.insert(
        wprs_php::Key::from_bytes(b"error".to_vec()),
        Value::Bool(false),
    );
    match apply_filters(
        ctx,
        "wp_handle_upload",
        Value::Array(res),
        &[Value::String(b"sideload".to_vec())],
    ) {
        Value::Array(a) => a,
        _ => wprs_php::PhpArray::new(),
    }
}

/// wp-includes/functions.php::recurse_dirsize( $directory, $exclude = null, $max_execution_time = null, &$directory_cache = null ).
pub fn recurse_dirsize<C: HookContext>(
    ctx: &mut C,
    directory: &[u8],
    exclude: &Value,
    max_execution_time: i64,
    directory_cache: &mut wprs_php::PhpArray,
) -> Value {
    let dir = wprs_php::functions_php::untrailingslashit_pub(directory);
    let dir_key = wprs_php::Key::from_bytes(dir.clone());
    if let Some(Value::Int(cached)) = directory_cache.get(&dir_key) {
        return Value::Int(*cached);
    }
    let Ok(dir_str) = std::str::from_utf8(&dir) else {
        return Value::Bool(false);
    };
    let path = std::path::Path::new(dir_str);
    if !path.exists() || !path.is_dir() {
        return Value::Bool(false);
    }
    let is_excluded = match exclude {
        Value::String(s) => s.as_slice() == dir.as_slice(),
        Value::Array(arr) => arr
            .iter()
            .any(|(_, v)| matches!(v, Value::String(s) if s.as_slice() == dir.as_slice())),
        _ => false,
    };
    if is_excluded {
        return Value::Bool(false);
    }
    let mut size = apply_filters(
        ctx,
        "pre_recurse_dirsize",
        Value::Bool(false),
        &[
            Value::String(dir.clone()),
            exclude.clone(),
            Value::Int(max_execution_time),
            Value::Array(directory_cache.clone()),
        ],
    );
    if matches!(size, Value::Bool(false)) {
        let mut total: i64 = 0;
        if let Ok(rd) = std::fs::read_dir(path) {
            for entry in rd.flatten() {
                let p = entry.path();
                if p.is_file() {
                    if let Ok(meta) = p.metadata() {
                        total += meta.len() as i64;
                    }
                } else if p.is_dir() {
                    let sub_bytes = p.to_string_lossy().into_owned().into_bytes();
                    if let Value::Int(sub) = recurse_dirsize(
                        ctx,
                        &sub_bytes,
                        exclude,
                        max_execution_time,
                        directory_cache,
                    ) && sub > 0
                    {
                        total += sub;
                    }
                }
            }
        }
        size = Value::Int(total);
    }
    directory_cache.insert(dir_key, size.clone());
    size
}

/// wp-includes/functions.php::get_dirsize( $directory, $max_execution_time = null ).
pub fn get_dirsize<C: HookContext>(
    ctx: &mut C,
    directory: &[u8],
    max_execution_time: i64,
    is_multisite: bool,
    is_main_site: bool,
    directory_cache: &mut wprs_php::PhpArray,
) -> Value {
    let exclude = if is_multisite && is_main_site {
        let mut sites = directory.to_vec();
        sites.extend_from_slice(b"/sites");
        Value::String(sites)
    } else {
        Value::Null
    };
    recurse_dirsize(
        ctx,
        directory,
        &exclude,
        max_execution_time,
        directory_cache,
    )
}

/// wp-includes/functions.php::clean_dirsize_cache( $path ).
/// Returns `Some(error_message)` when `$path` is not a non-empty string (matching `wp_trigger_error`),
/// or `None` after removing `$path` and its parent directories from `directory_cache`.
pub fn clean_dirsize_cache(
    path: &Value,
    directory_cache: &mut Option<wprs_php::PhpArray>,
) -> Option<Vec<u8>> {
    let path_bytes = match path {
        Value::String(s) if !s.is_empty() && s.as_slice() != b"0" => s.as_slice(),
        _ => {
            let php_type = match path {
                Value::Null => "NULL",
                Value::Bool(_) => "boolean",
                Value::Int(_) => "integer",
                Value::Float(_) => "double",
                Value::String(_) => "string",
                Value::Array(_) => "array",
                Value::Object { .. } => "object",
            };
            return Some(
                format!(
                    "<code>clean_dirsize_cache()</code> only accepts a non-empty path string, received <code>{php_type}</code>."
                )
                .into_bytes(),
            );
        }
    };
    let cache = directory_cache.as_mut()?;
    if cache.is_empty() {
        return None;
    }
    if !path_bytes.contains(&b'/') && !path_bytes.contains(&b'\\') {
        cache.remove(&wprs_php::Key::from_bytes(path_bytes.to_vec()));
        return None;
    }
    let mut last_path: Option<Vec<u8>> = None;
    let mut cur = wprs_php::functions_php::untrailingslashit_pub(path_bytes);
    cache.remove(&wprs_php::Key::from_bytes(cur.clone()));
    while last_path.as_deref() != Some(cur.as_slice())
        && cur.as_slice() != b"/"
        && cur.as_slice() != b"."
        && cur.as_slice() != b".."
    {
        last_path = Some(cur.clone());
        cur = php_dirname(&cur);
        cache.remove(&wprs_php::Key::from_bytes(cur.clone()));
    }
    None
}

/// wp-includes/functions.php::status_header( $code, $description = '' ).
/// Dispatches the `status_header` filter and returns `Some((header_line, code_int))`
/// when a header would be sent (non-empty description and `!headers_sent`), else `None`.
pub fn status_header<C: HookContext>(
    ctx: &mut C,
    code: &Value,
    description: &[u8],
    protocol: &str,
    headers_sent: bool,
) -> Option<(Vec<u8>, i64)> {
    let desc: Vec<u8> = if description.is_empty() || description == b"0" {
        wprs_php::functions_php::get_status_header_desc(code)
            .as_bytes()
            .to_vec()
    } else {
        description.to_vec()
    };
    if desc.is_empty() || desc.as_slice() == b"0" {
        return None;
    }
    let code_str = code.to_string_bytes();
    let mut header_line = Vec::with_capacity(protocol.len() + code_str.len() + desc.len() + 2);
    header_line.extend_from_slice(protocol.as_bytes());
    header_line.push(b' ');
    header_line.extend_from_slice(&code_str);
    header_line.push(b' ');
    header_line.extend_from_slice(&desc);

    let filtered = apply_filters(
        ctx,
        "status_header",
        Value::String(header_line),
        &[
            code.clone(),
            Value::String(desc),
            Value::String(protocol.as_bytes().to_vec()),
        ],
    );
    if headers_sent {
        None
    } else {
        Some((filtered.to_string_bytes(), code.to_int()))
    }
}

/// wp-includes/functions.php::wp_get_nocache_headers().
/// Dispatches the `nocache_headers` filter and forces `Last-Modified => false`.
pub fn wp_get_nocache_headers<C: HookContext>(ctx: &mut C) -> wprs_php::PhpArray {
    let mut headers = wprs_php::PhpArray::new();
    headers.insert(
        wprs_php::Key::from_bytes(b"Expires".to_vec()),
        Value::String(b"Wed, 11 Jan 1984 05:00:00 GMT".to_vec()),
    );
    headers.insert(
        wprs_php::Key::from_bytes(b"Cache-Control".to_vec()),
        Value::String(b"no-cache, must-revalidate, max-age=0, no-store, private".to_vec()),
    );
    let filtered = apply_filters(ctx, "nocache_headers", Value::Array(headers), &[]);
    let mut out = match filtered {
        Value::Array(a) => a,
        Value::Null => wprs_php::PhpArray::new(),
        other => {
            let mut a = wprs_php::PhpArray::new();
            a.insert(wprs_php::Key::Int(0), other);
            a
        }
    };
    out.insert(
        wprs_php::Key::from_bytes(b"Last-Modified".to_vec()),
        Value::Bool(false),
    );
    out
}

/// wp-includes/functions.php::wp_raise_memory_limit( $context = 'admin' ).
/// Dispatches `admin_memory_limit`, `image_memory_limit`, `cron_memory_limit`, or `{$context}_memory_limit`.
pub fn wp_raise_memory_limit<C: HookContext>(
    ctx: &mut C,
    context: &[u8],
    changeable: bool,
    current_limit: &[u8],
    wp_max_limit: &[u8],
    ini_set_ok: bool,
) -> Value {
    if !changeable {
        return Value::Bool(false);
    }
    let current_limit_int = wprs_php::functions_php::wp_convert_hr_to_bytes(current_limit);
    if current_limit_int == -1 {
        return Value::Bool(false);
    }
    let wp_max_limit_val = Value::String(wp_max_limit.to_vec());
    let wp_max_limit_int = wprs_php::functions_php::wp_convert_hr_to_bytes(wp_max_limit);
    let filtered_limit = match context {
        b"admin" => apply_filters(ctx, "admin_memory_limit", wp_max_limit_val.clone(), &[]),
        b"image" => apply_filters(ctx, "image_memory_limit", wp_max_limit_val.clone(), &[]),
        b"cron" => apply_filters(ctx, "cron_memory_limit", wp_max_limit_val.clone(), &[]),
        other => {
            let hook = format!("{}_memory_limit", String::from_utf8_lossy(other));
            apply_filters(ctx, &hook, wp_max_limit_val.clone(), &[])
        }
    };
    let filtered_limit_int =
        wprs_php::functions_php::wp_convert_hr_to_bytes(&filtered_limit.to_string_bytes());
    if filtered_limit_int == -1
        || (filtered_limit_int > wp_max_limit_int && filtered_limit_int > current_limit_int)
    {
        if ini_set_ok {
            filtered_limit
        } else {
            Value::Bool(false)
        }
    } else if wp_max_limit_int == -1 || wp_max_limit_int > current_limit_int {
        if ini_set_ok {
            wp_max_limit_val
        } else {
            Value::Bool(false)
        }
    } else {
        Value::Bool(false)
    }
}

/// wp-includes/functions.php::wp_auth_check_load().
/// Dispatches `wp_auth_check_load` and registers `wp_auth_check_html` at priority 5
/// on `admin_print_footer_scripts` and `wp_print_footer_scripts` when enabled.
/// Returns `true` if `wp-auth-check` style and script should be enqueued.
pub fn wp_auth_check_load<C: HookContext + 'static>(
    ctx: &mut C,
    is_admin: bool,
    is_user_logged_in: bool,
    iframe_request: bool,
    screen_id: &[u8],
    screen: &Value,
) -> bool {
    if !is_admin && !is_user_logged_in {
        return false;
    }
    if iframe_request {
        return false;
    }
    let hidden: &[&[u8]] = &[
        b"update",
        b"update-network",
        b"update-core",
        b"update-core-network",
        b"upgrade",
        b"upgrade-network",
        b"network",
    ];
    let show = !hidden.contains(&screen_id);
    let filtered = apply_filters(
        ctx,
        "wp_auth_check_load",
        Value::Bool(show),
        std::slice::from_ref(screen),
    );
    if filtered.to_bool() {
        let cb = Callback {
            accepted_args: 1,
            function: Arc::new(|_, _| Value::Null),
        };
        ctx.hooks().add_action(
            "admin_print_footer_scripts",
            "wp_auth_check_html",
            5,
            cb.clone(),
        );
        ctx.hooks()
            .add_action("wp_print_footer_scripts", "wp_auth_check_html", 5, cb);
        true
    } else {
        false
    }
}

/// wp-includes/functions.php::wp_auth_check_html().
/// Dispatches `wp_auth_check_same_domain` and returns the rendered dialog HTML.
pub fn wp_auth_check_html<C: HookContext>(
    ctx: &mut C,
    login_url: &[u8],
    current_domain: &[u8],
    user_locale: &[u8],
    add_query_arg_fn: impl Fn(&[u8], &[u8]) -> Vec<u8>,
    esc_url_fn: impl Fn(&[u8]) -> Vec<u8>,
) -> Vec<u8> {
    let same_domain = login_url.starts_with(current_domain);
    let same_domain = apply_filters(
        ctx,
        "wp_auth_check_same_domain",
        Value::Bool(same_domain),
        &[],
    )
    .to_bool();
    let wrap_class = if same_domain {
        b"hidden".as_slice()
    } else {
        b"hidden fallback".as_slice()
    };
    let mut out = Vec::with_capacity(512);
    out.extend_from_slice(b"\t<div id=\"wp-auth-check-wrap\" class=\"");
    out.extend_from_slice(wrap_class);
    out.extend_from_slice(b"\">\n");
    out.extend_from_slice(b"\t<div id=\"wp-auth-check-bg\"></div>\n");
    out.extend_from_slice(b"\t<div id=\"wp-auth-check\">\n");
    out.extend_from_slice(
        b"\t<button type=\"button\" class=\"wp-auth-check-close button-link\"><span class=\"screen-reader-text\">\n",
    );
    out.extend_from_slice(b"\t\tClose dialog\t</span></button>\n\t");
    if same_domain {
        let login_src = add_query_arg_fn(login_url, user_locale);
        let esc_src = esc_url_fn(&login_src);
        out.extend_from_slice(b"\t\t<div id=\"wp-auth-check-form\" class=\"loading\" data-src=\"");
        out.extend_from_slice(&esc_src);
        out.extend_from_slice(b"\"></div>\n\t\t");
    }
    let esc_login = esc_url_fn(login_url);
    out.extend_from_slice(b"\t<div class=\"wp-auth-fallback\">\n");
    out.extend_from_slice(
        b"\t\t<p><b class=\"wp-auth-fallback-expired\" tabindex=\"0\">Session expired</b></p>\n",
    );
    out.extend_from_slice(b"\t\t<p><a href=\"");
    out.extend_from_slice(&esc_login);
    out.extend_from_slice(b"\" target=\"_blank\">Please log in again.</a>\n");
    out.extend_from_slice(
        b"\t\tThe login page will open in a new tab. After logging in you can close it and return to this page.</p>\n",
    );
    out.extend_from_slice(b"\t</div>\n");
    out.extend_from_slice(b"\t</div>\n");
    out.extend_from_slice(b"\t</div>\n\t");
    out
}

/// wp-includes/functions.php::wp_maybe_load_widgets().
/// Dispatches `load_default_widgets` and hooks `wp_widgets_add_menu` on `_admin_menu`.
pub fn wp_maybe_load_widgets<C: HookContext + 'static>(ctx: &mut C) -> bool {
    if !apply_filters(ctx, "load_default_widgets", Value::Bool(true), &[]).to_bool() {
        return false;
    }
    ctx.hooks().add_action(
        "_admin_menu",
        "wp_widgets_add_menu",
        10,
        Callback {
            accepted_args: 1,
            function: Arc::new(|_, _| Value::Null),
        },
    );
    true
}
