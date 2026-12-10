//! Pure-Rust minimal valid WPRS guest WASM binary generator.
//!
//! Produces real `wprs_v1` guest `.wasm` modules without requiring
//! `wasm32-unknown-unknown` at test time. A single module can dispatch
//! multiple handlers (keyed by the first ASCII byte of `DispatchRequest.handler`)
//! to either a static JSON `DispatchResponse` or a live `wprs_v1::host_call`
//! invocation (`render_view`, `http_request`, `db_query`, `client_ip`, etc.).

use serde_json::Value;

/// Action executed when `wprs_dispatch` matches a handler's first byte.
#[derive(Debug, Clone)]
pub enum HandlerAction {
    /// Return a static `DispatchResponse` JSON (e.g. `{"ok":true,"data":"..."}`).
    StaticResponse(Value),
    /// Invoke `wprs_v1::host_call` with the given `HostCall` JSON and return its
    /// `HostResponse` directly (which has the same `{ok, data, error}` wire shape).
    HostCall(Value),
}

/// Build a valid `wprs_v1` guest `.wasm` module exporting:
/// - `memory` (2 pages = 128 KiB)
/// - `wprs_abi_version() -> i32` (1)
/// - `wprs_alloc(len: i32) -> i32` (bump/scratch pointer at 32768)
/// - `wprs_manifest() -> i64`
/// - `wprs_dispatch(ptr: i32, len: i32) -> i64`
///
/// Each entry in `routes` maps the **first ASCII byte** of `handler` (matched at
/// `ptr + 12`, right after `{"handler":"`) to a [`HandlerAction`]. If no route
/// matches, returns `default_action`.
pub fn build_guest_wasm(
    manifest: &Value,
    routes: &[(u8, HandlerAction)],
    default_action: HandlerAction,
) -> Vec<u8> {
    let manifest_bytes = serde_json::to_vec(manifest).expect("serialize guest manifest");

    // Lay out all constant blobs in linear memory starting at offset 1024.
    // `wprs_alloc` returns 49152 (inside page 0/1, well above all static blobs).
    let mut data_segments: Vec<(u32, Vec<u8>)> = Vec::new();
    let mut cursor: u32 = 1024;
    let mut alloc_blob = |bytes: Vec<u8>| -> (u32, u32) {
        let ptr = cursor;
        let len = bytes.len() as u32;
        data_segments.push((ptr, bytes));
        // Align next blob to 16 bytes.
        cursor = (cursor + len + 15) & !15;
        (ptr, len)
    };

    let (manifest_ptr, manifest_len) = alloc_blob(manifest_bytes);
    let manifest_packed = pack_ptr_len(manifest_ptr, manifest_len);

    let mut compiled_routes: Vec<(u8, CompiledAction)> = Vec::new();
    let mut needs_host_call = false;

    for (first_byte, action) in routes {
        let compiled = compile_action(action, &mut alloc_blob, &mut needs_host_call);
        compiled_routes.push((*first_byte, compiled));
    }
    let compiled_default = compile_action(&default_action, &mut alloc_blob, &mut needs_host_call);

    assert!(
        cursor < 49152,
        "static blobs exceeded 48 KiB scratch boundary"
    );

    let mut wasm = Vec::new();
    wasm.extend_from_slice(b"\x00asm\x01\x00\x00\x00");

    // Type section:
    // 0: () -> i32             (wprs_abi_version)
    // 1: (i32) -> i32          (wprs_alloc)
    // 2: () -> i64             (wprs_manifest)
    // 3: (i32, i32) -> i64     (wprs_dispatch & host_call)
    let mut types = vec![4u8];
    types.extend_from_slice(&[0x60, 0, 1, 0x7f]);
    types.extend_from_slice(&[0x60, 1, 0x7f, 1, 0x7f]);
    types.extend_from_slice(&[0x60, 0, 1, 0x7e]);
    types.extend_from_slice(&[0x60, 2, 0x7f, 0x7f, 1, 0x7e]);
    section(1, &types, &mut wasm);

    let func_offset: u32 = if needs_host_call {
        let mut imp = vec![1u8];
        imp.push(7);
        imp.extend_from_slice(b"wprs_v1");
        imp.push(9);
        imp.extend_from_slice(b"host_call");
        imp.push(0x00); // func
        imp.push(3); // type 3
        section(2, &imp, &mut wasm);
        1
    } else {
        0
    };

    // Function section: 4 defined functions
    section(3, &[4, 0, 1, 2, 3], &mut wasm);

    // Memory section: 1 memory, initial 2 pages (128 KiB)
    section(5, &[1, 0x00, 2], &mut wasm);

    // Export section
    let mut exps = vec![5u8];
    for (name, kind, idx) in [
        ("memory", 0x02u8, 0u32),
        ("wprs_abi_version", 0x00, func_offset),
        ("wprs_alloc", 0x00, func_offset + 1),
        ("wprs_manifest", 0x00, func_offset + 2),
        ("wprs_dispatch", 0x00, func_offset + 3),
    ] {
        exps.push(name.len() as u8);
        exps.extend_from_slice(name.as_bytes());
        exps.push(kind);
        leb_u32(idx, &mut exps);
    }
    section(7, &exps, &mut wasm);

    // Code section
    let mut code = vec![4u8];

    // 0: wprs_abi_version() -> 1
    let b0 = [0u8, 0x41, 1, 0x0b];
    leb_u32(b0.len() as u32, &mut code);
    code.extend_from_slice(&b0);

    // 1: wprs_alloc(_size: i32) -> 49152
    let mut b1 = vec![0u8, 0x41];
    leb_i32(49152, &mut b1);
    b1.push(0x0b);
    leb_u32(b1.len() as u32, &mut code);
    code.extend_from_slice(&b1);

    // 2: wprs_manifest() -> manifest_packed
    let mut b2 = vec![0u8];
    emit_i64_const(manifest_packed, &mut b2);
    b2.push(0x0b);
    leb_u32(b2.len() as u32, &mut code);
    code.extend_from_slice(&b2);

    // 3: wprs_dispatch(ptr: i32, len: i32) -> i64
    let mut b3 = vec![0u8]; // 0 extra locals
    for (first_byte, action) in &compiled_routes {
        // if (len > 12 && mem[ptr + 12] == first_byte) { return action; }
        // local.get 1; i32.const 12; i32.gt_u
        b3.push(0x20);
        b3.push(1);
        b3.push(0x41);
        leb_i32(12, &mut b3);
        b3.push(0x4b); // i32.gt_u
        b3.push(0x04); // if (void)
        b3.push(0x40);
        // local.get 0; i32.load8_u align=0 offset=12
        b3.push(0x20);
        b3.push(0);
        b3.push(0x2d); // i32.load8_u
        b3.push(0x00); // align
        leb_u32(12, &mut b3); // offset
        b3.push(0x41);
        leb_i32(*first_byte as i32, &mut b3);
        b3.push(0x46); // i32.eq
        b3.push(0x04); // if (void)
        b3.push(0x40);
        emit_action(action, &mut b3);
        b3.push(0x0f); // return
        b3.push(0x0b); // end inner if
        b3.push(0x0b); // end outer if
    }
    emit_action(&compiled_default, &mut b3);
    b3.push(0x0b); // end function
    leb_u32(b3.len() as u32, &mut code);
    code.extend_from_slice(&b3);

    section(10, &code, &mut wasm);

    // Data section
    let mut data = Vec::new();
    leb_u32(data_segments.len() as u32, &mut data);
    for (offset, bytes) in data_segments {
        data.push(0x00); // active memory 0
        data.push(0x41); // i32.const
        leb_i32(offset as i32, &mut data);
        data.push(0x0b);
        leb_u32(bytes.len() as u32, &mut data);
        data.extend_from_slice(&bytes);
    }
    section(11, &data, &mut wasm);

    wasm
}

