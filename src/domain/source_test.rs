use super::{LineRange, LocalSource, RepoPath, map_line_ranges_to_byte_ranges};
use super::{SourceChange, SourceDiff, SourceHunk};

#[test]
fn batch_ranges_preserve_exact_line_bytes() {
    // Given: whole-file, complete and incomplete line ranges over mixed line endings.
    let line_ranges = [
        None,
        Some(LineRange::new(1, 1).unwrap()),
        Some(LineRange::new(2, 2).unwrap()),
        Some(LineRange::new(2, 3).unwrap()),
        Some(LineRange::new(3, 4).unwrap()),
    ];

    // When / Then: exact byte ranges preserve line endings and reject the incomplete line range.
    assert_eq!(
        map_line_ranges_to_byte_ranges(b"a\r\nb\nlast", &line_ranges),
        vec![Some(0..9), Some(0..3), Some(3..5), Some(3..9), None]
    );
}

#[test]
fn batch_ranges_distinguish_empty_files_from_missing_lines() {
    // Given: ranges address the whole empty file and its first line.
    let line_ranges = [None, Some(LineRange::new(1, 1).unwrap())];

    // When / Then: only the whole file has an empty byte range.
    assert_eq!(
        map_line_ranges_to_byte_ranges(b"", &line_ranges),
        vec![Some(0..0), None]
    );
}

#[test]
fn batch_ranges_do_not_add_an_empty_line_after_trailing_lf() {
    // Given: ranges address the first and second lines of a file ending in a line feed.
    let line_ranges = [
        Some(LineRange::new(1, 1).unwrap()),
        Some(LineRange::new(2, 2).unwrap()),
    ];

    // When / Then: the trailing line feed belongs to the first line and adds no second line.
    assert_eq!(
        map_line_ranges_to_byte_ranges(b"a\n", &line_ranges),
        vec![Some(0..2), None]
    );
}

#[test]
fn batch_ranges_preserve_binary_bytes_and_line_range_order_with_duplicates() {
    // Given: unordered and repeated line ranges over binary bytes and mixed line endings.
    let line_ranges = [
        Some(LineRange::new(3, 3).unwrap()),
        Some(LineRange::new(1, 2).unwrap()),
        None,
        Some(LineRange::new(3, 3).unwrap()),
        Some(LineRange::new(1, 1).unwrap()),
        None,
    ];

    // When / Then: byte ranges preserve binary content, line range order and duplicates.
    assert_eq!(
        map_line_ranges_to_byte_ranges(b"\xff\0\r\n\n\x80", &line_ranges),
        vec![
            Some(5..6),
            Some(0..5),
            Some(0..6),
            Some(5..6),
            Some(0..4),
            Some(0..6),
        ]
    );
}

#[test]
fn batch_ranges_handle_maximum_line_numbers_without_overflow() {
    // Given: line ranges containing maximum line numbers and one available line.
    let line_ranges = [
        Some(LineRange::new(1, u64::MAX).unwrap()),
        Some(LineRange::new(u64::MAX, u64::MAX).unwrap()),
        Some(LineRange::new(1, 1).unwrap()),
    ];

    // When / Then: unavailable ranges return None without overflowing.
    assert_eq!(
        map_line_ranges_to_byte_ranges(b"a\n", &line_ranges),
        vec![None, None, Some(0..2)]
    );
}

#[test]
fn batch_ranges_accept_empty_line_range_lists() {
    // Given: nonempty and empty files with no line ranges.
    // When / Then: both selections return no byte ranges.
    assert!(map_line_ranges_to_byte_ranges(b"a\nb\n", &[]).is_empty());
    assert!(map_line_ranges_to_byte_ranges(b"", &[]).is_empty());
}

#[test]
fn batch_ranges_match_independent_selection_for_small_binary_arrays() {
    // Given: all small binary arrays and ordered line ranges including unavailable lines.
    let mut line_ranges = vec![None];
    for start in 1..=7 {
        for end in start..=8 {
            line_ranges.push(Some(LineRange::new(start, end).unwrap()));
        }
    }
    line_ranges.reverse();
    let alphabet = [0, b'\n', b'\r', 0xff];
    for length in 0..=6 {
        for mut encoded in 0..alphabet.len().pow(length) {
            let mut bytes = Vec::new();
            for _ in 0..length {
                bytes.push(alphabet[encoded % alphabet.len()]);
                encoded /= alphabet.len();
            }

            // When / Then: each batch selection matches the independent single-source selection.
            verify_batch_selection(&bytes, &line_ranges);
        }
    }
}

