pub fn bounded(value: i32) i32 {
    const result = blk: {
        if (value < 0) break :blk 0;
        if (value > 100) break :blk 100;
        break :blk value;
    };
    return result;
}
