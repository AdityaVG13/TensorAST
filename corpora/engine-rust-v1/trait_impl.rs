pub trait Store { type Item; fn get(&self, key: usize) -> Option<&Self::Item>; }
impl<T> Store for Vec<T> {
    type Item = T;
    fn get(&self, key: usize) -> Option<&T> { self.as_slice().get(key) }
}