#[test]
fn diff_selects_only_changed_lines_inside_the_binding() {
    // Given: a binding covering lines twenty through thirty of a numbered file.
    let lines: Vec<_> = (1..=35).map(|number| format!("{number}\n")).collect();
    let before = lines.concat();
    let source = LocalSource::parse("file#L20-L30").unwrap();
    for (index, remove, inserted, expected) in [
        (24, 1, "replacement\n", true),
        (29, 1, "", true),
        (19, 0, "inserted\n", true),
        (30, 1, "replacement\n", false),
        (4, 0, "inserted\n", false),
        (18, 1, "", false),
    ] {
        let after = format!(
            "{}{inserted}{}",
            lines[..index].concat(),
            lines[index + remove..].concat()
        );
        // When: the full files are aligned before the binding is selected.
        let change =
            SourceDiff::new(Some(before.as_bytes()), Some(after.as_bytes())).get_change(&source);
        // Then: only insertions and deletions within the binding produce hunks.
        assert_eq!(matches!(change, SourceChange::Text(_)), expected, "{index}");
    }
}

#[test]
fn diff_prefers_deletion_and_preserves_exact_line_bytes() {
    // Given: two equally short alignments with different common lines.
    let diff = SourceDiff::new(Some(b"x\r\ny\nz"), Some(b"y\nx\r\nz"));
    // When: all changes are selected.
    let change = diff.get_change(&LocalSource::parse("file").unwrap());
    // Then: the first old line is deleted and inserted again after the common line.
    assert_eq!(
        change,
        SourceChange::Text(vec![
            SourceHunk {
                old_line_num: 1,
                new_line_num: 1,
                old_lines: vec!["x\r\n".into()],
                new_lines: vec![]
            },
            SourceHunk {
                old_line_num: 3,
                new_line_num: 2,
                old_lines: vec![],
                new_lines: vec!["x\r\n".into()]
            },
        ])
    );
}

#[test]
fn diff_distinguishes_empty_binary_missing_and_incomplete_sources() {
    // Given: complete, partial and absent source versions.
    let whole = LocalSource::parse("file").unwrap();
    let range = LocalSource::parse("file#L2-L3").unwrap();
    // When / Then: empty files can be added or removed and missing versions stay unavailable.
    for (before, after) in [(Some(&b""[..]), None), (None, Some(&b""[..]))] {
        assert_eq!(
            SourceDiff::new(before, after).get_change(&whole),
            SourceChange::Text(vec![])
        );
    }
    assert_eq!(
        SourceDiff::new(None, None).get_change(&whole),
        SourceChange::Unavailable
    );
    // When / Then: only complete addressed bytes decide binary omission and equality.
    for bytes in [&b"bad\0"[..], &b"\xff"[..]] {
        assert_eq!(
            SourceDiff::new(None, Some(bytes)).get_change(&whole),
            SourceChange::NonText
        );
    }
    assert_eq!(
        SourceDiff::new(Some(b"a\nb\nc"), Some(b"x\nb\nc")).get_change(&range),
        SourceChange::Unchanged
    );
    assert_eq!(
        SourceDiff::new(Some(b"a\nb\nc"), Some(b"b\nc")).get_change(&range),
        SourceChange::Unavailable
    );
    // When / Then: only the complete side provides changed text, including the unterminated last line.
    assert_eq!(
        SourceDiff::new(Some(b"a\nb\nc"), Some(b"a\nb\n")).get_change(&range),
        SourceChange::Text(vec![SourceHunk {
            old_line_num: 3,
            new_line_num: 3,
            old_lines: vec!["c".into()],
            new_lines: vec![]
        }])
    );
}

