//! Public coordinates. Columns count bytes, and only LF advances the row.
use super::Tree;
use crate::control::{Control, Phase, charge};
use std::fmt;

/// A zero-based (row, byte-column) pair.
pub type Point = (u32, u32);

/// A source range, including its original source coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Range {
    /// Inclusive start byte.
    pub start_byte: u32,
    /// Exclusive end byte.
    pub end_byte: u32,
    /// Inclusive start point.
    pub start_point: Point,
    /// Exclusive end point.
    pub end_point: Point,
}

/// One edit, expressed in coordinates before and after the replacement.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InputEdit {
    /// Replacement starts here in both revisions.
    pub start_byte: u32,
    /// Replacement ends here in the old revision.
    pub old_end_byte: u32,
    /// Replacement ends here in the new revision.
    pub new_end_byte: u32,
    /// Replacement's start point.
    pub start_position: Point,
    /// Old replacement end point.
    pub old_end_position: Point,
    /// New replacement end point.
    pub new_end_position: Point,
}

/// Index of the first reversed or overlapping included range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IncludedRangesError(pub usize);

impl fmt::Display for IncludedRangesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid included range at index {}", self.0)
    }
}
impl std::error::Error for IncludedRangesError {}

pub(super) const FULL_RANGE: Range = Range {
    start_byte: 0,
    end_byte: u32::MAX,
    start_point: (0, 0),
    end_point: (u32::MAX, u32::MAX),
};

/// Validate byte ordering. Points are intentionally not validated: the public
/// reference accepts arbitrary point origins, even reversed end points.
/// Empty lists restore the entire input; adjacent and zero-width ranges are valid.
///
/// # Errors
/// Returns the index of the first range with reversed bytes or overlap.
pub fn validate_ranges(ranges: &[Range]) -> Result<(), IncludedRangesError> {
    let mut end = 0;
    for (i, range) in ranges.iter().enumerate() {
        if range.start_byte < end || range.end_byte < range.start_byte {
            return Err(IncludedRangesError(i));
        }
        end = range.end_byte;
    }
    Ok(())
}

/// Line and UTF-16 index of the bytes a tree was assembled from: the one
/// place that maps such a byte to its point and to its UTF-16 point.
#[derive(Clone, Debug)]
pub(crate) struct Lines {
    starts: Vec<u32>,
    // (byte, UTF-16 point) at each scalar start, then the end. Empty for
    // ASCII input, whose UTF-16 point is its byte point clamped to the end.
    units: Vec<(u32, Point)>,
    pub(crate) end: u32,
}

impl Lines {
    pub(super) fn scan(source: &[u8], control: Option<&dyn Control>) -> Option<Self> {
        let ascii = source.is_ascii();
        let end = u32::try_from(source.len()).unwrap_or(u32::MAX);
        let mut starts = Vec::with_capacity(source.len() / 32 + 1);
        starts.push(0);
        let mut units = Vec::new();
        if !ascii {
            units.reserve(source.len() + 1);
        }
        if ascii && control.is_none() {
            // ASCII has no UTF-16 table, so only newlines matter: test eight
            // bytes at a time and scan just the words that hold a newline.
            const ONES: u64 = u64::from_ne_bytes([0x01; 8]);
            const HIGHS: u64 = u64::from_ne_bytes([0x80; 8]);
            const LF: u64 = u64::from_ne_bytes([b'\n'; 8]);
            let (whole, remainder) = source.as_chunks::<8>();
            let mut base = 0;
            for word in whole {
                let x = u64::from_ne_bytes(*word) ^ LF;
                if x.wrapping_sub(ONES) & !x & HIGHS != 0 {
                    for (offset, &b) in word.iter().enumerate() {
                        if b == b'\n' {
                            starts.push(u32::try_from(base + offset + 1).unwrap_or(u32::MAX));
                        }
                    }
                }
                base += 8;
            }
            for (offset, &b) in remainder.iter().enumerate() {
                if b == b'\n' {
                    starts.push(u32::try_from(base + offset + 1).unwrap_or(u32::MAX));
                }
            }
            return Some(Self { starts, units, end });
        }
        let mut unit: Point = (0, 0);
        let mut step = |i: usize, b: u8| {
            if b == b'\n' {
                starts.push(u32::try_from(i + 1).unwrap_or(u32::MAX));
            }
            if !ascii && !crate::is_utf8_continuation(b) {
                units.push((u32::try_from(i).unwrap_or(u32::MAX), unit));
                if b == b'\n' {
                    unit = (unit.0 + 1, 0);
                } else {
                    unit.1 += if b >= 0xf0 { 2 } else { 1 };
                }
            }
        };
        // The uncontrolled loop carries no per-byte permission call.
        if control.is_none() {
            for (i, &b) in source.iter().enumerate() {
                step(i, b);
            }
        } else {
            for (i, &b) in source.iter().enumerate() {
                if !charge(
                    control,
                    Phase::Publish,
                    u32::try_from(i).unwrap_or(u32::MAX),
                    1,
                ) {
                    return None;
                }
                step(i, b);
            }
        }
        if !ascii {
            units.push((end, unit));
        }
        Some(Self { starts, units, end })
    }

