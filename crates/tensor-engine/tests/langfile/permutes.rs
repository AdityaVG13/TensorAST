//! `permutes` agrees with sorting on both sides of the 64-bit register width.
use super::permutes;

fn sorted_is_identity(row: &[u8]) -> bool {
    let mut sorted = row.to_vec();
    sorted.sort_unstable();
    sorted.iter().enumerate().all(|(i, &v)| usize::from(v) == i)
}

#[test]
fn permutation_check_matches_sorting_on_both_sides_of_the_register_width() {
    let mut seen = [0_u32; 256];
    let mut stamp = 0;
    let mut state = 0x9e37_79b9_u32;
    let mut next = |bound: usize| {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        u8::try_from(state as usize % bound).unwrap_or(u8::MAX)
    };
    for width in [2, 3, 31, 63, 64, 65, 66, 127, 128, 200, 256] {
        let identity: Vec<u8> = (0..=255).take(width).collect();
        let mut rows = vec![identity.clone(), identity.iter().rev().copied().collect()];
        for _ in 0..200 {
            let mut row = identity.clone();
            for i in (1..width).rev() {
                row.swap(i, usize::from(next(i + 1)));
            }
            rows.push(row.clone());
            let at = usize::from(next(width));
            let mut duplicate = row.clone();
            duplicate[at] = row[(at + 1) % width];
            rows.push(duplicate);
            for value in [width, width + 63, width + 64] {
                let mut outside = row.clone();
                outside[at] = u8::try_from(value).unwrap_or(u8::MAX);
                rows.push(outside);
            }
        }
        for row in &rows {
            stamp += 1;
            assert_eq!(permutes(row, &mut seen, stamp), sorted_is_identity(row), "{row:?}");
        }
    }
}
