const Event = union(enum) {
    open: []const u8,
    resize: struct { width: u32, height: u32 },
    close,
};
pub fn isClose(event: Event) bool { return event == .close; }
