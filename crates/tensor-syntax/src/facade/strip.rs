//! The `#strip!` operator of the tags query contract: every match of a
//! predicate's pattern is removed from one captured text.
//!
//! Reference semantics (black-box on `tree-sitter-tags` 0.27.1, recorded in
//! `corpora/engine-tags-v1/README.md`): the text is scanned for the leftmost
//! match, that match is deleted, and scanning resumes where the deletion ended;
//! an empty match consumes one character so scanning always advances. `^`
//! asserts the start of the text and `$` its end (a single trailing newline
//! still counts as the end), never a line start, so a leading `\s*` may consume
//! newlines: `^/\*\s*` on `/*\n * x\n */` leaves `* x\n */`.
//!
//! The accepted syntax is the bounded subset the shipped tags packs use:
//! literals, `.`, escapes (`\s`, `\S`, `\d`, `\w` and escaped punctuation),
//! character classes with ranges and negation, the quantifiers `*`, `+`, `?`,
//! top-level alternation, and the `^`/`$` anchors. A pattern outside the subset
//! is refused with the reason that names the unsupported construct.

/// One compiled `#strip!` pattern.
#[derive(Clone, Debug)]
pub(super) struct Strip {
    branches: Vec<Branch>,
}

#[derive(Clone, Debug)]
struct Branch {
    anchor_start: bool,
    anchor_end: bool,
    atoms: Vec<QuantifiedAtom>,
}

#[derive(Clone, Debug)]
struct QuantifiedAtom {
    atom: Atom,
    repeat: Option<(usize, Option<usize>)>,
}

#[derive(Clone, Debug)]
enum Atom {
    Literal(char),
    /// `.`: any character except a line feed.
    Any,
    Class {
        negated: bool,
        ranges: Vec<(char, char)>,
    },
}

impl Strip {
    /// Compile one predicate pattern. `Err` carries the reason, which the caller
    /// reports as a tags error.
    pub(super) fn compile(pattern: &str) -> Result<Self, String> {
        let chars: Vec<char> = pattern.chars().collect();
        let mut branches = Vec::new();
        for (index, part) in split_alternatives(&chars).into_iter().enumerate() {
            let mut branch = Branch {
                anchor_start: false,
                anchor_end: false,
                atoms: Vec::new(),
            };
            let mut rest = part.as_slice();
            if rest.first() == Some(&'^') {
                branch.anchor_start = true;
                rest = &rest[1..];
            }
            if rest.last() == Some(&'$') {
                branch.anchor_end = true;
                rest = &rest[..rest.len() - 1];
            }
            let mut at = 0;
            while at < rest.len() {
                let atom = read_atom(rest, &mut at)
                    .map_err(|reason| format!("branch {}: {reason}", index + 1))?;
                let atom = read_quantifier(rest, &mut at, atom);
                branch.atoms.push(atom);
            }
            branches.push(branch);
        }
        if branches.is_empty() {
            return Err("empty pattern".into());
        }
        Ok(Self { branches })
    }

    /// `text` with every match removed.
    pub(super) fn apply(&self, text: &str) -> String {
        let chars: Vec<char> = text.chars().collect();
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        while at <= chars.len() {
            let Some((start, end)) = self.find(&chars, at) else {
                out.extend(chars[at..].iter());
                break;
            };
            out.extend(chars[at..start].iter());
            if start == end {
                if start == chars.len() {
                    break;
                }
                out.push(chars[start]);
                at = start + 1;
            } else {
                at = end;
            }
        }
        out
    }

    /// Leftmost match starting at or after `from`, if any.
    fn find(&self, chars: &[char], from: usize) -> Option<(usize, usize)> {
        for at in from..=chars.len() {
            for branch in &self.branches {
                if branch.anchor_start && at != 0 {
                    continue;
                }
                if let Some(end) = match_from(&branch.atoms, chars, at, branch.anchor_end) {
                    return Some((at, end));
                }
            }
        }
        None
    }
}

