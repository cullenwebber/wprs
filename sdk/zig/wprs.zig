//! WPRS Guest SDK for Zig (`wasm32-wasi` or `wasm32-freestanding`).
//!
//! Build:
//!   zig build-exe -target wasm32-wasi -O ReleaseSmall -fno-entry \
//!     --export=wprs_alloc --export=wprs_free --export=wprs_manifest --export=wprs_dispatch \
//!     -femit-bin=plugin.wasm src/main.zig

const std = @import("std");

extern "wprs_v1" fn host_call(ptr: u32, len: u32) u64;

const allocator = std.heap.wasm_allocator;

pub export fn wprs_alloc(len: u32) u32 {
    if (len == 0) return 0;
    const slice = allocator.alloc(u8, len) catch return 0;
    return @intCast(@intFromPtr(slice.ptr));
}

pub export fn wprs_free(ptr: u32, len: u32) void {
    if (ptr == 0 or len == 0) return;
    const p: [*]u8 = @ptrFromInt(ptr);
    allocator.free(p[0..len]);
}

pub fn packPtrLen(ptr: u32, len: u32) u64 {
    return (@as(u64, ptr) << 32) | @as(u64, len);
}

pub fn readSlice(ptr: u32, len: u32) []const u8 {
    if (ptr == 0 or len == 0) return &.{};
    const p: [*]const u8 = @ptrFromInt(ptr);
    return p[0..len];
}

pub fn returnSlice(bytes: []const u8) u64 {
    if (bytes.len == 0) return 0;
    const len: u32 = @intCast(bytes.len);
    const ptr = wprs_alloc(len);
    if (ptr == 0) return 0;
    const dst: [*]u8 = @ptrFromInt(ptr);
    @memcpy(dst[0..len], bytes);
    return packPtrLen(ptr, len);
}

/// Invoke `wprs_v1::host_call` with a UTF-8 JSON request (caller owns returned slice).
pub fn hostCall(json_req: []const u8) ![]u8 {
    const packed_resp = host_call(
        @intCast(@intFromPtr(json_req.ptr)),
        @intCast(json_req.len),
    );
    if (packed_resp == 0) return error.HostCallFailed;
    const resp_ptr: u32 = @intCast(packed_resp >> 32);
    const resp_len: u32 = @intCast(packed_resp & 0xffffffff);
    defer wprs_free(resp_ptr, resp_len);
    return allocator.dupe(u8, readSlice(resp_ptr, resp_len));
}
