use crate::support::storage::get_current;
use letopis::service::StorageError;
use letopis::service::{CacheDatabase, StorageReader, VectorDatabase};
use support::storage::{Databases, open_storage};
mod support;

use letopis::{
    domain::{EdgeTarget, Sha256, SourceUri},
    service::{
        DocumentErrorKind, EmbeddingFailure, NodeMetadata, Refresher, SourceMetadata, VectorOutcome,
    },
    wire_document_refresher,
};
use rusqlite::{Connection, params};
use std::{fs, os::unix::fs::MetadataExt};
use support::documents::{DocumentRepo, State, build_external, build_whole};

const RANGE: &str = "source.txt#L2-L3";
const PRESERVED_PATHS: [&str; 6] = [
    "remote.md",
    ".git/HEAD",
    ".git/config",
    ".git/index",
    ".letopis/config.json",
    ".letopis/embed.lock",
];

#[test]
fn derive_minimum_from_effective_references() {
    // Given: equivalent spellings and duplicate links share one range identity.
    let repo = DocumentRepo::new();
    repo.write("source.txt", b"one\ntwo\nthree\n");
    let duplicate = build_external(3, "./source.txt#L02-L03", "EarlyToken");
    repo.write(
        "early.md",
        format!("{duplicate}[again]({RANGE} \"letopis:type=external;path={RANGE}\")\n"),
    );
    repo.write("late.md", build_external(8, RANGE, "LateToken"));
    let mut refresher = wire_document_refresher(repo.get_root()).unwrap();
    // When
    refresher.refresh(&[]).unwrap();
    let first = repo.get_state();
    // Then
    assert_eq!(get_source(&first, RANGE).uri.as_str(), "source.txt#L2-L3");
    assert_eq!(get_source(&first, RANGE).created_at, 3);
    assert_eq!(first.edges.len(), 2);

    // Given: the earliest referrer is removed.
    repo.remove("early.md");
    // When
    refresher.refresh(&[]).unwrap();
    // Then
    assert_eq!(get_source(&repo.get_state(), RANGE).created_at, 8);
    // Given
    repo.write("late.md", "<!-- letopis: {broken} -->\ninvalid\n");
    // When
    refresher.refresh(&[]).unwrap();
    let invalid = repo.get_state();
    // Then
    assert!(!invalid.get_file("late.md").valid);
    assert_eq!(get_source(&invalid, RANGE).created_at, 8);
    assert_eq!(invalid.edges.len(), 1);
    assert_eq!(invalid.edges[0].get_source().as_str(), "late.md");
    assert_eq!(
        invalid.edges[0].get_target(),
        &EdgeTarget::Source(SourceUri::parse(RANGE).unwrap())
    );
    assert_eq!(repo.search("LateToken"), ["late.md"]);

    // Given
    repo.remove("late.md");
    // When
    refresher.refresh(&[]).unwrap();
    // Then
    assert!(repo.get_state().nodes.is_empty());
    // Given
    repo.write("new.md", build_external(11, RANGE, "NewToken"));
    // When
    refresher.refresh(&[]).unwrap();
    // Then
    assert_eq!(get_source(&repo.get_state(), RANGE).created_at, 11);
}

#[test]
fn recompute_minimum_after_earliest_referrer_edit() {
    // Given
    let repo = DocumentRepo::new();
    repo.write("early.md", build_external(3, RANGE, "EarlyToken"));
    repo.write("late.md", build_external(8, RANGE, "LateToken"));
    let mut refresher = wire_document_refresher(repo.get_root()).unwrap();
    refresher.refresh(&[]).unwrap();

    repo.write("early.md", build_whole(3, "EditedToken"));
    refresher.refresh(&[]).unwrap();

    let state = repo.get_state();
    // When / Then
    assert_eq!(get_source(&state, RANGE).created_at, 8);
    assert_eq!(state.edges.len(), 1);
    assert_eq!(repo.search("EditedToken"), ["early.md"]);
}

#[test]
fn preserve_whole_and_range_nodes_when_source_file_disappears() {
    // Given
    let repo = DocumentRepo::new();
    repo.write("source.txt", b"one\ntwo\nthree\n");
    repo.write("whole.md", build_external(4, "source.txt", "WholeToken"));
    repo.write("range.md", build_external(8, RANGE, "RangeToken"));
    let mut refresher = wire_document_refresher(repo.get_root()).unwrap();
    refresher.refresh(&[]).unwrap();
    let before = repo.get_state();
    // When / Then
    assert_eq!(get_source(&before, "source.txt").created_at, 4);
    assert_eq!(get_source(&before, RANGE).created_at, 8);
    assert_eq!(before.nodes.len(), 4);

    // Touch referrers so projection observes the absent file too.
    // Given
    repo.remove("source.txt");
    repo.write(
        "whole.md",
        build_external(4, "source.txt", "StillWholeToken"),
    );
    repo.write("range.md", build_external(8, RANGE, "StillRangeToken"));
    refresher.refresh(&[]).unwrap();

    let missing = repo.get_state();
    // When / Then
    assert_eq!(missing.nodes.len(), 4);
    assert_eq!(get_source(&missing, "source.txt").hash, None);
    assert_eq!(get_source(&missing, RANGE).hash, None);
    assert_eq!(missing.edges, before.edges);
    assert_eq!(repo.search("StillWholeToken"), ["whole.md"]);
    assert_eq!(repo.search("StillRangeToken"), ["range.md"]);
}