/// Match `atoms` from `at`, returning the position after the match.
fn match_from(
    atoms: &[QuantifiedAtom],
    chars: &[char],
    at: usize,
    anchor_end: bool,
) -> Option<usize> {
    let stride = chars.len() + 1;
    let mut visited = Vec::new();
    let mut stack = vec![(0_usize, at)];
    while let Some((atom_index, pos)) = stack.pop() {
        if !visited.is_empty() {
            let idx = atom_index * stride + pos;
            if visited[idx] {
                continue;
            }
            visited[idx] = true;
        }
        let Some(item) = atoms.get(atom_index) else {
            // `$` accepts the end of the text and the position before a final LF.
            let ends = pos == chars.len() || (pos + 1 == chars.len() && chars[pos] == '\n');
            if !anchor_end || ends {
                return Some(pos);
            }
            continue;
        };
        if let Some((min, max)) = item.repeat {
            // Greedy: push shortest-to-longest so the stack pops the longest
            // acceptable repetition first, matching the recursive backtracking order.
            let limit = max.unwrap_or(usize::MAX);
            let mut positions = vec![pos];
            while positions.len() - 1 < limit {
                let Some(&current) = positions.last() else {
                    break;
                };
                match one(&item.atom, chars, current) {
                    Some(width) if width > 0 => positions.push(current + width),
                    _ => break,
                }
            }
            if positions.len().saturating_sub(min) > 1 && visited.is_empty() {
                visited.resize((atoms.len() + 1) * stride, false);
            }
            let next_atom = atom_index + 1;
            for current in positions.into_iter().skip(min) {
                if visited.is_empty() || !visited[next_atom * stride + current] {
                    stack.push((next_atom, current));
                }
            }
        } else if let Some(width) = one(&item.atom, chars, pos) {
            let next_atom = atom_index + 1;
            let next_pos = pos + width;
            if visited.is_empty() || !visited[next_atom * stride + next_pos] {
                stack.push((next_atom, next_pos));
            }
        }
    }
    None
}

/// Width of one non-repeated atom at `at`.
fn one(atom: &Atom, chars: &[char], at: usize) -> Option<usize> {
    let c = *chars.get(at)?;
    match atom {
        Atom::Literal(want) => (c == *want).then_some(1),
        Atom::Any => (c != '\n').then_some(1),
        Atom::Class { negated, ranges } => {
            let inside = ranges.iter().any(|&(lo, hi)| lo <= c && c <= hi);
            (inside != *negated).then_some(1)
        }
    }
}

/// Split on unescaped, class-external `|`.
fn split_alternatives(chars: &[char]) -> Vec<Vec<char>> {
    let mut parts = vec![Vec::new()];
    let mut at = 0;
    let mut in_class = false;
    while at < chars.len() {
        let last = parts.len() - 1;
        match chars[at] {
            '\\' => {
                parts[last].extend(&chars[at..(at + 2).min(chars.len())]);
                at += 2;
            }
            '[' if !in_class => {
                in_class = true;
                parts[last].push('[');
                at += 1;
            }
            ']' if in_class => {
                in_class = false;
                parts[last].push(']');
                at += 1;
            }
            '|' if !in_class => {
                parts.push(Vec::new());
                at += 1;
            }
            c => {
                parts[last].push(c);
                at += 1;
            }
        }
    }
    parts
}

fn read_atom(chars: &[char], at: &mut usize) -> Result<Atom, String> {
    let Some(&c) = chars.get(*at) else {
        return Err("trailing escape".into());
    };
    *at += 1;
    match c {
        '.' => Ok(Atom::Any),
        '[' => read_class(chars, at),
        '\\' => {
            let Some(&escaped) = chars.get(*at) else {
                return Err("trailing escape".into());
            };
            *at += 1;
            escape(escaped)
        }
        '*' | '+' | '?' => Err(format!("quantifier `{c}` has no atom")),
        ')' | '(' | '{' | '}' => Err(format!("unsupported construct `{c}`")),
        c => Ok(Atom::Literal(c)),
    }
}

