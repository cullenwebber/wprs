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
 * `get_option`, `update_option`, `db_query`, `get_post`, `render_view`).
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
