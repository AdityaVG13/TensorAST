macro_rules! point {
    ($x:expr, $y:expr) => { ($x, $y) };
    ($value:expr) => { point!($value, $value) };
}
const ORIGIN: (i32, i32) = point!(0);
fn shifted() -> (i32, i32) { point!(ORIGIN.0 + 1, 2) }
