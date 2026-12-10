//! Parity replay: runs every `parity/cases/**.json` against the Rust port and
//! compares with the golden recorded from PHP SCF (`parity/golden/`).
//!
//! A call name maps to a Rust function in one of the per-area tables below;
//! each lane adds its own `vectors/<area>.rs` and one line to [`tables`].
//! See wp-content/plugins/wprs-cf/parity/README.md.

mod core;
mod ctx;
mod fields;
mod integrations;
mod locations;
mod pro;
mod replay;

pub use ctx::{ParityCtx, new_ctx, query};

use wprs_php::Value;

pub type CallFn = fn(&mut ParityCtx, &[Value]) -> Value;

/// Every area's call table.
pub fn tables() -> Vec<(&'static str, CallFn)> {
    let mut all = Vec::new();
    all.extend(core::calls());
    all.extend(fields::calls());
    all.extend(integrations::calls());
    all.extend(locations::calls());
    all.extend(pro::calls());
    all
}

/// The i-th argument, or PHP's default when the case omits it.
pub fn arg(args: &[Value], i: usize, default: Value) -> Value {
    args.get(i).cloned().unwrap_or(default)
}

#[test]
fn call_tables_have_unique_names() {
    let mut names: Vec<&str> = tables().iter().map(|(n, _)| *n).collect();
    names.sort_unstable();
    let before = names.len();
    names.dedup();
    assert_eq!(
        before,
        names.len(),
        "duplicate call name in a vectors table"
    );
}
