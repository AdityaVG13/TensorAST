pub struct View<'a, T> { values: &'a [T] }
impl<'a, T> View<'a, T> {
    pub fn new(values: &'a [T]) -> Self { Self { values } }
    pub fn first(&self) -> Option<&'a T> { self.values.first() }
}
