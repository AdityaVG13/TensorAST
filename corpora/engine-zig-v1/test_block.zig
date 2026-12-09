const std = @import("std");
test "buffer starts empty" {
    var values = [_]u8{ 0, 0, 0 };
    values[1] = 4;
    try std.testing.expectEqual(@as(u8, 4), values[1]);
}
