pub fn sum(values: []const i32) i64 {
    var total: i64 = 0;
    for (values, 0..) |value, index| {
        if (index % 2 == 0) total += value;
    }
    return total;
}
