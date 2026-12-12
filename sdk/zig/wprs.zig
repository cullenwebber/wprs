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

fn jsonEscapedLen(s: []const u8) usize {
    var total: usize = 2; // opening and closing quotes
    for (s) |b| {
        total += switch (b) {
            '"', '\\', 0x08, 0x0c, '\n', '\r', '\t' => 2,
            0x00...0x07, 0x0b, 0x0e...0x1f => 6,
            else => 1,
        };
    }
    return total;
}

fn writeJsonEscaped(dst: []u8, pos: *usize, s: []const u8) void {
    const hex = "0123456789abcdef";
    dst[pos.*] = '"';
    pos.* += 1;
    for (s) |b| {
        switch (b) {
            '"' => {
                dst[pos.*] = '\\';
                dst[pos.* + 1] = '"';
                pos.* += 2;
            },
            '\\' => {
                dst[pos.*] = '\\';
                dst[pos.* + 1] = '\\';
                pos.* += 2;
            },
            0x08 => {
                dst[pos.*] = '\\';
                dst[pos.* + 1] = 'b';
                pos.* += 2;
            },
            0x0c => {
                dst[pos.*] = '\\';
                dst[pos.* + 1] = 'f';
                pos.* += 2;
            },
            '\n' => {
                dst[pos.*] = '\\';
                dst[pos.* + 1] = 'n';
                pos.* += 2;
            },
            '\r' => {
                dst[pos.*] = '\\';
                dst[pos.* + 1] = 'r';
                pos.* += 2;
            },
            '\t' => {
                dst[pos.*] = '\\';
                dst[pos.* + 1] = 't';
                pos.* += 2;
            },
            0x00...0x07, 0x0b, 0x0e...0x1f => {
                dst[pos.*] = '\\';
                dst[pos.* + 1] = 'u';
                dst[pos.* + 2] = '0';
                dst[pos.* + 3] = '0';
                dst[pos.* + 4] = hex[(b >> 4) & 0x0f];
                dst[pos.* + 5] = hex[b & 0x0f];
                pos.* += 6;
            },
            else => {
                dst[pos.*] = b;
                pos.* += 1;
            },
        }
    }
    dst[pos.*] = '"';
    pos.* += 1;
}

fn writeBytes(dst: []u8, pos: *usize, src: []const u8) void {
    @memcpy(dst[pos.* .. pos.* + src.len], src);
    pos.* += src.len;
}

/// Build the UTF-8 JSON request payload for `get_post_meta_batch`.
/// Pass an empty `keys` slice (`&.{}`) to fetch all metadata keys.
/// Caller owns the returned slice and must free it with `alloc`.
pub fn buildGetPostMetaBatchRequest(
    alloc: std.mem.Allocator,
    post_ids: []const i64,
    keys: []const []const u8,
) ![]u8 {
    const prefix = "{\"op\":\"get_post_meta_batch\",\"post_ids\":[";
    const middle = "],\"keys\":[";
    const suffix = "]}";

    var total: usize = prefix.len + middle.len + suffix.len;
    var num_buf: [32]u8 = undefined;
    for (post_ids, 0..) |id, idx| {
        if (idx > 0) total += 1;
        const formatted = std.fmt.bufPrint(&num_buf, "{d}", .{id}) catch unreachable;
        total += formatted.len;
    }
    for (keys, 0..) |key, idx| {
        if (idx > 0) total += 1;
        total += jsonEscapedLen(key);
    }

    const out = try alloc.alloc(u8, total);
    var pos: usize = 0;
    writeBytes(out, &pos, prefix);
    for (post_ids, 0..) |id, idx| {
        if (idx > 0) {
            out[pos] = ',';
            pos += 1;
        }
        const formatted = std.fmt.bufPrint(&num_buf, "{d}", .{id}) catch unreachable;
        writeBytes(out, &pos, formatted);
    }
    writeBytes(out, &pos, middle);
    for (keys, 0..) |key, idx| {
        if (idx > 0) {
            out[pos] = ',';
            pos += 1;
        }
        writeJsonEscaped(out, &pos, key);
    }
    writeBytes(out, &pos, suffix);
    return out;
}

/// Fetch post metadata for multiple post IDs in a single `wprs_v1::host_call`.
/// Pass an empty `keys` slice (`&.{}`) to fetch all metadata keys for the requested posts.
/// Caller owns the returned JSON response slice (`{"ok":true,"data":{...}}`).
pub fn getPostMetaBatch(post_ids: []const i64, keys: []const []const u8) ![]u8 {
    const req = try buildGetPostMetaBatchRequest(allocator, post_ids, keys);
    defer allocator.free(req);
    return hostCall(req);
}