    pub(crate) fn point(&self, byte: u32) -> Point {
        let row = self
            .starts
            .partition_point(|&s| s <= byte)
            .saturating_sub(1);
        (
            u32::try_from(row).unwrap_or(u32::MAX),
            byte.saturating_sub(self.starts[row]),
        )
    }

    /// [`Lines::point`] starting from the row of a nearby byte. Line starts are
    /// strictly increasing from 0, so the row is the unique `r` with
    /// `starts[r] <= byte < starts[r + 1]`; a short walk from `row` finds it
    /// for the source-local sequences tree assembly visits, and a binary
    /// search over the remaining side bounds the far case.
    pub(super) fn point_near(&self, byte: u32, row: &mut usize) -> Point {
        const WALK: usize = 4;
        let starts = &self.starts;
        let mut r = (*row).min(starts.len() - 1);
        if starts[r] > byte {
            let floor = r.saturating_sub(WALK);
            while r > floor && starts[r] > byte {
                r -= 1;
            }
            if starts[r] > byte {
                r = starts[..r]
                    .partition_point(|&s| s <= byte)
                    .saturating_sub(1);
            }
        } else {
            let ceiling = (r + WALK).min(starts.len() - 1);
            while r < ceiling && starts[r + 1] <= byte {
                r += 1;
            }
            if r == ceiling && r + 1 < starts.len() && starts[r + 1] <= byte {
                r += starts[r..].partition_point(|&s| s <= byte) - 1;
            }
        }
        *row = r;
        (
            u32::try_from(r).unwrap_or(u32::MAX),
            byte.saturating_sub(starts[r]),
        )
    }

    /// UTF-16 points of a span whose byte points are `points`: for ASCII
    /// input they are the byte points (spans never pass the end), so the two
    /// searches per node are skipped.
    pub(super) fn utf16_pair(
        &self,
        start: u32,
        end: u32,
        points: (Point, Point),
    ) -> (Point, Point) {
        if self.units.is_empty() && end <= self.end {
            points
        } else {
            (self.utf16(start), self.utf16(end))
        }
    }

    pub(super) fn utf16(&self, byte: u32) -> Point {
        if self.units.is_empty() {
            return self.point(byte.min(self.end));
        }
        let i = self
            .units
            .partition_point(|&(at, _)| at <= byte)
            .saturating_sub(1);
        self.units[i].1
    }
}

pub(super) fn add_point(origin: Point, delta: Point) -> Point {
    (
        origin.0.saturating_add(delta.0),
        if delta.0 == 0 {
            origin.1.saturating_add(delta.1)
        } else {
            delta.1
        },
    )
}

pub(super) fn sub_point(end: Point, start: Point) -> Point {
    (
        end.0.saturating_sub(start.0),
        if end.0 == start.0 {
            end.1.saturating_sub(start.1)
        } else {
            end.1
        },
    )
}

