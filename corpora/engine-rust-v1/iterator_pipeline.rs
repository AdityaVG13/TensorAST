use std::collections::BTreeMap;
pub fn counts(words: &[String]) -> BTreeMap<String, usize> {
    let mut result = BTreeMap::new();
    words.iter().filter(|word| !word.is_empty()).for_each(|word| {
        *result.entry(word.to_lowercase()).or_insert(0) += 1;
    });
    result
}
