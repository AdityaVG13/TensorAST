pub fn encode<T, E>(items: impl IntoIterator<Item = T>, mut emit: E)
where T: AsRef<str>, E: FnMut(&str) {
    for item in items { emit(item.as_ref()); }
}
