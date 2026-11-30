use super::{LineRange, RepoPath, ValueError};
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::OnceLock;

/// A canonical local source address or an opaque absolute HTTP/HTTPS address.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SourceUri {
    address: String,
    local: Option<LocalSource>,
}

/// Validated local source components with exact, inclusive line selection.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct LocalSource {
    path: RepoPath,
    lines: Option<LineRange>,
}

impl SourceUri {
    /// Parses a source address, normalizing local components and preserving remote addresses.
    ///
    /// Remote fragments are kept as written, even when they resemble local line ranges.
    /// This operation performs no I/O or URL equivalence normalization.
    ///
    /// # Arguments
    ///
    /// * `raw` — the source address, either a local path with optional line range or an
    ///   HTTP/HTTPS address.
    ///
    /// # Returns
    /// The parsed source address.
    ///
    /// # Errors
    /// Returns [`ValueError::InvalidPath`] for invalid local paths or remote
    /// addresses without `://` and a nonempty authority, or with controls,
    /// whitespace or backslashes. Local paths whose normalization exposes a
    /// case-insensitive `http:` or `https:` prefix are also invalid: their
    /// serialized identity would otherwise be reclassified as remote.
    /// Returns [`ValueError::InvalidRange`] for
    /// malformed, zero, reversed or overflowing local line ranges.
    pub fn parse(raw: &str) -> Result<Self, ValueError> {
        if is_remote_scheme(raw) {
            validate_remote_address(raw)?;
            return Ok(Self {
                address: raw.into(),
                local: None,
            });
        }
        let local = LocalSource::parse(raw)?;
        if is_remote_scheme(local.path.as_str()) {
            return Err(ValueError::InvalidPath);
        }
        let mut address = local.path.as_str().to_owned();
        if let Some(lines) = local.lines {
            address.push_str(&format!("#L{}-L{}", lines.get_start(), lines.get_end()));
        }
        Ok(Self {
            address,
            local: Some(local),
        })
    }

    /// Returns the canonical address, which is also the source identity.
    pub fn as_str(&self) -> &str {
        &self.address
    }

    /// Returns validated local components, or `None` for remote addresses.
    pub fn get_local(&self) -> Option<&LocalSource> {
        self.local.as_ref()
    }
}

impl LocalSource {
    /// Returns the normalized root-relative source path.
    pub fn get_path(&self) -> &RepoPath {
        &self.path
    }

    /// Returns the inclusive line range, or `None` for the whole file.
    pub fn get_lines(&self) -> Option<LineRange> {
        self.lines
    }

    /// Returns all bytes or the complete addressed line range without decoding.
    ///
    /// LF terminates a line and remains in its bytes; CR is preserved. An
    /// unterminated final line counts, but a trailing LF adds no empty line.
    /// Whole empty files return `Some`, while empty or incomplete line ranges
    /// return `None`. The returned slice borrows only the supplied bytes.
    ///
    /// # Arguments
    ///
    /// * `bytes` — the complete file contents from which the selected slice is taken.
    ///
    /// # Returns
    /// The selected bytes, or `None` for an empty or incomplete line range.
    pub fn select_bytes<'a>(&self, bytes: &'a [u8]) -> Option<&'a [u8]> {
        let Some(lines) = self.lines else {
            return Some(bytes);
        };
        let mut offset = 0;
        let mut start = 0;
        for (line, number) in bytes.split_inclusive(|byte| *byte == b'\n').zip(1_u64..) {
            if number == lines.get_start() {
                start = offset;
            }
            offset += line.len();
            if number == lines.get_end() {
                return Some(&bytes[start..offset]);
            }
        }
        None
    }

    fn parse(raw: &str) -> Result<Self, ValueError> {
        let (path, fragment) = raw
            .split_once('#')
            .map_or((raw, None), |(path, fragment)| (path, Some(fragment)));
        Ok(Self {
            path: RepoPath::parse(path)?,
            lines: fragment.map(parse_line_range).transpose()?,
        })
    }
}

/// Comparison of two file versions reusable across bindings of the same path.
#[derive(Debug)]
pub struct SourceDiff<'a> {
    before: Option<&'a [u8]>,
    after: Option<&'a [u8]>,
    line_changes: OnceLock<LineChanges<'a>>,
}

