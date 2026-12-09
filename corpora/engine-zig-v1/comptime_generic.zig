pub fn Buffer(comptime T: type, comptime size: usize) type {
    return struct {
        values: [size]T,
        pub fn slice(self: *@This()) []T { return &self.values; }
    };
}
