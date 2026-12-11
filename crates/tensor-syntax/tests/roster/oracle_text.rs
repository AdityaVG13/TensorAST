//! Shared text conventions for the frozen oracle rows.
pub(super) fn first_diff(want: &str, got: &str) -> String {
    let (w, g): (Vec<_>, Vec<_>) = (want.lines().collect(), got.lines().collect());
    (0..w.len().max(g.len()))
        .find(|&i| w.get(i) != g.get(i))
        .map(|i| {
            format!(
                "row {i}: want {:?} got {:?}",
                w.get(i).copied().unwrap_or("<none>"),
                g.get(i).copied().unwrap_or("<none>")
            )
        })
        .unwrap_or_default()
}

pub(super) fn escape_oracle_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out
}