#[derive(Debug)]
struct LineChanges<'a> {
    old_lines: Vec<&'a [u8]>,
    new_lines: Vec<&'a [u8]>,
    changes: Vec<ChangedLines>,
}

/// Result of selecting changes within a local source binding.
#[derive(Debug, PartialEq, Eq)]
pub enum SourceChange {
    /// Both addressed slices exist and the binding has no confirmed change.
    Unchanged,
    /// At least one slice is unavailable and no change can be confirmed.
    Unavailable,
    /// The binding changed and a complete addressed slice contains a zero byte or invalid UTF-8.
    NonText,
    /// The binding changed, with zero hunks for an empty file creation or deletion.
    Text(Vec<SourceHunk>),
}

/// Changed text clipped to the complete addressed slices of a binding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceHunk {
    /// One-based first old line, or the block position on an empty side.
    pub old_line_num: usize,
    /// One-based first new line, or the block position on an empty side.
    pub new_line_num: usize,
    /// Removed lines with their original endings.
    pub old_lines: Vec<String>,
    /// Inserted lines with their original endings.
    pub new_lines: Vec<String>,
}

#[derive(Debug)]
struct ChangedLines {
    old: Range<usize>,
    new: Range<usize>,
}

impl<'a> SourceDiff<'a> {
    /// Compares two versions of a regular file using exact line bytes.
    ///
    /// # Arguments
    ///
    /// * `before` - complete old file, or an absent file.
    /// * `after` - complete new file, or an absent file.
    ///
    /// # Returns
    /// A comparison that computes line changes when a binding first needs them.
    pub fn new(before: Option<&'a [u8]>, after: Option<&'a [u8]>) -> Self {
        Self {
            before,
            after,
            line_changes: OnceLock::new(),
        }
    }

    /// Selects changed lines that intersect a complete side of the binding.
    ///
    /// # Arguments
    ///
    /// * `source` - whole-file or inclusive line address within the compared file.
    ///
    /// # Returns
    /// Clipped text changes, a confirmed non-text change, or the state of an unchanged or unavailable binding.
    pub fn get_change(&self, source: &LocalSource) -> SourceChange {
        let before = self.before.and_then(|bytes| source.select_bytes(bytes));
        let after = self.after.and_then(|bytes| source.select_bytes(bytes));
        if before.is_some() && before == after {
            return SourceChange::Unchanged;
        }
        if before.is_none() && after.is_none() {
            return SourceChange::Unavailable;
        }
        let is_non_text = [before, after]
            .into_iter()
            .flatten()
            .any(|bytes| bytes.contains(&0) || std::str::from_utf8(bytes).is_err());
        if source.lines.is_none() && is_non_text {
            return SourceChange::NonText;
        }
        let line_changes = self.line_changes.get_or_init(|| {
            LineChanges::new(
                self.before.unwrap_or_default(),
                self.after.unwrap_or_default(),
            )
        });
        let mut hunks = Vec::new();
        for change in &line_changes.changes {
            let old = clip_lines(&change.old, source.lines, before.is_some());
            let new = clip_lines(&change.new, source.lines, after.is_some());
            if old.is_empty() && new.is_empty() {
                continue;
            }
            if is_non_text {
                return SourceChange::NonText;
            }
            hunks.push(SourceHunk {
                old_line_num: old.start + 1,
                new_line_num: new.start + 1,
                old_lines: line_changes.old_lines[old]
                    .iter()
                    .map(map_line_to_string)
                    .collect(),
                new_lines: line_changes.new_lines[new]
                    .iter()
                    .map(map_line_to_string)
                    .collect(),
            });
        }
        if !hunks.is_empty()
            || (source.lines.is_none() && self.before.is_some() != self.after.is_some())
        {
            return SourceChange::Text(hunks);
        }
        if before.is_some() && after.is_some() {
            SourceChange::Unchanged
        } else {
            SourceChange::Unavailable
        }
    }
}

