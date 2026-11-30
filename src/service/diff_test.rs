use super::DiffService;
use crate::{
    domain::{CommitOid, Sha256},
    filesystem::LocalFileSystem,
    git::GitRepository,
    process_test_support::{ObjectFormat, TempRepo},
    service::{
        CacheDatabase, CommandErrorKind, DiffRequest, DiffSourceState, FileError, FileErrorKind,
        FileReader, MockFileReader, MockRefresher, SourceDiffer, TransactionRequirement,
    },
    storage::{CacheStorage, open_test_storage},
    utils::SERVICE_DIRECTORY,
    wire_document_refresher_with_storage,
};
use std::{error::Error, fs, io, path::Path, rc::Rc};

#[test]
fn one_working_capture_serves_multiple_owners_ranges_and_bases() {
    // Given: two owners reference the same path, but only the older basis differs.
    let repo = create_repository();
    let root = repo.get_root();
    let newer_tree = repo.get_oid(&["rev-parse", "HEAD^{tree}"], None);
    let older_tree = repo.get_oid(&["rev-parse", "HEAD~1^{tree}"], None);
    write_note(root, "older.md", &older_tree, &["a.txt", "a.txt#L1-L1"]);
    write_note(root, "fresh.md", &newer_tree, &["a.txt#L1-L1"]);
    let mut service = create_service(root);
    let filesystem = LocalFileSystem::new(root).unwrap();
    let mut files = MockFileReader::new();
    files
        .expect_file_get_by_path()
        .withf(|path| path == Path::new("a.txt"))
        .once()
        .returning_st(move |path| filesystem.file_get_by_path(path));
    service.file_reader = Box::new(files);

    // When: diff compares each owner to its own declared tree.
    let report = service.diff(&DiffRequest::default()).unwrap();

    // Then: only the older owner changed and both its bindings use the single captured file.
    assert!(report.problems.is_empty());
    assert_eq!(report.elements.len(), 1);
    let element = &report.elements[0];
    assert_eq!(element.element_id.as_str(), "older.md");
    assert_eq!(
        element.source_snapshot.as_ref().unwrap().as_str(),
        older_tree
    );
    let addresses: Vec<_> = element
        .sources
        .iter()
        .map(|source| source.address.as_str())
        .collect();
    assert_eq!(addresses, ["a.txt", "a.txt#L1-L1"]);
}

#[test]
fn checkout_movement_during_working_file_capture_invalidates_the_result() {
    // Given: a working source is changed and its read moves HEAD to an earlier commit.
    let repo = create_repository();
    let root = repo.get_root();
    let basis = repo.get_oid(&["rev-parse", "HEAD^{tree}"], None);
    write_note(root, "note.md", &basis, &["a.txt"]);
    fs::write(root.join("a.txt"), b"working edit\n").unwrap();
    let mut service = create_service(root);
    let moving_repo = Rc::clone(&repo);
    let filesystem = LocalFileSystem::new(root).unwrap();
    let mut files = MockFileReader::new();
    files
        .expect_file_get_by_path()
        .once()
        .returning_st(move |path| {
            let captured = filesystem.file_get_by_path(path)?;
            moving_repo.run_git_successfully(&["update-ref", "HEAD", "HEAD~1"], None);
            Ok(captured)
        });
    service.file_reader = Box::new(files);

    // When: diff compares the original checkout to working files while HEAD moves.
    let error = service
        .diff(&DiffRequest {
            from: Some("HEAD".into()),
            ..Default::default()
        })
        .unwrap_err();

    // Then: the service returns a retryable diagnostic and releases its read scope.
    assert_eq!(error.get_kind(), CommandErrorKind::InternalError);
    assert!(error.get_message().contains("retry"));
    service
        .cache
        .verify_transaction_scope(TransactionRequirement::Inactive)
        .unwrap();
}

#[test]
fn late_file_access_failure_keeps_its_cause_and_releases_the_cache_read() {
    // Given: the first path differs and the second file capture fails with a private cause.
    let repo = create_repository();
    let root = repo.get_root();
    let basis = repo.get_oid(&["rev-parse", "HEAD~1^{tree}"], None);
    write_note(root, "note.md", &basis, &["a.txt", "z.txt"]);
    let mut service = create_service(root);
    let mut sequence = mockall::Sequence::new();
    let mut files = MockFileReader::new();
    let filesystem = LocalFileSystem::new(root).unwrap();
    files
        .expect_file_get_by_path()
        .withf(|path| path == Path::new("a.txt"))
        .once()
        .in_sequence(&mut sequence)
        .returning_st(move |path| filesystem.file_get_by_path(path));
    files
        .expect_file_get_by_path()
        .withf(|path| path == Path::new("z.txt"))
        .once()
        .in_sequence(&mut sequence)
        .returning(|_| {
            Err(FileError::new_with_cause(
                FileErrorKind::Io,
                io::Error::new(io::ErrorKind::PermissionDenied, "private source cause"),
            ))
        });
    service.file_reader = Box::new(files);

    // When: the later capture fails after the preceding binding has been compared.
    let error = service.diff(&DiffRequest::default()).unwrap_err();

    // Then: the command preserves the private cause and leaves the storage owner inactive.
    assert_eq!(error.get_kind(), CommandErrorKind::InternalError);
    assert!(!error.get_message().contains("private source cause"));
    assert_eq!(
        error.source().unwrap().source().unwrap().to_string(),
        "private source cause"
    );
    service
        .cache
        .verify_transaction_scope(TransactionRequirement::Inactive)
        .unwrap();
}

