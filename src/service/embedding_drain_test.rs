use super::EmbeddingDrainService;
use crate::{
    build_embedding_provider,
    domain::Sha256,
    filesystem::LocalFileSystem,
    markdown::MarkdownParser,
    process::SystemClock,
    service::{
        EmbeddingConfig, EmbeddingError, EmbeddingErrorKind, EmbeddingResult, EmbeddingService,
        TransactionError, VectorDatabase, VectorOutcome,
    },
    storage::open_test_storage,
};
use rusqlite::Connection;
use tempfile::TempDir;

#[test]
fn reservation_joins_the_shared_vector_scope_and_rolls_back_with_its_parent() {
    // Given: a ready document index and an independent vector observer.
    let root = TempDir::new().unwrap();
    let storage =
        open_test_storage(&root.path().join("cache"), &root.path().join("vectors")).unwrap();
    let config = EmbeddingConfig::parse(
        br#"{"provider":"ollama","model":"test","parameters":{"base_url":"http://localhost/api"},"max_retries":0}"#,
    ).unwrap();
    let vectors = &storage.vector_storage;
    vectors.reset_vectors(None, &config.get_identity()).unwrap();
    let filesystem = LocalFileSystem::new(root.path()).unwrap();
    let inference = EmbeddingService::new(build_embedding_provider().unwrap());
    let clock = SystemClock::new();
    let drain = EmbeddingDrainService::new(
        &storage.cache_storage,
        vectors,
        &filesystem,
        &MarkdownParser,
        &inference,
        &clock,
    );
    let hash = Sha256::digest(b"joined attempt");
    let observer = Connection::open(root.path().join("vectors")).unwrap();
    // When: a nested reservation succeeds but its parent rejects the operation.
    let result = vectors.with_write_tx(&config.get_identity(), || -> EmbeddingResult<()> {
        assert!(matches!(
            drain.reserve(&config, &hash)?,
            VectorOutcome::Current(true)
        ));
        assert_eq!(get_failure_count(&observer), 0);
        Err(EmbeddingError::new(EmbeddingErrorKind::Input))
    });
    // Then: the parent error rolls back the attempt.
    assert!(matches!(
        result,
        Err(TransactionError::Operation(error)) if error.get_kind() == EmbeddingErrorKind::Input
    ));
    assert_eq!(get_failure_count(&observer), 0);
    // When / Then: a fresh reservation succeeds and persists exactly one attempt.
    assert!(matches!(
        drain.reserve(&config, &hash).unwrap(),
        VectorOutcome::Current(true)
    ));
    assert_eq!(
        observer
            .query_row("select attempts from embed_failures", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        1
    );
}

fn get_failure_count(observer: &Connection) -> i64 {
    observer
        .query_row("select count(*) from embed_failures", [], |row| row.get(0))
        .unwrap()
}
