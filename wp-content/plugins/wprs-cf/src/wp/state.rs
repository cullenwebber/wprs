//! Request-scoped state: the PHP globals and statics SCF keeps per request.

use std::any::Any;
use wprs_hooks::HookContext;

/// The request's instance of `T`, created with `T::default()` on first use.
pub fn get<C: HookContext, T: Any + Send + Default>(cx: &mut C) -> &mut T {
    cx.hooks().state().get_mut::<T>()
}
