use super::{KnowledgeId, ValueError};
use std::collections::BTreeSet;

#[test]
fn knowledge_ids_support_exact_canonical_text_lookup() {
    // Given: the stored identity normalizes path components but preserves case and the anchor.
    let ids = BTreeSet::from([KnowledgeId::parse("./Notes.md#intro").unwrap()]);

    // When / Then: only the canonical text compares equal to the stored identity.
    assert!(ids.contains("Notes.md#intro"));
    assert!(!ids.contains("notes.md#intro"));
    assert!(!ids.contains("Notes.md"));
    assert!(!ids.contains("./Notes.md#intro"));
}

#[test]
fn knowledge_ids_preserve_canonical_text_and_normalize_only_the_path() {
    // Given: equivalent canonical and noncanonical spellings with a Unicode path.
    for raw in ["Doc/тема.markdown#A_1", "Doc//./tmp/../тема.markdown#A_1"] {
        // When: a caller parses the complete knowledge identity.
        let id = KnowledgeId::parse(raw).unwrap();

        // Then: the path is canonical and anchor spelling is preserved.
        assert_eq!(id.as_str(), "Doc/тема.markdown#A_1");
    }
}

#[test]
fn knowledge_ids_preserve_validation_errors_for_both_path_spellings() {
    // Given: each spelling contains an invalid suffix, anchor or path component.
    for (raw, expected) in [
        ("file.txt#ok", ValueError::InvalidPath),
        ("./file.txt#ok", ValueError::InvalidPath),
        ("bad.txt#L1-L2", ValueError::InvalidAnchor),
        ("../bad.txt#L1-L2", ValueError::InvalidAnchor),
        ("bad\0.md#ok", ValueError::InvalidPath),
        ("dir/../../file.md#ok", ValueError::InvalidPath),
    ] {
        // When / Then: anchor errors still precede path errors.
        assert_eq!(KnowledgeId::parse(raw), Err(expected));
    }
}
