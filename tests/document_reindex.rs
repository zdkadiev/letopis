mod support;
use letopis::{
    domain::Sha256,
    service::{DocumentErrorKind, NodeMetadata, Refresher},
    wire_document_refresher,
};
use rusqlite::Connection;
use std::{fs, os::unix::fs::symlink};
use support::documents::{DocumentRepo, build_external, build_whole};

#[test]
fn canonical_edge_order_determines_the_first_publication_failure() {
    // Given: a source-kind node declares a missing knowledge identity and an edge conflicting with z.md.
    let repo = DocumentRepo::new();
    repo.write("z.md", build_whole(2, "ExistingToken"));
    let mut service = wire_document_refresher(repo.get_root()).unwrap();
    let initial_outcome = service.refresh(&[]).unwrap();
    let db = Connection::open(repo.get_root().join(".letopis/cache.db")).unwrap();
    seed_edge_source(&db, &["./z.md", "a.txt"]);

    // When: the stored spellings sort differently after conversion to canonical identities.
    let error = service.reindex(&[]).unwrap_err();

    // Then: a.txt reports the missing knowledge identity first and the failed rebuild rolls back.
    assert_eq!(error.get_kind(), DocumentErrorKind::InternalError);
    assert_eq!(repo.get_state().revision, initial_outcome.revision);
}

#[test]
fn canonical_edge_aliases_from_storage_and_new_text_are_published_once() {
    // Given: stored aliases and a new knowledge element declare the same canonical source.
    let repo = DocumentRepo::new();
    let mut service = wire_document_refresher(repo.get_root()).unwrap();
    service.refresh(&[]).unwrap();
    let db = Connection::open(repo.get_root().join(".letopis/cache.db")).unwrap();
    seed_edge_source(&db, &["./a.txt", "folder/../a.txt"]);
    repo.write(
        "declarer.md",
        build_external(2, "a.txt", "NewDeclarerToken"),
    );

    // When: the new projection gives the existing source node a knowledge identity.
    let outcome = service.refresh(&[]).unwrap();

    // Then: exactly one resolved declaration is inserted for the canonical target.
    assert_eq!(outcome.files_updated, 1);
    let edge_count: i64 = db
        .query_row("select count(*) from edges", [], |row| row.get(0))
        .unwrap();
    assert_eq!(edge_count, 1);
}

#[test]
fn normalized_stored_edge_source_and_new_knowledge_link_publish_one_canonical_edge() {
    // Given: a source-kind node declares a knowledge declaration under an aliased spelling.
    let repo = DocumentRepo::new();
    repo.write("z.md", build_whole(1, "TargetToken"));
    let mut service = wire_document_refresher(repo.get_root()).unwrap();
    let initial_outcome = service.refresh(&[]).unwrap();
    let db = Connection::open(repo.get_root().join(".letopis/cache.db")).unwrap();
    db.execute(
        "insert into nodes(uri, kind, created_at) values ('./declarer.md', 'source', 1)",
        [],
    )
    .unwrap();
    db.execute(
        "insert into edges(source_id, target_id, type)
         select declarer.id, target.id, 'includes' from nodes declarer, nodes target
         where declarer.uri = './declarer.md' and target.uri = 'z.md'",
        [],
    )
    .unwrap();
    repo.write(
        "declarer.md",
        build_whole(2, "[target](z.md \"letopis:type=includes;path=z.md\")"),
    );

    // When: the new file declares the same link with the canonical source spelling.
    let outcome = service.refresh(&[]).unwrap();

    // Then: the canonical source's declaration is written once and the publication advances.
    assert_eq!(outcome.revision, initial_outcome.revision + 1);
    let edge_count: i64 = db.query_row(
        "select count(*) from edges join nodes on nodes.id = edges.source_id where nodes.uri = 'declarer.md'",
        [], |row| row.get(0)
    ).unwrap();
    assert_eq!(edge_count, 1);
}

#[test]
fn reindex_preserves_invalid_owner_and_publishes_other_file() {
    // Given.
    let repo = DocumentRepo::new();
    repo.write("source.txt", "source bytes");
    repo.write("a.md", build_external(1, "source.txt", "AlphaToken"));
    repo.write("b.md", build_whole(2, "BravoToken"));
    let mut service = wire_document_refresher(repo.get_root()).unwrap();
    service.refresh(&[]).unwrap();
    let before = repo.get_state();
    repo.write("a.md", "<!-- letopis: SECRET_INVALID -->\nBadToken");
    repo.write("b.md", build_whole(2, "CharlieToken"));
    // When.
    let outcome = service.reindex(&[]).unwrap();
    // Then.
    assert_eq!((outcome.revision, outcome.invalid_files_updated), (2, 1));
    let after = repo.get_state();
    assert_eq!(after.get_node("a.md"), before.get_node("a.md"));
    assert_eq!(after.edges, before.edges);
    assert!(!after.get_file("a.md").valid);
    assert!(
        !after
            .get_file("a.md")
            .error
            .as_ref()
            .unwrap()
            .contains("SECRET_INVALID")
    );
    assert_eq!(repo.search("AlphaToken"), ["a.md"]);
    assert_eq!(repo.search("CharlieToken"), ["b.md"]);
    assert!(repo.search("BravoToken").is_empty());
    assert!(repo.search("BadToken").is_empty());
    // A subsequent valid change must not be hidden by the invalid owner's fingerprint.
    repo.write("b.md", build_whole(2, "DeltaToken"));
    assert_eq!(service.refresh(&[]).unwrap().revision, 3);
    assert_eq!(repo.search("DeltaToken"), ["b.md"]);
}

