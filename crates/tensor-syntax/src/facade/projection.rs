//! Native CST projections and bounded span compilation over [`Tree`].
use super::parser::ParseFailure;
use super::tree::Tree;
use super::types::{
    line_starts, CallSite, JobSpan, NamedSpan, Point, Range, StructuralJob, Surface,
};
use super::{Language, LanguageActivationError, Parser};
use streaming_iterator::StreamingIterator;

/// Error from [`compile_span`]: the request and why it produced no tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompileSpanError {
    /// Requested start.
    pub start: usize,
    /// Requested exclusive end.
    pub end: usize,
    /// Byte length of the source that was compiled against.
    pub source_len: usize,
    /// Why no tree was produced.
    pub cause: CompileSpanCause,
}

/// Why [`compile_span`] produced no tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompileSpanCause {
    /// The span is inverted, past EOF, or splits a UTF-8 character.
    Bounds,
    /// The language has no loadable language file.
    Language(LanguageActivationError),
    /// The engine refused the window.
    Refused(tensor_engine::control::Refusal),
}

/// One native extract row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JobHit<K = String> {
    /// Grammar-shaped kind.
    pub kind: K,
    /// Inclusive start of the name / callee / import path.
    pub name_start: usize,
    /// Exclusive end of the name / callee / import path.
    pub name_end: usize,
    /// Inclusive start of the enclosing item or call.
    pub start: usize,
    /// Exclusive end of the enclosing item or call.
    pub end: usize,
}

impl<K> JobHit<K> {
    /// Name slice inside `src` (`""` if the row has no name span).
    #[must_use]
    pub fn name<'a>(&self, src: &'a str) -> &'a str {
        src.get(self.name_start..self.name_end).unwrap_or("")
    }
}

impl<K: AsRef<str>> JobHit<K> {
    fn span(&self) -> NamedSpan {
        NamedSpan {
            start: self.start,
            end: self.end,
            kind: self.kind.as_ref().to_owned(),
            name_start: self.name_start,
            name_end: self.name_end,
        }
    }
}

impl Tree {
    /// The language's tags pack over this tree, through the same core as
    /// [`super::TagsContext::generate_tags`] (the reference's tag computation,
    /// with the pack's own locals query when its language file carries one).
    ///
    /// # Errors
    ///
    /// Returns [`super::TagsError`] if the language carries no tags pack or the pack is invalid.
    pub fn tags(&self) -> Result<Vec<super::Tag>, super::TagsError> {
        let config = self
            .language()
            .tags_configuration()
            .ok_or(super::TagsError::NoPack)?
            .map_err(super::TagsError::Refused)?;
        Ok(super::tags::collect(
            &config,
            self.root_node(),
            self.source().as_bytes(),
        ))
    }

    /// Nodes the grammar's tags pack captures as `@definition.*`, with their
    /// `@name`; empty when the language ships no tags pack.
    #[must_use]
    pub fn defs(&self) -> Vec<JobHit<&str>> {
        self.tagged(|role| role.starts_with("definition."))
    }

    /// Nodes the tags pack captures as `@reference.call`.
    #[must_use]
    pub fn calls(&self) -> Vec<JobHit<&str>> {
        self.tagged(|role| role == "reference.call")
    }

    /// Nodes the tags pack captures as `@reference.import`.
    #[must_use]
    pub fn imports(&self) -> Vec<JobHit<&str>> {
        self.tagged(|role| role == "reference.import")
    }

    /// Nodes the tags pack captures as `@reference.implementation`.
    #[must_use]
    pub fn impls(&self) -> Vec<JobHit<&str>> {
        self.tagged(|role| role == "reference.implementation")
    }

    /// Tags-pack matches whose role capture satisfies `accepts`, in preorder
    /// (start, then outer first), each node once.
    fn tagged(&self, accepts: impl Fn(&str) -> bool) -> Vec<JobHit<&str>> {
        let Some(tags) = self.language().tags() else {
            return Vec::new();
        };
        let name = tags.capture_index_for_name("name");
        let mut out = Vec::new();
        for found in super::QueryCursor::new()
            .matches(&tags, self.root_node(), self.source().as_bytes())
            .cloned()
        {
            let owner = found
                .captures
                .iter()
                .find(|capture| tags.capture_name(capture.index).is_some_and(&accepts));
            let Some(owner) = owner.map(|capture| capture.node) else {
                continue;
            };
            let owner_range = owner.canonical_range();
            let (name_start, name_end) = name
                .and_then(|index| found.nodes_for_capture_index(index).next())
                .map_or((owner_range.start, owner_range.start), |node| {
                    let range = node.canonical_range();
                    (range.start, range.end)
                });
            out.push(JobHit {
                kind: owner.kind(),
                name_start,
                name_end,
                start: owner_range.start,
                end: owner_range.end,
            });
        }
        out.sort_by_key(|hit| (hit.start, std::cmp::Reverse(hit.end), hit.name_start));
        out.dedup_by(|a, b| (a.start, a.end, a.kind) == (b.start, b.end, b.kind));
        out
    }

