const Header = packed struct {
    active: bool,
    mode: u3,
    reserved: u4 = 0,
};
pub fn bits(header: Header) u8 { return @bitCast(header); }