#[test]
fn an_empty_side_on_the_first_addressed_line_does_not_intersect() {
    // Given: insertion at new line two is positioned before old line three after a deletion.
    let diff = SourceDiff::new(Some(b"a\nb\nc\nd\n"), Some(b"b\nx\nc\ny\nd\n"));
    let source = LocalSource::parse("file#L3-L4").unwrap();
    // When: selecting the binding also includes an unrelated real insertion at new line four.
    let change = diff.get_change(&source);
    // Then: only that real insertion is reported and the empty old side emits no text.
    assert_eq!(
        change,
        SourceChange::Text(vec![SourceHunk {
            old_line_num: 4,
            new_line_num: 4,
            old_lines: vec![],
            new_lines: vec!["y\n".into()],
        }])
    );
}

#[test]
fn diff_matches_the_common_suffix_before_aligning_duplicate_lines() {
    // Given: the middle line repeats and the last two lines match exactly.
    let diff = SourceDiff::new(Some(b"x\na\na\ny"), Some(b"b\na\ny"));
    // When: the full file is selected.
    let change = diff.get_change(&LocalSource::parse("file").unwrap());
    // Then: the earlier duplicate belongs to the replacement and the common suffix stays intact.
    assert_eq!(
        change,
        SourceChange::Text(vec![SourceHunk {
            old_line_num: 1,
            new_line_num: 1,
            old_lines: vec!["x\n".into(), "a\n".into()],
            new_lines: vec!["b\n".into()],
        }])
    );
}

#[test]
fn line_changes_are_deferred_until_a_binding_needs_them() {
    // Given: a binary file with an unchanged first line and an insertion above line three.
    let diff = SourceDiff::new(Some(b"a\nb\n\0c\nd\n"), Some(b"a\nnew\nb\n\0c\nd\n"));
    let first = LocalSource::parse("file#L1-L1").unwrap();
    let whole = LocalSource::parse("file").unwrap();
    let shifted = LocalSource::parse("file#L3-L3").unwrap();
    // When: equal addressed bytes and a confirmed whole-file binary change need no alignment.
    assert_eq!(diff.get_change(&first), SourceChange::Unchanged);
    assert_eq!(diff.get_change(&whole), SourceChange::NonText);
    assert!(diff.line_changes.get().is_none());
    // Then: the ranged binary binding needs locations to rule out the insertion above it.
    assert_eq!(diff.get_change(&shifted), SourceChange::Unchanged);
    let alignment = diff.line_changes.get().unwrap();
    let inserted = LocalSource::parse("file#L2-L2").unwrap();
    assert!(matches!(diff.get_change(&inserted), SourceChange::Text(_)));
    assert!(std::ptr::eq(alignment, diff.line_changes.get().unwrap()));
}

#[test]
fn diff_clips_both_sides_and_ignores_binary_bytes_outside_the_binding() {
    // Given: a three-line replacement with binary bytes in the first line of each version.
    let diff = SourceDiff::new(Some(b"\0old\nb\nc\n"), Some(b"\xffnew\nB\r\nC"));
    // When: the same alignment is reused for two overlapping bindings.
    let last_two = diff.get_change(&LocalSource::parse("file#L2-L3").unwrap());
    let first_two = diff.get_change(&LocalSource::parse("file#L1-L2").unwrap());
    // Then: only the first binding can emit text and its hunk starts at absolute line two.
    assert_eq!(
        last_two,
        SourceChange::Text(vec![SourceHunk {
            old_line_num: 2,
            new_line_num: 2,
            old_lines: vec!["b\n".into(), "c\n".into()],
            new_lines: vec!["B\r\n".into(), "C".into()],
        }])
    );
    assert_eq!(first_two, SourceChange::NonText);
}

fn verify_batch_selection(bytes: &[u8], line_ranges: &[Option<LineRange>]) {
    let ranges = map_line_ranges_to_byte_ranges(bytes, line_ranges);
    assert_eq!(ranges.len(), line_ranges.len());
    for (range, lines) in ranges.into_iter().zip(line_ranges) {
        let local_source = LocalSource {
            path: RepoPath::parse("source.bin").unwrap(),
            lines: *lines,
        };
        let map_byte_range_to_bytes = |range| &bytes[range];
        let actual = range.map(map_byte_range_to_bytes);
        assert_eq!(
            actual,
            local_source.select_bytes(bytes),
            "{lines:?} over {bytes:?}"
        );
    }
}