#[test]
fn reject_source_knowledge_collision_without_publishing_or_changing_fts() {
    // Given
    let repo = DocumentRepo::new();
    repo.write("knowledge.md", build_whole(1, "OriginalToken"));
    let mut refresher = wire_document_refresher(repo.get_root()).unwrap();
    refresher.refresh(&[]).unwrap();
    let before = repo.get_state();
    repo.write(
        "referrer.md",
        build_external(2, "knowledge.md", "RejectedToken"),
    );

    // When
    let error = refresher.refresh(&[]).unwrap_err();

    // Then
    assert_eq!(error.get_kind(), DocumentErrorKind::InvalidRequest);
    assert_eq!(repo.get_state(), before);
    assert_eq!(repo.search("OriginalToken"), ["knowledge.md"]);
    assert!(repo.search("RejectedToken").is_empty());
}

#[test]
fn rebuild_source_identity_from_canonical_files() {
    // Given: local, ranged and remote references with two spellings of the same range.
    let repo = DocumentRepo::new();
    repo.write("source.txt", b"one\ntwo\nthree\n");
    repo.write(
        "a.md",
        build_external(3, "./source.txt#L02-L03", "EarlyToken"),
    );
    repo.write("b.md", build_external(8, RANGE, "LaterToken"));
    repo.write("whole.md", build_external(5, "source.txt", "WholeToken"));
    repo.write(
        "remote.md",
        build_external(7, "https://Host/a", "RemoteToken"),
    );
    // When: publish the marked documents.
    refresh_once(&repo);
    let before = collect_sources(&repo.get_state());
    let expected = vec![
        ("https://Host/a".to_owned(), 7),
        ("source.txt".to_owned(), 5),
        ("source.txt#L2-L3".to_owned(), 3),
    ];
    // Then: the initial projection has one canonical range with the earliest timestamp.
    assert_eq!(before, expected);
    let vectors = fs::read(repo.get_root().join(".letopis/vectors.db")).unwrap();

    // When: rebuild the cache after all connections and readers have left scope.
    remove_fixture_cache(&repo);
    refresh_once(&repo);

    // Then: the rebuilt projection preserves sources, vectors and both searchable documents.
    assert_eq!(collect_sources(&repo.get_state()), expected);
    assert_eq!(
        fs::read(repo.get_root().join(".letopis/vectors.db")).unwrap(),
        vectors
    );
    assert_eq!(repo.search("EarlyToken"), ["a.md"]);
    assert_eq!(repo.search("LaterToken"), ["b.md"]);
}

#[test]
fn repair_legacy_url_only_after_explicit_cache_rebuild() {
    // Given: a legacy URL projection from the previous parser.
    let repo = DocumentRepo::new();
    repo.write(
        "remote.md",
        build_external(7, "https://Host/a", "RemoteToken"),
    );
    repo.run_git(&["add", "remote.md"]);
    refresh_once(&repo);
    write_preserved_files(&repo);
    let canonical = get_preserved_files(&repo);
    let identity = Sha256::digest(b"existing vector configuration");
    let hash = Sha256::digest(b"durable vector");
    let failure_hash = Sha256::digest(b"attempt sentinel");
    seed_vector_sentinels(&repo, &identity, &hash, &failure_hash);
    seed_legacy_address(&repo);
    let vectors = fs::read(repo.get_root().join(".letopis/vectors.db")).unwrap();

    // This explicit fixture-only upgrade is the compatibility boundary.
    let lock = get_index_lock(&repo);
    remove_fixture_cache(&repo);
    // When / Then: the cache is explicitly rebuilt; the repaired URL appears only after rebuilding.
    assert_eq!(get_index_lock(&repo), lock);
    refresh_once(&repo);
    assert_eq!(get_index_lock(&repo).0, lock.0);

    let state = repo.get_state();
    let remote = get_source(&state, "https://Host/a");
    assert_eq!(remote.uri.as_str(), "https://Host/a");
    assert_eq!(remote.created_at, 7);
    assert_eq!(collect_sources(&state), [("https://Host/a".to_owned(), 7)]);
    assert_eq!(get_preserved_files(&repo), canonical);
    assert_eq!(
        fs::read(repo.get_root().join(".letopis/vectors.db")).unwrap(),
        vectors
    );
    let storage = open_fixture_storage(&repo);
    storage
        .cache
        .with_read_tx(|| {
            let view = &storage.cache;
            let preserved_vector = unwrap_current(
                view.vector_keys_get_by_search_hash(&identity, &hash)
                    .unwrap(),
            );
            assert_eq!(preserved_vector, Some(vec![1.0, 0.0, 0.0]));
            assert_eq!(
                unwrap_current(
                    view.embed_failures_get_by_search_hash(&identity, &failure_hash)
                        .unwrap()
                ),
                Some(EmbeddingFailure {
                    search_hash: failure_hash,
                    attempts: 1,
                    error: Some("preserved failure sentinel".to_owned()),
                })
            );

            Ok::<_, StorageError>(())
        })
        .unwrap();
}