impl Tree<'_> {
    pub(crate) fn set_included_ranges_with_control(
        &mut self,
        ranges: &[Range],
        control: Option<&dyn Control>,
    ) -> Option<()> {
        if ranges.is_empty() {
            return Some(());
        }
        let allow = |byte| charge(control, Phase::Ranges, byte, 1);
        self.body.parsed_whole_input = ranges == [FULL_RANGE];
        self.body.included_ranges.clear();
        for &range in ranges {
            if !allow(range.start_byte) {
                return None;
            }
            self.body.included_ranges.push(range);
        }
        self.body.window_points = self.window_points(ranges, control)?;
        for i in 0..self.body.nodes.len() {
            let node = self.body.nodes[i];
            if !allow(node.start) {
                return None;
            }
            self.body.geometry[i].points = (
                self.coordinate(node.start, false),
                self.coordinate(node.end, true),
            );
        }
        let remap = |tree: &Self, mut range: Range| {
            if !allow(range.start_byte) {
                return None;
            }
            range.start_point = tree.coordinate(range.start_byte, false);
            range.end_point = tree.coordinate(range.end_byte, true);
            Some(range)
        };
        for i in 0..self.body.search_fences.len() {
            self.body.search_fences[i].range = remap(self, self.body.search_fences[i].range)?;
        }
        for i in 0..self.body.query_parents.len() {
            self.body.query_parents[i].1 = remap(self, self.body.query_parents[i].1)?;
        }
        Some(())
    }

    pub(super) fn coordinate(&self, byte: u32, end: bool) -> Point {
        self.coordinate_near(byte, end, &mut 0)
    }

    /// [`Tree::coordinate`] with a row hint for the byte-point lookup. The
    /// whole-input range maps every byte to its own point (origin (0, 0) at
    /// byte 0), so that case needs neither the range search nor the origin.
    pub(super) fn coordinate_near(&self, byte: u32, end: bool, row: &mut usize) -> Point {
        let ranges = &self.body.included_ranges;
        if ranges.as_slice() == [FULL_RANGE] {
            return self.line_point(byte, row);
        }
        let i = ranges
            .partition_point(|r| r.start_byte <= byte)
            .saturating_sub(1);
        let range = ranges[i];
        if end
            && range.start_byte == byte
            && i > 0
            && ranges[i - 1].end_byte == byte
            && let Some(points) = self.body.window_points.get(i - 1)
        {
            return points.1;
        }
        let start = self
            .body
            .window_points
            .get(i)
            .map_or(range.start_point, |p| p.0);
        add_point(
            start,
            sub_point(
                self.line_point(byte, row),
                self.line_point(range.start_byte, &mut 0),
            ),
        )
    }

    fn token_reach(
        &self,
        windows: &[Range],
        control: Option<&dyn Control>,
    ) -> Option<Vec<u32>> {
        let mut ends = vec![0; windows.len()];
        let original = |byte| {
            self.body.source.as_ref().map_or(byte, |s| s.lexical_location(byte).0)
        };
        let nodes = self.body.nodes.iter().map(|n| (n.start, n.end, n.child_count == 0));
        let hidden = self.body.search_fences.iter().map(|f| {
            (f.range.start_byte, f.range.end_byte, true)
        });
        for (start, end, leaf) in nodes.chain(hidden) {
            if !charge(control, Phase::Ranges, end, 1) {
                return None;
            }
            if !leaf || start == end {
                continue;
            }
            let byte = original(start);
            let index = windows.partition_point(|span| span.end_byte <= byte);
            if windows.get(index).is_some_and(|span| span.start_byte <= byte) {
                ends[index] = ends[index].max(original(end));
            }
        }
        Some(ends)
    }

    /// Start and end point of each declared window in the caller's point space,
    /// or nothing for a single window, whose declared points are used directly.
    ///
    /// At a touching boundary, carry the last token's position, not skipped
    /// padding. A token crossing the boundary carries its consumed prefix.
    /// When the carry is not on an earlier row, use its row and the larger
    /// of its column and the declared column.
    /// It then spans the rows and columns of its own bytes. The declared end of
    /// the window, or of the empty windows after it, replaces that extent only
    /// when it lies on a later row than the bytes reach, the window touches the
    /// next one or is followed by empty windows, and a token ends exactly at the
    /// window's end. So an empty marker between tokens moves what follows, while
    /// a marker inside a token does not. Empty windows take the end point of the
    /// window they follow.
    pub(super) fn window_points(
        &self,
        windows: &[Range],
        control: Option<&dyn Control>,
    ) -> Option<Vec<(Point, Point)>> {
        let lexical = &self.body.included_ranges;
        let mut points = Vec::new();
        if windows.len() < 2 {
            return Some(points);
        }
        let mut i = 0;
        let mut previous: Option<(u32, Point)> = None;
        let token_reach = self.token_reach(windows, control)?;
        let mut through = 0;
        while i < windows.len() {
            let span = windows[i];
            if !charge(control, Phase::Ranges, lexical[i].start_byte, 1) {
                return None;
            }
            let mut next = i + 1;
            while let Some(empty) = windows.get(next)
                && empty.start_byte == span.end_byte
                && empty.end_byte == span.end_byte
            {
                if !charge(control, Phase::Ranges, lexical[next].start_byte, 1) {
                    return None;
                }
                next += 1;
            }
            let mut start = span.start_point;
            if let Some((end, prior)) = previous
                && end == span.start_byte
                && prior.0 >= start.0
            {
                start = (prior.0, prior.1.max(start.1));
            }
            let origin = self.line_point(span.start_byte, &mut 0);
            let delta = sub_point(self.line_point(span.end_byte, &mut 0), origin);
            let last = windows[next - 1];
            let trailing = if next == windows.len() && next > i + 1 {
                last.start_point
            } else {
                last.end_point
            };
            through = through.max(token_reach[i]);
            let mut extent = delta;
            if through == span.end_byte && through > span.start_byte
                && trailing.0 > span.start_point.0.saturating_add(delta.0)
                && (windows.get(next).is_some_and(|s| s.start_byte == span.end_byte)
                    || next > i + 1)
            {
                extent = sub_point(trailing, span.start_point);
            }
            let end = add_point(start, extent);
            points.push((start, end));
            points.resize(next, (end, end));
            previous = if through > span.start_byte {
                let consumed = if through >= span.end_byte {
                    end
                } else {
                    add_point(start, sub_point(self.line_point(through, &mut 0), origin))
                };
                Some((span.end_byte, consumed))
            } else {
                previous.filter(|p| p.0 == span.start_byte).map(|p| (span.end_byte, p.1))
            };
            i = next;
        }
        Some(points)
    }

    /// Point of `byte` in the tree's own line table or, once a source map is
    /// attached, in the original source's coordinates.
    fn line_point(&self, byte: u32, row: &mut usize) -> Point {
        match &self.body.source {
            Some(source)
                if !source.boundaries.is_empty() || !self.body.included_ranges.is_empty() =>
            {
                source.original_point(byte)
            }
            _ => self.body.lines.point_near(byte, row),
        }
    }
}
