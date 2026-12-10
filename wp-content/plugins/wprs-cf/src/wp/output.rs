//! PHP output (`echo`) and output buffering (`ob_start` / `ob_get_clean`).
//!
//! Ported template and render functions echo through [`echo`]; callers that
//! need a string wrap them in [`ob_start`] / [`ob_get_clean`], as SCF does.

use super::state;
use wprs_hooks::HookContext;

#[derive(Debug, Default)]
pub struct Output {
    /// Buffers opened by `ob_start()`, innermost last; index 0 is the page.
    stack: Vec<String>,
}

/// `echo $text`.
pub fn echo<C: HookContext>(cx: &mut C, text: &str) {
    let out = state::get::<C, Output>(cx);
    if out.stack.is_empty() {
        out.stack.push(String::new());
    }
    if let Some(top) = out.stack.last_mut() {
        top.push_str(text);
    }
}

/// `ob_start()`.
pub fn ob_start<C: HookContext>(cx: &mut C) {
    let out = state::get::<C, Output>(cx);
    if out.stack.is_empty() {
        out.stack.push(String::new());
    }
    out.stack.push(String::new());
}

/// `ob_get_clean()`.
pub fn ob_get_clean<C: HookContext>(cx: &mut C) -> String {
    let out = state::get::<C, Output>(cx);
    if out.stack.len() > 1 {
        out.stack.pop().unwrap_or_default()
    } else {
        std::mem::take(out.stack.first_mut().unwrap_or(&mut String::new()))
    }
}

/// Everything echoed outside a buffer so far (the page body).
pub fn take_page<C: HookContext>(cx: &mut C) -> String {
    let out = state::get::<C, Output>(cx);
    out.stack
        .first_mut()
        .map(std::mem::take)
        .unwrap_or_default()
}
