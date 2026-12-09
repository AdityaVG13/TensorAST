const std = @import("std");
pub fn logFile(path: []const u8) void {
    const file = std.fs.cwd().openFile(path, .{}) catch |err| {
        std.debug.print("open failed: {s}", .{@errorName(err)});
        return;
    };
    defer file.close();
}
