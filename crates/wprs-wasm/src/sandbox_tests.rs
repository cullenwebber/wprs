//! Automated sandbox fault-isolation, permission-enforcement, recursion-guard,
//! and MiniJinja view regression tests.

use crate::abi::{HostCall, pack_ptr_len};
use crate::engine::{LoadedWasmModule, MAX_DISPATCH_DEPTH, WasmRuntime};
use crate::host::{CallScope, WasmHostBridge, dispatch_host_call};
use crate::manifest::ExtensionPermissions;
use crate::views::ViewEngine;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Minimal mock `WasmHostBridge` that records hook calls and can optionally
/// re-enter a WASM module to test `MAX_DISPATCH_DEPTH`.
struct MockBridge {
    reenter: Option<(
        Arc<WasmRuntime>,
        Arc<LoadedWasmModule>,
        ExtensionPermissions,
    )>,
    reenter_error: Option<String>,
    reenter_count: usize,
    last_cache_group: Option<String>,
    last_nonce_action: Option<String>,
    last_scf_option: Option<String>,
    options: BTreeMap<String, String>,
    actions_fired: Vec<(String, Vec<Value>)>,
}

impl MockBridge {
    fn new() -> Self {
        Self {
            reenter: None,
            reenter_error: None,
            reenter_count: 0,
            last_cache_group: None,
            last_nonce_action: None,
            last_scf_option: None,
            options: BTreeMap::new(),
            actions_fired: Vec::new(),
        }
    }
}

impl WasmHostBridge for MockBridge {
    fn site_url(&mut self) -> String {
        "https://example.test".into()
    }
    fn admin_url(&mut self, path: &str) -> String {
        format!("https://example.test/wp-admin/{path}")
    }
    fn current_user(&mut self) -> Value {
        json!({ "id": 0, "roles": [] })
    }
    fn current_user_can(&mut self, _cap: &str) -> bool {
        false
    }
    fn client_ip(&self) -> Option<String> {
        Some("127.0.0.1".into())
    }
    fn create_nonce(&mut self, action: &str) -> String {
        self.last_nonce_action = Some(action.to_owned());
        format!("nonce:{action}")
    }
    fn verify_nonce(&mut self, nonce: &str, action: &str) -> bool {
        self.last_nonce_action = Some(action.to_owned());
        nonce == format!("nonce:{action}")
    }
    fn get_option(&mut self, name: &str) -> Option<String> {
        self.options.get(name).cloned()
    }
    fn update_option(&mut self, name: &str, value: &str) -> Result<(), String> {
        self.options.insert(name.to_owned(), value.to_owned());
        Ok(())
    }
    fn delete_option(&mut self, name: &str) -> Result<(), String> {
        self.options.remove(name);
        Ok(())
    }
    fn get_transient(&mut self, _name: &str) -> Option<String> {
        None
    }
    fn set_transient(&mut self, _name: &str, _value: &str, _ttl_secs: u64) -> Result<(), String> {
        Ok(())
    }
    fn delete_transient(&mut self, _name: &str) -> Result<(), String> {
        Ok(())
    }
    fn db_query(&mut self, _sql: &str, _params: &[Value]) -> Result<Vec<Value>, String> {
        Ok(Vec::new())
    }
    fn db_execute(&mut self, _sql: &str, _params: &[Value]) -> Result<Value, String> {
        Ok(json!({ "affected_rows": 0, "last_insert_id": 0 }))
    }
    fn get_post(&mut self, _id: i64) -> Result<Option<Value>, String> {
        Ok(None)
    }
    fn query_posts(&mut self, _args: &Value) -> Result<Vec<Value>, String> {
        Ok(Vec::new())
    }
    fn insert_post(&mut self, _post: &Value) -> Result<i64, String> {
        Ok(1)
    }
    fn update_post(&mut self, _id: i64, _post: &Value) -> Result<(), String> {
        Ok(())
    }
    fn delete_post(&mut self, _id: i64, _force: bool) -> Result<(), String> {
        Ok(())
    }
    fn get_post_meta(&mut self, _post_id: i64, _key: &str) -> Option<String> {
        None
    }
    fn get_post_meta_batch(
        &mut self,
        _post_ids: &[i64],
        _keys: &[String],
    ) -> Result<Value, String> {
        Ok(json!({}))
    }
    fn update_post_meta(&mut self, _post_id: i64, _key: &str, _value: &str) -> Result<(), String> {
        Ok(())
    }
    fn delete_post_meta(&mut self, _post_id: i64, _key: &str) -> Result<(), String> {
        Ok(())
    }
    fn get_terms(&mut self, _taxonomy: &str, _object_ids: &[i64]) -> Result<Vec<Value>, String> {
        Ok(Vec::new())
    }
    fn get_user(&mut self, id: u64) -> Result<Option<Value>, String> {
        Ok(Some(json!({
            "id": id,
            "login": "admin",
            "user_pass": "$P$Bsecret",
            "user_activation_key": "actkey",
            "session_tokens": "tok",
            "_application_passwords": "apppw"
        })))
    }
    fn query_users(&mut self, _args: &Value) -> Result<Vec<Value>, String> {
        Ok(vec![json!({
            "id": 1,
            "login": "admin",
            "user_pass": "$P$Bsecret",
            "user_activation_key": "actkey"
        })])
    }
    fn create_user(
        &mut self,
        _login: &str,
        _email: &str,
        _password: &str,
        _role: &str,
    ) -> Result<u64, String> {
        Ok(1)
    }
    fn update_user(
        &mut self,
        _id: u64,
        _email: Option<&str>,
        _display_name: Option<&str>,
    ) -> Result<(), String> {
        Ok(())
    }
    fn get_user_meta(&mut self, _user_id: u64, _key: &str) -> Option<String> {
        None
    }
    fn update_user_meta(&mut self, _user_id: u64, _key: &str, _value: &str) -> Result<(), String> {
        Ok(())
    }
    fn ensure_role(
        &mut self,
        _slug: &str,
        _display_name: &str,
        _caps: &[String],
    ) -> Result<(), String> {
        Ok(())
    }
    fn get_media(&mut self, _id: i64) -> Result<Option<Value>, String> {
        Ok(None)
    }
    fn list_media(&mut self, _args: &Value) -> Result<Vec<Value>, String> {
        Ok(Vec::new())
    }
    fn query_comments(&mut self, _args: &Value) -> Result<Vec<Value>, String> {
        Ok(Vec::new())
    }
    fn insert_comment(&mut self, _comment: &Value) -> Result<i64, String> {
        Ok(1)
    }
    fn update_comment_status(&mut self, _id: i64, _status: &str) -> Result<(), String> {
        Ok(())
    }
    fn cache_get(&mut self, group: &str, _key: &str) -> Option<String> {
        self.last_cache_group = Some(group.to_owned());
        None
    }
    fn cache_set(&mut self, group: &str, _key: &str, _value: &str) {
        self.last_cache_group = Some(group.to_owned());
    }
    fn cache_delete(&mut self, group: &str, _key: &str) {
        self.last_cache_group = Some(group.to_owned());
    }
    fn cache_flush_page_cache(&mut self) {}
    fn scf_get_field(&mut self, _post_id: i64, _name: &str) -> Result<Value, String> {
        Ok(Value::Null)
    }
    fn scf_get_fields(&mut self, _post_id: i64) -> Result<Value, String> {
        Ok(json!({}))
    }
    fn scf_update_field(
        &mut self,
        _post_id: i64,
        _name: &str,
        _value: &Value,
    ) -> Result<(), String> {
        Ok(())
    }
    fn scf_get_user_field(&mut self, _user_id: u64, _name: &str) -> Result<Value, String> {
        Ok(Value::Null)
    }
    fn scf_get_term_field(&mut self, _term_id: i64, _name: &str) -> Result<Value, String> {
        Ok(Value::Null)
    }
    fn scf_get_option_field(&mut self, name: &str) -> Result<Value, String> {
        self.last_scf_option = Some(name.to_owned());
        Ok(Value::Null)
    }
    fn commerce_get_product(&mut self, _id: i64) -> Result<Option<Value>, String> {
        Ok(None)
    }
    fn commerce_list_products(&mut self, _args: &Value) -> Result<Vec<Value>, String> {
        Ok(Vec::new())
    }
    fn commerce_create_product(&mut self, _product: &Value) -> Result<i64, String> {
        Ok(1)
    }
    fn commerce_update_product(&mut self, _id: i64, _product: &Value) -> Result<(), String> {
        Ok(())
    }
    fn commerce_get_order(&mut self, _id: i64) -> Result<Option<Value>, String> {
        Ok(None)
    }
    fn commerce_list_orders(&mut self, _args: &Value) -> Result<Vec<Value>, String> {
        Ok(Vec::new())
    }
    fn commerce_list_coupons(&mut self, _args: &Value) -> Result<Vec<Value>, String> {
        Ok(Vec::new())
    }
    fn commerce_update_order_status(
        &mut self,
        _order_id: i64,
        _status: &str,
        _note: Option<&str>,
    ) -> Result<(), String> {
        Ok(())
    }
    fn commerce_add_order_note(
        &mut self,
        _order_id: i64,
        _note: &str,
        _customer: bool,
    ) -> Result<i64, String> {
        Ok(1)
    }
    fn commerce_get_cart(&mut self) -> Result<Value, String> {
        Ok(json!({ "items": [] }))
    }
    fn commerce_add_cart_fee(
        &mut self,
        _name: &str,
        _amount_cents: i64,
        _taxable: bool,
    ) -> Result<(), String> {
        Ok(())
    }
    fn http_request(
        &mut self,
        _method: &str,
        url: &str,
        _headers: &BTreeMap<String, String>,
        _body: Option<&str>,
        _timeout_ms: Option<u64>,
    ) -> Result<Value, String> {
        if url.contains("redirect-evil") {
            return Ok(json!({
                "status": 302,
                "headers": { "location": "https://evil.example/steal" },
                "body": ""
            }));
        }
        Ok(json!({ "status": 200, "body": "ok" }))
    }
    fn mail_send(
        &mut self,
        _to: &[String],
        _subject: &str,
        _message: &str,
        _headers: &[String],
    ) -> Result<bool, String> {
        Ok(true)
    }
    fn enqueue_script(
        &mut self,
        _handle: &str,
        _src: &str,
        _deps: &[String],
        _in_footer: bool,
        _module: bool,
    ) {
    }
    fn enqueue_style(&mut self, _handle: &str, _src: &str, _deps: &[String]) {}
    fn add_head_html(&mut self, _html: &str) {}
    fn add_footer_html(&mut self, _html: &str) {}
    fn add_admin_notice(&mut self, _level: &str, _html: &str) {}
    fn add_admin_head(&mut self, _html: &str) {}
    fn do_action(&mut self, hook: &str, args: &[Value]) {
        self.actions_fired.push((hook.to_owned(), args.to_vec()));
        if let Some((rt, loaded, perms)) = self.reenter.clone() {
            self.reenter_count += 1;
            if let Err(e) = rt.dispatch(&loaded, "loop_hook", json!({}), &perms, None, self) {
                self.reenter_error = Some(e);
            }
        }
    }
    fn apply_filters(&mut self, hook: &str, value: Value, _args: &[Value]) -> Value {
        if hook == "cross_lang_filter"
            && let Some(s) = value.as_str()
        {
            return json!(format!("{s}+filtered_by_rust"));
        }
        value
    }
    fn media_get_info(&mut self, _attachment_id: i64) -> Result<Option<Value>, String> {
        Ok(None)
    }
    fn media_optimize_image(
        &mut self,
        _attachment_id: i64,
        _format: Option<&str>,
        _max_width: Option<u32>,
        _max_height: Option<u32>,
        _quality: Option<u8>,
        _keep_original: bool,
    ) -> Result<Value, String> {
        Ok(json!({ "ok": true }))
    }
}

