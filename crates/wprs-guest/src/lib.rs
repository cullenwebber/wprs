//! Ergonomic Rust SDK for writing drop-in WPRS WASM plugins and themes.
//!
//! Compile any plugin or theme with:
//! ```bash
//! cargo build --target wasm32-unknown-unknown --release
//! ```
//! or simply run `wprs ext build`.

pub mod app;
pub mod host;

pub use app::{
    AdminPageResponse, App, FrontendResponse, HandlerFn, PaymentResult, RefundResult, RestResponse,
    ShippingRate,
};
pub use serde_json::{Value, json};

pub mod prelude {
    pub use crate::app::{
        AdminPageResponse, App, FrontendResponse, PaymentResult, RefundResult, RestResponse,
        ShippingRate,
    };
    pub use crate::host;
    pub use crate::{wprs_plugin, wprs_theme};
    pub use serde_json::{Value, json};
}

/// Allocate `len` bytes in guest linear memory for the WPRS host.
#[unsafe(no_mangle)]
pub extern "C" fn wprs_alloc(len: u32) -> u32 {
    let mut buf = Vec::<u8>::with_capacity(len as usize);
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr as u32
}

/// Free a guest buffer previously returned to or allocated for the WPRS host.
///
/// # Safety
/// Must only be called with a `(ptr, len)` originally allocated via `wprs_alloc`
/// or `leak_bytes`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wprs_free(ptr: u32, len: u32) {
    if ptr != 0 && len > 0 {
        let _ = unsafe { Vec::from_raw_parts(ptr as *mut u8, len as usize, len as usize) };
    }
}

/// Leak a `Vec<u8>` into guest memory and pack `(ptr, len)` into a `u64` for the host.
#[doc(hidden)]
pub fn leak_bytes(bytes: Vec<u8>) -> u64 {
    let mut boxed = bytes.into_boxed_slice();
    let len = boxed.len() as u32;
    let ptr = boxed.as_mut_ptr() as u32;
    std::mem::forget(boxed);
    ((ptr as u64) << 32) | (len as u64)
}

/// Read guest bytes written by the host at `(ptr, len)`.
///
/// # Safety
/// `(ptr, len)` must point to valid initialized guest memory.
#[doc(hidden)]
pub unsafe fn read_slice<'a>(ptr: u32, len: u32) -> &'a [u8] {
    if ptr == 0 || len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) }
    }
}

/// Export a drop-in WPRS WASM plugin (`plugin.wasm`).
///
/// ```ignore
/// use wprs_guest::prelude::*;
///
/// wprs_plugin!("my-plugin", "My Plugin", "1.0.0", register);
///
/// fn register(app: &mut App) {
///     app.add_shortcode("hello", |_| Ok(json!("Hello from WASM!")));
/// }
/// ```
#[macro_export]
macro_rules! wprs_plugin {
    ($slug:expr, $name:expr, $version:expr, $register:path) => {
        fn __wprs_build_app() -> $crate::App {
            let mut app = $crate::App::new("plugin", $slug, $name, $version);
            $register(&mut app);
            app
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn wprs_manifest() -> u64 {
            $crate::leak_bytes(__wprs_build_app().manifest_json())
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn wprs_dispatch(ptr: u32, len: u32) -> u64 {
            let input = unsafe { $crate::read_slice(ptr, len) };
            let out = __wprs_build_app().dispatch_bytes(input);
            $crate::leak_bytes(out)
        }
    };
}

/// Export a drop-in WPRS WASM theme (`theme.wasm`).
#[macro_export]
macro_rules! wprs_theme {
    ($slug:expr, $name:expr, $version:expr, $register:path) => {
        fn __wprs_build_app() -> $crate::App {
            let mut app = $crate::App::new("theme", $slug, $name, $version);
            $register(&mut app);
            app
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn wprs_manifest() -> u64 {
            $crate::leak_bytes(__wprs_build_app().manifest_json())
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn wprs_dispatch(ptr: u32, len: u32) -> u64 {
            let input = unsafe { $crate::read_slice(ptr, len) };
            let out = __wprs_build_app().dispatch_bytes(input);
            $crate::leak_bytes(out)
        }
    };
}
