const std = @import("std");
const wprs = @import("../zig/wprs.zig");

test "multi_post_filtered_keys" {
    const req = try wprs.buildGetPostMetaBatchRequest(
        std.testing.allocator,
        &.{ 10, 20, 30 },
        &.{ "_price", "_sku" },
    );
    defer std.testing.allocator.free(req);
    try std.testing.expectEqualStrings(
        "{\"op\":\"get_post_meta_batch\",\"post_ids\":[10,20,30],\"keys\":[\"_price\",\"_sku\"]}",
        req,
    );
}

test "all_keys_empty_list" {
    const req = try wprs.buildGetPostMetaBatchRequest(
        std.testing.allocator,
        &.{ 10, 20 },
        &.{},
    );
    defer std.testing.allocator.free(req);
    try std.testing.expectEqualStrings(
        "{\"op\":\"get_post_meta_batch\",\"post_ids\":[10,20],\"keys\":[]}",
        req,
    );
}

test "empty_post_ids" {
    const req = try wprs.buildGetPostMetaBatchRequest(
        std.testing.allocator,
        &.{},
        &.{"_price"},
    );
    defer std.testing.allocator.free(req);
    try std.testing.expectEqualStrings(
        "{\"op\":\"get_post_meta_batch\",\"post_ids\":[],\"keys\":[\"_price\"]}",
        req,
    );
}

test "special_char_keys_escaping" {
    const req = try wprs.buildGetPostMetaBatchRequest(
        std.testing.allocator,
        &.{42},
        &.{
            "quote\"key",
            "back\\slash",
            "line\nbreak\ttab\rcr",
            "ctrl\x01\x1fchar",
            "unicode_café_🚀",
        },
    );
    defer std.testing.allocator.free(req);
    try std.testing.expectEqualStrings(
        "{\"op\":\"get_post_meta_batch\",\"post_ids\":[42],\"keys\":[" ++
            "\"quote\\\"key\"," ++
            "\"back\\\\slash\"," ++
            "\"line\\nbreak\\ttab\\rcr\"," ++
            "\"ctrl\\u0001\\u001fchar\"," ++
            "\"unicode_café_🚀\"" ++
            "]}",
        req,
    );
}

test "int64_bounds" {
    const req = try wprs.buildGetPostMetaBatchRequest(
        std.testing.allocator,
        &.{ std.math.minInt(i64), -1, 0, 1, std.math.maxInt(i64) },
        &.{"_edge"},
    );
    defer std.testing.allocator.free(req);
    try std.testing.expectEqualStrings(
        "{\"op\":\"get_post_meta_batch\",\"post_ids\":[-9223372036854775808,-1,0,1,9223372036854775807],\"keys\":[\"_edge\"]}",
        req,
    );
}
