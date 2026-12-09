pub fn bucket(value: Option<(u8, u8)>) -> u8 {
    let Some((left, right)) = value else { return 0; };
    match left {
        0..=9 => right.saturating_add(1),
        rest @ 10..=100 => rest,
        _ => 255,
    }
}
