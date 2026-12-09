pub fn first(values: []const u8) ?u8 {
    if (values.len == 0) return null;
    return values[0];
}
pub fn initial(values: []const u8) u8 { return first(values) orelse 0; }