#[test]
fn reindex_initializes_empty_and_invalid_corpus_without_inventing_history() {
    for invalid in [false, true] {
        // Given.
        let repo = DocumentRepo::new();
        if invalid {
            repo.write("a.md", "<!-- letopis: invalid -->");
            repo.write("b.md", build_whole(2, "BravoToken"));
        }
        let mut service = wire_document_refresher(repo.get_root()).unwrap();
        // When.
        let result = service.reindex(&[]).unwrap();
        // Then.
        assert_eq!(result.revision, 1);
        let state = repo.get_state();
        assert_eq!(state.nodes.len(), usize::from(invalid));
        assert_eq!(result.invalid_files_updated, usize::from(invalid));
        if invalid {
            assert!(!state.get_file("a.md").valid);
            assert_eq!(repo.search("BravoToken"), ["b.md"]);
        }
        assert!(!service.refresh(&[]).unwrap().is_published);
        assert_eq!(service.reindex(&[]).unwrap().revision, 2);
    }
}

#[test]
fn reindex_reconciles_unchanged_and_invalid_source_references() {
    // Given: only the source changes, so incremental refresh intentionally skips it.
    let repo = DocumentRepo::new();
    repo.write("source.txt", "OldSource");
    repo.write("a.md", build_external(3, "source.txt", "AlphaToken"));
    repo.write("b.md", build_external(8, "source.txt", "BravoToken"));
    let mut service = wire_document_refresher(repo.get_root()).unwrap();
    service.refresh(&[]).unwrap();
    repo.write("a.md", "<!-- letopis: invalid -->");
    service.refresh(&[]).unwrap();
    repo.write("b.md", "<!-- letopis: invalid -->");
    service.refresh(&[]).unwrap();
    repo.write("source.txt", "NewSource");
    // When.
    service.reindex(&[]).unwrap();
    // Then: even an invalid referrer contributes its old valid declaration.
    let state = repo.get_state();
    let NodeMetadata::Source(source) = &state.get_node("source.txt").metadata else {
        panic!()
    };
    assert_eq!(source.hash, Some(Sha256::digest(b"NewSource")));
    assert_eq!(source.created_at, 3);
    repo.remove("source.txt");
    service.reindex(&[]).unwrap();
    let missing = repo.get_state();
    let NodeMetadata::Source(source) = &missing.get_node("source.txt").metadata else {
        panic!()
    };
    assert_eq!(source.hash, None);
}

#[test]
fn reindex_removes_deleted_unmarked_and_orphaned_projections() {
    // Given.
    let repo = DocumentRepo::new();
    repo.write("source.txt", "Source");
    repo.write("a.md", build_external(1, "source.txt", "AlphaToken"));
    repo.write("b.md", build_whole(2, "BravoToken"));
    repo.write("c.md", build_whole(3, "CharlieToken"));
    let mut service = wire_document_refresher(repo.get_root()).unwrap();
    service.refresh(&[]).unwrap();
    repo.remove("a.md");
    repo.write("b.md", "ordinary Markdown");
    // When.
    let result = service.reindex(&[]).unwrap();
    // Then.
    assert_eq!((result.files_updated, result.files_removed), (2, 1));
    let state = repo.get_state();
    assert_eq!(state.nodes.len(), 1);
    assert!(state.edges.is_empty());
    assert!(state.get_file("b.md").valid);
    assert_eq!(repo.search("CharlieToken"), ["c.md"]);
    assert!(repo.search("AlphaToken").is_empty());
    assert!(repo.search("BravoToken").is_empty());
}

#[test]
fn reindex_source_capture_error_rolls_back_every_file() {
    // Given: retain a source binding, then replace its source with an unsafe path.
    let repo = DocumentRepo::new();
    fs::create_dir(repo.get_root().join("source")).unwrap();
    repo.write("source/source.txt", "Source");
    repo.write("a.md", build_external(1, "source/source.txt", "AlphaToken"));
    repo.write("b.md", build_whole(2, "BravoToken"));
    let mut service = wire_document_refresher(repo.get_root()).unwrap();
    service.refresh(&[]).unwrap();
    let before = repo.get_state();
    fs::remove_dir_all(repo.get_root().join("source")).unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("private.txt"), "SECRET_OUTSIDE").unwrap();
    symlink(outside.path(), repo.get_root().join("source")).unwrap();
    repo.write("b.md", build_whole(2, "ChangedToken"));
    // When: reindex observes the unsafe parent.
    let error = service.reindex(&[]).unwrap_err();
    // Then: the operation fails without changing the published state.
    assert!(!format!("{error:?}").contains("SECRET_OUTSIDE"));
    assert_eq!(repo.get_state(), before);
    assert_eq!(repo.search("AlphaToken"), ["a.md"]);
    assert_eq!(repo.search("BravoToken"), ["b.md"]);
    assert!(repo.search("ChangedToken").is_empty());
}

fn seed_edge_source(db: &Connection, target_uris: &[&str]) {
    db.execute(
        "insert into nodes(uri, kind, created_at) values ('declarer.md', 'source', 1)",
        [],
    )
    .unwrap();
    let source_id = db.last_insert_rowid();
    for target_uri in target_uris {
        db.execute(
            "insert into unresolved_edges(source_id, target_uri, type) values (?1, ?2, 'external')",
            (source_id, target_uri),
        )
        .unwrap();
    }
}
