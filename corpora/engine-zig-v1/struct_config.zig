const Config = struct {
    root: []const u8,
    retries: u32 = 3,
    pub fn ready(self: Config) bool { return self.retries > 0; }
};
const default = Config{ .root = "." };
