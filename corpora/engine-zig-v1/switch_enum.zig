const Mode = enum { read, write, append };
pub fn label(mode: Mode) []const u8 {
    return switch (mode) { .read => "read", .write => "write", .append => "append" };
}