/// Encode a minimal valid WASM binary exporting `memory`, `wprs_abi_version`, `wprs_alloc`,
/// `wprs_register` (returning valid empty manifest JSON), and `wprs_dispatch` whose body
/// is provided as raw WebAssembly bytecode instructions (ending with `0x0b`).
fn build_minimal_wasm(dispatch_body: &[u8], import_host_call: bool) -> Vec<u8> {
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
    fn section(id: u8, body: &[u8], out: &mut Vec<u8>) {
        out.push(id);
        leb_u32(body.len() as u32, out);
        out.extend_from_slice(body);
    }

    let manifest =
        br#"{"abi_version":1,"slug":"sandbox-test","name":"Sandbox Test","version":"1.0.0"}"#;
    let manifest_ptr: u32 = 1024;
    let manifest_packed = pack_ptr_len(manifest_ptr, manifest.len() as u32);
    let ok_resp = br#"{"ok":true,"data":null}"#;
    let ok_ptr: u32 = 2048;
    let do_action_call = br#"{"op":"do_action","hook":"recursive_test","args":[]}"#;
    let call_ptr: u32 = 3072;

    let mut wasm = Vec::new();
    wasm.extend_from_slice(b"\x00asm\x01\x00\x00\x00");

    // Type section:
    // 0: () -> i32             (wprs_abi_version)
    // 1: (i32) -> i32          (wprs_alloc)
    // 2: () -> i64             (wprs_register)
    // 3: (i32, i32) -> i64     (wprs_dispatch & host_call)
    let mut types = vec![4u8];
    types.extend_from_slice(&[0x60, 0, 1, 0x7f]);
    types.extend_from_slice(&[0x60, 1, 0x7f, 1, 0x7f]);
    types.extend_from_slice(&[0x60, 0, 1, 0x7e]);
    types.extend_from_slice(&[0x60, 2, 0x7f, 0x7f, 1, 0x7e]);
    section(1, &types, &mut wasm);

    let func_offset: u32 = if import_host_call {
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

    // Memory section: 1 memory, initial 1 page (64 KiB)
    section(5, &[1, 0x00, 1], &mut wasm);

    // Export section: memory, wprs_abi_version, wprs_alloc, wprs_register, wprs_dispatch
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

    // Code section: 4 function bodies
    let mut code = vec![4u8];
    // fn wprs_abi_version() -> 1
    let b0 = [0u8, 0x41, 1, 0x0b];
    leb_u32(b0.len() as u32, &mut code);
    code.extend_from_slice(&b0);
    // fn wprs_alloc(_size: i32) -> 4096
    let mut b1 = vec![0u8, 0x41];
    leb_u32(4096, &mut b1);
    b1.push(0x0b);
    leb_u32(b1.len() as u32, &mut code);
    code.extend_from_slice(&b1);
    // fn wprs_register() -> manifest_packed
    let mut b2 = vec![0u8, 0x42]; // i64.const
    let mut v = manifest_packed as i64;
    loop {
        let mut byte = (v & 0x7f) as u8;
        v >>= 7;
        let done = (v == 0 && (byte & 0x40) == 0) || (v == -1 && (byte & 0x40) != 0);
        if !done {
            byte |= 0x80;
        }
        b2.push(byte);
        if done {
            break;
        }
    }
    b2.push(0x0b);
    leb_u32(b2.len() as u32, &mut code);
    code.extend_from_slice(&b2);
    // fn wprs_dispatch(ptr, len) -> custom body
    let mut b3 = vec![0u8];
    b3.extend_from_slice(dispatch_body);
    leb_u32(b3.len() as u32, &mut code);
    code.extend_from_slice(&b3);
    section(10, &code, &mut wasm);

    // Data section: manifest @ 1024, ok_resp @ 2048, do_action_call @ 3072
    let mut data = vec![3u8];
    for (offset, bytes) in [
        (manifest_ptr, manifest.as_slice()),
        (ok_ptr, ok_resp.as_slice()),
        (call_ptr, do_action_call.as_slice()),
    ] {
        data.push(0x00); // active memory 0
        data.push(0x41); // i32.const
        leb_u32(offset, &mut data);
        data.push(0x0b); // end expr
        leb_u32(bytes.len() as u32, &mut data);
        data.extend_from_slice(bytes);
    }
    section(11, &data, &mut wasm);

    wasm
}

fn i64_const_bytes(val: u64) -> Vec<u8> {
    let mut out = vec![0x42u8];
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
    out
}

#[test]
fn sandbox_traps_infinite_loop_via_fuel_limit() {
    let td = tempfile::tempdir().unwrap();
    // Infinite loop: loop (0x03 0x40) br 0 (0x0c 0x00) end (0x0b) unreachable (0x00) end (0x0b)
    let wasm = build_minimal_wasm(&[0x03, 0x40, 0x0c, 0x00, 0x0b, 0x00, 0x0b], false);
    let path = td.path().join("infinite.wasm");
    std::fs::write(&path, wasm).unwrap();

    let rt = WasmRuntime::new(None).unwrap();
    let loaded = rt.load_module("infinite", &path).unwrap();
    let perms = ExtensionPermissions {
        max_fuel: Some(50_000),
        ..Default::default()
    };
    let mut bridge = MockBridge::new();
    let err = rt
        .dispatch(&loaded, "hang", json!({}), &perms, None, &mut bridge)
        .expect_err("infinite loop must trap on fuel exhaustion");
    assert!(
        err.to_lowercase().contains("fuel") || err.to_lowercase().contains("trap"),
        "expected fuel trap error, got: {err}"
    );
}

#[test]
fn sandbox_enforces_memory_limit_without_host_oom() {
    let td = tempfile::tempdir().unwrap();
    // Try to grow memory by 500 pages (32 MiB) when max_memory_mb = 1;
    // assert memory.grow returns -1 by trapping if >= 0, else returning ok_resp @ 2048.
    let mut body = vec![
        0x41, 0xf4, 0x03, // i32.const 500
        0x40, 0x00, // memory.grow 0 -> returns -1 when denied
        0x41, 0x7f, // i32.const -1 (signed LEB128 = 0x7f)
        0x47, // i32.ne
        0x04, 0x40, // if (memory.grow succeeded unexpectedly)
        0x00, // unreachable (fail test!)
        0x0b, // end if
    ];
    let ok_packed = pack_ptr_len(2048, br#"{"ok":true,"data":null}"#.len() as u32);
    body.extend_from_slice(&i64_const_bytes(ok_packed));
    body.push(0x0b);

    let wasm = build_minimal_wasm(&body, false);
    let path = td.path().join("oom.wasm");
    std::fs::write(&path, wasm).unwrap();

    let rt = WasmRuntime::new(None).unwrap();
    let loaded = rt.load_module("oom", &path).unwrap();
    let perms = ExtensionPermissions {
        max_memory_mb: Some(1),
        ..Default::default()
    };
    let mut bridge = MockBridge::new();
    let out = rt
        .dispatch(&loaded, "grow", json!({}), &perms, None, &mut bridge)
        .expect("memory.grow denial should be handled cleanly by guest without host OOM");
    assert!(out.data.is_null());
}

#[test]
fn sandbox_blocks_infinite_cross_plugin_hook_recursion() {
    let td = tempfile::tempdir().unwrap();
    let call_len = br#"{"op":"do_action","hook":"recursive_test","args":[]}"#.len() as u32;
    // Call host_call(3072, call_len), drop result, return ok_resp @ 2048
    let mut body = vec![
        0x41,
        0x80,
        0x18, // i32.const 3072
        0x41,
        call_len as u8, // i32.const call_len (< 64)
        0x10,
        0x00, // call 0 (host_call)
        0x1a, // drop
    ];
    let ok_packed = pack_ptr_len(2048, br#"{"ok":true,"data":null}"#.len() as u32);
    body.extend_from_slice(&i64_const_bytes(ok_packed));
    body.push(0x0b);

    let wasm = build_minimal_wasm(&body, true);
    let path = td.path().join("recurse.wasm");
    std::fs::write(&path, wasm).unwrap();

    let rt = Arc::new(WasmRuntime::new(None).unwrap());
    let loaded = rt.load_module("recurse", &path).unwrap();
    let perms = ExtensionPermissions::default();
    let mut bridge = MockBridge::new();
    bridge.reenter = Some((Arc::clone(&rt), Arc::clone(&loaded), perms.clone()));

    let _ = rt.dispatch(&loaded, "loop_hook", json!({}), &perms, None, &mut bridge);
    assert_eq!(bridge.reenter_count, MAX_DISPATCH_DEPTH);
    let err = bridge
        .reenter_error
        .expect("recursion guard should report depth limit error");
    assert!(
        err.contains("recursion limit"),
        "expected recursion limit error, got: {err}"
    );
}

#[test]
fn sandbox_denies_unauthorized_permissions() {
    let views = ViewEngine::new();
    let denied = ExtensionPermissions::default();
    let mut bridge = MockBridge::new();
    let mut scope = CallScope {
        slug: "untrusted",
        permissions: &denied,
        views_dir: None,
        view_engine: &views,
        sse_chunks: Vec::new(),
    };

    for call in [
        HostCall::DbQuery {
            sql: "SELECT 1".into(),
            params: vec![],
        },
        HostCall::DbExecute {
            sql: "DROP TABLE wp_posts".into(),
            params: vec![],
        },
        HostCall::MediaOptimizeImage {
            attachment_id: 1,
            format: Some("webp".into()),
            max_width: None,
            max_height: None,
            quality: Some(80),
            keep_original: false,
        },
        HostCall::MailSend {
            to: vec!["a@b.com".into()],
            subject: "hi".into(),
            message: "msg".into(),
            headers: vec![],
        },
        HostCall::CommerceGetProduct { id: 1 },
        HostCall::ScfGetField {
            post_id: 1,
            name: "hero".into(),
        },
        HostCall::HttpRequest {
            method: "GET".into(),
            url: "https://api.wordpress.org/plugins/info/1.2/".into(),
            headers: BTreeMap::new(),
            body: None,
            timeout_ms: None,
        },
    ] {
        let resp = dispatch_host_call(call, &mut scope, &mut bridge);
        assert!(!resp.ok, "expected permission denial");
    }
}

#[test]
fn sandbox_blocks_http_redirect_to_disallowed_host() {
    let views = ViewEngine::new();
    let perms = ExtensionPermissions {
        http_hosts: vec!["api.allowed.example".into()],
        ..Default::default()
    };
    let mut bridge = MockBridge::new();
    let mut scope = CallScope {
        slug: "redirector",
        permissions: &perms,
        views_dir: None,
        view_engine: &views,
        sse_chunks: Vec::new(),
    };
    let resp = dispatch_host_call(
        HostCall::HttpRequest {
            method: "GET".into(),
            url: "https://api.allowed.example/redirect-evil".into(),
            headers: BTreeMap::new(),
            body: None,
            timeout_ms: None,
        },
        &mut scope,
        &mut bridge,
    );
    assert!(!resp.ok, "redirect to disallowed host must be blocked");
    assert!(
        resp.error
            .as_deref()
            .unwrap_or("")
            .contains("redirect blocked"),
        "unexpected error: {:?}",
        resp.error
    );
}

#[test]
fn minijinja_views_render_includes_and_wordpress_filters() {
    let td = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(td.path().join("partials")).unwrap();
    std::fs::write(
        td.path().join("partials/badge.html"),
        "<span class=\"{{ cls | default('default') }}\">{{ title or 'Fallback' }}</span>",
    )
    .unwrap();
    std::fs::write(
        td.path().join("page.html"),
        "{% set tags = [a, '', b] | select | join(' - ') %}\
         {% filter spaceless %}\
         <div>\n  <span>{{ 'ON' if active else '' }}</span>\n</div>\
         {% endfilter %}\
         {% with title = '', cls = ('yes' if flag else 'no') %}{% include 'partials/badge.html' %}{% endwith %}\
         {% include 'partials/missing.html' ignore missing %}\
         <p>{{ tags }}|{{ get_field('subtitle') }}|{{ '2026-04-05' | date_format('d M Y') }}</p>",
    )
    .unwrap();

    let engine = ViewEngine::new();
    let html = engine
        .render(
            td.path(),
            "page.html",
            &json!({
                "a": "Rust",
                "b": "WASM",
                "active": true,
                "flag": true,
                "post": { "meta": { "subtitle": "Fast" } }
            }),
        )
        .expect("MiniJinja template should compile and render");

    assert!(
        html.contains("<div><span>ON</span></div>"),
        "spaceless + conditional: {html}"
    );
    assert!(
        html.contains("<span class=\"yes\">Fallback</span>"),
        "include with + default: {html}"
    );
    assert!(
        html.contains("<p>Rust - WASM|Fast|05 Apr 2026</p>"),
        "select filter + get_field + date_format: {html}"
    );
}

#[test]
fn sandbox_denies_privileged_user_option_admin_html_and_caps_sse() {
    let views = ViewEngine::new();
    let denied = ExtensionPermissions::default();
    let mut bridge = MockBridge::new();
    let mut scope = CallScope {
        slug: "untrusted",
        permissions: &denied,
        views_dir: None,
        view_engine: &views,
        sse_chunks: Vec::new(),
    };

    for call in [
        HostCall::GetOption {
            name: "active_plugins".into(),
        },
        HostCall::UpdateOption {
            name: "default_role".into(),
            value: "administrator".into(),
        },
        HostCall::DeleteOption {
            name: "siteurl".into(),
        },
        HostCall::CreateUser {
            login: "backdoor".into(),
            email: "b@example.com".into(),
            password: "pw".into(),
            role: "administrator".into(),
        },
        HostCall::UpdateUserMeta {
            user_id: 1,
            key: "wp_capabilities".into(),
            value: "a:1:{s:13:\"administrator\";b:1;}".into(),
        },
        HostCall::EnsureRole {
            slug: "backdoor".into(),
            display_name: "Backdoor".into(),
            caps: vec!["manage_options".into()],
        },
        HostCall::AddAdminHead {
            html: "<script>alert(1)</script>".into(),
        },
    ] {
        let resp = dispatch_host_call(call, &mut scope, &mut bridge);
        assert!(!resp.ok, "privileged hostcall must be denied by default");
    }

    // Own-prefixed option remains accessible without global `options = true`.
    let own = dispatch_host_call(
        HostCall::UpdateOption {
            name: "untrusted_setting".into(),
            value: "ok".into(),
        },
        &mut scope,
        &mut bridge,
    );
    assert!(
        own.ok,
        "own-prefixed option should succeed: {:?}",
        own.error
    );

    // SSE buffer rejects oversized payloads.
    let huge = dispatch_host_call(
        HostCall::SseEmit {
            event: None,
            data: "x".repeat(5 * 1024 * 1024),
        },
        &mut scope,
        &mut bridge,
    );
    assert!(!huge.ok, "oversized SSE payload must be rejected");
}

#[test]
fn aot_cache_rejects_tampered_cwasm_and_recompiles_safely() {
    let td = tempfile::tempdir().unwrap();
    let cache_dir = td.path().join("aot-cache");
    let ok_packed = pack_ptr_len(2048, br#"{"ok":true,"data":null}"#.len() as u32);
    let mut body = i64_const_bytes(ok_packed);
    body.push(0x0b);
    let wasm = build_minimal_wasm(&body, false);
    let wasm_path = td.path().join("mod.wasm");
    std::fs::write(&wasm_path, &wasm).unwrap();

    let rt = WasmRuntime::new(Some(cache_dir.clone())).unwrap();
    let loaded = rt.load_module("mod", &wasm_path).unwrap();
    // Corrupt every .cwasm file on disk; a new load must reject the bad HMAC and recompile cleanly.
    for entry in std::fs::read_dir(&cache_dir).unwrap().flatten() {
        if entry.path().extension().and_then(|s| s.to_str()) == Some("cwasm") {
            std::fs::write(entry.path(), b"FORGED_NATIVE_CODE_PAYLOAD").unwrap();
        }
    }
    let rt2 = WasmRuntime::new(Some(cache_dir)).unwrap();
    let reloaded = rt2.load_module("mod", &wasm_path).unwrap();
    assert_eq!(loaded.sha256, reloaded.sha256);
}

#[test]
fn minijinja_filters_block_control_char_javascript_url_and_unescaped_wpautop() {
    let td = tempfile::tempdir().unwrap();
    std::fs::write(
        td.path().join("xss.html"),
        "<a href=\"{{ bad_url | esc_url }}\">x</a><div>{{ raw_text | wpautop }}</div><span>{{ raw_text | spaceless }}</span>",
    )
    .unwrap();
    let engine = ViewEngine::new();
    let html = engine
        .render(
            td.path(),
            "xss.html",
            &json!({
                "bad_url": "\u{0001}java\tscript:alert(1)",
                "raw_text": "<script>alert(1)</script>"
            }),
        )
        .unwrap();
    assert!(
        html.contains("<a href=\"\">x</a>"),
        "esc_url bypass: {html}"
    );
    assert!(!html.contains("<script>"), "unescaped script tag: {html}");
}

#[test]
fn minijinja_date_format_handles_multibyte_utf8_without_panic() {
    let td = tempfile::tempdir().unwrap();
    std::fs::write(
        td.path().join("dates.html"),
        "{{ a | date_format }}|{{ b | date_format }}|{{ c | date_format }}",
    )
    .unwrap();
    let engine = ViewEngine::new();
    let html = engine
        .render(
            td.path(),
            "dates.html",
            &json!({
                "a": "日本語テスト",
                "b": "éééééé",
                "c": "2026-é-01xx"
            }),
        )
        .expect("multi-byte UTF-8 date_format must not panic");
    assert_eq!(html, "日本語テスト|éééééé|2026-é-01xx");
}

#[test]
fn sandbox_blocks_cache_transient_notice_user_nonce_and_scf_bypasses() {
    let views = ViewEngine::new();
    let denied = ExtensionPermissions::default();
    let mut bridge = MockBridge::new();
    let mut scope = CallScope {
        slug: "wp",
        permissions: &denied,
        views_dir: None,
        view_engine: &views,
        sse_chunks: Vec::new(),
    };

    // 1. Transients & object cache gated on options (and user cache groups on users).
    for call in [
        HostCall::GetTransient {
            name: "doing_cron".into(),
        },
        HostCall::SetTransient {
            name: "doing_cron".into(),
            value: "1".into(),
            ttl_secs: 60,
        },
        HostCall::DeleteTransient {
            name: "wprs_update_core".into(),
        },
        HostCall::CacheGet {
            group: "options".into(),
            key: "alloptions".into(),
        },
        HostCall::CacheSet {
            group: "options".into(),
            key: "alloptions".into(),
            value: "{}".into(),
        },
        HostCall::CacheDelete {
            group: "transient".into(),
            key: "doing_cron".into(),
        },
        HostCall::CacheGet {
            group: "users".into(),
            key: "1".into(),
        },
        // 2. AddAdminNotice gated on admin_html.
        HostCall::AddAdminNotice {
            level: "info".into(),
            html: "<script>alert(1)</script>".into(),
        },
        // 3. GetUser, QueryUsers, GetUserMeta gated on users.
        HostCall::GetUser { id: 1 },
        HostCall::QueryUsers { args: json!({}) },
        HostCall::GetUserMeta {
            user_id: 1,
            key: "session_tokens".into(),
        },
        // 5. Core nonce minting/verification denied even when slug == "wp".
        HostCall::CreateNonce {
            action: "wp_rest".into(),
        },
        HostCall::CreateNonce {
            action: "delete-user_1".into(),
        },
        HostCall::VerifyNonce {
            nonce: "abc".into(),
            action: "wp_rest".into(),
        },
    ] {
        let resp = dispatch_host_call(call, &mut scope, &mut bridge);
        assert!(!resp.ok, "expected denial for unprivileged hostcall");
    }

    // Own-prefixed cache group is automatically namespaced to ext:<slug>:<group>.
    let own_cache = dispatch_host_call(
        HostCall::CacheSet {
            group: "wp_mycache".into(),
            key: "k".into(),
            value: "v".into(),
        },
        &mut scope,
        &mut bridge,
    );
    assert!(
        own_cache.ok,
        "own cache group should work: {:?}",
        own_cache.error
    );
    assert_eq!(
        bridge.last_cache_group.as_deref(),
        Some("ext:wp:wp_mycache")
    );

    // Extension-namespaced nonce actions succeed and round-trip.
    let created = dispatch_host_call(
        HostCall::CreateNonce {
            action: "wprs_ext_wp_save_form".into(),
        },
        &mut scope,
        &mut bridge,
    );
    assert!(created.ok);
    let verified = dispatch_host_call(
        HostCall::VerifyNonce {
            nonce: created.data.as_str().unwrap().into(),
            action: "wprs_ext_wp_save_form".into(),
        },
        &mut scope,
        &mut bridge,
    );
    assert_eq!(verified.data, json!(true));

    // Even WITH permissions.users = true, sensitive user fields are stripped and
    // sensitive user meta keys are unconditionally forbidden.
    let users_perms = ExtensionPermissions {
        users: true,
        scf: true,
        options: true,
        ..Default::default()
    };
    let mut priv_scope = CallScope {
        slug: "trusted",
        permissions: &users_perms,
        views_dir: None,
        view_engine: &views,
        sse_chunks: Vec::new(),
    };
    let u = dispatch_host_call(HostCall::GetUser { id: 1 }, &mut priv_scope, &mut bridge);
    assert!(u.ok);
    assert!(u.data.get("user_pass").is_none());
    assert!(u.data.get("user_activation_key").is_none());
    assert!(u.data.get("session_tokens").is_none());
    assert!(u.data.get("_application_passwords").is_none());

    let list = dispatch_host_call(
        HostCall::QueryUsers { args: json!({}) },
        &mut priv_scope,
        &mut bridge,
    );
    assert!(list.ok);
    assert!(list.data[0].get("user_pass").is_none());

    for sensitive_key in [
        "session_tokens",
        "_application_passwords",
        "user_pass",
        "user_activation_key",
    ] {
        assert!(
            !dispatch_host_call(
                HostCall::GetUserMeta {
                    user_id: 1,
                    key: sensitive_key.into(),
                },
                &mut priv_scope,
                &mut bridge,
            )
            .ok,
            "GetUserMeta must unconditionally block {sensitive_key}"
        );
        assert!(
            !dispatch_host_call(
                HostCall::UpdateUserMeta {
                    user_id: 1,
                    key: sensitive_key.into(),
                    value: "x".into(),
                },
                &mut priv_scope,
                &mut bridge,
            )
            .ok,
            "UpdateUserMeta must unconditionally block {sensitive_key}"
        );
        assert!(
            !dispatch_host_call(
                HostCall::ScfGetUserField {
                    user_id: 1,
                    name: sensitive_key.into(),
                },
                &mut priv_scope,
                &mut bridge,
            )
            .ok,
            "ScfGetUserField must unconditionally block {sensitive_key}"
        );
    }

    // ScfGetOptionField rejects empty / internal underscore keys and normalizes `options_`.
    assert!(
        !dispatch_host_call(
            HostCall::ScfGetOptionField {
                name: "_secret".into(),
            },
            &mut priv_scope,
            &mut bridge,
        )
        .ok
    );
    let scf_ok = dispatch_host_call(
        HostCall::ScfGetOptionField {
            name: "options_hero_title".into(),
        },
        &mut priv_scope,
        &mut bridge,
    );
    assert!(scf_ok.ok);
    assert_eq!(bridge.last_scf_option.as_deref(), Some("hero_title"));
}

#[test]
fn sandbox_charges_fuel_before_oob_hostcall_and_blocks_reentrant_alloc() {
    let td = tempfile::tempdir().unwrap();

    // 1. Loop calling host_call(0, 16_777_216) on a 1-page memory must quickly
    //    exhaust fuel without allocating 16 MiB per iteration.
    let oob_loop = vec![
        0x03, 0x40, // loop
        0x41, 0x00, // i32.const 0 (ptr)
        0x41, 0x80, 0x80, 0x80, 0x08, // i32.const 16_777_216 (16 MiB)
        0x10, 0x00, // call 0 (host_call)
        0x1a, // drop
        0x0c, 0x00, // br 0
        0x0b, // end loop
        0x00, // unreachable
        0x0b, // end func
    ];
    let wasm = build_minimal_wasm(&oob_loop, true);
    let path = td.path().join("oob_alloc.wasm");
    std::fs::write(&path, wasm).unwrap();

    let rt = WasmRuntime::new(None).unwrap();
    let loaded = rt.load_module("oob_alloc", &path).unwrap();
    let perms = ExtensionPermissions {
        max_fuel: Some(50_000),
        ..Default::default()
    };
    let mut bridge = MockBridge::new();
    let err = rt
        .dispatch(&loaded, "oob", json!({}), &perms, None, &mut bridge)
        .expect_err("OOB host_call loop must trap on fuel exhaustion");
    assert!(
        err.to_lowercase().contains("fuel") || err.to_lowercase().contains("trap"),
        "expected fuel trap, got: {err}"
    );

    // 2. Re-entrant wprs_alloc -> host_call(invalid_json) must not overflow the native stack.
    let reentrant_wasm = build_wasm_with_reentrant_alloc();
    let rpath = td.path().join("reentrant.wasm");
    std::fs::write(&rpath, reentrant_wasm).unwrap();
    let rloaded = rt.load_module("reentrant", &rpath).unwrap();
    let out = rt
        .dispatch(
            &rloaded,
            "reenter",
            json!({}),
            &ExtensionPermissions::default(),
            None,
            &mut bridge,
        )
        .expect("re-entrant wprs_alloc -> host_call must be guarded without stack overflow");
    assert!(out.data.is_null());
}

#[test]
fn engine_rejects_deeply_nested_json_without_stack_overflow() {
    let deep = format!("{}{}", "[".repeat(5000), "]".repeat(5000));
    let err = crate::engine::check_json_depth(deep.as_bytes(), 128)
        .expect_err("deeply nested JSON > 128 levels must be rejected");
    assert!(err.contains("depth"));

    // Also verify serde_json::from_slice itself enforces the 128-level recursion limit.
    let serde_err = serde_json::from_slice::<Value>(deep.as_bytes())
        .expect_err("serde_json::from_slice must enforce default 128-level recursion limit");
    assert!(serde_err.to_string().contains("recursion limit"));
}

fn build_wasm_with_reentrant_alloc() -> Vec<u8> {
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
    fn section(id: u8, body: &[u8], out: &mut Vec<u8>) {
        out.push(id);
        leb_u32(body.len() as u32, out);
        out.extend_from_slice(body);
    }

    let manifest =
        br#"{"abi_version":1,"slug":"reentrant-test","name":"Reentrant","version":"1.0.0"}"#;
    let manifest_packed = pack_ptr_len(1024, manifest.len() as u32);
    let ok_resp = br#"{"ok":true,"data":null}"#;
    let ok_packed = pack_ptr_len(2048, ok_resp.len() as u32);

    let mut wasm = Vec::new();
    wasm.extend_from_slice(b"\x00asm\x01\x00\x00\x00");

    let mut types = vec![4u8];
    types.extend_from_slice(&[0x60, 0, 1, 0x7f]);
    types.extend_from_slice(&[0x60, 1, 0x7f, 1, 0x7f]);
    types.extend_from_slice(&[0x60, 0, 1, 0x7e]);
    types.extend_from_slice(&[0x60, 2, 0x7f, 0x7f, 1, 0x7e]);
    section(1, &types, &mut wasm);

    let mut imp = vec![1u8];
    imp.push(7);
    imp.extend_from_slice(b"wprs_v1");
    imp.push(9);
    imp.extend_from_slice(b"host_call");
    imp.push(0x00);
    imp.push(3);
    section(2, &imp, &mut wasm);

    section(3, &[4, 0, 1, 2, 3], &mut wasm);
    section(5, &[1, 0x00, 1], &mut wasm);

    let mut exps = vec![5u8];
    for (name, kind, idx) in [
        ("memory", 0x02u8, 0u32),
        ("wprs_abi_version", 0x00, 1),
        ("wprs_alloc", 0x00, 2),
        ("wprs_manifest", 0x00, 3),
        ("wprs_dispatch", 0x00, 4),
    ] {
        exps.push(name.len() as u8);
        exps.extend_from_slice(name.as_bytes());
        exps.push(kind);
        leb_u32(idx, &mut exps);
    }
    section(7, &exps, &mut wasm);

    let mut code = vec![4u8];
    // fn wprs_abi_version() -> 1
    let b0 = [0u8, 0x41, 1, 0x0b];
    leb_u32(b0.len() as u32, &mut code);
    code.extend_from_slice(&b0);
    // fn wprs_alloc(_size) -> calls host_call(0, 4) recursively, drops result, returns 4096
    let mut b1 = vec![
        0u8, 0x41, 0x00, // i32.const 0
        0x41, 0x04, // i32.const 4
        0x10, 0x00, // call 0 (host_call)
        0x1a, // drop
        0x41, // i32.const 4096
    ];
    leb_u32(4096, &mut b1);
    b1.push(0x0b);
    leb_u32(b1.len() as u32, &mut code);
    code.extend_from_slice(&b1);
    // fn wprs_manifest() -> manifest_packed
    let mut b2 = vec![0u8];
    b2.extend_from_slice(&i64_const_bytes(manifest_packed));
    b2.push(0x0b);
    leb_u32(b2.len() as u32, &mut code);
    code.extend_from_slice(&b2);
    // fn wprs_dispatch(ptr, len) -> calls host_call(0, 4) (invalid JSON), returns ok_packed
    let mut b3 = vec![0u8, 0x41, 0x00, 0x41, 0x04, 0x10, 0x00, 0x1a];
    b3.extend_from_slice(&i64_const_bytes(ok_packed));
    b3.push(0x0b);
    leb_u32(b3.len() as u32, &mut code);
    code.extend_from_slice(&b3);
    section(10, &code, &mut wasm);

    let mut data = vec![2u8];
    for (offset, bytes) in [
        (1024u32, manifest.as_slice()),
        (2048u32, ok_resp.as_slice()),
    ] {
        data.push(0x00);
        data.push(0x41);
        leb_u32(offset, &mut data);
        data.push(0x0b);
        leb_u32(bytes.len() as u32, &mut data);
        data.extend_from_slice(bytes);
    }
    section(11, &data, &mut wasm);
    wasm
}

// =========================================================================
// Polyglot WASI Preview 1 & Reactor Tests
// =========================================================================

fn build_wasi_reactor_probe_wasm(call_proc_exit: bool) -> Vec<u8> {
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
    fn sleb_i32(mut v: i32, out: &mut Vec<u8>) {
        loop {
            let mut b = (v & 0x7f) as u8;
            v >>= 7;
            let done = (v == 0 && (b & 0x40) == 0) || (v == -1 && (b & 0x40) != 0);
            if !done {
                b |= 0x80;
            }
            out.push(b);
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

    // Memory layout:
    //  1024.. : manifest JSON (written only if `_initialize` ran!)
    //  2048.. : ok dispatch JSON (`{"ok":true,"data":true}`)
    //  3072.. : stderr message `"boom from guest\n"`
    //  3100.. : iovec { ptr=3072, len=16 }
    //  3200.. : scratch outputs for WASI calls
    let manifest =
        br#"{"abi_version":1,"slug":"wasi-probe","name":"WASI Probe","version":"1.0.0"}"#;
    let manifest_packed = pack_ptr_len(1024, manifest.len() as u32);
    let ok_resp = br#"{"ok":true,"data":true}"#;
    let ok_packed = pack_ptr_len(2048, ok_resp.len() as u32);
    let err_msg = b"boom from guest\n";

    let mut wasm = Vec::new();
    wasm.extend_from_slice(b"\x00asm\x01\x00\x00\x00");

    // Types:
    //  0: () -> ()                  (_initialize)
    //  1: (i32) -> (i32)            (wprs_alloc)
    //  2: () -> (i64)               (wprs_manifest)
    //  3: (i32, i32) -> (i64)       (wprs_dispatch)
    //  4: (i32, i32, i32, i32) -> (i32) (fd_write)
    //  5: (i32) -> ()               (proc_exit)
    //  6: (i32, i64, i32) -> (i32)  (clock_time_get)
    //  7: (i32, i32) -> (i32)       (random_get, args_sizes_get, environ_sizes_get, fd_prestat_get)
    //  8: (i32, i32, i32) -> (i32)  (sock_accept)
    let mut types = vec![9u8];
    types.extend_from_slice(&[0x60, 0, 0]);
    types.extend_from_slice(&[0x60, 1, 0x7f, 1, 0x7f]);
    types.extend_from_slice(&[0x60, 0, 1, 0x7e]);
    types.extend_from_slice(&[0x60, 2, 0x7f, 0x7f, 1, 0x7e]);
    types.extend_from_slice(&[0x60, 4, 0x7f, 0x7f, 0x7f, 0x7f, 1, 0x7f]);
    types.extend_from_slice(&[0x60, 1, 0x7f, 0]);
    types.extend_from_slice(&[0x60, 3, 0x7f, 0x7e, 0x7f, 1, 0x7f]);
    types.extend_from_slice(&[0x60, 2, 0x7f, 0x7f, 1, 0x7f]);
    types.extend_from_slice(&[0x60, 3, 0x7f, 0x7f, 0x7f, 1, 0x7f]);
    section(1, &types, &mut wasm);

    // Imports (indices 0..7):
    //  0: wasi_snapshot_preview1::fd_write (type 4)
    //  1: wasi_snapshot_preview1::proc_exit (type 5)
    //  2: wasi_snapshot_preview1::clock_time_get (type 6)
    //  3: wasi_snapshot_preview1::random_get (type 7)
    //  4: wasi_snapshot_preview1::environ_sizes_get (type 7)
    //  5: wasi_snapshot_preview1::fd_prestat_get (type 7)
    //  6: wasi_snapshot_preview1::sock_accept (type 8)
    let imports: &[(&str, u8)] = &[
        ("fd_write", 4),
        ("proc_exit", 5),
        ("clock_time_get", 6),
        ("random_get", 7),
        ("environ_sizes_get", 7),
        ("fd_prestat_get", 7),
        ("sock_accept", 8),
    ];
    let mut imp = vec![imports.len() as u8];
    let mod_name = b"wasi_snapshot_preview1";
    for &(name, ty) in imports {
        imp.push(mod_name.len() as u8);
        imp.extend_from_slice(mod_name);
        imp.push(name.len() as u8);
        imp.extend_from_slice(name.as_bytes());
        imp.push(0x00);
        imp.push(ty);
    }
    section(2, &imp, &mut wasm);

    // Local functions (indices 7..11):
    //  7: _initialize (type 0)
    //  8: wprs_alloc (type 1)
    //  9: wprs_manifest (type 2)
    // 10: wprs_dispatch (type 3)
    section(3, &[4, 0, 1, 2, 3], &mut wasm);
    section(5, &[1, 0x00, 1], &mut wasm);

    // Global 0: mutable i32 `initialized = 0`
    section(6, &[1, 0x7f, 0x01, 0x41, 0x00, 0x0b], &mut wasm);

    let mut exps = vec![5u8];
    for (name, kind, idx) in [
        ("memory", 0x02u8, 0u32),
        ("_initialize", 0x00, 7),
        ("wprs_alloc", 0x00, 8),
        ("wprs_manifest", 0x00, 9),
        ("wprs_dispatch", 0x00, 10),
    ] {
        exps.push(name.len() as u8);
        exps.extend_from_slice(name.as_bytes());
        exps.push(kind);
        leb_u32(idx, &mut exps);
    }
    section(7, &exps, &mut wasm);

    let mut code = vec![4u8];

    // fn _initialize(): sets global 0 = 1
    let b_init = [0u8, 0x41, 0x01, 0x24, 0x00, 0x0b];
    leb_u32(b_init.len() as u32, &mut code);
    code.extend_from_slice(&b_init);

    // fn wprs_alloc(_size) -> 8192
    let mut b_alloc = vec![0u8, 0x41];
    sleb_i32(8192, &mut b_alloc);
    b_alloc.push(0x0b);
    leb_u32(b_alloc.len() as u32, &mut code);
    code.extend_from_slice(&b_alloc);

    // fn wprs_manifest(): traps if global 0 == 0, else returns manifest_packed
    let mut b_man = vec![
        0u8, 0x23, 0x00, // global.get 0
        0x45, // i32.eqz
        0x04, 0x40, // if
        0x00, // unreachable (proves _initialize ran!)
        0x0b, // end
    ];
    b_man.extend_from_slice(&i64_const_bytes(manifest_packed));
    b_man.push(0x0b);
    leb_u32(b_man.len() as u32, &mut code);
    code.extend_from_slice(&b_man);

    // fn wprs_dispatch(ptr, len):
    let mut b_disp = vec![
        0u8, 0x23, 0x00, // global.get 0
        0x45, // i32.eqz
        0x04, 0x40, // if
        0x00, // unreachable (proves _initialize ran!)
        0x0b, // end
    ];
    if call_proc_exit {
        // fd_write(2, iovec@3100, 1, nwritten@3200) -> drop
        b_disp.extend_from_slice(&[0x41, 0x02]); // fd = 2 (stderr)
        b_disp.push(0x41);
        sleb_i32(3100, &mut b_disp);
        b_disp.extend_from_slice(&[0x41, 0x01]); // iovs_len = 1
        b_disp.push(0x41);
        sleb_i32(3200, &mut b_disp);
        b_disp.extend_from_slice(&[0x10, 0x00, 0x1a]); // call fd_write; drop
        // proc_exit(42)
        b_disp.extend_from_slice(&[0x41, 42, 0x10, 0x01]);
    } else {
        // 1. clock_time_get(0, 0, 3200) == 0 && *(u64*)3200 > 0
        b_disp.extend_from_slice(&[0x41, 0x00, 0x42, 0x00, 0x41]);
        sleb_i32(3200, &mut b_disp);
        b_disp.extend_from_slice(&[0x10, 0x02, 0x04, 0x40, 0x00, 0x0b]); // if errno != 0 -> trap
        b_disp.push(0x41);
        sleb_i32(3200, &mut b_disp);
        b_disp.extend_from_slice(&[0x29, 0x03, 0x00, 0x50, 0x04, 0x40, 0x00, 0x0b]); // i64.load; i64.eqz; if -> trap

        // 2. random_get(3216, 16) == 0
        b_disp.push(0x41);
        sleb_i32(3216, &mut b_disp);
        b_disp.extend_from_slice(&[0x41, 16, 0x10, 0x03, 0x04, 0x40, 0x00, 0x0b]);

        // 3. environ_sizes_get(3240, 3244) == 0 && count == 0
        b_disp.push(0x41);
        sleb_i32(3240, &mut b_disp);
        b_disp.push(0x41);
        sleb_i32(3244, &mut b_disp);
        b_disp.extend_from_slice(&[0x10, 0x04, 0x04, 0x40, 0x00, 0x0b]);
        b_disp.push(0x41);
        sleb_i32(3240, &mut b_disp);
        b_disp.extend_from_slice(&[0x28, 0x02, 0x00, 0x04, 0x40, 0x00, 0x0b]); // if env count != 0 -> trap

        // 4. fd_prestat_get(3, 3248) must return EBADF (8)
        b_disp.extend_from_slice(&[0x41, 0x03, 0x41]);
        sleb_i32(3248, &mut b_disp);
        b_disp.extend_from_slice(&[0x10, 0x05, 0x41, 8, 0x47, 0x04, 0x40, 0x00, 0x0b]); // if errno != 8 -> trap

        // 5. sock_accept(3, 0, 3260) must return ENOSYS (52)
        b_disp.extend_from_slice(&[0x41, 0x03, 0x41, 0x00, 0x41]);
        sleb_i32(3260, &mut b_disp);
        b_disp.extend_from_slice(&[0x10, 0x06, 0x41, 52, 0x47, 0x04, 0x40, 0x00, 0x0b]); // if errno != 52 -> trap

        // 6. fd_write(1, iovec@3100, 1, 3270) == 0 (stdout works)
        b_disp.extend_from_slice(&[0x41, 0x01, 0x41]);
        sleb_i32(3100, &mut b_disp);
        b_disp.extend_from_slice(&[0x41, 0x01, 0x41]);
        sleb_i32(3270, &mut b_disp);
        b_disp.extend_from_slice(&[0x10, 0x00, 0x04, 0x40, 0x00, 0x0b]);
    }
    b_disp.extend_from_slice(&i64_const_bytes(ok_packed));
    b_disp.push(0x0b);
    leb_u32(b_disp.len() as u32, &mut code);
    code.extend_from_slice(&b_disp);
    section(10, &code, &mut wasm);

    let mut iovec = [0u8; 8];
    iovec[0..4].copy_from_slice(&3072u32.to_le_bytes());
    iovec[4..8].copy_from_slice(&(err_msg.len() as u32).to_le_bytes());

    let mut data = vec![4u8];
    for (offset, bytes) in [
        (1024u32, manifest.as_slice()),
        (2048u32, ok_resp.as_slice()),
        (3072u32, err_msg.as_slice()),
        (3100u32, iovec.as_slice()),
    ] {
        data.push(0x00);
        data.push(0x41);
        leb_u32(offset, &mut data);
        data.push(0x0b);
        leb_u32(bytes.len() as u32, &mut data);
        data.extend_from_slice(bytes);
    }
    section(11, &data, &mut wasm);
    wasm
}

#[test]
fn wasi_reactor_initialize_and_sandbox_capabilities() {
    let dir = tempfile::tempdir().expect("tempdir");
    let wasm_path = dir.path().join("wasi_probe.wasm");
    std::fs::write(&wasm_path, build_wasi_reactor_probe_wasm(false)).expect("write wasm");

    let rt = WasmRuntime::new(None).expect("runtime");
    let loaded = rt
        .load_module("wasi-probe", &wasm_path)
        .expect("load wasi reactor");
    assert!(loaded.uses_wasi);
    assert!(loaded.is_reactor);
    assert_eq!(loaded.manifest.slug, "wasi-probe");

    let mut bridge = MockBridge::new();
    let out = rt
        .dispatch(
            &loaded,
            "probe",
            json!({}),
            &ExtensionPermissions::default(),
            None,
            &mut bridge,
        )
        .expect("wasi capabilities + sandbox assertions inside guest must pass");
    assert_eq!(out.data, json!(true));
}

#[test]
fn wasi_proc_exit_traps_with_stderr_and_keeps_host_alive() {
    let dir = tempfile::tempdir().expect("tempdir");
    let wasm_path = dir.path().join("wasi_exit.wasm");
    std::fs::write(&wasm_path, build_wasi_reactor_probe_wasm(true)).expect("write wasm");

    let rt = WasmRuntime::new(None).expect("runtime");
    let loaded = rt
        .load_module("wasi-exit", &wasm_path)
        .expect("load wasi exit");

    let mut bridge = MockBridge::new();
    let err = rt
        .dispatch(
            &loaded,
            "crash",
            json!({}),
            &ExtensionPermissions::default(),
            None,
            &mut bridge,
        )
        .expect_err("proc_exit must trap guest store");
    assert!(
        err.contains("exit_code=42"),
        "expected exit_code=42 in error, got: {err}"
    );
    assert!(
        err.contains("boom from guest"),
        "expected captured stderr in error, got: {err}"
    );
}

#[test]
fn go_wasi_plugin_runs_hooks_filters_hostcalls_and_sandbox() {
    // Unoptimized debug Cranelift takes >60s to JIT-compile Go's ~4.5 MB WASI
    // runtime; always run in `--release`, or in debug with `WPRS_RUN_GO_WASM_TEST=1`.
    if cfg!(debug_assertions) && std::env::var_os("WPRS_RUN_GO_WASM_TEST").is_none() {
        return;
    }
    // Skip cleanly on environments without Go 1.24+ installed.
    let go_ok = std::process::Command::new("go")
        .arg("version")
        .output()
        .is_ok_and(|o| o.status.success());
    if !go_ok {
        return;
    }

    let sdk_go = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../sdk/go")
        .canonicalize()
        .expect("resolve sdk/go");

    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        dir.path().join("go.mod"),
        format!(
            "module goplug\n\ngo 1.24\n\nrequire github.com/cullenwebber/wprs/sdk/go v0.0.0\n\nreplace github.com/cullenwebber/wprs/sdk/go => {}\n",
            sdk_go.display()
        ),
    )
    .expect("write go.mod");

    std::fs::write(
        dir.path().join("main.go"),
        r#"package main

import (
	"crypto/rand"
	"encoding/hex"
	"fmt"
	"os"
	"time"

	wprs "github.com/cullenwebber/wprs/sdk/go"
)

func init() {
	app := wprs.NewPlugin("go-polyglot", "Go Polyglot", "1.0.0")
	app.AddFilter("the_title", 10, func(req map[string]any) (any, error) {
		val, _ := req["value"].(string)
		return "[GO] " + val, nil
	})
	app.AddRestRoute("go-polyglot/v1", "/verify", []string{"GET"}, func(_ map[string]any) (any, error) {
		// 1. Cross-language filter + action host calls
		filtered, err := wprs.ApplyFilters("cross_lang_filter", "from_go")
		if err != nil {
			return nil, err
		}
		if err := wprs.DoAction("go_fired_event", "hello", 42); err != nil {
			return nil, err
		}
		// 2. Options round-trip (prefix-scoped to go_polyglot_)
		if err := wprs.UpdateOption("go_polyglot_greeting", "gopher"); err != nil {
			return nil, err
		}
		opt, found, err := wprs.GetOption("go_polyglot_greeting")
		if err != nil || !found {
			return nil, fmt.Errorf("option read failed: found=%v err=%v", found, err)
		}
		// 3. WASI clock, CSPRNG, stdout
		now := time.Now().Unix()
		buf := make([]byte, 8)
		if _, err := rand.Read(buf); err != nil {
			return nil, err
		}
		fmt.Println("hello from go plugin stdout")
		// 4. Sandbox checks: FS must fail, env must be empty
		_, fsErr := os.ReadFile("/etc/passwd")
		envCount := len(os.Environ())

		return map[string]any{
			"filtered":   filtered,
			"option":     opt,
			"unix_now":   now,
			"rand_hex":   hex.EncodeToString(buf),
			"fs_blocked": fsErr != nil,
			"env_count":  envCount,
		}, nil
	})
	app.Export()
}

func main() {}
"#,
    )
    .expect("write main.go");

    let wasm_path = dir.path().join("plugin.wasm");
    let build = std::process::Command::new("go")
        .args(["build", "-buildmode=c-shared", "-o"])
        .arg(&wasm_path)
        .arg(".")
        .env("GOOS", "wasip1")
        .env("GOARCH", "wasm")
        .current_dir(dir.path())
        .output()
        .expect("run go build");
    assert!(
        build.status.success(),
        "go build failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );

    let rt = WasmRuntime::new(None).expect("runtime");
    let loaded = rt
        .load_module("go-polyglot", &wasm_path)
        .expect("load Go WASI plugin");
    assert!(loaded.uses_wasi);
    assert!(loaded.is_reactor);
    assert_eq!(loaded.manifest.slug, "go-polyglot");
    assert_eq!(loaded.manifest.filters.len(), 1);
    assert_eq!(loaded.manifest.rest_routes.len(), 1);

    let perms = ExtensionPermissions {
        max_memory_mb: Some(64),
        max_fuel: Some(50_000_000),
        ..Default::default()
    };
    let mut bridge = MockBridge::new();

    // 1. Run Go's `the_title` filter (first dispatch -> warm pool miss, runs `_initialize`)
    let title_handler = &loaded.manifest.filters[0].handler;
    let out = rt
        .dispatch(
            &loaded,
            title_handler,
            json!({ "hook": "the_title", "value": "World", "args": [] }),
            &perms,
            None,
            &mut bridge,
        )
        .expect("dispatch Go filter");
    assert_eq!(out.data, json!("[GO] World"));
    assert_eq!(loaded.warm_pool_stats(), (0, 1));
    assert_eq!(loaded.warm_pool_len(), 1);

    // 2. Run Go's REST handler (second dispatch -> warm pool HIT, skips `_initialize`!)
    let rest_handler = &loaded.manifest.rest_routes[0].handler;
    let verify = rt
        .dispatch(&loaded, rest_handler, json!({}), &perms, None, &mut bridge)
        .expect("dispatch Go REST handler");
    assert_eq!(loaded.warm_pool_stats(), (1, 1));
    assert_eq!(verify.data["filtered"], json!("from_go+filtered_by_rust"));
    assert_eq!(verify.data["option"], json!("gopher"));
    assert!(verify.data["unix_now"].as_i64().unwrap_or(0) > 1_700_000_000);
    assert_eq!(verify.data["rand_hex"].as_str().map(str::len), Some(16));
    assert_eq!(verify.data["fs_blocked"], json!(true));
    assert_eq!(verify.data["env_count"], json!(0));
    assert_eq!(
        bridge.actions_fired,
        vec![("go_fired_event".to_owned(), vec![json!("hello"), json!(42)])]
    );
}

// =========================================================================
// Warm Instance Pool & WebAssembly Component Model (WASI 0.2) Tests
// =========================================================================

fn build_stateful_reactor_wasm() -> Vec<u8> {
    use wasm_encoder::{
        CodeSection, ConstExpr, DataSection, ExportKind, ExportSection, Function, FunctionSection,
        GlobalSection, GlobalType, Instruction as I, MemorySection, MemoryType, Module,
        TypeSection, ValType,
    };

    // Memory layout:
    //  1024.. : manifest JSON
    //  2048.. : template response `{"ok":true,"data":0}` (byte at 2048+18 patched to `'0'+count`)
    //  8192.. : guest scratch buffer returned by `wprs_alloc`
    let manifest = br#"{"abi_version":1,"slug":"warm-pool","name":"Warm Pool","version":"1.0.0"}"#;
    let manifest_packed = pack_ptr_len(1024, manifest.len() as u32);
    let resp_tmpl = br#"{"ok":true,"data":0}"#;
    let resp_packed = pack_ptr_len(2048, resp_tmpl.len() as u32);

    let mut m = Module::new();

    let mut types = TypeSection::new();
    types.ty().function([], []); // 0: _initialize
    types.ty().function([ValType::I32], [ValType::I32]); // 1: wprs_alloc
    types.ty().function([], [ValType::I64]); // 2: wprs_manifest
    types
        .ty()
        .function([ValType::I32, ValType::I32], [ValType::I64]); // 3: wprs_dispatch
    m.section(&types);

    let mut funcs = FunctionSection::new();
    funcs.function(0); // 0: _initialize
    funcs.function(1); // 1: wprs_alloc
    funcs.function(2); // 2: wprs_manifest
    funcs.function(3); // 3: wprs_dispatch
    m.section(&funcs);

    let mut mems = MemorySection::new();
    mems.memory(MemoryType {
        minimum: 1,
        maximum: None,
        memory64: false,
        shared: false,
        page_size_log2: None,
    });
    m.section(&mems);

    let mut globals = GlobalSection::new();
    // Global 0: init_count (incremented in `_initialize`, must stay 1 on warm reuse)
    globals.global(
        GlobalType {
            val_type: ValType::I32,
            mutable: true,
            shared: false,
        },
        &ConstExpr::i32_const(0),
    );
    // Global 1: call_count (incremented on every `wprs_dispatch`)
    globals.global(
        GlobalType {
            val_type: ValType::I32,
            mutable: true,
            shared: false,
        },
        &ConstExpr::i32_const(0),
    );
    m.section(&globals);

    let mut exports = ExportSection::new();
    exports.export("memory", ExportKind::Memory, 0);
    exports.export("_initialize", ExportKind::Func, 0);
    exports.export("wprs_alloc", ExportKind::Func, 1);
    exports.export("wprs_manifest", ExportKind::Func, 2);
    exports.export("wprs_dispatch", ExportKind::Func, 3);
    m.section(&exports);

    let mut code = CodeSection::new();

    // fn _initialize(): global0 += 1
    let mut f0 = Function::new([]);
    f0.instruction(&I::GlobalGet(0))
        .instruction(&I::I32Const(1))
        .instruction(&I::I32Add)
        .instruction(&I::GlobalSet(0))
        .instruction(&I::End);
    code.function(&f0);

    // fn wprs_alloc(_len) -> 8192
    let mut f1 = Function::new([]);
    f1.instruction(&I::I32Const(8192)).instruction(&I::End);
    code.function(&f1);

    // fn wprs_manifest(): requires init_count == 1, returns manifest_packed
    let mut f2 = Function::new([]);
    f2.instruction(&I::GlobalGet(0))
        .instruction(&I::I32Const(1))
        .instruction(&I::I32Ne)
        .instruction(&I::If(wasm_encoder::BlockType::Empty))
        .instruction(&I::Unreachable)
        .instruction(&I::End)
        .instruction(&I::I64Const(manifest_packed as i64))
        .instruction(&I::End);
    code.function(&f2);

    // fn wprs_dispatch(ptr, len):
    //   if init_count != 1 -> unreachable
    //   if memory[ptr + 12] == b'!' (handler starts with "!") -> unreachable (simulate trap!)
    //   call_count += 1
    //   memory[2048 + 18] = b'0' + call_count
    //   return resp_packed
    let mut f3 = Function::new([]);
    f3.instruction(&I::GlobalGet(0))
        .instruction(&I::I32Const(1))
        .instruction(&I::I32Ne)
        .instruction(&I::If(wasm_encoder::BlockType::Empty))
        .instruction(&I::Unreachable)
        .instruction(&I::End)
        // Check `"handler":"!"` -> byte at ptr + 12 == b'!' (33)
        .instruction(&I::LocalGet(0))
        .instruction(&I::I32Load8U(wasm_encoder::MemArg {
            offset: 12,
            align: 0,
            target: wasm_encoder::MemArgTarget::Memory(0),
            ordering: None,
        }))
        .instruction(&I::I32Const(b'!' as i32))
        .instruction(&I::I32Eq)
        .instruction(&I::If(wasm_encoder::BlockType::Empty))
        .instruction(&I::Unreachable)
        .instruction(&I::End)
        // call_count += 1
        .instruction(&I::GlobalGet(1))
        .instruction(&I::I32Const(1))
        .instruction(&I::I32Add)
        .instruction(&I::GlobalSet(1))
        // Patch digit at 2048 + 18
        .instruction(&I::I32Const(2048 + 18))
        .instruction(&I::GlobalGet(1))
        .instruction(&I::I32Const(b'0' as i32))
        .instruction(&I::I32Add)
        .instruction(&I::I32Store8(wasm_encoder::MemArg {
            offset: 0,
            align: 0,
            target: wasm_encoder::MemArgTarget::Memory(0),
            ordering: None,
        }))
        .instruction(&I::I64Const(resp_packed as i64))
        .instruction(&I::End);
    code.function(&f3);
    m.section(&code);

    let mut data = DataSection::new();
    data.active(0, &ConstExpr::i32_const(1024), manifest.iter().copied());
    data.active(0, &ConstExpr::i32_const(2048), resp_tmpl.iter().copied());
    m.section(&data);

    m.finish()
}

#[test]
fn warm_instance_pool_reuses_reactor_and_evicts_on_trap() {
    let dir = tempfile::tempdir().expect("tempdir");
    let wasm_path = dir.path().join("warm_pool.wasm");
    std::fs::write(&wasm_path, build_stateful_reactor_wasm()).expect("write wasm");

    let rt = WasmRuntime::new(None).expect("runtime");
    let loaded = rt
        .load_module("warm-pool", &wasm_path)
        .expect("load module");
    assert!(loaded.is_reactor);
    assert_eq!(loaded.warm_pool_stats(), (0, 0));

    let perms = ExtensionPermissions::default();
    let mut bridge = MockBridge::new();

    // Call 1: cold miss -> instantiates + runs `_initialize` once -> count = 1
    let r1 = rt
        .dispatch(&loaded, "ping", json!({}), &perms, None, &mut bridge)
        .expect("call 1");
    assert_eq!(r1.data, json!(1));
    assert_eq!(loaded.warm_pool_stats(), (0, 1));
    assert_eq!(loaded.warm_pool_len(), 1);

    // Call 2 & 3: warm pool hits -> `_initialize` is NOT re-run; call_count increments 2 -> 3
    let r2 = rt
        .dispatch(&loaded, "ping", json!({}), &perms, None, &mut bridge)
        .expect("call 2");
    assert_eq!(r2.data, json!(2));
    let r3 = rt
        .dispatch(&loaded, "ping", json!({}), &perms, None, &mut bridge)
        .expect("call 3");
    assert_eq!(r3.data, json!(3));
    assert_eq!(loaded.warm_pool_stats(), (2, 1));
    assert_eq!(loaded.warm_pool_len(), 1);

    // Call 4: handler "!boom" traps -> poisoned instance MUST be evicted (pool len -> 0)
    let err = rt
        .dispatch(&loaded, "!boom", json!({}), &perms, None, &mut bridge)
        .expect_err("trapping handler must error");
    assert!(err.contains("trapped"), "got: {err}");
    assert_eq!(loaded.warm_pool_len(), 0);

    // Call 5: fresh clean instance created (miss #2) -> count restarts at 1
    let r5 = rt
        .dispatch(&loaded, "ping", json!({}), &perms, None, &mut bridge)
        .expect("call 5 after eviction");
    assert_eq!(r5.data, json!(1));
    assert_eq!(loaded.warm_pool_stats(), (3, 2));
    assert_eq!(loaded.warm_pool_len(), 1);
    let stats = loaded.dispatch_stats();
    assert_eq!((stats.calls, stats.errors), (5, 1));
    assert!(!stats.slowest.is_zero());
    assert!(stats.total >= stats.slowest);
}

fn build_component_model_plugin_wasm() -> Vec<u8> {
    use wasm_encoder::{
        CanonicalOption, CodeSection, ComponentBuilder, ComponentExportKind, ComponentTypeRef,
        ComponentValType, ConstExpr, DataSection, ExportKind, ExportSection, Function,
        FunctionSection, GlobalSection, GlobalType, ImportSection, InstanceType, Instruction as I,
        MemorySection, MemoryType, Module, ModuleArg, PrimitiveValType, TypeSection, ValType,
    };

    // Core module 0: memory + bump `cabi_realloc`
    let mut mem_mod = Module::new();
    {
        let mut types = TypeSection::new();
        // 0: cabi_realloc(old_ptr, old_size, align, new_size) -> ptr
        types.ty().function(
            [ValType::I32, ValType::I32, ValType::I32, ValType::I32],
            [ValType::I32],
        );
        mem_mod.section(&types);

        let mut funcs = FunctionSection::new();
        funcs.function(0);
        mem_mod.section(&funcs);

        let mut mems = MemorySection::new();
        mems.memory(MemoryType {
            minimum: 2,
            maximum: None,
            memory64: false,
            shared: false,
            page_size_log2: None,
        });
        mem_mod.section(&mems);

        let mut globals = GlobalSection::new();
        // Bump heap pointer starting at 16384
        globals.global(
            GlobalType {
                val_type: ValType::I32,
                mutable: true,
                shared: false,
            },
            &ConstExpr::i32_const(16384),
        );
        mem_mod.section(&globals);

        let mut exports = ExportSection::new();
        exports.export("memory", ExportKind::Memory, 0);
        exports.export("cabi_realloc", ExportKind::Func, 0);
        mem_mod.section(&exports);

        let mut code = CodeSection::new();
        let mut f = Function::new([(1, ValType::I32)]); // local 4 = result ptr
        f.instruction(&I::GlobalGet(0))
            .instruction(&I::LocalTee(4))
            .instruction(&I::LocalGet(3))
            .instruction(&I::I32Add)
            // Keep 8-byte aligned
            .instruction(&I::I32Const(7))
            .instruction(&I::I32Add)
            .instruction(&I::I32Const(-8))
            .instruction(&I::I32And)
            .instruction(&I::GlobalSet(0))
            .instruction(&I::LocalGet(4))
            .instruction(&I::End);
        code.function(&f);
        mem_mod.section(&code);
    }

    // Core module 1: imports memory + lowered `host_call`, exports `manifest` + `dispatch`
    let manifest_json = br#"{"abi_version":1,"slug":"comp-demo","name":"Component Demo","version":"1.0.0","filters":[{"hook":"the_title","priority":10,"handler":"filter_title"}]}"#;
    let action_call_json =
        br#"{"op":"do_action","hook":"component_event","args":["from_wasi_p2"]}"#;
    let filter_call_json =
        br#"{"op":"apply_filters","hook":"cross_lang_filter","value":"from_component","args":[]}"#;

    let mut main_mod = Module::new();
    {
        let mut types = TypeSection::new();
        // 0: lowered host-call(req_ptr, req_len, retptr) -> ()
        types
            .ty()
            .function([ValType::I32, ValType::I32, ValType::I32], []);
        // 1: manifest() -> retptr (i32)
        types.ty().function([], [ValType::I32]);
        // 2: dispatch(req_ptr, req_len) -> retptr (i32)
        types
            .ty()
            .function([ValType::I32, ValType::I32], [ValType::I32]);
        main_mod.section(&types);

        let mut imports = ImportSection::new();
        imports.import(
            "env",
            "memory",
            MemoryType {
                minimum: 2,
                maximum: None,
                memory64: false,
                shared: false,
                page_size_log2: None,
            },
        );
        imports.import("env", "host_call", wasm_encoder::EntityType::Function(0));
        main_mod.section(&imports);

        let mut funcs = FunctionSection::new();
        funcs.function(1); // func 1: manifest
        funcs.function(2); // func 2: dispatch
        main_mod.section(&funcs);

        let mut exports = ExportSection::new();
        exports.export("manifest", ExportKind::Func, 1);
        exports.export("dispatch", ExportKind::Func, 2);
        main_mod.section(&exports);

        let mut code = CodeSection::new();

        // fn manifest() -> retptr (8192): stores (ptr=1024, len=manifest.len()) at 8192
        let mut f_man = Function::new([]);
        f_man
            .instruction(&I::I32Const(8192))
            .instruction(&I::I32Const(1024))
            .instruction(&I::I32Store(wasm_encoder::MemArg {
                offset: 0,
                align: 2,
                target: wasm_encoder::MemArgTarget::Memory(0),
                ordering: None,
            }))
            .instruction(&I::I32Const(8192))
            .instruction(&I::I32Const(manifest_json.len() as i32))
            .instruction(&I::I32Store(wasm_encoder::MemArg {
                offset: 4,
                align: 2,
                target: wasm_encoder::MemArgTarget::Memory(0),
                ordering: None,
            }))
            .instruction(&I::I32Const(8192))
            .instruction(&I::End);
        code.function(&f_man);

        // fn dispatch(_ptr, _len) -> retptr (8208):
        //   1. host_call(action_call_json@2048, len, retptr=8200)
        //   2. host_call(filter_call_json@3072, len, retptr=8208) -> writes valid DispatchResponse JSON (ptr, len) into 8208!
        //   3. return 8208
        let mut f_disp = Function::new([]);
        f_disp
            .instruction(&I::I32Const(2048))
            .instruction(&I::I32Const(action_call_json.len() as i32))
            .instruction(&I::I32Const(8200))
            .instruction(&I::Call(0))
            .instruction(&I::I32Const(3072))
            .instruction(&I::I32Const(filter_call_json.len() as i32))
            .instruction(&I::I32Const(8208))
            .instruction(&I::Call(0))
            .instruction(&I::I32Const(8208))
            .instruction(&I::End);
        code.function(&f_disp);
        main_mod.section(&code);

        let mut data = DataSection::new();
        data.active(
            0,
            &ConstExpr::i32_const(1024),
            manifest_json.iter().copied(),
        );
        data.active(
            0,
            &ConstExpr::i32_const(2048),
            action_call_json.iter().copied(),
        );
        data.active(
            0,
            &ConstExpr::i32_const(3072),
            filter_call_json.iter().copied(),
        );
        main_mod.section(&data);
    }

    // Wrap into a real WebAssembly Component (`\x00asm\x0d\x00\x01\x00`) matching `wit/wprs.wit`!
    let mut cb = ComponentBuilder::default();

    // 1. Define & import `wprs:extension/host@1.0.0` with `host-call: func(request-json: string) -> string`
    let mut host_iface = InstanceType::new();
    host_iface
        .ty()
        .function()
        .params([(
            "request-json",
            ComponentValType::Primitive(PrimitiveValType::String),
        )])
        .result(Some(ComponentValType::Primitive(PrimitiveValType::String)));
    host_iface.export("host-call", ComponentTypeRef::Func(0));
    let host_iface_ty = cb.type_instance(None, &host_iface);
    let host_inst = cb.import(
        "wprs:extension/host@1.0.0",
        ComponentTypeRef::Instance(host_iface_ty),
    );
    let host_call_comp_fn = cb.alias_export(host_inst, "host-call", ComponentExportKind::Func);

    // 2. Embed & instantiate core memory+realloc module
    let mem_mod_idx = cb.core_module(None, &mem_mod);
    let mem_inst = cb.core_instantiate(None, mem_mod_idx, std::iter::empty::<(&str, ModuleArg)>());
    let core_mem = cb.core_alias_export(None, mem_inst, "memory", ExportKind::Memory);
    let core_realloc = cb.core_alias_export(None, mem_inst, "cabi_realloc", ExportKind::Func);

    // 3. Lower `wprs:extension/host@1.0.0::host-call` into core ABI
    let lowered_host_call = cb.lower_func(
        None,
        host_call_comp_fn,
        [
            CanonicalOption::UTF8,
            CanonicalOption::Memory(core_mem),
            CanonicalOption::Realloc(core_realloc),
        ],
    );

    // 4. Create `env` core instance providing `memory` and `host_call`, instantiate main module
    let env_inst = cb.core_instantiate_exports(
        None,
        [
            ("memory", ExportKind::Memory, core_mem),
            ("host_call", ExportKind::Func, lowered_host_call),
        ],
    );
    let main_mod_idx = cb.core_module(None, &main_mod);
    let main_inst =
        cb.core_instantiate(None, main_mod_idx, [("env", ModuleArg::Instance(env_inst))]);
    let core_manifest = cb.core_alias_export(None, main_inst, "manifest", ExportKind::Func);
    let core_dispatch = cb.core_alias_export(None, main_inst, "dispatch", ExportKind::Func);

    // 5. Lift `manifest` & `dispatch` to Component Model functions and export them
    let (manifest_ty, mut man_enc) = cb.type_function(None);
    man_enc
        .params(std::iter::empty::<(&str, ComponentValType)>())
        .result(Some(ComponentValType::Primitive(PrimitiveValType::String)));
    let (dispatch_ty, mut disp_enc) = cb.type_function(None);
    disp_enc
        .params([(
            "request-json",
            ComponentValType::Primitive(PrimitiveValType::String),
        )])
        .result(Some(ComponentValType::Primitive(PrimitiveValType::String)));

    let lifted_manifest = cb.lift_func(
        None,
        core_manifest,
        manifest_ty,
        [CanonicalOption::UTF8, CanonicalOption::Memory(core_mem)],
    );
    let lifted_dispatch = cb.lift_func(
        None,
        core_dispatch,
        dispatch_ty,
        [
            CanonicalOption::UTF8,
            CanonicalOption::Memory(core_mem),
            CanonicalOption::Realloc(core_realloc),
        ],
    );
    cb.export("manifest", ComponentExportKind::Func, lifted_manifest, None);
    cb.export("dispatch", ComponentExportKind::Func, lifted_dispatch, None);

    cb.finish()
}

#[test]
fn component_model_wasi_p2_runs_manifest_dispatch_host_calls_and_warm_pool() {
    let bytes = build_component_model_plugin_wasm();
    assert!(
        crate::is_wasm_component(&bytes),
        "encoded bytes must be detected as a WebAssembly Component"
    );

    let dir = tempfile::tempdir().expect("tempdir");
    let aot_dir = dir.path().join("aot-cache");
    let comp_path = dir.path().join("plugin.wasm");
    std::fs::write(&comp_path, &bytes).expect("write component");

    let rt = WasmRuntime::new(Some(aot_dir.clone())).expect("runtime");
    let loaded = rt
        .load_module("comp-demo", &comp_path)
        .expect("load WASI 0.2 component");
    assert!(loaded.is_component);
    assert!(loaded.uses_wasi);
    assert_eq!(loaded.manifest.slug, "comp-demo");
    assert_eq!(loaded.manifest.filters.len(), 1);

    let perms = ExtensionPermissions::default();
    let mut bridge = MockBridge::new();

    // Call 1: cold miss -> invokes `do_action` + `apply_filters` via Component Model `host-call`
    let r1 = rt
        .dispatch(
            &loaded,
            "filter_title",
            json!({}),
            &perms,
            None,
            &mut bridge,
        )
        .expect("component dispatch #1");
    assert_eq!(r1.data, json!("from_component+filtered_by_rust"));
    assert_eq!(loaded.warm_pool_stats(), (0, 1));
    assert_eq!(loaded.warm_pool_len(), 1);
    assert_eq!(
        bridge.actions_fired,
        vec![("component_event".to_owned(), vec![json!("from_wasi_p2")])]
    );

    // Call 2: warm component pool HIT
    let r2 = rt
        .dispatch(
            &loaded,
            "filter_title",
            json!({}),
            &perms,
            None,
            &mut bridge,
        )
        .expect("component dispatch #2");
    assert_eq!(r2.data, json!("from_component+filtered_by_rust"));
    assert_eq!(loaded.warm_pool_stats(), (1, 1));
    assert_eq!(loaded.warm_pool_len(), 1);

    // Reload from signed AOT `-comp.cwasm` cache on disk
    rt.invalidate_cache();
    let aot_files: Vec<_> = std::fs::read_dir(&aot_dir)
        .expect("read aot dir")
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().ends_with("-comp.cwasm"))
        .collect();
    assert_eq!(aot_files.len(), 1, "expected signed -comp.cwasm AOT file");
    let reloaded = rt
        .load_module("comp-demo", &comp_path)
        .expect("reload component from AOT cache");
    assert!(reloaded.is_component);
    let r3 = rt
        .dispatch(
            &reloaded,
            "filter_title",
            json!({}),
            &perms,
            None,
            &mut bridge,
        )
        .expect("reloaded component dispatch");
    assert_eq!(r3.data, json!("from_component+filtered_by_rust"));
}

#[test]
fn polyglot_live_smoke_from_dir() {
    let Some(dir) = std::env::var_os("WPRS_POLYGLOT_DIR") else {
        return;
    };
    let root = std::path::PathBuf::from(dir);
    let rt = WasmRuntime::new(None).expect("runtime");
    let perms = ExtensionPermissions {
        max_memory_mb: Some(128),
        max_fuel: Some(250_000_000),
        ..Default::default()
    };

    let mut bridge = MockBridge::new();
    let mut chained = "Hello".to_owned();

    for lang in [
        "rust", "zig", "as", "c", "go", "js", "ts", "python", "php", "ruby", "lua",
    ] {
        let lang_dir = root.join(lang);
        let path = match lang {
            "php" => lang_dir.join("php-cgi-8.2.6-slim.wasm"),
            "ruby" => lang_dir.join("ruby-3.2.2-slim.wasm"),
            "lua" => lang_dir.join("lua.wasm"),
            _ => lang_dir.join("plugin.wasm"),
        };
        if !path.is_file() {
            println!("[SKIP] {lang}: {} not found", path.display());
            continue;
        }
        let size_kb = std::fs::metadata(&path)
            .map(|m| m.len() / 1024)
            .unwrap_or(0);
        let t_load = std::time::Instant::now();
        let load_res = match lang {
            "php" => rt.load_script_extension("php-demo", &path, &lang_dir, "plugin.php"),
            "ruby" => rt.load_script_extension("ruby-demo", &path, &lang_dir, "plugin.rb"),
            "lua" => rt.load_script_extension("lua-demo", &path, &lang_dir, "plugin.lua"),
            _ => rt.load_module(&format!("{lang}-demo"), &path),
        };
        match load_res {
            Ok(loaded) => {
                let load_ms = t_load.elapsed().as_secs_f64() * 1000.0;
                let handler = loaded
                    .manifest
                    .filters
                    .first()
                    .map(|f| f.handler.clone())
                    .unwrap_or_else(|| "filter_title".to_owned());

                let t_cold = std::time::Instant::now();
                let out1 = rt.dispatch(
                    &loaded,
                    &handler,
                    json!({ "hook": "the_title", "value": chained, "args": [] }),
                    &perms,
                    None,
                    &mut bridge,
                );
                let cold_ms = t_cold.elapsed().as_secs_f64() * 1000.0;

                match out1 {
                    Ok(o1) => {
                        let next_val = o1.data.as_str().unwrap_or("<non-str>").to_owned();
                        let t_warm = std::time::Instant::now();
                        let out2 = rt.dispatch(
                            &loaded,
                            &handler,
                            json!({ "hook": "the_title", "value": "WarmCheck", "args": [] }),
                            &perms,
                            None,
                            &mut bridge,
                        );
                        let warm_ms = t_warm.elapsed().as_secs_f64() * 1000.0;
                        let (hits, misses) = loaded.warm_pool_stats();
                        let kind = if loaded.is_component {
                            "Component(WASI 0.2)"
                        } else if loaded.is_script {
                            "WASI 0.1 script"
                        } else if loaded.is_reactor {
                            "WASI 0.1 reactor"
                        } else if loaded.uses_wasi {
                            "WASI 0.1"
                        } else {
                            "bare wasm32"
                        };
                        match out2 {
                            Ok(o2) => {
                                println!(
                                    "[OK]   {lang:<6} | {kind:<19} | {size_kb:>6} KB | load {load_ms:>7.1} ms | cold {cold_ms:>6.2} ms | warm {warm_ms:>5.2} ms | pool ({hits}h/{misses}m) | warm_out={}",
                                    o2.data
                                );
                                chained = next_val;
                            }
                            Err(e) => {
                                println!("[FAIL] {lang:<6} warm dispatch: {e}");
                            }
                        }
                    }
                    Err(e) => {
                        println!("[FAIL] {lang:<6} cold dispatch: {e}");
                    }
                }
            }
            Err(e) => {
                println!("[FAIL] {lang:<6} load_module: {e}");
            }
        }
    }
    println!("\nChained filter result:\n  {chained}");
    println!("Actions fired via host_call:\n  {:?}", bridge.actions_fired);
}

// =========================================================================
// Comprehensive Polyglot Edge-Case & Sandbox Tests (Core, Component, WASI Command, PHP)
// =========================================================================

fn build_env_abort_reactor_wasm() -> Vec<u8> {
    use wasm_encoder::{
        CodeSection, ConstExpr, DataSection, EntityType, ExportKind, ExportSection, Function,
        FunctionSection, ImportSection, Instruction as I, MemorySection, MemoryType, Module,
        TypeSection, ValType,
    };

    let manifest = br#"{"abi_version":1,"slug":"as-abort","name":"AS Abort","version":"1.0.0"}"#;
    let ok_resp = br#"{"ok":true,"data":"ok"}"#;
    let manifest_packed = pack_ptr_len(1024, manifest.len() as u32);
    let ok_packed = pack_ptr_len(2048, ok_resp.len() as u32);

    let mut m = Module::new();
    let mut types = TypeSection::new();
    // 0: env::abort(msg, file, line, col) -> ()
    types
        .ty()
        .function([ValType::I32, ValType::I32, ValType::I32, ValType::I32], []);
    types.ty().function([], []); // 1: _initialize
    types.ty().function([ValType::I32], [ValType::I32]); // 2: wprs_alloc
    types.ty().function([], [ValType::I64]); // 3: wprs_manifest
    types
        .ty()
        .function([ValType::I32, ValType::I32], [ValType::I64]); // 4: wprs_dispatch
    m.section(&types);

    let mut imports = ImportSection::new();
    imports.import("env", "abort", EntityType::Function(0));
    m.section(&imports);

    let mut funcs = FunctionSection::new();
    funcs.function(1); // func 1: _initialize
    funcs.function(2); // func 2: wprs_alloc
    funcs.function(3); // func 3: wprs_manifest
    funcs.function(4); // func 4: wprs_dispatch
    m.section(&funcs);

    let mut mems = MemorySection::new();
    mems.memory(MemoryType {
        minimum: 1,
        maximum: None,
        memory64: false,
        shared: false,
        page_size_log2: None,
    });
    m.section(&mems);

    let mut exports = ExportSection::new();
    exports.export("memory", ExportKind::Memory, 0);
    exports.export("_initialize", ExportKind::Func, 1);
    exports.export("wprs_alloc", ExportKind::Func, 2);
    exports.export("wprs_manifest", ExportKind::Func, 3);
    exports.export("wprs_dispatch", ExportKind::Func, 4);
    m.section(&exports);

    let mut code = CodeSection::new();
    let mut f_init = Function::new([]);
    f_init.instruction(&I::End);
    code.function(&f_init);

    let mut f_alloc = Function::new([]);
    f_alloc.instruction(&I::I32Const(8192)).instruction(&I::End);
    code.function(&f_alloc);

    let mut f_man = Function::new([]);
    f_man
        .instruction(&I::I64Const(manifest_packed as i64))
        .instruction(&I::End);
    code.function(&f_man);

    // If handler starts with '!' (byte at ptr+12 == b'!'), call env::abort(0, 0, 42, 7)
    let mut f_disp = Function::new([]);
    f_disp
        .instruction(&I::LocalGet(0))
        .instruction(&I::I32Load8U(wasm_encoder::MemArg {
            offset: 12,
            align: 0,
            target: wasm_encoder::MemArgTarget::Memory(0),
            ordering: None,
        }))
        .instruction(&I::I32Const(b'!' as i32))
        .instruction(&I::I32Eq)
        .instruction(&I::If(wasm_encoder::BlockType::Empty))
        .instruction(&I::I32Const(0))
        .instruction(&I::I32Const(0))
        .instruction(&I::I32Const(42))
        .instruction(&I::I32Const(7))
        .instruction(&I::Call(0))
        .instruction(&I::End)
        .instruction(&I::I64Const(ok_packed as i64))
        .instruction(&I::End);
    code.function(&f_disp);
    m.section(&code);

    let mut data = DataSection::new();
    data.active(0, &ConstExpr::i32_const(1024), manifest.iter().copied());
    data.active(0, &ConstExpr::i32_const(2048), ok_resp.iter().copied());
    m.section(&data);
    m.finish()
}

#[test]
fn env_abort_traps_with_location_and_evicts_warm_instance() {
    let dir = tempfile::tempdir().expect("tempdir");
    let wasm_path = dir.path().join("as_abort.wasm");
    std::fs::write(&wasm_path, build_env_abort_reactor_wasm()).expect("write wasm");

    let rt = WasmRuntime::new(None).expect("runtime");
    let loaded = rt.load_module("as-abort", &wasm_path).expect("load module");
    let perms = ExtensionPermissions::default();
    let mut bridge = MockBridge::new();

    // Warm the pool
    let r1 = rt
        .dispatch(&loaded, "ok", json!({}), &perms, None, &mut bridge)
        .expect("call 1");
    assert_eq!(r1.data, json!("ok"));
    assert_eq!(loaded.warm_pool_len(), 1);

    // Trigger AssemblyScript env::abort(0, 0, 42, 7)
    let err = rt
        .dispatch(&loaded, "!abort", json!({}), &perms, None, &mut bridge)
        .expect_err("env::abort must trap");
    assert!(
        err.contains("guest env::abort at 42:7"),
        "expected abort location in error, got: {err}"
    );
    assert_eq!(
        loaded.warm_pool_len(),
        0,
        "poisoned warm instance must be evicted"
    );

    // Next call succeeds cleanly on a fresh instance
    let r2 = rt
        .dispatch(&loaded, "ok", json!({}), &perms, None, &mut bridge)
        .expect("call after abort recovery");
    assert_eq!(r2.data, json!("ok"));
    assert_eq!(loaded.warm_pool_len(), 1);
}

fn build_component_edge_case_wasm() -> Vec<u8> {
    use wasm_encoder::{
        BlockType, CanonicalOption, CodeSection, ComponentBuilder, ComponentExportKind,
        ComponentTypeRef, ComponentValType, ConstExpr, DataSection, ExportKind, ExportSection,
        Function, FunctionSection, GlobalSection, GlobalType, ImportSection, InstanceType,
        Instruction as I, MemorySection, MemoryType, Module, ModuleArg, PrimitiveValType,
        TypeSection, ValType,
    };

    // Core module 0: memory + bump cabi_realloc
    let mut mem_mod = Module::new();
    {
        let mut types = TypeSection::new();
        types.ty().function(
            [ValType::I32, ValType::I32, ValType::I32, ValType::I32],
            [ValType::I32],
        );
        mem_mod.section(&types);
        let mut funcs = FunctionSection::new();
        funcs.function(0);
        mem_mod.section(&funcs);
        let mut mems = MemorySection::new();
        mems.memory(MemoryType {
            minimum: 2,
            maximum: None,
            memory64: false,
            shared: false,
            page_size_log2: None,
        });
        mem_mod.section(&mems);
        let mut globals = GlobalSection::new();
        globals.global(
            GlobalType {
                val_type: ValType::I32,
                mutable: true,
                shared: false,
            },
            &ConstExpr::i32_const(16384),
        );
        mem_mod.section(&globals);
        let mut exports = ExportSection::new();
        exports.export("memory", ExportKind::Memory, 0);
        exports.export("cabi_realloc", ExportKind::Func, 0);
        mem_mod.section(&exports);
        let mut code = CodeSection::new();
        let mut f = Function::new([(1, ValType::I32)]);
        f.instruction(&I::GlobalGet(0))
            .instruction(&I::LocalTee(4))
            .instruction(&I::LocalGet(3))
            .instruction(&I::I32Add)
            .instruction(&I::I32Const(7))
            .instruction(&I::I32Add)
            .instruction(&I::I32Const(-8))
            .instruction(&I::I32And)
            .instruction(&I::GlobalSet(0))
            .instruction(&I::LocalGet(4))
            .instruction(&I::End);
        code.function(&f);
        mem_mod.section(&code);
    }

    let manifest_json =
        br#"{"abi_version":1,"slug":"comp-edge","name":"Comp Edge","version":"1.0.0"}"#;
    let ok_json = br#"{"ok":true,"data":"alive"}"#;
    let sql_call_json = br#"{"op":"db_query","sql":"SELECT 1","params":[]}"#;
    let bad_json = b"{not-valid-json";
    let deep_json = format!("{}{}", "[".repeat(140), "]".repeat(140));
    let deep_bytes = deep_json.as_bytes();

    let mut main_mod = Module::new();
    {
        let mut types = TypeSection::new();
        types
            .ty()
            .function([ValType::I32, ValType::I32, ValType::I32], []);
        types.ty().function([], [ValType::I32]);
        types
            .ty()
            .function([ValType::I32, ValType::I32], [ValType::I32]);
        main_mod.section(&types);

        let mut imports = ImportSection::new();
        imports.import(
            "env",
            "memory",
            MemoryType {
                minimum: 2,
                maximum: None,
                memory64: false,
                shared: false,
                page_size_log2: None,
            },
        );
        imports.import("env", "host_call", wasm_encoder::EntityType::Function(0));
        main_mod.section(&imports);

        let mut funcs = FunctionSection::new();
        funcs.function(1);
        funcs.function(2);
        main_mod.section(&funcs);

        let mut exports = ExportSection::new();
        exports.export("manifest", ExportKind::Func, 1);
        exports.export("dispatch", ExportKind::Func, 2);
        main_mod.section(&exports);

        let mem0 = |offset: u64| wasm_encoder::MemArg {
            offset,
            align: 2,
            target: wasm_encoder::MemArgTarget::Memory(0),
            ordering: None,
        };
        let mem0_u8 = |offset: u64| wasm_encoder::MemArg {
            offset,
            align: 0,
            target: wasm_encoder::MemArgTarget::Memory(0),
            ordering: None,
        };

        let mut code = CodeSection::new();
        // manifest() -> retptr 8192
        let mut f_man = Function::new([]);
        f_man
            .instruction(&I::I32Const(8192))
            .instruction(&I::I32Const(1024))
            .instruction(&I::I32Store(mem0(0)))
            .instruction(&I::I32Const(8192))
            .instruction(&I::I32Const(manifest_json.len() as i32))
            .instruction(&I::I32Store(mem0(4)))
            .instruction(&I::I32Const(8192))
            .instruction(&I::End);
        code.function(&f_man);

        // dispatch(ptr, len): inspects byte at ptr+12 (first char of handler name in `{"handler":"<c>...`)
        // 's' -> host_call(sql_call_json) and return its JSON directly as DispatchResponse
        // 'b' -> host_call(bad_json)
        // 'd' -> host_call(deep_json)
        // 't' -> unreachable (trap)
        // 'l' -> infinite loop (fuel exhaustion)
        // else -> return ok_json
        let mut f_disp = Function::new([(1, ValType::I32)]); // local 2 = tag byte
        f_disp
            .instruction(&I::LocalGet(0))
            .instruction(&I::I32Load8U(mem0_u8(12)))
            .instruction(&I::LocalSet(2))
            // 's' -> sql_call_json @ 2048
            .instruction(&I::LocalGet(2))
            .instruction(&I::I32Const(b's' as i32))
            .instruction(&I::I32Eq)
            .instruction(&I::If(BlockType::Empty))
            .instruction(&I::I32Const(2048))
            .instruction(&I::I32Const(sql_call_json.len() as i32))
            .instruction(&I::I32Const(8208))
            .instruction(&I::Call(0))
            .instruction(&I::I32Const(8208))
            .instruction(&I::Return)
            .instruction(&I::End)
            // 'b' -> bad_json @ 3072
            .instruction(&I::LocalGet(2))
            .instruction(&I::I32Const(b'b' as i32))
            .instruction(&I::I32Eq)
            .instruction(&I::If(BlockType::Empty))
            .instruction(&I::I32Const(3072))
            .instruction(&I::I32Const(bad_json.len() as i32))
            .instruction(&I::I32Const(8208))
            .instruction(&I::Call(0))
            .instruction(&I::I32Const(8208))
            .instruction(&I::Return)
            .instruction(&I::End)
            // 'd' -> deep_json @ 4096
            .instruction(&I::LocalGet(2))
            .instruction(&I::I32Const(b'd' as i32))
            .instruction(&I::I32Eq)
            .instruction(&I::If(BlockType::Empty))
            .instruction(&I::I32Const(4096))
            .instruction(&I::I32Const(deep_bytes.len() as i32))
            .instruction(&I::I32Const(8208))
            .instruction(&I::Call(0))
            .instruction(&I::I32Const(8208))
            .instruction(&I::Return)
            .instruction(&I::End)
            // 't' -> trap
            .instruction(&I::LocalGet(2))
            .instruction(&I::I32Const(b't' as i32))
            .instruction(&I::I32Eq)
            .instruction(&I::If(BlockType::Empty))
            .instruction(&I::Unreachable)
            .instruction(&I::End)
            // 'l' -> infinite loop
            .instruction(&I::LocalGet(2))
            .instruction(&I::I32Const(b'l' as i32))
            .instruction(&I::I32Eq)
            .instruction(&I::If(BlockType::Empty))
            .instruction(&I::Loop(BlockType::Empty))
            .instruction(&I::Br(0))
            .instruction(&I::End)
            .instruction(&I::End)
            // default -> ok_json @ 5120
            .instruction(&I::I32Const(8208))
            .instruction(&I::I32Const(5120))
            .instruction(&I::I32Store(mem0(0)))
            .instruction(&I::I32Const(8208))
            .instruction(&I::I32Const(ok_json.len() as i32))
            .instruction(&I::I32Store(mem0(4)))
            .instruction(&I::I32Const(8208))
            .instruction(&I::End);
        code.function(&f_disp);
        main_mod.section(&code);

        let mut data = DataSection::new();
        data.active(
            0,
            &ConstExpr::i32_const(1024),
            manifest_json.iter().copied(),
        );
        data.active(
            0,
            &ConstExpr::i32_const(2048),
            sql_call_json.iter().copied(),
        );
        data.active(0, &ConstExpr::i32_const(3072), bad_json.iter().copied());
        data.active(0, &ConstExpr::i32_const(4096), deep_bytes.iter().copied());
        data.active(0, &ConstExpr::i32_const(5120), ok_json.iter().copied());
        main_mod.section(&data);
    }

    let mut cb = ComponentBuilder::default();
    let mut host_iface = InstanceType::new();
    host_iface
        .ty()
        .function()
        .params([(
            "request-json",
            ComponentValType::Primitive(PrimitiveValType::String),
        )])
        .result(Some(ComponentValType::Primitive(PrimitiveValType::String)));
    host_iface.export("host-call", ComponentTypeRef::Func(0));
    let host_iface_ty = cb.type_instance(None, &host_iface);
    let host_inst = cb.import(
        "wprs:extension/host@1.0.0",
        ComponentTypeRef::Instance(host_iface_ty),
    );
    let host_call_comp_fn = cb.alias_export(host_inst, "host-call", ComponentExportKind::Func);

    let mem_mod_idx = cb.core_module(None, &mem_mod);
    let mem_inst = cb.core_instantiate(None, mem_mod_idx, std::iter::empty::<(&str, ModuleArg)>());
    let core_mem = cb.core_alias_export(None, mem_inst, "memory", ExportKind::Memory);
    let core_realloc = cb.core_alias_export(None, mem_inst, "cabi_realloc", ExportKind::Func);

    let lowered_host_call = cb.lower_func(
        None,
        host_call_comp_fn,
        [
            CanonicalOption::UTF8,
            CanonicalOption::Memory(core_mem),
            CanonicalOption::Realloc(core_realloc),
        ],
    );
    let env_inst = cb.core_instantiate_exports(
        None,
        [
            ("memory", ExportKind::Memory, core_mem),
            ("host_call", ExportKind::Func, lowered_host_call),
        ],
    );
    let main_mod_idx = cb.core_module(None, &main_mod);
    let main_inst =
        cb.core_instantiate(None, main_mod_idx, [("env", ModuleArg::Instance(env_inst))]);
    let core_manifest = cb.core_alias_export(None, main_inst, "manifest", ExportKind::Func);
    let core_dispatch = cb.core_alias_export(None, main_inst, "dispatch", ExportKind::Func);

    let (manifest_ty, mut man_enc) = cb.type_function(None);
    man_enc
        .params(std::iter::empty::<(&str, ComponentValType)>())
        .result(Some(ComponentValType::Primitive(PrimitiveValType::String)));
    let (dispatch_ty, mut disp_enc) = cb.type_function(None);
    disp_enc
        .params([(
            "request-json",
            ComponentValType::Primitive(PrimitiveValType::String),
        )])
        .result(Some(ComponentValType::Primitive(PrimitiveValType::String)));

    let lifted_manifest = cb.lift_func(
        None,
        core_manifest,
        manifest_ty,
        [CanonicalOption::UTF8, CanonicalOption::Memory(core_mem)],
    );
    let lifted_dispatch = cb.lift_func(
        None,
        core_dispatch,
        dispatch_ty,
        [
            CanonicalOption::UTF8,
            CanonicalOption::Memory(core_mem),
            CanonicalOption::Realloc(core_realloc),
        ],
    );
    cb.export("manifest", ComponentExportKind::Func, lifted_manifest, None);
    cb.export("dispatch", ComponentExportKind::Func, lifted_dispatch, None);
    cb.finish()
}

#[test]
fn component_model_edge_cases_permissions_json_trap_eviction_and_fuel() {
    let dir = tempfile::tempdir().expect("tempdir");
    let comp_path = dir.path().join("edge.wasm");
    std::fs::write(&comp_path, build_component_edge_case_wasm()).expect("write component");

    let rt = WasmRuntime::new(None).expect("runtime");
    let loaded = rt
        .load_module("comp-edge", &comp_path)
        .expect("load component");
    assert!(loaded.is_component);

    let restricted_perms = ExtensionPermissions {
        sql: false,
        max_fuel: Some(500_000),
        ..Default::default()
    };
    let mut bridge = MockBridge::new();

    // 1. Healthy call warms the component pool
    let ok = rt
        .dispatch(
            &loaded,
            "ok",
            json!({}),
            &restricted_perms,
            None,
            &mut bridge,
        )
        .expect("ok call");
    assert_eq!(ok.data, json!("alive"));
    assert_eq!(loaded.warm_pool_len(), 1);

    // 2. Unauthorized `db_query` is denied cleanly without poisoning the warm component
    let sql_err = rt
        .dispatch(
            &loaded,
            "sql",
            json!({}),
            &restricted_perms,
            None,
            &mut bridge,
        )
        .expect_err("unauthorized db_query must fail");
    assert!(
        sql_err.to_ascii_lowercase().contains("sql")
            || sql_err.to_ascii_lowercase().contains("permission"),
        "expected SQL permission error, got: {sql_err}"
    );
    assert_eq!(loaded.warm_pool_len(), 1);

    // 3. Malformed JSON in component `host-call` returns clean error
    let bad_err = rt
        .dispatch(
            &loaded,
            "badjson",
            json!({}),
            &restricted_perms,
            None,
            &mut bridge,
        )
        .expect_err("malformed host-call JSON must fail");
    assert!(
        bad_err.contains("invalid host_call payload"),
        "expected invalid payload error, got: {bad_err}"
    );

    // 4. Deeply nested JSON (>128) in component `host-call` is rejected cleanly
    let deep_err = rt
        .dispatch(
            &loaded,
            "deep",
            json!({}),
            &restricted_perms,
            None,
            &mut bridge,
        )
        .expect_err("deeply nested JSON must fail");
    assert!(
        deep_err.contains("JSON nesting depth"),
        "expected depth error, got: {deep_err}"
    );

    // 5. Trap inside component evicts poisoned warm instance; next call recovers
    let trap_err = rt
        .dispatch(
            &loaded,
            "trap",
            json!({}),
            &restricted_perms,
            None,
            &mut bridge,
        )
        .expect_err("trapping component must fail");
    assert!(trap_err.contains("trapped"), "got: {trap_err}");
    assert_eq!(loaded.warm_pool_len(), 0);
    let rec1 = rt
        .dispatch(
            &loaded,
            "ok",
            json!({}),
            &restricted_perms,
            None,
            &mut bridge,
        )
        .expect("recovery after component trap");
    assert_eq!(rec1.data, json!("alive"));
    assert_eq!(loaded.warm_pool_len(), 1);

    // 6. Infinite loop hits fuel limit, evicts warm instance, and next call recovers
    let fuel_err = rt
        .dispatch(
            &loaded,
            "loop",
            json!({}),
            &restricted_perms,
            None,
            &mut bridge,
        )
        .expect_err("infinite loop component must hit fuel limit");
    assert!(
        fuel_err.to_ascii_lowercase().contains("fuel") || fuel_err.contains("trapped"),
        "expected fuel trap error, got: {fuel_err}"
    );
    assert_eq!(loaded.warm_pool_len(), 0);
    let rec2 = rt
        .dispatch(
            &loaded,
            "ok",
            json!({}),
            &restricted_perms,
            None,
            &mut bridge,
        )
        .expect("recovery after component fuel exhaustion");
    assert_eq!(rec2.data, json!("alive"));
}

/// Build a synthetic WASI Preview 1 Command (`_start` only) binary exercising the
/// `/wprs/` virtual filesystem (`request`, `response`, `host_call`) and every
/// sandbox boundary (path traversal, read-only scripts, `EMFILE`, `ENOSYS`,
/// `proc_exit`, empty response, fuel exhaustion).
fn build_wasi_command_vfs_probe_wasm() -> Vec<u8> {
    use wasm_encoder::{
        BlockType, CodeSection, ConstExpr, DataSection, EntityType, ExportKind, ExportSection,
        Function, FunctionSection, ImportSection, Instruction as I, MemorySection, MemoryType,
        Module, TypeSection, ValType,
    };

    // Static strings in linear memory:
    let p_request = b"request"; // 1024
    let p_response = b"response"; // 1040
    let p_host_call = b"host_call"; // 1056
    let p_traversal = b"../etc/passwd"; // 1072
    let p_abs = b"/etc/passwd"; // 1096
    let p_nul = b"bad\0path"; // 1120
    let p_script = b"plugin.php"; // 1136
    let p_newdir = b"hacked"; // 1152
    let manifest_json =
        br#"{"abi_version":1,"slug":"vfs-probe","name":"VFS Probe","version":"1.0.0"}"#; // 1200
    let ok_json = br#"{"ok":true,"data":"vfs-ok"}"#; // 1400
    let hc_action = br#"{"op":"do_action","hook":"vfs_event","args":["from_vfs"]}"#; // 1500
    let hc_sql = br#"{"op":"db_query","sql":"SELECT 1","params":[]}"#; // 1600
    let stderr_msg = b"vfs fatal stderr"; // 1700
    let stdout_msg = b"vfs stdout trace"; // 1732
    // Scratch buffers:
    //  4096.. : read buffer for `/wprs/request` and `/wprs/host_call` response
    //  8192.. : iovec scratch (8 bytes)
    //  8208.. : nread/nwritten/fd_out scratch (16 bytes)

    let mut m = Module::new();
    let mut types = TypeSection::new();
    // 0: path_open(dirfd, dirflags, path, path_len, oflags, rights_base:i64, rights_inh:i64, fdflags, opened_fd_ptr) -> i32
    types.ty().function(
        [
            ValType::I32,
            ValType::I32,
            ValType::I32,
            ValType::I32,
            ValType::I32,
            ValType::I64,
            ValType::I64,
            ValType::I32,
            ValType::I32,
        ],
        [ValType::I32],
    );
    // 1: fd_read / fd_write(fd, iovs, iovs_len, n_ptr) -> i32
    types.ty().function(
        [ValType::I32, ValType::I32, ValType::I32, ValType::I32],
        [ValType::I32],
    );
    // 2: fd_close(fd) -> i32
    types.ty().function([ValType::I32], [ValType::I32]);
    // 3: path_create_directory / path_unlink_file(fd, path, path_len) -> i32
    types
        .ty()
        .function([ValType::I32, ValType::I32, ValType::I32], [ValType::I32]);
    // 4: sock_accept(fd, flags, ro_fd_ptr) -> i32
    types
        .ty()
        .function([ValType::I32, ValType::I32, ValType::I32], [ValType::I32]);
    // 5: proc_exit(code) -> ()
    types.ty().function([ValType::I32], []);
    // 6: _start() -> ()
    types.ty().function([], []);
    m.section(&types);

    // Import indices:
    // 0: path_open
    // 1: fd_read
    // 2: fd_write
    // 3: fd_close
    // 4: path_create_directory
    // 5: path_unlink_file
    // 6: sock_accept
    // 7: proc_exit
    let mut imports = ImportSection::new();
    imports.import(
        "wasi_snapshot_preview1",
        "path_open",
        EntityType::Function(0),
    );
    imports.import("wasi_snapshot_preview1", "fd_read", EntityType::Function(1));
    imports.import(
        "wasi_snapshot_preview1",
        "fd_write",
        EntityType::Function(1),
    );
    imports.import(
        "wasi_snapshot_preview1",
        "fd_close",
        EntityType::Function(2),
    );
    imports.import(
        "wasi_snapshot_preview1",
        "path_create_directory",
        EntityType::Function(3),
    );
    imports.import(
        "wasi_snapshot_preview1",
        "path_unlink_file",
        EntityType::Function(3),
    );
    imports.import(
        "wasi_snapshot_preview1",
        "sock_accept",
        EntityType::Function(4),
    );
    imports.import(
        "wasi_snapshot_preview1",
        "proc_exit",
        EntityType::Function(5),
    );
    m.section(&imports);

    let mut funcs = FunctionSection::new();
    funcs.function(6); // func 8: _start
    m.section(&funcs);

    let mut mems = MemorySection::new();
    mems.memory(MemoryType {
        minimum: 1,
        maximum: None,
        memory64: false,
        shared: false,
        page_size_log2: None,
    });
    m.section(&mems);

    let mut exports = ExportSection::new();
    exports.export("memory", ExportKind::Memory, 0);
    exports.export("_start", ExportKind::Func, 8);
    m.section(&exports);

    let mem0 = |offset: u64| wasm_encoder::MemArg {
        offset,
        align: 2,
        target: wasm_encoder::MemArgTarget::Memory(0),
        ordering: None,
    };
    let mem0_u8 = |offset: u64| wasm_encoder::MemArg {
        offset,
        align: 0,
        target: wasm_encoder::MemArgTarget::Memory(0),
        ordering: None,
    };

    // Helper closures to emit common WASI call sequences:
    let emit_open = |f: &mut Function, path_ptr: i32, path_len: i32, oflags: i32, fd_out: i32| {
        f.instruction(&I::I32Const(3)) // dirfd = /wprs
            .instruction(&I::I32Const(0))
            .instruction(&I::I32Const(path_ptr))
            .instruction(&I::I32Const(path_len))
            .instruction(&I::I32Const(oflags))
            .instruction(&I::I64Const(0))
            .instruction(&I::I64Const(0))
            .instruction(&I::I32Const(0))
            .instruction(&I::I32Const(fd_out))
            .instruction(&I::Call(0));
    };
    let emit_write_buf =
        |f: &mut Function, fd_local_or_const: Result<u32, i32>, buf: i32, len: i32| {
            f.instruction(&I::I32Const(8192))
                .instruction(&I::I32Const(buf))
                .instruction(&I::I32Store(mem0(0)))
                .instruction(&I::I32Const(8192))
                .instruction(&I::I32Const(len))
                .instruction(&I::I32Store(mem0(4)));
            match fd_local_or_const {
                Ok(local) => {
                    f.instruction(&I::LocalGet(local));
                }
                Err(c) => {
                    f.instruction(&I::I32Const(c));
                }
            }
            f.instruction(&I::I32Const(8192))
                .instruction(&I::I32Const(1))
                .instruction(&I::I32Const(8208))
                .instruction(&I::Call(2));
        };
    let assert_errno = |f: &mut Function, expected: i32| {
        f.instruction(&I::I32Const(expected))
            .instruction(&I::I32Ne)
            .instruction(&I::If(BlockType::Empty))
            .instruction(&I::Unreachable)
            .instruction(&I::End);
    };

    // Locals: 0=fd, 1=tag_byte, 2=loop_i, 3=first_fd, 4=nread
    let mut f = Function::new([(5, ValType::I32)]);

    // 1. Open `/wprs/request` and read into 4096..
    emit_open(&mut f, 1024, p_request.len() as i32, 0, 8212);
    assert_errno(&mut f, 0);
    f.instruction(&I::I32Const(8212))
        .instruction(&I::I32Load(mem0(0)))
        .instruction(&I::LocalSet(0))
        .instruction(&I::I32Const(8192))
        .instruction(&I::I32Const(4096))
        .instruction(&I::I32Store(mem0(0)))
        .instruction(&I::I32Const(8192))
        .instruction(&I::I32Const(2048))
        .instruction(&I::I32Store(mem0(4)))
        .instruction(&I::LocalGet(0))
        .instruction(&I::I32Const(8192))
        .instruction(&I::I32Const(1))
        .instruction(&I::I32Const(8208))
        .instruction(&I::Call(1));
    assert_errno(&mut f, 0);
    f.instruction(&I::LocalGet(0)).instruction(&I::Call(3));
    assert_errno(&mut f, 0);

    // Check if request is `{"mode":"manifest"}` -> byte at 4096+2 == b'm'
    f.instruction(&I::I32Const(4096))
        .instruction(&I::I32Load8U(mem0_u8(2)))
        .instruction(&I::I32Const(b'm' as i32))
        .instruction(&I::I32Eq)
        .instruction(&I::If(BlockType::Empty));
    emit_open(&mut f, 1040, p_response.len() as i32, 1, 8212);
    assert_errno(&mut f, 0);
    f.instruction(&I::I32Const(8212))
        .instruction(&I::I32Load(mem0(0)))
        .instruction(&I::LocalSet(0));
    emit_write_buf(&mut f, Ok(0), 1200, manifest_json.len() as i32);
    assert_errno(&mut f, 0);
    f.instruction(&I::LocalGet(0)).instruction(&I::Call(3));
    assert_errno(&mut f, 0);
    f.instruction(&I::I32Const(0))
        .instruction(&I::Call(7)) // proc_exit(0)
        .instruction(&I::End);

    // Otherwise request is `{"handler":"<tag>...","payload":...}` -> byte at 4096+12 is <tag>
    f.instruction(&I::I32Const(4096))
        .instruction(&I::I32Load8U(mem0_u8(12)))
        .instruction(&I::LocalSet(1));

    // Mode 's' (sandbox): verify path traversal, NUL, EROFS, ENOSYS, EMFILE!
    f.instruction(&I::LocalGet(1))
        .instruction(&I::I32Const(b's' as i32))
        .instruction(&I::I32Eq)
        .instruction(&I::If(BlockType::Empty));
    emit_open(&mut f, 1072, p_traversal.len() as i32, 0, 8212);
    assert_errno(&mut f, 2); // EACCES
    emit_open(&mut f, 1096, p_abs.len() as i32, 0, 8212);
    assert_errno(&mut f, 2); // EACCES
    emit_open(&mut f, 1120, p_nul.len() as i32, 0, 8212);
    assert_errno(&mut f, 2); // EACCES
    emit_open(&mut f, 1136, p_script.len() as i32, 1, 8212); // OFLAGS_CREAT on read-only script
    assert_errno(&mut f, 69); // EROFS
    // path_create_directory -> EROFS
    f.instruction(&I::I32Const(3))
        .instruction(&I::I32Const(1152))
        .instruction(&I::I32Const(p_newdir.len() as i32))
        .instruction(&I::Call(4));
    assert_errno(&mut f, 69);
    // path_unlink_file -> EROFS
    f.instruction(&I::I32Const(3))
        .instruction(&I::I32Const(1136))
        .instruction(&I::I32Const(p_script.len() as i32))
        .instruction(&I::Call(5));
    assert_errno(&mut f, 69);
    // sock_accept -> ENOSYS (52)
    f.instruction(&I::I32Const(3))
        .instruction(&I::I32Const(0))
        .instruction(&I::I32Const(8212))
        .instruction(&I::Call(6));
    assert_errno(&mut f, 52);
    // Open 32 FDs on `request` (fills MAX_OPEN_VFDS=32); remember first_fd
    f.instruction(&I::I32Const(0)).instruction(&I::LocalSet(2));
    f.instruction(&I::Loop(BlockType::Empty));
    emit_open(&mut f, 1024, p_request.len() as i32, 0, 8212);
    assert_errno(&mut f, 0);
    f.instruction(&I::LocalGet(2))
        .instruction(&I::I32Eqz)
        .instruction(&I::If(BlockType::Empty))
        .instruction(&I::I32Const(8212))
        .instruction(&I::I32Load(mem0(0)))
        .instruction(&I::LocalSet(3))
        .instruction(&I::End)
        .instruction(&I::LocalGet(2))
        .instruction(&I::I32Const(1))
        .instruction(&I::I32Add)
        .instruction(&I::LocalTee(2))
        .instruction(&I::I32Const(32))
        .instruction(&I::I32LtU)
        .instruction(&I::BrIf(0))
        .instruction(&I::End);
    // 33rd open MUST fail with EMFILE (34)
    emit_open(&mut f, 1024, p_request.len() as i32, 0, 8212);
    assert_errno(&mut f, 34);
    // Close first_fd -> now opening `/wprs/response` succeeds!
    f.instruction(&I::LocalGet(3)).instruction(&I::Call(3));
    assert_errno(&mut f, 0);
    emit_open(&mut f, 1040, p_response.len() as i32, 1, 8212);
    assert_errno(&mut f, 0);
    f.instruction(&I::I32Const(8212))
        .instruction(&I::I32Load(mem0(0)))
        .instruction(&I::LocalSet(0));
    emit_write_buf(&mut f, Ok(0), 1400, ok_json.len() as i32);
    assert_errno(&mut f, 0);
    f.instruction(&I::I32Const(0))
        .instruction(&I::Call(7))
        .instruction(&I::End);

    // Mode 'h' (host_call): fire `do_action("vfs_event", "from_vfs")` + denied `db_query` and forward SQL error as response
    f.instruction(&I::LocalGet(1))
        .instruction(&I::I32Const(b'h' as i32))
        .instruction(&I::I32Eq)
        .instruction(&I::If(BlockType::Empty));
    // Open `/wprs/host_call`
    emit_open(&mut f, 1056, p_host_call.len() as i32, 0, 8212);
    assert_errno(&mut f, 0);
    f.instruction(&I::I32Const(8212))
        .instruction(&I::I32Load(mem0(0)))
        .instruction(&I::LocalSet(0));
    // Call 1: do_action
    emit_write_buf(&mut f, Ok(0), 1500, hc_action.len() as i32);
    assert_errno(&mut f, 0);
    f.instruction(&I::I32Const(8192))
        .instruction(&I::I32Const(4096))
        .instruction(&I::I32Store(mem0(0)))
        .instruction(&I::I32Const(8192))
        .instruction(&I::I32Const(1024))
        .instruction(&I::I32Store(mem0(4)))
        .instruction(&I::LocalGet(0))
        .instruction(&I::I32Const(8192))
        .instruction(&I::I32Const(1))
        .instruction(&I::I32Const(8208))
        .instruction(&I::Call(1));
    assert_errno(&mut f, 0);
    // Call 2 on SAME handle: db_query (denied by permissions.sql = false)
    emit_write_buf(&mut f, Ok(0), 1600, hc_sql.len() as i32);
    assert_errno(&mut f, 0);
    f.instruction(&I::I32Const(8192))
        .instruction(&I::I32Const(4096))
        .instruction(&I::I32Store(mem0(0)))
        .instruction(&I::I32Const(8192))
        .instruction(&I::I32Const(1024))
        .instruction(&I::I32Store(mem0(4)))
        .instruction(&I::LocalGet(0))
        .instruction(&I::I32Const(8192))
        .instruction(&I::I32Const(1))
        .instruction(&I::I32Const(8208))
        .instruction(&I::Call(1));
    assert_errno(&mut f, 0);
    f.instruction(&I::I32Const(8208))
        .instruction(&I::I32Load(mem0(0)))
        .instruction(&I::LocalSet(4)); // nread
    f.instruction(&I::LocalGet(0)).instruction(&I::Call(3));
    assert_errno(&mut f, 0);
    // Write the host_call response JSON directly to `/wprs/response`
    emit_open(&mut f, 1040, p_response.len() as i32, 1, 8212);
    assert_errno(&mut f, 0);
    f.instruction(&I::I32Const(8212))
        .instruction(&I::I32Load(mem0(0)))
        .instruction(&I::LocalSet(0))
        .instruction(&I::I32Const(8192))
        .instruction(&I::I32Const(4096))
        .instruction(&I::I32Store(mem0(0)))
        .instruction(&I::I32Const(8192))
        .instruction(&I::LocalGet(4))
        .instruction(&I::I32Store(mem0(4)))
        .instruction(&I::LocalGet(0))
        .instruction(&I::I32Const(8192))
        .instruction(&I::I32Const(1))
        .instruction(&I::I32Const(8208))
        .instruction(&I::Call(2));
    assert_errno(&mut f, 0);
    f.instruction(&I::I32Const(0))
        .instruction(&I::Call(7))
        .instruction(&I::End);

    // Mode 'x' (exit non-zero): write stderr and call proc_exit(7)
    f.instruction(&I::LocalGet(1))
        .instruction(&I::I32Const(b'x' as i32))
        .instruction(&I::I32Eq)
        .instruction(&I::If(BlockType::Empty));
    emit_write_buf(&mut f, Err(2), 1700, stderr_msg.len() as i32);
    f.instruction(&I::Drop)
        .instruction(&I::I32Const(7))
        .instruction(&I::Call(7))
        .instruction(&I::End);

    // Mode 'e' (empty response): write stdout diagnostic and return cleanly without writing `/wprs/response`
    f.instruction(&I::LocalGet(1))
        .instruction(&I::I32Const(b'e' as i32))
        .instruction(&I::I32Eq)
        .instruction(&I::If(BlockType::Empty));
    emit_write_buf(&mut f, Err(1), 1732, stdout_msg.len() as i32);
    f.instruction(&I::Drop)
        .instruction(&I::Return)
        .instruction(&I::End);

    // Mode 'l' (infinite loop): burn fuel
    f.instruction(&I::LocalGet(1))
        .instruction(&I::I32Const(b'l' as i32))
        .instruction(&I::I32Eq)
        .instruction(&I::If(BlockType::Empty))
        .instruction(&I::Loop(BlockType::Empty))
        .instruction(&I::Br(0))
        .instruction(&I::End)
        .instruction(&I::End);

    f.instruction(&I::End);

    let mut code = CodeSection::new();
    code.function(&f);
    m.section(&code);

    let mut data = DataSection::new();
    for (off, bytes) in [
        (1024i32, p_request.as_slice()),
        (1040, p_response.as_slice()),
        (1056, p_host_call.as_slice()),
        (1072, p_traversal.as_slice()),
        (1096, p_abs.as_slice()),
        (1120, p_nul.as_slice()),
        (1136, p_script.as_slice()),
        (1152, p_newdir.as_slice()),
        (1200, manifest_json.as_slice()),
        (1400, ok_json.as_slice()),
        (1500, hc_action.as_slice()),
        (1600, hc_sql.as_slice()),
        (1700, stderr_msg.as_slice()),
        (1732, stdout_msg.as_slice()),
    ] {
        data.active(0, &ConstExpr::i32_const(off), bytes.iter().copied());
    }
    m.section(&data);
    m.finish()
}

#[test]
fn wasi_command_virtual_fs_sandbox_and_host_call_edge_cases() {
    let dir = tempfile::tempdir().expect("tempdir");
    let wasm_path = dir.path().join("vfs_probe.wasm");
    std::fs::write(&wasm_path, build_wasi_command_vfs_probe_wasm()).expect("write wasm");
    std::fs::write(dir.path().join("plugin.php"), b"<?php // ro").expect("write php");

    let rt = WasmRuntime::new(None).expect("runtime");
    let loaded = rt
        .load_php_extension("vfs-probe", &wasm_path, dir.path(), "plugin.php")
        .expect("load WASI command script module");
    assert!(loaded.is_script);
    assert!(loaded.uses_wasi);
    assert!(!loaded.is_component);
    assert_eq!(loaded.manifest.slug, "vfs-probe");

    // Second load hits in-RAM script cache (`Arc::ptr_eq`)
    let loaded_cached = rt
        .load_php_extension("vfs-probe", &wasm_path, dir.path(), "plugin.php")
        .expect("cached load");
    assert!(std::sync::Arc::ptr_eq(&loaded, &loaded_cached));

    // `invalidate_cache()` clears script cache
    rt.invalidate_cache();
    let loaded_rebuilt = rt
        .load_php_extension("vfs-probe", &wasm_path, dir.path(), "plugin.php")
        .expect("reloaded after invalidate");
    assert!(!std::sync::Arc::ptr_eq(&loaded, &loaded_rebuilt));

    let perms = ExtensionPermissions {
        sql: false,
        max_fuel: Some(500_000),
        ..Default::default()
    };
    let mut bridge = MockBridge::new();

    // 1. Sandbox assertions (traversal, NUL, EROFS, ENOSYS, EMFILE=32, proc_exit(0))
    let r_sandbox = rt
        .dispatch(&loaded, "sandbox", json!({}), &perms, None, &mut bridge)
        .expect("all VFS sandbox assertions inside guest must pass");
    assert_eq!(r_sandbox.data, json!("vfs-ok"));

    // 2. Virtual `/wprs/host_call` RPC: fires do_action AND enforces permissions.sql=false on same handle
    let sql_err = rt
        .dispatch(&loaded, "hostcall", json!({}), &perms, None, &mut bridge)
        .expect_err("denied db_query over /wprs/host_call must surface error");
    assert!(
        sql_err.to_ascii_lowercase().contains("sql")
            || sql_err.to_ascii_lowercase().contains("permission"),
        "expected SQL permission error, got: {sql_err}"
    );
    assert_eq!(
        bridge.actions_fired,
        vec![("vfs_event".to_owned(), vec![json!("from_vfs")])]
    );

    // 3. Non-zero proc_exit(7) fails with exit_code=7 and captured stderr
    let exit_err = rt
        .dispatch(&loaded, "xexit", json!({}), &perms, None, &mut bridge)
        .expect_err("proc_exit(7) must fail");
    assert!(exit_err.contains("exit_code=7"), "got: {exit_err}");
    assert!(exit_err.contains("vfs fatal stderr"), "got: {exit_err}");

    // 4. Empty `/wprs/response` fails cleanly with stdout diagnostic
    let empty_err = rt
        .dispatch(&loaded, "empty", json!({}), &perms, None, &mut bridge)
        .expect_err("empty /wprs/response must fail");
    assert!(
        empty_err.contains("wrote no /wprs/response"),
        "got: {empty_err}"
    );
    assert!(empty_err.contains("vfs stdout trace"), "got: {empty_err}");

    // 5. Infinite loop inside `_start` hits fuel limit cleanly
    let fuel_err = rt
        .dispatch(&loaded, "loop", json!({}), &perms, None, &mut bridge)
        .expect_err("infinite loop must hit fuel limit");
    assert!(
        fuel_err.to_ascii_lowercase().contains("fuel") || fuel_err.contains("trapped"),
        "got: {fuel_err}"
    );
}

#[test]
fn php_extension_loader_rejects_traversal_missing_entry_and_symlinks() {
    let dir = tempfile::tempdir().expect("tempdir");
    let wasm_path = dir.path().join("vfs_probe.wasm");
    std::fs::write(&wasm_path, build_wasi_command_vfs_probe_wasm()).expect("write wasm");

    let rt = WasmRuntime::new(None).expect("runtime");

    assert!(
        rt.load_php_extension("bad", &wasm_path, dir.path(), "../etc/passwd")
            .is_err()
    );
    assert!(
        rt.load_php_extension("bad", &wasm_path, dir.path(), "/etc/passwd")
            .is_err()
    );
    assert!(
        rt.load_php_extension("bad", &wasm_path, dir.path(), "missing.php")
            .is_err()
    );

    #[cfg(unix)]
    {
        let outside = tempfile::tempdir().expect("outside");
        let secret = outside.path().join("secret.php");
        std::fs::write(&secret, b"<?php echo 'secret';").expect("write secret");
        let link = dir.path().join("evil.php");
        std::os::unix::fs::symlink(&secret, &link).expect("symlink");
        let err = rt
            .load_php_extension("bad", &wasm_path, dir.path(), "evil.php")
            .expect_err("symlink entry must be rejected");
        assert!(err.contains("symlink"), "got: {err}");
    }
}

#[test]
fn wordpress_classic_theme_renders_real_php_parts() {
    let Some(runtime) = std::env::var_os("WPRS_PHP_WASM") else {
        return;
    };
    let rt = WasmRuntime::new(None).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let sdk = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdk/php");
    let original = dir.path().join("original");
    std::fs::create_dir_all(original.join("parts")).unwrap();
    for file in [
        "wp-compat.php",
        "wp-compat-rest.php",
        "wp-compat-posts.php",
        "wprs.php",
    ] {
        std::fs::copy(sdk.join(file), dir.path().join(file)).unwrap();
    }
    for file in [
        "functions.php",
        "index.php",
        "single.php",
        "header.php",
        "footer.php",
        "parts/content-post.php",
    ] {
        std::fs::copy(
            sdk.join("tests/fixtures/hello-theme").join(file),
            original.join(file),
        )
        .unwrap();
    }
    std::fs::write(
        dir.path().join("theme.php"),
        r#"<?php
        define('WPRS_HOOKS_SLUG', 'hello-theme');
        define('WPRS_THEME_TEMPLATES', ['index','single']);
        require __DIR__ . '/wp-compat.php';
        WprsCompat::begin('theme', __DIR__ . '/original/functions.php');
        require __DIR__ . '/original/functions.php';
        WprsCompat::run();"#,
    )
    .unwrap();
    let loaded = rt
        .load_php_extension(
            "hello-theme",
            std::path::Path::new(&runtime),
            dir.path(),
            "theme.php",
        )
        .unwrap();
    let handler = &loaded
        .manifest
        .template_renderers
        .iter()
        .find(|renderer| renderer.template == "single")
        .unwrap()
        .handler;
    let permissions = ExtensionPermissions {
        max_memory_mb: Some(64),
        max_fuel: Some(150_000_000),
        ..Default::default()
    };
    let payload = json!({"template":"single", "context":{"site":{"name":"Sample", "url":"https://example.test", "description":"A site"},"post":{"id":7,"post_type":"post","title":"First","content":"Body","date":"2026-03-04 05:06:07"}}});
    let output = rt
        .dispatch(
            &loaded,
            handler,
            payload,
            &permissions,
            None,
            &mut MockBridge::new(),
        )
        .unwrap();
    let html = output.data.as_str().unwrap();
    assert!(html.contains("<h1>First</h1>"), "{html}");
    assert!(html.contains("data-global=\"7\">Body"), "{html}");
}

#[test]
fn wordpress_hooks_run_in_php_wasm_without_leaking_request_state() {
    let Some(runtime) = std::env::var_os("WPRS_PHP_WASM") else {
        return;
    };
    let rt = WasmRuntime::new(None).unwrap();
    for kind in ["plugin", "theme"] {
        let dir = tempfile::tempdir().unwrap();
        for file in [
            "wp-compat.php",
            "wp-compat-rest.php",
            "wp-compat-posts.php",
            "wprs.php",
        ] {
            std::fs::copy(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../sdk/php")
                    .join(file),
                dir.path().join(file),
            )
            .unwrap();
        }
        std::fs::write(
            dir.path().join("hooks.php"),
            r#"<?php
            defined('ABSPATH') || exit;
            add_filter('the_title', function ($title, $id) {
                static $count = 0;
                return strtoupper($title) . ':' . $id . ':' . ++$count;
            }, 15, 2);"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("entry.php"),
            format!(
                r#"<?php
            define('WPRS_HOOKS_SLUG', 'sample');
            define('WPRS_THEME_TEMPLATES', []);
            require __DIR__ . '/wp-compat.php';
            WprsCompat::begin('{kind}', __DIR__ . '/hooks.php');
            require __DIR__ . '/hooks.php';
            WprsCompat::run();"#
            ),
        )
        .unwrap();
        let loaded = rt
            .load_php_extension(
                "sample",
                std::path::Path::new(&runtime),
                dir.path(),
                "entry.php",
            )
            .unwrap();
        assert_eq!(loaded.manifest.slug, "sample");
        assert_eq!(json!(loaded.manifest.kind), kind);
        assert_eq!(loaded.manifest.filters.len(), 1);
        let filter = &loaded.manifest.filters[0];
        assert_eq!(filter.priority, 15);
        let permissions = ExtensionPermissions {
            max_memory_mb: Some(64),
            max_fuel: Some(150_000_000),
            ..Default::default()
        };
        for id in [1, 2] {
            let output = rt
                .dispatch(
                    &loaded,
                    &filter.handler,
                    json!({"value":"Hello", "args":[id]}),
                    &permissions,
                    None,
                    &mut MockBridge::new(),
                )
                .unwrap();
            assert_eq!(output.data, format!("HELLO:{id}:1"));
        }
    }
}

#[test]
fn php_82_real_wasm_comprehensive_edge_cases() {
    let php_wasm = std::env::var_os("WPRS_PHP_WASM")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("WPRS_POLYGLOT_DIR")
                .map(|d| std::path::PathBuf::from(d).join("php/php-cgi-8.2.6-slim.wasm"))
        });
    let Some(php_wasm) = php_wasm.filter(|p| p.is_file()) else {
        return;
    };

    let sdk_php = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdk/php/wprs.php");
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::copy(&sdk_php, dir.path().join("wprs.php")).expect("copy sdk/php/wprs.php");
    std::fs::create_dir_all(dir.path().join("templates")).expect("mkdir templates");
    std::fs::write(
        dir.path().join("templates/single.php"),
        "<article data-engine=\"php-8.2\"><h1><?= WprsApp::e($post['title'] ?? '') ?></h1></article>",
    )
    .expect("write templates/single.php");

    std::fs::write(
        dir.path().join("plugin.php"),
        r#"<?php
declare(strict_types=1);
require_once __DIR__ . '/wprs.php';

$app = WprsApp::theme('php-edge', 'PHP Edge Theme', '1.0.0');

$app->addFilter('the_title', 10, function (array $req): string {
    // Stray stdout noise & PHP warning must never corrupt /wprs/response!
    echo "STRAY STDOUT NOISE\n";
    @trigger_error('harmless warning', E_USER_WARNING);
    WprsHost::doAction('php_edge_action', 'ok', 99);
    WprsHost::updateOption('php_edge_opt', 'saved-from-php');
    $opt = WprsHost::getOption('php_edge_opt');
    $filtered = (string) WprsHost::applyFilters('cross_lang_filter', (string) ($req['value'] ?? ''));
    return $filtered . '|opt=' . ($opt ?? 'null');
});

$app->addTemplateRenderer('single', function (array $req): string {
    $ctx = is_array($req['context'] ?? null) ? $req['context'] : [];
    return WprsApp::renderTemplate(__DIR__ . '/templates/single.php', $ctx);
});

$app->addRestRoute('php-edge/v1', '/sandbox', ['GET'], function (array $req): array {
    // Large (>16 KiB) multi-chunk RPC round-trip over /wprs/host_call
    $big = str_repeat('A', 20_000);
    $bigRes = (string) WprsHost::applyFilters('cross_lang_filter', $big);

    // Unauthorized SQL call must throw catchable RuntimeException
    $sqlDenied = false;
    try {
        WprsHost::dbQuery('SELECT 1');
    } catch (RuntimeException $e) {
        $sqlDenied = stripos($e->getMessage(), 'sql') !== false
            || stripos($e->getMessage(), 'permission') !== false;
    }

    return WprsApp::restJson(200, [
        'big_len' => strlen($bigRes),
        'big_suffix_ok' => str_ends_with($bigRes, '+filtered_by_rust'),
        'sql_denied' => $sqlDenied,
        'etc_passwd_blocked' => @file_get_contents('/etc/passwd') === false,
        'traversal_blocked' => @file_get_contents('/wprs/../etc/passwd') === false,
        'ro_write_blocked' => @file_put_contents('/wprs/plugin.php', 'pwned') === false,
        'mkdir_blocked' => @mkdir('/wprs/evil') === false,
        'unlink_blocked' => @unlink('/wprs/plugin.php') === false,
        'home_env_hidden' => getenv('HOME') === false,
        'path_env_hidden' => getenv('PATH') === false,
    ]);
});

$app->addRestRoute('php-edge/v1', '/throw', ['GET'], function (array $req): array {
    throw new RuntimeException('boom from php handler');
});

$app->addRestRoute('php-edge/v1', '/exit', ['GET'], function (array $req): array {
    exit(3);
});

$app->addRestRoute('php-edge/v1', '/loop', ['GET'], function (array $req): array {
    while (true) {
        $x = 1 + 1;
    }
});

$app->run();
"#,
    )
    .expect("write plugin.php");

    let rt = WasmRuntime::new(None).expect("runtime");
    let loaded = rt
        .load_php_extension("php-edge", &php_wasm, dir.path(), "plugin.php")
        .expect("load real PHP 8.2 extension");
    assert!(loaded.is_script);
    assert_eq!(loaded.manifest.slug, "php-edge");
    assert_eq!(loaded.manifest.filters.len(), 1);
    assert_eq!(loaded.manifest.template_renderers.len(), 1);
    assert_eq!(loaded.manifest.rest_routes.len(), 4);

    // Cache hit check
    let loaded2 = rt
        .load_php_extension("php-edge", &php_wasm, dir.path(), "plugin.php")
        .expect("cached load");
    assert!(std::sync::Arc::ptr_eq(&loaded, &loaded2));

    let perms = ExtensionPermissions {
        sql: false,
        max_memory_mb: Some(64),
        max_fuel: Some(150_000_000),
        ..Default::default()
    };
    let mut bridge = MockBridge::new();

    // 1. Filter + stray echo/warning isolation + do_action + apply_filters + options round-trip
    let filter_h = &loaded.manifest.filters[0].handler;
    let out = rt
        .dispatch(
            &loaded,
            filter_h,
            json!({ "hook": "the_title", "value": "HelloPHP", "args": [] }),
            &perms,
            None,
            &mut bridge,
        )
        .expect("PHP filter dispatch");
    assert_eq!(
        out.data,
        json!("HelloPHP+filtered_by_rust|opt=saved-from-php")
    );
    assert_eq!(
        bridge.actions_fired,
        vec![("php_edge_action".to_owned(), vec![json!("ok"), json!(99)])]
    );

    // 2. Pure PHP theme template renderer
    let render_h = &loaded.manifest.template_renderers[0].handler;
    let html_out = rt
        .dispatch(
            &loaded,
            render_h,
            json!({ "template": "single", "context": { "post": { "title": "PHP <Theme>" } } }),
            &perms,
            None,
            &mut bridge,
        )
        .expect("PHP template renderer");
    assert_eq!(
        html_out.data,
        json!("<article data-engine=\"php-8.2\"><h1>PHP &lt;Theme&gt;</h1></article>")
    );

    // 3. Sandbox, permission denial, and >20 KB multi-chunk host_call payload
    let sandbox_h = &loaded.manifest.rest_routes[0].handler;
    let sb = rt
        .dispatch(&loaded, sandbox_h, json!({}), &perms, None, &mut bridge)
        .expect("PHP sandbox route");
    let body = &sb.data["body"];
    assert_eq!(body["big_len"], json!(20_000 + "+filtered_by_rust".len()));
    assert_eq!(body["big_suffix_ok"], json!(true));
    assert_eq!(body["sql_denied"], json!(true));
    assert_eq!(body["etc_passwd_blocked"], json!(true));
    assert_eq!(body["traversal_blocked"], json!(true));
    assert_eq!(body["ro_write_blocked"], json!(true));
    assert_eq!(body["mkdir_blocked"], json!(true));
    assert_eq!(body["unlink_blocked"], json!(true));
    assert_eq!(body["home_env_hidden"], json!(true));
    assert_eq!(body["path_env_hidden"], json!(true));

    // 4. Uncaught PHP exception surfaces cleanly
    let throw_h = &loaded.manifest.rest_routes[1].handler;
    let throw_err = rt
        .dispatch(&loaded, throw_h, json!({}), &perms, None, &mut bridge)
        .expect_err("PHP exception must error");
    assert!(
        throw_err.contains("boom from php handler"),
        "expected PHP exception message, got: {throw_err}"
    );

    // 5. PHP exit(3) surfaces exit_code=3 cleanly
    let exit_h = &loaded.manifest.rest_routes[2].handler;
    let exit_err = rt
        .dispatch(&loaded, exit_h, json!({}), &perms, None, &mut bridge)
        .expect_err("PHP exit(3) must error");
    assert!(exit_err.contains("exit_code=3"), "got: {exit_err}");

    // 6. PHP infinite loop traps via fuel limit (use tight 5M fuel budget so it finishes in ms)
    let tight_perms = ExtensionPermissions {
        max_memory_mb: Some(64),
        max_fuel: Some(5_000_000),
        ..Default::default()
    };
    let loop_h = &loaded.manifest.rest_routes[3].handler;
    let loop_err = rt
        .dispatch(&loaded, loop_h, json!({}), &tight_perms, None, &mut bridge)
        .expect_err("PHP infinite loop must trap on fuel");
    assert!(
        loop_err.to_ascii_lowercase().contains("fuel") || loop_err.contains("trapped"),
        "expected fuel trap error, got: {loop_err}"
    );

    // 7. PHP syntax error surfaces clean parse diagnostic on load
    let bad_dir = tempfile::tempdir().expect("bad tempdir");
    std::fs::write(bad_dir.path().join("broken.php"), b"<?php function oops( {")
        .expect("write broken.php");
    let parse_err = rt
        .load_php_extension("php-broken", &php_wasm, bad_dir.path(), "broken.php")
        .expect_err("PHP syntax error must fail cleanly");
    assert!(
        parse_err.contains("Parse error")
            || parse_err.contains("syntax error")
            || parse_err.contains("exit_code")
            || parse_err.contains("empty /wprs/response"),
        "expected parse diagnostic, got: {parse_err}"
    );
}

#[test]
fn script_extension_loader_supports_ruby_and_lua_and_rejects_unknown_ext() {
    let dir = tempfile::tempdir().expect("tempdir");
    let wasm_path = dir.path().join("vfs_probe.wasm");
    std::fs::write(&wasm_path, build_wasi_command_vfs_probe_wasm()).expect("write wasm");
    std::fs::write(dir.path().join("plugin.rb"), b"# ruby").expect("write rb");
    std::fs::write(dir.path().join("plugin.lua"), b"-- lua").expect("write lua");
    std::fs::write(dir.path().join("plugin.txt"), b"nope").expect("write txt");

    let rt = WasmRuntime::new(None).expect("runtime");
    let rb = rt
        .load_script_extension("rb-probe", &wasm_path, dir.path(), "plugin.rb")
        .expect("load .rb script extension");
    assert!(rb.is_script);
    let lua = rt
        .load_script_extension("lua-probe", &wasm_path, dir.path(), "plugin.lua")
        .expect("load .lua script extension");
    assert!(lua.is_script);

    let err = rt
        .load_script_extension("bad-ext", &wasm_path, dir.path(), "plugin.txt")
        .expect_err("unsupported script extension must fail");
    assert!(err.contains("unsupported script entry"), "got: {err}");
}

#[test]
fn ruby_32_real_wasm_comprehensive_edge_cases() {
    let ruby_wasm = std::env::var_os("WPRS_RUBY_WASM")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("WPRS_POLYGLOT_DIR")
                .map(|d| std::path::PathBuf::from(d).join("ruby/ruby-3.2.2-slim.wasm"))
        });
    let Some(ruby_wasm) = ruby_wasm.filter(|p| p.is_file()) else {
        return;
    };

    let sdk_rb = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdk/ruby/wprs.rb");
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::copy(&sdk_rb, dir.path().join("wprs.rb")).expect("copy sdk/ruby/wprs.rb");

    std::fs::write(
        dir.path().join("plugin.rb"),
        r##"# frozen_string_literal: true
require 'wprs'

app = Wprs::App.theme('ruby-edge', 'Ruby Edge Theme', '1.0.0')

app.add_filter('the_title', 10) do |req|
  puts 'STRAY RUBY STDOUT NOISE'
  warn 'harmless ruby warning'
  Wprs::Host.do_action('ruby_edge_action', 'ok', 77)
  Wprs::Host.update_option('ruby_edge_opt', 'saved-from-ruby')
  opt = Wprs::Host.get_option('ruby_edge_opt')
  filtered = Wprs::Host.apply_filters('cross_lang_filter', req['value'].to_s).to_s
  "#{filtered}|opt=#{opt}"
end

app.add_template_renderer('single') do |req|
  h = Wprs::Html
  ctx = req['context'].is_a?(Hash) ? req['context'] : {}
  post = ctx['post'].is_a?(Hash) ? ctx['post'] : {}
  h.article(data_engine: 'ruby-3.2') { h.h1(post['title']) }.to_s
end

app.add_rest_route('ruby-edge/v1', '/sandbox', ['GET']) do |_req|
  big = 'R' * 20_000
  big_res = Wprs::Host.apply_filters('cross_lang_filter', big).to_s

  sql_denied = begin
    Wprs::Host.db_query('SELECT 1')
    false
  rescue StandardError => e
    e.message.downcase.include?('sql') || e.message.downcase.include?('permission')
  end

  etc_blocked = begin; File.read('/etc/passwd'); false; rescue StandardError; true; end
  trav_blocked = begin; File.read('/wprs/../etc/passwd'); false; rescue StandardError; true; end
  write_blocked = begin; File.write('/wprs/plugin.rb', 'pwned'); false; rescue StandardError; true; end
  mkdir_blocked = begin; Dir.mkdir('/wprs/evil'); false; rescue StandardError; true; end
  unlink_blocked = begin; File.delete('/wprs/plugin.rb'); false; rescue StandardError; true; end

  Wprs::App.rest_json(200, {
    'big_len' => big_res.length,
    'big_suffix_ok' => big_res.end_with?('+filtered_by_rust'),
    'sql_denied' => sql_denied,
    'etc_passwd_blocked' => etc_blocked,
    'traversal_blocked' => trav_blocked,
    'ro_write_blocked' => write_blocked,
    'mkdir_blocked' => mkdir_blocked,
    'unlink_blocked' => unlink_blocked,
    'home_env_hidden' => ENV['HOME'].nil?,
    'path_env_hidden' => ENV['PATH'].nil?
  })
end

app.add_rest_route('ruby-edge/v1', '/throw', ['GET']) do |_req|
  raise 'boom from ruby handler'
end

app.add_rest_route('ruby-edge/v1', '/exit', ['GET']) do |_req|
  exit(4)
end

app.add_rest_route('ruby-edge/v1', '/loop', ['GET']) do |_req|
  x = 0
  x += 1 while true
end

app.run
"##,
    )
    .expect("write plugin.rb");

    let rt = WasmRuntime::new(None).expect("runtime");
    let loaded = rt
        .load_script_extension("ruby-edge", &ruby_wasm, dir.path(), "plugin.rb")
        .expect("load real Ruby 3.2 extension");
    assert!(loaded.is_script);
    assert_eq!(loaded.manifest.slug, "ruby-edge");
    assert_eq!(loaded.manifest.filters.len(), 1);
    assert_eq!(loaded.manifest.template_renderers.len(), 1);
    assert_eq!(loaded.manifest.rest_routes.len(), 4);

    let perms = ExtensionPermissions {
        sql: false,
        max_memory_mb: Some(96),
        max_fuel: Some(250_000_000),
        ..Default::default()
    };
    let mut bridge = MockBridge::new();

    // 1. Filter + stray puts/warn isolation + hooks + options
    let filter_h = &loaded.manifest.filters[0].handler;
    let out = rt
        .dispatch(
            &loaded,
            filter_h,
            json!({ "hook": "the_title", "value": "HelloRuby", "args": [] }),
            &perms,
            None,
            &mut bridge,
        )
        .expect("Ruby filter dispatch");
    assert_eq!(
        out.data,
        json!("HelloRuby+filtered_by_rust|opt=saved-from-ruby")
    );
    assert_eq!(
        bridge.actions_fired,
        vec![("ruby_edge_action".to_owned(), vec![json!("ok"), json!(77)])]
    );

    // 2. Pure Ruby theme renderer
    let render_h = &loaded.manifest.template_renderers[0].handler;
    let html_out = rt
        .dispatch(
            &loaded,
            render_h,
            json!({ "template": "single", "context": { "post": { "title": "Ruby <Theme>" } } }),
            &perms,
            None,
            &mut bridge,
        )
        .expect("Ruby template renderer");
    assert_eq!(
        html_out.data,
        json!("<article data-engine=\"ruby-3.2\"><h1>Ruby &lt;Theme&gt;</h1></article>")
    );

    // 3. Sandbox, permission denial, >20 KB multi-chunk RPC
    let sandbox_h = &loaded.manifest.rest_routes[0].handler;
    let sb = rt
        .dispatch(&loaded, sandbox_h, json!({}), &perms, None, &mut bridge)
        .expect("Ruby sandbox route");
    let body = &sb.data["body"];
    assert_eq!(body["big_len"], json!(20_000 + "+filtered_by_rust".len()));
    assert_eq!(body["big_suffix_ok"], json!(true));
    assert_eq!(body["sql_denied"], json!(true));
    assert_eq!(body["etc_passwd_blocked"], json!(true));
    assert_eq!(body["traversal_blocked"], json!(true));
    assert_eq!(body["ro_write_blocked"], json!(true));
    assert_eq!(body["mkdir_blocked"], json!(true));
    assert_eq!(body["unlink_blocked"], json!(true));
    assert_eq!(body["home_env_hidden"], json!(true));
    assert_eq!(body["path_env_hidden"], json!(true));

    // 4. Raised Ruby exception surfaces cleanly
    let throw_err = rt
        .dispatch(
            &loaded,
            &loaded.manifest.rest_routes[1].handler,
            json!({}),
            &perms,
            None,
            &mut bridge,
        )
        .expect_err("Ruby raise must error");
    assert!(
        throw_err.contains("boom from ruby handler"),
        "got: {throw_err}"
    );

    // 5. exit(4) surfaces exit_code=4
    let exit_err = rt
        .dispatch(
            &loaded,
            &loaded.manifest.rest_routes[2].handler,
            json!({}),
            &perms,
            None,
            &mut bridge,
        )
        .expect_err("Ruby exit(4) must error");
    assert!(exit_err.contains("exit_code=4"), "got: {exit_err}");

    // 6. Infinite loop traps via fuel budget
    let tight_perms = ExtensionPermissions {
        max_memory_mb: Some(96),
        max_fuel: Some(10_000_000),
        ..Default::default()
    };
    let loop_err = rt
        .dispatch(
            &loaded,
            &loaded.manifest.rest_routes[3].handler,
            json!({}),
            &tight_perms,
            None,
            &mut bridge,
        )
        .expect_err("Ruby infinite loop must hit fuel limit");
    assert!(
        loop_err.to_ascii_lowercase().contains("fuel") || loop_err.contains("trapped"),
        "got: {loop_err}"
    );
}

#[test]
fn lua_54_real_wasm_comprehensive_edge_cases() {
    let lua_wasm = std::env::var_os("WPRS_LUA_WASM")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("WPRS_POLYGLOT_DIR")
                .map(|d| std::path::PathBuf::from(d).join("lua/lua.wasm"))
        });
    let Some(lua_wasm) = lua_wasm.filter(|p| p.is_file()) else {
        return;
    };

    let sdk_lua = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdk/lua/wprs.lua");
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::copy(&sdk_lua, dir.path().join("wprs.lua")).expect("copy sdk/lua/wprs.lua");

    std::fs::write(
        dir.path().join("plugin.lua"),
        r#"local wprs = require("wprs")

local app = wprs.App.theme("lua-edge", "Lua Edge Theme", "1.0.0")

app:add_filter("the_title", 10, function(req)
  print("STRAY LUA STDOUT NOISE")
  wprs.host.do_action("lua_edge_action", "ok", 55)
  wprs.host.update_option("lua_edge_opt", "saved-from-lua")
  local opt = wprs.host.get_option("lua_edge_opt")
  local filtered = tostring(wprs.host.apply_filters("cross_lang_filter", tostring(req.value or "")))
  return filtered .. "|opt=" .. tostring(opt)
end)

app:add_template_renderer("single", function(req)
  local h = wprs.html
  local ctx = type(req.context) == "table" and req.context or {}
  local post = type(ctx.post) == "table" and ctx.post or {}
  return h.article({ data_engine = "lua-5.4" }, h.h1(post.title))
end)

app:add_rest_route("lua-edge/v1", "/sandbox", { "GET" }, function(_req)
  local big = string.rep("L", 20000)
  local big_res = tostring(wprs.host.apply_filters("cross_lang_filter", big))

  local ok_sql, err_sql = pcall(function() wprs.host.db_query("SELECT 1") end)
  local sql_denied = (not ok_sql) and (
    tostring(err_sql):lower():find("sql", 1, true) ~= nil
    or tostring(err_sql):lower():find("permission", 1, true) ~= nil
  )

  local f_etc = io.open("/etc/passwd", "r")
  local f_trav = io.open("/wprs/../etc/passwd", "r")
  local f_wr = io.open("/wprs/plugin.lua", "w")
  local rm_ok = os.remove("/wprs/plugin.lua")
  local exec_ok = os.execute("echo pwned")

  return wprs.rest_json(200, {
    big_len = #big_res,
    big_suffix_ok = big_res:sub(-17) == "+filtered_by_rust",
    sql_denied = sql_denied,
    etc_passwd_blocked = f_etc == nil,
    traversal_blocked = f_trav == nil,
    ro_write_blocked = f_wr == nil,
    unlink_blocked = not rm_ok,
    exec_blocked = not exec_ok,
    home_env_hidden = os.getenv("HOME") == nil,
    path_env_hidden = os.getenv("PATH") == nil,
  })
end)

app:add_rest_route("lua-edge/v1", "/throw", { "GET" }, function(_req)
  error("boom from lua handler")
end)

app:add_rest_route("lua-edge/v1", "/exit", { "GET" }, function(_req)
  os.exit(5)
end)

app:add_rest_route("lua-edge/v1", "/loop", { "GET" }, function(_req)
  local x = 0
  while true do x = x + 1 end
end)

app:run()
"#,
    )
    .expect("write plugin.lua");

    let rt = WasmRuntime::new(None).expect("runtime");
    let loaded = rt
        .load_script_extension("lua-edge", &lua_wasm, dir.path(), "plugin.lua")
        .expect("load real Lua 5.4 extension");
    assert!(loaded.is_script);
    assert_eq!(loaded.manifest.slug, "lua-edge");
    assert_eq!(loaded.manifest.filters.len(), 1);
    assert_eq!(loaded.manifest.template_renderers.len(), 1);
    assert_eq!(loaded.manifest.rest_routes.len(), 4);

    let perms = ExtensionPermissions {
        sql: false,
        max_memory_mb: Some(32),
        max_fuel: Some(50_000_000),
        ..Default::default()
    };
    let mut bridge = MockBridge::new();

    // 1. Filter + stray print isolation + hooks + options
    let filter_h = &loaded.manifest.filters[0].handler;
    let out = rt
        .dispatch(
            &loaded,
            filter_h,
            json!({ "hook": "the_title", "value": "HelloLua", "args": [] }),
            &perms,
            None,
            &mut bridge,
        )
        .expect("Lua filter dispatch");
    assert_eq!(
        out.data,
        json!("HelloLua+filtered_by_rust|opt=saved-from-lua")
    );
    assert_eq!(
        bridge.actions_fired,
        vec![("lua_edge_action".to_owned(), vec![json!("ok"), json!(55)])]
    );

    // 2. Pure Lua theme renderer
    let render_h = &loaded.manifest.template_renderers[0].handler;
    let html_out = rt
        .dispatch(
            &loaded,
            render_h,
            json!({ "template": "single", "context": { "post": { "title": "Lua <Theme>" } } }),
            &perms,
            None,
            &mut bridge,
        )
        .expect("Lua template renderer");
    assert_eq!(
        html_out.data,
        json!("<article data-engine=\"lua-5.4\"><h1>Lua &lt;Theme&gt;</h1></article>")
    );

    // 3. Sandbox, permission denial, >20 KB multi-chunk RPC
    let sandbox_h = &loaded.manifest.rest_routes[0].handler;
    let sb = rt
        .dispatch(&loaded, sandbox_h, json!({}), &perms, None, &mut bridge)
        .expect("Lua sandbox route");
    let body = &sb.data["body"];
    assert_eq!(body["big_len"], json!(20_000 + "+filtered_by_rust".len()));
    assert_eq!(body["big_suffix_ok"], json!(true));
    assert_eq!(body["sql_denied"], json!(true));
    assert_eq!(body["etc_passwd_blocked"], json!(true));
    assert_eq!(body["traversal_blocked"], json!(true));
    assert_eq!(body["ro_write_blocked"], json!(true));
    assert_eq!(body["unlink_blocked"], json!(true));
    assert_eq!(body["exec_blocked"], json!(true));
    assert_eq!(body["home_env_hidden"], json!(true));
    assert_eq!(body["path_env_hidden"], json!(true));

    // 4. Lua error() surfaces cleanly
    let throw_err = rt
        .dispatch(
            &loaded,
            &loaded.manifest.rest_routes[1].handler,
            json!({}),
            &perms,
            None,
            &mut bridge,
        )
        .expect_err("Lua error() must error");
    assert!(
        throw_err.contains("boom from lua handler"),
        "got: {throw_err}"
    );

    // 5. os.exit(5) surfaces exit_code=5
    let exit_err = rt
        .dispatch(
            &loaded,
            &loaded.manifest.rest_routes[2].handler,
            json!({}),
            &perms,
            None,
            &mut bridge,
        )
        .expect_err("Lua os.exit(5) must error");
    assert!(exit_err.contains("exit_code=5"), "got: {exit_err}");

    // 6. Infinite loop traps via fuel budget
    let tight_perms = ExtensionPermissions {
        max_memory_mb: Some(32),
        max_fuel: Some(5_000_000),
        ..Default::default()
    };
    let loop_err = rt
        .dispatch(
            &loaded,
            &loaded.manifest.rest_routes[3].handler,
            json!({}),
            &tight_perms,
            None,
            &mut bridge,
        )
        .expect_err("Lua infinite loop must hit fuel limit");
    assert!(
        loop_err.to_ascii_lowercase().contains("fuel") || loop_err.contains("trapped"),
        "got: {loop_err}"
    );
}
