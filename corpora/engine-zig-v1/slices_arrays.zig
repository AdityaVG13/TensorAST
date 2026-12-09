const primes = [_]u32{ 2, 3, 5, 7, 11 };
pub fn prefix(count: usize) []const u32 {
    const end = @min(count, primes.len);
    return primes[0..end];
}
