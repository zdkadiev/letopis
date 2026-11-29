use super::KnowledgeId;
use std::collections::BTreeSet;

#[test]
fn knowledge_ids_support_exact_canonical_text_lookup() {
    // Given: the stored ID normalizes path components but preserves case and the anchor.
    let ids = BTreeSet::from([KnowledgeId::parse("./Notes.md#intro").unwrap()]);

    // When / Then: only the canonical address compares equal to the stored ID.
    assert!(ids.contains("Notes.md#intro"));
    assert!(!ids.contains("notes.md#intro"));
    assert!(!ids.contains("Notes.md"));
    assert!(!ids.contains("./Notes.md#intro"));
}