enum CompiledAction {
    StaticPacked(u64),
    HostCall { ptr: u32, len: u32 },
}

fn compile_action(
    action: &HandlerAction,
    alloc_blob: &mut impl FnMut(Vec<u8>) -> (u32, u32),
    needs_host_call: &mut bool,
) -> CompiledAction {
    match action {
        HandlerAction::StaticResponse(val) => {
            let bytes = serde_json::to_vec(val).expect("serialize static response");
            let (ptr, len) = alloc_blob(bytes);
            CompiledAction::StaticPacked(pack_ptr_len(ptr, len))
        }
        HandlerAction::HostCall(val) => {
            *needs_host_call = true;
            let bytes = serde_json::to_vec(val).expect("serialize host call");
            let (ptr, len) = alloc_blob(bytes);
            CompiledAction::HostCall { ptr, len }
        }
    }
}

fn emit_action(action: &CompiledAction, out: &mut Vec<u8>) {
    match action {
        CompiledAction::StaticPacked(packed) => {
            emit_i64_const(*packed, out);
        }
        CompiledAction::HostCall { ptr, len } => {
            out.push(0x41);
            leb_i32(*ptr as i32, out);
            out.push(0x41);
            leb_i32(*len as i32, out);
            out.push(0x10); // call 0 (imported wprs_v1::host_call)
            out.push(0);
        }
    }
}

fn pack_ptr_len(ptr: u32, len: u32) -> u64 {
    ((ptr as u64) << 32) | (len as u64)
}

fn leb_u32(mut v: u32, out: &mut Vec<u8>) {
    loop {
        let mut b = (v & 0x7f) as u8;
        v >>= 7;
        if v != 0 {
            b |= 0x80;
        }
        out.push(b);
        if v == 0 {
            break;
        }
    }
}

fn leb_i32(mut v: i32, out: &mut Vec<u8>) {
    loop {
        let mut byte = (v & 0x7f) as u8;
        v >>= 7;
        let done = (v == 0 && (byte & 0x40) == 0) || (v == -1 && (byte & 0x40) != 0);
        if !done {
            byte |= 0x80;
        }
        out.push(byte);
        if done {
            break;
        }
    }
}

fn emit_i64_const(val: u64, out: &mut Vec<u8>) {
    out.push(0x42);
    let mut v = val as i64;
    loop {
        let mut byte = (v & 0x7f) as u8;
        v >>= 7;
        let done = (v == 0 && (byte & 0x40) == 0) || (v == -1 && (byte & 0x40) != 0);
        if !done {
            byte |= 0x80;
        }
        out.push(byte);
        if done {
            break;
        }
    }
}

fn section(id: u8, body: &[u8], out: &mut Vec<u8>) {
    out.push(id);
    leb_u32(body.len() as u32, out);
    out.extend_from_slice(body);
}