fn get_source<'a>(state: &'a State, address: &str) -> &'a SourceMetadata {
    let NodeMetadata::Source(source) = &state.get_node(address).metadata else {
        panic!("expected source metadata")
    };
    source
}

fn collect_sources(state: &State) -> Vec<(String, u64)> {
    let mut sources: Vec<_> = state
        .nodes
        .iter()
        .filter_map(|node| match &node.metadata {
            NodeMetadata::Source(source) => {
                Some((source.uri.as_str().to_owned(), source.created_at))
            }
            NodeMetadata::Knowledge(_) => None,
        })
        .collect();
    sources.sort();
    sources
}

fn refresh_once(repo: &DocumentRepo) {
    wire_document_refresher(repo.get_root())
        .unwrap()
        .refresh(&[])
        .unwrap();
}

fn remove_fixture_cache(repo: &DocumentRepo) {
    for name in [
        "cache.db",
        "cache.db-wal",
        "cache.db-shm",
        "cache.db-journal",
    ] {
        let path = repo.get_root().join(".letopis").join(name);
        if path.exists() {
            fs::remove_file(path).unwrap();
        }
    }
}

fn write_preserved_files(repo: &DocumentRepo) {
    repo.write(".letopis/config.json", br#"{"embedding_model":{"enabled":false,"provider":null,"model":null,"parameters":{},"max_retries":0}}"#);
    repo.write(".letopis/index.lock", b"fixture-index-lock\n");
    repo.write(".letopis/embed.lock", b"fixture-embed-lock\n");
}

fn get_preserved_files(repo: &DocumentRepo) -> Vec<Vec<u8>> {
    PRESERVED_PATHS
        .iter()
        .map(|path| fs::read(repo.get_root().join(path)).unwrap())
        .collect()
}

fn seed_vector_sentinels(
    repo: &DocumentRepo,
    identity: &Sha256,
    hash: &Sha256,
    failure_hash: &Sha256,
) {
    let storage = open_fixture_storage(repo);
    storage.vectors.reset_vectors(None, identity).unwrap();
    storage
        .vectors
        .with_write_tx(identity, || {
            let unit = &storage.vectors;
            unit.store_vector(hash, &[1.0, 0.0, 0.0], 3).unwrap();
            assert!(
                unit.embed_failures_upsert_by_search_hash_and_attempts(failure_hash, 3)
                    .unwrap()
            );
            assert!(
                unit.embed_failures_update_by_search_hash(
                    failure_hash,
                    "preserved failure sentinel"
                )
                .unwrap()
            );

            Ok::<_, StorageError>(())
        })
        .map(get_current)
        .unwrap();
}

fn open_fixture_storage(
    repo: &DocumentRepo,
) -> Databases<impl CacheDatabase + use<>, impl VectorDatabase + use<>> {
    open_storage(
        &repo.get_root().join(".letopis/cache.db"),
        &repo.get_root().join(".letopis/vectors.db"),
    )
    .unwrap()
}

fn unwrap_current<T>(outcome: VectorOutcome<T>) -> T {
    let VectorOutcome::Current(value) = outcome else {
        panic!("unexpected vector identity change")
    };
    value
}

fn seed_legacy_address(repo: &DocumentRepo) {
    let mut connection = Connection::open(repo.get_root().join(".letopis/cache.db")).unwrap();
    let transaction = connection.transaction().unwrap();
    transaction
        .execute(
            "update nodes set uri=?1 where uri=?2",
            params!["https:/Host/a", "https://Host/a"],
        )
        .unwrap();
    transaction.commit().unwrap();
    let cached: String = connection
        .query_row("select uri from nodes where kind=?1", ["source"], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(cached, "https:/Host/a");
}

fn get_index_lock(repo: &DocumentRepo) -> (u64, Vec<u8>) {
    let path = repo.get_root().join(".letopis/index.lock");
    (fs::metadata(&path).unwrap().ino(), fs::read(path).unwrap())
}