#[test]
fn explicit_revisions_keep_the_resolved_objects_when_a_ref_moves_during_refresh() {
    // Given: a branch points at the older of two commits and an owner references their changed file.
    let repo = create_repository();
    let root = repo.get_root();
    let older = repo.get_oid(&["rev-parse", "HEAD~1"], None);
    let newer = repo.get_oid(&["rev-parse", "HEAD"], None);
    let basis = repo.get_oid(&["rev-parse", "HEAD^{tree}"], None);
    repo.run_git_successfully(&["update-ref", "refs/heads/start", &older], None);
    write_note(root, "note.md", &basis, &["a.txt"]);
    let mut service = create_service(root);
    let mut refresher = MockRefresher::new();
    let moving_repo = Rc::clone(&repo);
    let mut original = service.refresher;
    refresher
        .expect_refresh()
        .once()
        .returning_st(move |paths| {
            moving_repo.run_git_successfully(&["update-ref", "refs/heads/start", "HEAD"], None);
            original.refresh(paths)
        });
    service.refresher = Box::new(refresher);

    // When: the named start moves after the boundaries were resolved and before file reads.
    let report = service
        .diff(&DiffRequest {
            from: Some("refs/heads/start".into()),
            to: Some("HEAD".into()),
            ..Default::default()
        })
        .unwrap();

    // Then: both the reported identities and file comparison still use the original commits.
    assert_eq!(report.from, Some(CommitOid::parse(&older).unwrap()));
    assert_eq!(report.to, Some(CommitOid::parse(&newer).unwrap()));
    assert!(report.problems.is_empty());
    assert_eq!(report.elements.len(), 1);
    let element = &report.elements[0];
    assert_eq!(element.element_id.as_str(), "note.md");
    let DiffSourceState::Available { source_hash } = element.sources[0].after else {
        panic!("the final commit contains the addressed source");
    };
    assert_eq!(
        source_hash,
        Sha256::parse("66ed1142ab3b2f1cdb29e8b81c9471444a5d9e6fb657a54d089073ab8bd34e27").unwrap()
    );
}

fn create_service(root: &Path) -> DiffService<CacheStorage> {
    let git = GitRepository::open(root, &[SERVICE_DIRECTORY]).unwrap();
    let directory = root.join(SERVICE_DIRECTORY);
    fs::create_dir_all(&directory).unwrap();
    let storage =
        open_test_storage(&directory.join("cache.db"), &directory.join("vectors.db")).unwrap();
    let cache = Rc::new(storage.cache_storage);
    let refresher = wire_document_refresher_with_storage(
        git.clone(),
        LocalFileSystem::new(root).unwrap(),
        Rc::clone(&cache),
    )
    .unwrap();
    DiffService {
        refresher: Box::new(refresher),
        cache,
        revisions: Box::new(git.clone()),
        snapshots: Box::new(git),
        file_reader: Box::new(LocalFileSystem::new(root).unwrap()),
    }
}

fn create_repository() -> Rc<TempRepo> {
    let repo = Rc::new(TempRepo::new(ObjectFormat::Sha1));
    let root = repo.get_root();
    fs::write(root.join("a.txt"), b"first version\n").unwrap();
    fs::write(root.join("z.txt"), b"unchanged\n").unwrap();
    repo.run_git_successfully(&["add", "--", "a.txt", "z.txt"], None);
    repo.run_git_successfully(&["commit", "-qm", "first"], None);
    fs::write(root.join("a.txt"), b"second version\n").unwrap();
    repo.run_git_successfully(&["commit", "-qam", "second"], None);
    repo
}

fn write_note(root: &Path, owner: &str, basis: &str, sources: &[&str]) {
    let mut note = format!(
        "<!-- letopis: {{\"created_at\":3,\"source_snapshot\":\"{basis}\"}} -->\nknowledge\n"
    );
    for source in sources {
        note.push_str(&format!(
            "[source]({source} \"letopis:type=external;path={source}\")\n"
        ));
    }
    fs::write(root.join(owner), note).unwrap();
}