fn read_quantifier(chars: &[char], at: &mut usize, atom: Atom) -> QuantifiedAtom {
    let repeat = match chars.get(*at) {
        Some('*') => {
            *at += 1;
            Some((0, None))
        }
        Some('+') => {
            *at += 1;
            Some((1, None))
        }
        Some('?') => {
            *at += 1;
            Some((0, Some(1)))
        }
        _ => None,
    };
    QuantifiedAtom { atom, repeat }
}

fn read_class(chars: &[char], at: &mut usize) -> Result<Atom, String> {
    let negated = chars.get(*at) == Some(&'^');
    if negated {
        *at += 1;
    }
    let mut ranges = Vec::new();
    let mut first = true;
    loop {
        let Some(&c) = chars.get(*at) else {
            return Err("unterminated character class".into());
        };
        *at += 1;
        if c == ']' && !first {
            break;
        }
        first = false;
        let mut parts = match c {
            '\\' => {
                let Some(&escaped) = chars.get(*at) else {
                    return Err("trailing escape".into());
                };
                *at += 1;
                class_escape(escaped)
            }
            c => vec![(c, c)],
        };
        if chars.get(*at) == Some(&'-') && chars.get(*at + 1).is_some_and(|&next| next != ']') {
            let Some(&hi) = chars.get(*at + 1) else {
                return Err("bad class range".into());
            };
            *at += 2;
            let lo = parts.last().map_or(c, |&(lo, _)| lo);
            parts = vec![(lo, hi)];
        }
        ranges.extend(parts);
    }
    Ok(Atom::Class { negated, ranges })
}

fn class_escape(c: char) -> Vec<(char, char)> {
    match c {
        's' => whitespace(),
        'd' => vec![('0', '9')],
        'w' => vec![('0', '9'), ('A', 'Z'), ('_', '_'), ('a', 'z')],
        c => vec![(c, c)],
    }
}

fn escape(c: char) -> Result<Atom, String> {
    match c {
        's' => Ok(Atom::Class {
            negated: false,
            ranges: whitespace(),
        }),
        'S' => Ok(Atom::Class {
            negated: true,
            ranges: whitespace(),
        }),
        'd' => Ok(Atom::Class {
            negated: false,
            ranges: vec![('0', '9')],
        }),
        'w' => Ok(Atom::Class {
            negated: false,
            ranges: vec![('0', '9'), ('A', 'Z'), ('_', '_'), ('a', 'z')],
        }),
        'n' => Ok(Atom::Literal('\n')),
        'r' => Ok(Atom::Literal('\r')),
        't' => Ok(Atom::Literal('\t')),
        c if c.is_alphanumeric() => Err(format!("unsupported escape `\\{c}`")),
        c => Ok(Atom::Literal(c)),
    }
}

fn whitespace() -> Vec<(char, char)> {
    vec![('\t', '\r'), (' ', ' ')]
}

#[cfg(test)]
mod tests {
    use super::Strip;

    #[test]
    fn memoized_backtracking_handles_large_overlapping_quantifiers() {
        let text = "a".repeat(40);
        for prefix in ["a*", "a+", ".*"] {
            let pattern = format!("{}b", prefix.repeat(40));
            let compiled = Strip::compile(&pattern);
            assert_eq!(compiled.as_ref().map(|s| s.apply(&text)), Ok(text.clone()));
        }
    }

    #[test]
    fn greedy_and_end_anchor_semantics_preserved() {
        assert_eq!(
            Strip::compile("a*a").map(|s| s.apply("aaab")),
            Ok(String::from("b"))
        );
        assert_eq!(
            Strip::compile(".*a").map(|s| s.apply("xxaxa")),
            Ok(String::new())
        );
        assert_eq!(
            Strip::compile("a*$").map(|s| s.apply("xaa\n")),
            Ok(String::from("x\n"))
        );
        assert_eq!(
            Strip::compile("a*b?$").map(|s| s.apply("aa\nx")),
            Ok(String::from("aa\nx"))
        );
        assert_eq!(
            Strip::compile("^/\\*\\s*|\\s*\\*/$").map(|s| s.apply("/*\n * x\n */")),
            Ok(String::from("* x"))
        );
    }
}
