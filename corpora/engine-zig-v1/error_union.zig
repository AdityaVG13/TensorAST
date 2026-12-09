const ParseError = error{Empty, Invalid};
pub fn parseDigit(text: []const u8) ParseError!u8 {
    if (text.len == 0) return error.Empty;
    if (text[0] < '0' or text[0] > '9') return error.Invalid;
    return text[0] - '0';
}
