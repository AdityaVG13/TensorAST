#[derive(Debug)]
pub struct Buffer<T, const N: usize> { slots: [T; N] }
impl<T: Copy, const N: usize> Buffer<T, N> {
    pub const fn filled(value: T) -> Self { Self { slots: [value; N] } }
    pub fn as_slice(&self) -> &[T] { &self.slots[..] }
}
