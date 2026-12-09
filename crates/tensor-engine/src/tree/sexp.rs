//! Named-node s-expressions, with fields and explicit MISSING/UNEXPECTED nodes.
use super::NodeRef;
use std::fmt::Write;

// Oracle (tree/json pin): an anonymous `"` node renders as `(""")`; the kind
// is written raw between quotes, never escaped.
fn quoted(out: &mut String, text: &str) {
    out.push('"');
    out.push_str(text);
    out.push('"');
}

impl NodeRef<'_, '_> {
    /// Exact named-node s-expression. Ordinary anonymous children are omitted;
    /// missing anonymous tokens are retained as `(MISSING "token")`.
    #[must_use]
    pub fn to_sexp(&self) -> String {
        let mut out = String::new();
        let mut ancestors = Vec::new();
        let mut node = *self;
        let mut next = 0;
        node.write_head(&mut out);
        loop {
            if let Some(child) = node.child(next) {
                next += 1;
                if !child.is_named() && !child.is_missing() {
                    continue;
                }
                out.push(' ');
                if let Some(field) = child.field_name() {
                    out.push_str(field);
                    out.push_str(": ");
                }
                child.write_head(&mut out);
                if child.child_count() == 0 {
                    out.push(')');
                } else {
                    ancestors.push((node, next));
                    (node, next) = (child, 0);
                }
            } else {
                out.push(')');
                let Some(parent) = ancestors.pop() else {
                    return out;
                };
                (node, next) = parent;
            }
        }
    }

    fn write_head(&self, out: &mut String) {
        out.push('(');
        if self.is_missing() {
            out.push_str("MISSING ");
        }
        let unexpected = &self.tree.body.unexpected;
        if let Ok(at) = unexpected.binary_search_by_key(&self.index, |&(index, _)| index) {
            let unexpected = unexpected[at].1;
            match unexpected {
                Unexpected::Invalid => out.push_str("UNEXPECTED INVALID"),
                Unexpected::Character('\0') => out.push_str("UNEXPECTED '\\0'"),
                Unexpected::Character('\n') => out.push_str("UNEXPECTED '\\n'"),
                Unexpected::Character('\r') => out.push_str("UNEXPECTED '\\r'"),
                Unexpected::Character('\t') => out.push_str("UNEXPECTED '\\t'"),
                Unexpected::Character(c) if c.is_ascii() && !c.is_control() => {
                    out.push_str("UNEXPECTED '");
                    out.push(c);
                    out.push('\'');
                }
                Unexpected::Character(c) => {
                    let _ = write!(out, "UNEXPECTED {}", u32::from(c));
                }
            }
        } else if self.is_named() {
            out.push_str(self.kind());
        } else {
            quoted(out, self.kind());
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Unexpected {
    Character(char),
    Invalid,
}

/// The unexpected character is the lexer's failure lookahead, not necessarily
/// the first byte of its failed prefix: json `tru` reports EOF, `\\x` reports x.
pub(super) fn unexpected_character(
    language: &crate::language::Language,
    source: &[u8],
    start: u32,
    control: Option<&dyn crate::control::Control>,
) -> Option<Unexpected> {
    let tables = &language.lexer;
    let mut state = tables.modes.get(usize::from(tables.error_mode))?.start;
    for (offset, &byte) in source.get(start as usize..)?.iter().enumerate() {
        let at = start as usize + offset;
        let byte_at = u32::try_from(at).unwrap_or(u32::MAX);
        if !crate::control::charge(control, crate::control::Phase::Publish, byte_at, 1) {
            return None;
        }
        let class = tables.byte_class(byte);
        state = tables.transition(state, class).0;
        if state == crate::lexer::DEAD {
            // A byte DFA can reject at a continuation byte. The observable
            // lookahead is the containing scalar, not that invalid UTF-8 tail.
            let failed = at;
            let mut first = failed;
            while first > start as usize
                && failed - first < 3
                && crate::is_utf8_continuation(source[first])
            {
                first -= 1;
            }
            let tail = source.get(first..)?;
            for length in 1..=tail.len().min(4) {
                if let Ok(text) = std::str::from_utf8(&tail[..length])
                    && let Some(c) = text.chars().next()
                    && first + c.len_utf8() > failed
                {
                    return Some(Unexpected::Character(c));
                }
            }
            return Some(Unexpected::Invalid);
        }
    }
    Some(Unexpected::Character('\0'))
}
