const std = @import("std");
pub fn copy(allocator: std.mem.Allocator, input: []const u8) ![]u8 {
    const result = try allocator.alloc(u8, input.len);
    errdefer allocator.free(result);
    @memcpy(result, input);
    return result;
}
