// WPRS Guest SDK for AssemblyScript (TypeScript -> WebAssembly).
//
// Build:
//   npx asc assembly/index.ts -O --outFile plugin.wasm

@external("wprs_v1", "host_call")
declare function rawHostCall(ptr: u32, len: u32): u64;

const pinned = new Map<u32, ArrayBuffer>();

export function wprs_alloc(len: u32): u32 {
  if (len == 0) return 0;
  const buf = new ArrayBuffer(len);
  const ptr = changetype<u32>(buf);
  pinned.set(ptr, buf);
  return ptr;
}

export function wprs_free(ptr: u32, _len: u32): void {
  pinned.delete(ptr);
}

export function packPtrLen(ptr: u32, len: u32): u64 {
  return (u64(ptr) << 32) | u64(len);
}

export function readUtf8(ptr: u32, len: u32): string {
  if (ptr == 0 || len == 0) return "";
  return String.UTF8.decodeUnsafe(ptr, len);
}

export function returnJson(json: string): u64 {
  const bytes = String.UTF8.encode(json);
  const len = u32(bytes.byteLength);
  if (len == 0) return 0;
  const ptr = wprs_alloc(len);
  memory.copy(ptr, changetype<usize>(bytes), len);
  return packPtrLen(ptr, len);
}

/**
 * Invoke any `wprs_v1::host_call` operation (e.g. `do_action`, `apply_filters`,
 * `get_option`, `update_option`, `db_query`, `get_post`, `get_post_meta_batch`, `render_view`).
 */
export function hostCall(jsonPayload: string): string {
  const bytes = String.UTF8.encode(jsonPayload);
  const packed = rawHostCall(changetype<u32>(bytes), u32(bytes.byteLength));
  if (packed == 0) return '{"ok":false,"error":"host_call failed"}';
  const respPtr = u32(packed >> 32);
  const respLen = u32(packed & 0xffffffff);
  const out = readUtf8(respPtr, respLen);
  wprs_free(respPtr, respLen);
  return out;
}

const HEX_DIGITS: string = "0123456789abcdef";

function escapeJsonString(value: string): string {
  let out = '"';
  for (let i: i32 = 0; i < value.length; i++) {
    const code: i32 = value.charCodeAt(i);
    if (code == 0x22) {
      out += '\\"';
    } else if (code == 0x5c) {
      out += "\\\\";
    } else if (code == 0x08) {
      out += "\\b";
    } else if (code == 0x0c) {
      out += "\\f";
    } else if (code == 0x0a) {
      out += "\\n";
    } else if (code == 0x0d) {
      out += "\\r";
    } else if (code == 0x09) {
      out += "\\t";
    } else if (code < 0x20) {
      out += "\\u00" + HEX_DIGITS.charAt((code >> 4) & 0xf) + HEX_DIGITS.charAt(code & 0xf);
    } else {
      out += value.charAt(i);
    }
  }
  out += '"';
  return out;
}

/**
 * Build the UTF-8 JSON request payload for `get_post_meta_batch`.
 * Pass an empty `keys` array to fetch all metadata keys for the requested posts.
 */
export function buildGetPostMetaBatchRequest(
  postIds: Array<i64>,
  keys: Array<string> = [],
): string {
  let out = '{"op":"get_post_meta_batch","post_ids":[';
  for (let i: i32 = 0; i < postIds.length; i++) {
    if (i > 0) out += ",";
    out += postIds[i].toString();
  }
  out += '],"keys":[';
  for (let i: i32 = 0; i < keys.length; i++) {
    if (i > 0) out += ",";
    out += escapeJsonString(keys[i]);
  }
  out += "]}";
  return out;
}

/**
 * Fetch post metadata for multiple post IDs in a single `wprs_v1::host_call`.
 * Pass an empty `keys` array to fetch all metadata keys for the requested posts.
 * Returns the raw JSON response envelope (`{"ok":true,"data":{...}}`).
 */
export function getPostMetaBatch(
  postIds: Array<i64>,
  keys: Array<string> = [],
): string {
  return hostCall(buildGetPostMetaBatchRequest(postIds, keys));
}