    /// Outermost named construct that begins on `line` (1-indexed).
    #[must_use]
    pub fn construct_at_line(&self, line: usize) -> Option<super::Node<'_>> {
        let row = line.checked_sub(1)?;
        let starts = line_starts(self.source().as_bytes());
        if row >= starts.len() {
            return None;
        }
        let lo = starts[row];
        let hi = starts.get(row + 1).copied().unwrap_or(self.source().len());
        let bytes = self.source().as_bytes();
        let mut col = lo;
        while col < hi && bytes.get(col).copied().unwrap_or(0).is_ascii_whitespace() {
            col += 1;
        }
        if col >= hi {
            return None;
        }
        let col = self.inner().original_byte(col)?;
        let mut node = self.root_node().named_descendant_for_byte_range(col, col)?;
        let root_kind = self.root_node().kind();
        for _ in 0..64 {
            let Some(parent) = node.parent() else {
                break;
            };
            if parent.kind() == root_kind {
                break;
            }
            if parent.start_position().row != row {
                break;
            }
            node = parent;
        }
        if node.kind() == root_kind {
            return None;
        }
        if node.start_position().row != row || node.is_extra() || node.has_error() {
            return None;
        }
        Some(node)
    }

    /// Declaration items from the CST.
    #[must_use]
    pub fn items(&self) -> Vec<NamedSpan> {
        self.defs().iter().map(JobHit::span).collect()
    }

    /// Structural surface projected from the CST.
    #[must_use]
    pub fn surface(&self) -> Surface {
        let (defs, calls) = (self.defs(), self.calls());
        let mut jobs: Vec<JobSpan> = defs
            .iter()
            .map(|hit| (hit, StructuralJob::Definition))
            .chain(calls.iter().map(|hit| (hit, StructuralJob::Call)))
            .map(|(hit, role)| JobSpan {
                span: hit.span(),
                role,
            })
            .collect();
        jobs.sort();
        Surface {
            items: defs.iter().map(JobHit::span).collect(),
            calls: calls
                .into_iter()
                .map(|hit| CallSite {
                    start: hit.start,
                    end: hit.end,
                    path_end: hit.name_end.max(hit.start),
                })
                .collect(),
            jobs,
        }
    }
}

/// Parse one byte window with included ranges.
///
/// # Errors
///
/// Returns [`CompileSpanError`] if `[start, end)` is invalid or parsing is refused.
#[allow(clippy::needless_pass_by_value)]
pub fn compile_span(
    lang: Language,
    src: &str,
    start: usize,
    end: usize,
) -> Result<Tree, CompileSpanError> {
    let error = |cause| CompileSpanError {
        start,
        end,
        source_len: src.len(),
        cause,
    };
    if start > end || end > src.len() || !src.is_char_boundary(start) || !src.is_char_boundary(end)
    {
        return Err(error(CompileSpanCause::Bounds));
    }
    let mut parser = Parser::new();
    parser
        .bind_language(&lang)
        .map_err(|e| error(CompileSpanCause::Language(e)))?;
    // A window's declared points are the origin of every point inside it, so a
    // span declares the window's real source points; declaring (0, 0) would
    // rebase the whole tree onto row 0.
    let point_at = |byte: usize| {
        let before = &src[..byte];
        Point::new(
            before.bytes().filter(|&b| b == b'\n').count(),
            byte - before.rfind('\n').map_or(0, |newline| newline + 1),
        )
    };
    let range = Range {
        start_byte: start,
        end_byte: end,
        start_point: point_at(start),
        end_point: point_at(end),
    };
    parser
        .set_included_ranges(&[range])
        .map_err(|_| error(CompileSpanCause::Bounds))?;
    parser.parse_bytes(src.as_bytes(), None).map_err(|failure| {
        error(match failure {
            ParseFailure::Language(e) => CompileSpanCause::Language(e),
            ParseFailure::Refused(refusal) => CompileSpanCause::Refused(refusal),
        })
    })
}

/// Outermost named construct that begins on `line`.
#[must_use]
#[allow(clippy::needless_pass_by_value)]
pub fn construct_at_line(lang: Language, src: &str, line: usize) -> Option<JobHit> {
    let tree = lang.try_parse(src.as_bytes()).ok()?;
    let node = tree.construct_at_line(line)?;
    let (name_start, name_end) = tree
        .tagged(|role| role.starts_with("definition.") || role.starts_with("reference."))
        .into_iter()
        .find(|hit| {
            (hit.start, hit.end, hit.kind) == (node.start_byte(), node.end_byte(), node.kind())
        })
        .map_or((node.start_byte(), node.start_byte()), |hit| {
            (hit.name_start, hit.name_end)
        });
    Some(JobHit {
        kind: node.kind().to_owned(),
        name_start,
        name_end,
        start: node.start_byte(),
        end: node.end_byte(),
    })
}