impl<'a> LineChanges<'a> {
    fn new(before: &'a [u8], after: &'a [u8]) -> Self {
        let old_lines: Vec<_> = before.split_inclusive(|b| *b == b'\n').collect();
        let new_lines: Vec<_> = after.split_inclusive(|b| *b == b'\n').collect();
        let prefix = old_lines
            .iter()
            .zip(&new_lines)
            .take_while(|(a, b)| a == b)
            .count();
        let suffix = old_lines[prefix..]
            .iter()
            .rev()
            .zip(new_lines[prefix..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let old_end = old_lines.len() - suffix;
        let new_end = new_lines.len() - suffix;
        let mut line_changes = Self {
            old_lines,
            new_lines,
            changes: Vec::new(),
        };
        line_changes.collect_changes(prefix..old_end, prefix..new_end);
        line_changes
    }

    fn collect_changes(&mut self, mut old: Range<usize>, mut new: Range<usize>) {
        while !old.is_empty()
            && !new.is_empty()
            && self.old_lines[old.start] == self.new_lines[new.start]
        {
            old.start += 1;
            new.start += 1;
        }
        if old.is_empty() || new.is_empty() {
            self.add_change(old, new);
            return;
        }
        if old.len() == 1 {
            if let Some(index) = self.new_lines[new.clone()]
                .iter()
                .position(|line| *line == self.old_lines[old.start])
            {
                self.add_change(old.start..old.start, new.start..new.start + index);
                self.add_change(old.end..old.end, new.start + index + 1..new.end);
            } else {
                self.add_change(old, new);
            }
            return;
        }
        let middle = old.start + old.len() / 2;
        let split =
            new.start + get_line_split(&self.old_lines[old.clone()], &self.new_lines[new.clone()]);
        self.collect_changes(old.start..middle, new.start..split);
        self.collect_changes(middle..old.end, split..new.end);
    }

    fn add_change(&mut self, old: Range<usize>, new: Range<usize>) {
        if old.is_empty() && new.is_empty() {
            return;
        }
        if let Some(previous) = self.changes.last_mut()
            && previous.old.end == old.start
            && previous.new.end == new.start
        {
            previous.old.end = old.end;
            previous.new.end = new.end;
            return;
        }
        self.changes.push(ChangedLines { old, new });
    }
}

// Each cell tracks where its preferred shortest path first reaches the middle row.
// Propagating this column alongside the suffix score keeps tie-breaking exact with linear memory.
fn get_line_split(old: &[&[u8]], new: &[&[u8]]) -> usize {
    let middle = old.len() / 2;
    let mut scores = vec![0; new.len() + 1];
    let mut crossings: Vec<_> = (0..=new.len()).collect();
    for row in (0..old.len()).rev() {
        let mut diagonal_score = 0;
        let mut diagonal_crossing = new.len();
        for column in (0..new.len()).rev() {
            let below_score = scores[column];
            let below_crossing = crossings[column];
            let (score, crossing) = if old[row] == new[column] {
                (diagonal_score + 1, diagonal_crossing)
            } else if below_score >= scores[column + 1] {
                (below_score, below_crossing)
            } else {
                (scores[column + 1], crossings[column + 1])
            };
            scores[column] = score;
            if row < middle {
                crossings[column] = crossing;
            }
            diagonal_score = below_score;
            diagonal_crossing = below_crossing;
        }
    }
    crossings[0]
}

fn clip_lines(block: &Range<usize>, lines: Option<LineRange>, is_available: bool) -> Range<usize> {
    if is_available {
        let Some(lines) = lines else {
            return block.clone();
        };
        let start = block
            .start
            .max(usize::try_from(lines.get_start() - 1).unwrap_or(usize::MAX));
        let end = block
            .end
            .min(usize::try_from(lines.get_end()).unwrap_or(usize::MAX));
        if start < end {
            return start..end;
        }
    }
    block.start..block.start
}

fn map_line_to_string(line: &&[u8]) -> String {
    String::from_utf8_lossy(line).into_owned()
}

/// Converts inclusive line ranges into byte ranges in the supplied file contents.
///
/// Each byte range starts at the first byte of its starting line and ends
/// immediately after its ending line. A `None` input addresses the whole file,
/// including an empty file. As in [`LocalSource::select_bytes`], line feed bytes remain
/// part of their lines, carriage return and binary bytes are preserved, and a
/// trailing line feed adds no empty line. The bytes are scanned at most once.
/// Only requested line boundaries are retained; no per-line index is built.
/// This operation does not read files or copy their contents.
///
/// # Arguments
///
/// * `file_bytes` - the complete file contents used to locate the requested ranges.
/// * `line_ranges` - inclusive line ranges, or `None` for the whole file, in result order.
///
/// # Returns
/// One zero-based, end-exclusive byte range per input in the original order,
/// including duplicates, or `None` when the complete line range is unavailable.
pub fn map_line_ranges_to_byte_ranges(
    file_bytes: &[u8],
    line_ranges: &[Option<LineRange>],
) -> Vec<Option<Range<usize>>> {
    let line_byte_ranges_by_line_number = get_line_byte_ranges(file_bytes, line_ranges);
    let mut byte_ranges = Vec::with_capacity(line_ranges.len());
    for line_range in line_ranges {
        let Some(line_range) = line_range else {
            byte_ranges.push(Some(0..file_bytes.len()));
            continue;
        };
        let start = line_byte_ranges_by_line_number.get(&line_range.get_start());
        let end = line_byte_ranges_by_line_number.get(&line_range.get_end());
        byte_ranges.push(match (start, end) {
            (Some(start), Some(end)) => Some(start.start..end.end),
            _ => None,
        });
    }
    byte_ranges
}

/// Returns byte ranges for the first and last lines of the requested line ranges.
///
/// Scans the file at most once and retains only requested boundary lines, avoiding
/// a complete line index. Line feed bytes remain part of their lines; carriage
/// return bytes are preserved, and a trailing line feed adds no empty line.
///
/// # Arguments
///
/// * `file_bytes` - the complete file contents used to locate line boundaries.
/// * `line_ranges` - inclusive line ranges whose boundary lines are requested;
///   `None` selects the whole file and requires no line boundaries.
///
/// # Returns
/// Zero-based, end-exclusive byte ranges keyed by distinct one-based boundary
/// line numbers. Missing lines are omitted; no requested lines yields an empty map.
fn get_line_byte_ranges(
    file_bytes: &[u8],
    line_ranges: &[Option<LineRange>],
) -> BTreeMap<u64, Range<usize>> {
    let mut line_numbers = Vec::new();
    for line_range in line_ranges.iter().flatten() {
        line_numbers.push(line_range.get_start());
        line_numbers.push(line_range.get_end());
    }
    line_numbers.sort_unstable();
    line_numbers.dedup();
    let mut requested_line_numbers = line_numbers.into_iter().peekable();
    let mut line_byte_ranges_by_line_number = BTreeMap::new();
    if requested_line_numbers.peek().is_none() {
        return line_byte_ranges_by_line_number;
    }
    let mut offset = 0;
    for (line, line_number) in file_bytes
        .split_inclusive(|byte| *byte == b'\n')
        .zip(1_u64..)
    {
        let start = offset;
        offset += line.len();
        if requested_line_numbers.peek() == Some(&line_number) {
            line_byte_ranges_by_line_number.insert(line_number, start..offset);
            requested_line_numbers.next();
        }
        if requested_line_numbers.peek().is_none() {
            break;
        }
    }
    line_byte_ranges_by_line_number
}

fn is_remote_scheme(raw: &str) -> bool {
    raw.split_once(':').is_some_and(|(scheme, _)| {
        scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
    })
}

fn validate_remote_address(raw: &str) -> Result<(), ValueError> {
    if raw
        .chars()
        .any(|character| character.is_control() || character.is_whitespace() || character == '\\')
    {
        return Err(ValueError::InvalidPath);
    }
    let (_, suffix) = raw.split_once(':').ok_or(ValueError::InvalidPath)?;
    let remaining = suffix.strip_prefix("//").ok_or(ValueError::InvalidPath)?;
    let authority = remaining.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() {
        return Err(ValueError::InvalidPath);
    }
    Ok(())
}

fn parse_line_range(fragment: &str) -> Result<LineRange, ValueError> {
    let (start, end) = fragment
        .strip_prefix('L')
        .and_then(|fragment| fragment.split_once("-L"))
        .ok_or(ValueError::InvalidRange)?;
    if [start, end]
        .iter()
        .any(|number| number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return Err(ValueError::InvalidRange);
    }
    LineRange::new(
        start.parse().map_err(|_| ValueError::InvalidRange)?,
        end.parse().map_err(|_| ValueError::InvalidRange)?,
    )
}

#[cfg(test)]
#[path = "source_test.rs"]
mod tests;
