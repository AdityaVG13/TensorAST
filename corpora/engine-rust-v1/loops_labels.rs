pub fn first_pair(rows: &[Vec<i32>]) -> Option<i32> {
    let mut answer = None;
    'search: for row in rows {
        for &value in row {
            if value > 10 { answer = Some(value); break 'search; }
        }
    }
    answer
}
