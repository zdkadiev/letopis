use crate::support::storage::get_current;
use letopis::service::StorageError;
use letopis::service::{CacheDatabase, StorageReader, VectorDatabase};
mod support;
use letopis::{
    domain::LineRange,
    service::{
        CommandErrorKind, CommandResult, Refresher, SearchFlag, SearchLink, SearchRequest,
        Searcher, VectorOutcome,
    },
    wire_document_refresher, wire_searcher,
};
use std::{collections::BTreeMap, num::NonZeroUsize, thread};
use support::{
    embedding::{FixtureReply, HttpFixture, ResponseBarrier},
    reading::{ReadingRepo, run_with_credentials},
};

struct PausedSearch {
    barrier: ResponseBarrier,
    worker: Option<thread::JoinHandle<CommandResult<Vec<SearchLink>>>>,
}

#[test]
fn six_channel_ranks_contribute_directly_to_one_top_k() {
    // Given: three equally long documents have different term frequencies for A, B and C.
    let repo = ReadingRepo::new();
    repo.write_knowledge("x.md", "A B B C word word word word");
    repo.write_knowledge("y.md", "A A A B C C word word");
    repo.write_knowledge("z.md", "A A B B B C C C");
    let server = HttpFixture::start_by_text(BTreeMap::from([
        ("A".into(), build_axis_reply([1, 0, 0, 0])),
        ("B".into(), build_axis_reply([0, 1, 0, 0])),
        ("C".into(), build_axis_reply([0, 0, 1, 0])),
    ]));
    let config = repo.write_config("ollama", &server.get_base_url(), "fixture");
    wire_document_refresher(repo.get_root())
        .unwrap()
        .refresh(&[])
        .unwrap();
    // Equal vector lengths make the first three coordinates determine the three cosine orders.
    repo.seed_vectors(
        &config,
        &[
            ("x.md", &[3.0, 2.0, 3.0, 3.0]),
            ("y.md", &[1.0, 1.0, 2.0, 5.0]),
            ("z.md", &[2.0, 3.0, 1.0, 17.0_f32.sqrt()]),
        ],
    );
    let mut search = wire_searcher(repo.get_root()).unwrap();

    // When: A and B run together, followed by C. The repeated A earns no extra votes.
    let request = SearchRequest {
        queries: ["C", "A", "B", "A"].map(String::from).to_vec(),
        limit: NonZeroUsize::MIN,
        filters: Default::default(),
    };
    let links = search.search(&request).unwrap();

    // Then: the six lists YZX, XZY, ZXY, ZXY, ZYX, XYZ give Z 0.452232 and X 0.440774.
    // Ranking within each pair first would make X win instead.
    assert_eq!(get_link_ids(&links), ["z.md"]);
    assert_eq!(server.take_requests().len(), 3);
}

#[test]
fn next_group_can_use_a_vector_published_during_the_first_pair() {
    // Given: the first pair has no semantic matches and the last query has no text match.
    let repo = ReadingRepo::new();
    repo.write_knowledge("a.md", "first document");
    repo.write_knowledge("b.md", "second document");
    let barrier = ResponseBarrier::default();
    let server = HttpFixture::start_by_text(BTreeMap::from([
        (
            "alpha".into(),
            FixtureReply::Barrier {
                barrier: barrier.clone(),
                body: "invalid".into(),
            },
        ),
        (
            "beta".into(),
            FixtureReply::Status {
                status: 500,
                body: String::new(),
            },
        ),
        (
            "gamma".into(),
            FixtureReply::Status {
                status: 200,
                body: r#"{"model":"fixture","embeddings":[[1,0]]}"#.into(),
            },
        ),
    ]));
    let config = repo.write_config("ollama", &server.get_base_url(), "fixture");
    let revision = wire_document_refresher(repo.get_root())
        .unwrap()
        .refresh(&[])
        .unwrap()
        .revision;
    repo.seed_vectors(&config, &[("a.md", &[0.0, 1.0])]);
    let queries = ["gamma", "alpha", "beta"].map(String::from).to_vec();
    let worker = PausedSearch::spawn_queries(repo.get_root(), barrier.clone(), queries);

    // When: the background writer adds a closer vector before gamma can start.
    barrier.wait_until_entered();
    repo.seed_vectors(&config, &[("b.md", &[1.0, 0.0])]);
    let links = worker.join().unwrap();

    // Then: gamma reads both vectors, while the cache revision is unchanged.
    assert_eq!(get_link_ids(&links), ["b.md", "a.md"]);
    assert!(links.iter().all(|link| link.revision == revision));
    assert_eq!(server.take_requests().len(), 3);
    assert_can_checkpoint(&repo);
}

#[test]
fn different_knowledge_revisions_do_not_mix_links_between_groups() {
    // Given: three requests span two groups and the first model call is waiting.
    let repo = ReadingRepo::new();
    repo.write_knowledge("a.md", "alpha");
    let (server, barrier) = start_paused("ollama");
    let config = repo.write_config("ollama", &server.get_base_url(), "fixture");
    let mut refresher = wire_document_refresher(repo.get_root()).unwrap();
    let revision = refresher.refresh(&[]).unwrap().revision;
    repo.seed_vectors(&config, &[("a.md", &[1.0, 0.0])]);
    let queries = ["alpha", "beta", "gamma"].map(String::from).to_vec();
    let worker = PausedSearch::spawn_queries(repo.get_root(), barrier.clone(), queries);
    barrier.wait_until_entered();

    // When: a writer changes the knowledge publication before the next group starts.
    repo.write_knowledge("b.md", "gamma");
    let published = refresher.refresh(&[]).unwrap().revision;
    let error = worker.join().unwrap_err();

    // Then: the old metadata cannot be combined with matches from the later publication.
    assert!(published > revision);
    assert_eq!(error.get_kind(), CommandErrorKind::InternalError);
    assert_eq!(
        error.get_message(),
        "knowledge revision changed during search"
    );
    assert!(
        server
            .take_requests()
            .iter()
            .all(|request| request["input"][0] != "gamma")
    );
    assert_can_checkpoint(&repo);
}

#[test]
fn publication_during_last_task_keeps_its_pinned_revision() {
    // Given: old.md has a vector and new.md is indexed without one before the search starts.
    let repo = ReadingRepo::new();
    for (path, body) in [
        ("a.md", "alpha"),
        ("b.md", "beta"),
        ("c.md", "gamma"),
        ("old.md", "semantic"),
        ("new.md", "added"),
    ] {
        repo.write_knowledge(path, body);
    }
    let barrier = ResponseBarrier::default();
    let server = start_paused_last_query(&barrier);
    let config = repo.write_config("ollama", &server.get_base_url(), "fixture");
    let mut refresher = wire_document_refresher(repo.get_root()).unwrap();
    let old_revision = refresher.refresh(&[]).unwrap().revision;
    repo.seed_vectors(&config, &[("old.md", &[1.0, 0.0])]);
    let queries = vec!["gamma".into(), "beta".into(), "alpha".into()];
    let worker = PausedSearch::spawn_queries(repo.get_root(), barrier.clone(), queries.clone());

    // When: another writer publishes new lines, lexical membership and vectors during the second group.
    barrier.wait_until_entered();
    assert_eq!(server.take_requests().len(), 3);
    repo.write_knowledge("a.md", "alpha\nchanged");
    std::fs::remove_file(repo.get_root().join("c.md")).unwrap();
    std::fs::remove_file(repo.get_root().join("old.md")).unwrap();
    repo.write_knowledge("d.md", "gamma");
    let next_revision = refresher.refresh(&[]).unwrap().revision;
    repo.seed_vectors(&config, &[("new.md", &[1.0, 0.0])]);
    let links = worker.join().unwrap();

    // Then: every task pinned the old publication before the edit and released it after use.
    assert!(next_revision > old_revision);
    assert!(links.iter().all(|link| link.revision == old_revision));
    assert!(
        links
            .iter()
            .all(|link| link.lines == LineRange::new(1, 2).unwrap())
    );
    assert_eq!(get_link_ids(&links), ["old.md", "a.md", "b.md", "c.md"]);
    assert_can_checkpoint(&repo);

    // When: the same search opens a new view.
    let next = wire_searcher(repo.get_root())
        .unwrap()
        .search(&SearchRequest {
            filters: Default::default(),
            queries,
            limit: NonZeroUsize::new(10).unwrap(),
        })
        .unwrap();

    // Then: the new publication replaces both channels and the changed coordinates.
    assert!(next.iter().all(|link| link.revision == next_revision));
    assert_eq!(get_link_ids(&next), ["new.md", "a.md", "b.md", "d.md"]);
    assert_eq!(next[1].lines, LineRange::new(1, 3).unwrap());
    assert_can_checkpoint(&repo);
}

#[test]
fn model_reset_between_groups_keeps_only_accepted_vectors() {
    // Given: the first group favors z.md, both pending responses favor a.md.
    let repo = ReadingRepo::new();
    repo.write_knowledge("z.md", "first");
    repo.write_knowledge("a.md", "other");
    repo.write_knowledge("pending.md", "gamma");
    repo.write_knowledge("tail.md", "omega");
    let barrier = ResponseBarrier::default();
    let server = start_paused_second_group(&barrier);
    let config = repo.write_config("ollama", &server.get_base_url(), "fixture");
    let revision = wire_document_refresher(repo.get_root())
        .unwrap()
        .refresh(&[])
        .unwrap()
        .revision;
    repo.seed_vectors(&config, &[("z.md", &[1.0, 0.0]), ("a.md", &[0.0, 1.0])]);
    let queries = ["alpha", "beta", "delta", "gamma", "omega"]
        .map(String::from)
        .to_vec();
    let worker = PausedSearch::spawn_queries(repo.get_root(), barrier.clone(), queries);

    // When: another writer resets the model and records an unrelated error during inference.
    barrier.wait_until_entered();
    let next = repo.write_config("ollama", &server.get_base_url(), "next");
    repo.seed_vectors(&next, &[("tail.md", &[1.0, 0.0, 0.0])]);
    let storage = repo.open_storage();
    storage
        .vectors
        .with_write_tx(&next.get_identity(), || {
            storage
                .vectors
                .query_error_upsert_by_id(9, "new diagnostic")
        })
        .map(get_current)
        .unwrap();
    let links = worker.join().unwrap();

    // Then: the earlier vector order survives and the last query contributes only text.
    assert_eq!(
        get_link_ids(&links),
        ["z.md", "a.md", "pending.md", "tail.md"]
    );
    assert!(links.iter().all(|link| link.revision == revision));
    let requests = server.take_requests();
    assert_eq!(requests.len(), 4);
    assert!(
        requests
            .iter()
            .all(|request| request["input"][0] != "omega")
    );
    let error = storage
        .cache
        .with_read_tx(|| storage.cache.query_error_get_by_id())
        .unwrap()
        .unwrap();
    assert_eq!(error.error, "new diagnostic");
    assert_eq!(error.at, 9);
    assert_can_checkpoint(&repo);
}

#[test]
fn concurrent_publication_preserves_old_membership_coordinates_and_revision() {
    // Given
    let repo = ReadingRepo::new();
    for id in ["a.md", "b.md", "c.md"] {
        repo.write_knowledge(id, "sqlite");
    }
    let barrier = ResponseBarrier::default();
    let server = HttpFixture::start(FixtureReply::Barrier {
        barrier: barrier.clone(),
        body: r#"{"model":"fixture","embeddings":[[1,0]]}"#.into(),
    });
    let config = repo.write_config("ollama", &server.get_base_url(), "fixture");
    let revision = wire_document_refresher(repo.get_root())
        .unwrap()
        .refresh(&[])
        .unwrap()
        .revision;
    repo.seed_vectors(&config, &[("a.md", &[1.0, 0.0])]);
    let root = repo.get_root().to_owned();
    let worker = PausedSearch::spawn(&root, barrier.clone());
    barrier.wait_until_entered();
    repo.write_knowledge("a.md", "changed\ncoordinates\n");
    std::fs::remove_file(repo.get_root().join("b.md")).unwrap();
    repo.write("c.md", b"<!-- letopis: {invalid} -->\ninvalid");
    repo.write_knowledge("new.md", "sqlite");
    // When / Then
    assert!(
        wire_document_refresher(repo.get_root())
            .unwrap()
            .refresh(&[])
            .unwrap()
            .revision
            > revision
    );
    barrier.release();
    let links = worker.join().unwrap();
    assert_eq!(
        links
            .iter()
            .map(|x| x.element_id.as_str())
            .collect::<Vec<_>>(),
        ["a.md", "b.md", "c.md"]
    );
    for link in links {
        // When / Then
        assert_eq!(link.revision, revision);
        assert_eq!(link.lines, LineRange::new(1, 2).unwrap());
        assert_eq!(
            link.flags.iter().copied().collect::<Vec<_>>(),
            [SearchFlag::Stale]
        );
    }
}
#[test]
fn old_native_reader_survives_vector_schema_reset_without_new_model_candidates() {
    // Given: a pinned reader under the original two-dimensional model.
    let repo = ReadingRepo::new();
    repo.write_knowledge("a.md", "sqlite");
    wire_document_refresher(repo.get_root())
        .unwrap()
        .refresh(&[])
        .unwrap();
    let config = repo.write_config("ollama", "http://localhost/api", "fixture");
    repo.seed_vectors(&config, &[("a.md", &[1.0, 0.0])]);
    let old_storage = repo.open_storage();
    let next = old_storage
        .cache
        .with_read_tx(|| {
            let old = &old_storage.cache;
            let identity = config.get_identity();
            // When / Then: the old reader retains original dimensions and candidates across model reset.
            assert_eq!(
                old.vector_index_config_get_by_id(&identity).unwrap(),
                VectorOutcome::Current(NonZeroUsize::new(2))
            );
            let next = repo.write_config("ollama", "http://localhost/api", "next");
            repo.seed_vectors(&next, &[("a.md", &[0.0, 0.0, 1.0])]);
            let matches = old
                .vector_index_get_by_vector(&identity, &[1.0, 0.0], 2)
                .unwrap();
            let VectorOutcome::Current(matches) = matches else {
                panic!("old identity must remain pinned")
            };
            assert_eq!(matches.len(), 1);
            assert_eq!(matches[0].id.as_str(), "a.md");
            assert!(matches[0].distance.abs() < 1e-6);

            Ok::<_, StorageError>(next)
        })
        .unwrap();

    let write_storage = repo.open_storage();
    write_storage
        .vectors
        .with_write_tx(&next.get_identity(), || {
            let unit = &write_storage.vectors;
            unit.query_error_upsert_by_id(1, "new diagnostic").unwrap();

            Ok::<_, StorageError>(())
        })
        .map(get_current)
        .unwrap();
}

#[test]
fn reset_during_query_preserves_original_fts_and_new_model_diagnostic() {
    // Given: a configuration reset during query embedding.
    if run_with_credentials("reset_during_query_preserves_original_fts_and_new_model_diagnostic") {
        return;
    }
    // When / Then: the old query completes; original lexical results and new-model diagnostics survive.
    for protocol in ["ollama", "openai"] {
        let repo = ReadingRepo::new();
        repo.write_knowledge("a.md", "sqlite");
        repo.write_knowledge("b.md", "semantic");
        let (server, barrier) = start_paused(protocol);
        let config = repo.write_config(protocol, &server.get_base_url(), "fixture");
        let revision = wire_document_refresher(repo.get_root())
            .unwrap()
            .refresh(&[])
            .unwrap()
            .revision;
        repo.seed_vectors(&config, &[("a.md", &[0.0, 1.0]), ("b.md", &[1.0, 0.0])]);
        let worker = PausedSearch::spawn(repo.get_root(), barrier.clone());
        barrier.wait_until_entered();
        let next = repo.write_config(protocol, &server.get_base_url(), "next");
        repo.seed_vectors(&next, &[("b.md", &[0.0, 0.0, 1.0])]);
        let storage = repo.open_storage();
        storage
            .vectors
            .with_write_tx(&next.get_identity(), || {
                let unit = &storage.vectors;
                unit.query_error_upsert_by_id(9, "new model diagnostic")
                    .unwrap();

                Ok::<_, StorageError>(())
            })
            .map(get_current)
            .unwrap();
        barrier.release();
        let links = worker.join().unwrap();
        // When / Then: the old query completes; original lexical results and new-model diagnostics survive.
        assert_eq!(
            links
                .iter()
                .map(|x| x.element_id.as_str())
                .collect::<Vec<_>>(),
            ["a.md"]
        );
        assert_eq!(links[0].revision, revision);
        storage
            .cache
            .with_read_tx(|| {
                let read = &storage.cache;
                assert_eq!(read.meta_get_by_id().unwrap(), Some(next.get_identity()));
                assert_eq!(
                    read.query_error_get_by_id().unwrap().unwrap().error,
                    "new model diagnostic"
                );
                assert_eq!(server.take_requests().len(), 1);
                Ok::<_, StorageError>(())
            })
            .unwrap();
    }
}
#[test]
fn concurrent_vector_insert_cannot_add_membership_to_pinned_channel() {
    // Given
    if run_with_credentials("concurrent_vector_insert_cannot_add_membership_to_pinned_channel") {
        return;
    }
    let repo = ReadingRepo::new();
    repo.write_knowledge("a.md", "sqlite");
    repo.write_knowledge("b.md", "semantic");
    let (server, barrier) = start_paused("openai");
    let config = repo.write_config("openai", &server.get_base_url(), "fixture");
    let revision = wire_document_refresher(repo.get_root())
        .unwrap()
        .refresh(&[])
        .unwrap()
        .revision;
    repo.seed_vectors(&config, &[("a.md", &[0.0, 1.0])]);
    let worker = PausedSearch::spawn(repo.get_root(), barrier.clone());
    barrier.wait_until_entered();
    repo.seed_vectors(&config, &[("b.md", &[1.0, 0.0])]);
    barrier.release();
    // When
    let links = worker.join().unwrap();
    // Then
    assert_eq!(
        links
            .iter()
            .map(|x| x.element_id.as_str())
            .collect::<Vec<_>>(),
        ["a.md"]
    );
    assert_eq!(links[0].revision, revision);
    assert_eq!(server.take_requests().len(), 1);
}
#[test]
fn inference_failure_releases_read_before_subsequent_reset_and_publication() {
    // Given: an inference failure with a pinned search view.
    let repo = ReadingRepo::new();
    repo.write_knowledge("a.md", "sqlite");
    let barrier = ResponseBarrier::default();
    let server = HttpFixture::start(FixtureReply::Barrier {
        barrier: barrier.clone(),
        body: "malformed".into(),
    });
    let config = repo.write_config("ollama", &server.get_base_url(), "fixture");
    wire_document_refresher(repo.get_root())
        .unwrap()
        .refresh(&[])
        .unwrap();
    repo.seed_vectors(&config, &[("a.md", &[1.0, 0.0])]);
    let worker = PausedSearch::spawn(repo.get_root(), barrier.clone());
    barrier.wait_until_entered();
    barrier.release();
    // When: the failed query embedding completes with lexical fallback.
    let links = worker.join().unwrap();
    // Then: search returns one lexical link, stores a query diagnostic and permits reset.
    assert_eq!(links.len(), 1);
    assert!(
        {
            let scope_databases = repo.open_storage();
            scope_databases
                .cache
                .with_read_tx(|| {
                    Ok::<_, StorageError>(scope_databases.cache.query_error_get_by_id())
                })
                .unwrap()
        }
        .unwrap()
        .is_some()
    );
    let next = repo.write_config("ollama", &server.get_base_url(), "next");
    assert_eq!(
        repo.open_storage()
            .vectors
            .reset_vectors(Some(&config.get_identity()), &next.get_identity())
            .unwrap(),
        VectorOutcome::Current(true)
    );
    // Given: a new knowledge file is added after the failed query embedding.
    repo.write_knowledge("b.md", "sqlite");
    // When / Then: refresh publishes the new file and a checkpoint confirms the read was released.
    assert!(
        wire_document_refresher(repo.get_root())
            .unwrap()
            .refresh(&[])
            .unwrap()
            .is_published
    );
    assert_can_checkpoint(&repo);
}
#[test]
fn live_confinement_error_releases_read_before_subsequent_reset() {
    // Given: an in-flight search and a document parent replaced by a symlink.
    let repo = ReadingRepo::new();
    repo.write_knowledge("dir/a.md", "sqlite");
    let (server, barrier) = start_paused("ollama");
    let config = repo.write_config("ollama", &server.get_base_url(), "fixture");
    wire_document_refresher(repo.get_root())
        .unwrap()
        .refresh(&[])
        .unwrap();
    repo.seed_vectors(&config, &[("dir/a.md", &[1.0, 0.0])]);
    let worker = PausedSearch::spawn(repo.get_root(), barrier.clone());
    barrier.wait_until_entered();
    std::fs::remove_dir_all(repo.get_root().join("dir")).unwrap();
    std::os::unix::fs::symlink("/private/tmp", repo.get_root().join("dir")).unwrap();
    barrier.release();
    // When: the paused search resumes.
    let error = worker.join().unwrap_err();
    // Then: confinement fails and the read lock is released.
    assert_eq!(error.get_kind(), CommandErrorKind::InternalError);
    let next = repo.write_config("ollama", &server.get_base_url(), "next");
    assert_eq!(
        repo.open_storage()
            .vectors
            .reset_vectors(Some(&config.get_identity()), &next.get_identity())
            .unwrap(),
        VectorOutcome::Current(true)
    );
    assert_can_checkpoint(&repo);
}

#[test]
fn corrupt_declared_root_releases_read_before_inference_and_allows_new_publication() {
    // Given: a seeded search projection with a deliberately malformed source root.
    let repo = ReadingRepo::new();
    repo.write_knowledge("a.md", "sqlite");
    let server = HttpFixture::start(FixtureReply::Status {
        status: 200,
        body: r#"{"model":"fixture","embeddings":[[1,0]]}"#.into(),
    });
    let config = repo.write_config("ollama", &server.get_base_url(), "fixture");
    wire_document_refresher(repo.get_root())
        .unwrap()
        .refresh(&[])
        .unwrap();
    repo.seed_vectors(&config, &[("a.md", &[1.0, 0.0])]);
    let connection = rusqlite::Connection::open(repo.get_root().join(".letopis/cache.db")).unwrap();
    update_source_snapshot(&connection, Some("malformed"));
    // Refresh validates declared source roots before inference without decoding unrelated metadata.
    // When: search validates the persisted source roots before querying the provider.
    let error = wire_searcher(repo.get_root())
        .unwrap()
        .search(&SearchRequest {
            filters: Default::default(),
            queries: vec!["sqlite".into()],
            limit: NonZeroUsize::new(10).unwrap(),
        })
        .unwrap_err();
    // Then: malformed roots fail safely without inference and release the read view.
    assert_eq!(error.get_kind(), CommandErrorKind::InternalError);
    assert!(server.take_requests().is_empty());
    let next = repo.write_config("ollama", &server.get_base_url(), "next");
    assert_eq!(
        repo.open_storage()
            .vectors
            .reset_vectors(Some(&config.get_identity()), &next.get_identity())
            .unwrap(),
        VectorOutcome::Current(true)
    );
    // Repair deliberately malformed persisted data before asking refresh to publish it.
    update_source_snapshot(&connection, None);
    // Given: the persisted source root and canonical document are repaired.
    repo.write_knowledge("a.md", "repaired sqlite");
    // When / Then: refresh publishes the repair and permits an immediate checkpoint.
    assert!(
        wire_document_refresher(repo.get_root())
            .unwrap()
            .refresh(&[])
            .unwrap()
            .is_published
    );
    assert_can_checkpoint(&repo);
}

impl PausedSearch {
    fn spawn(root: &std::path::Path, barrier: ResponseBarrier) -> Self {
        Self::spawn_queries(root, barrier, vec!["sqlite".into()])
    }

    fn spawn_queries(
        root: &std::path::Path,
        barrier: ResponseBarrier,
        queries: Vec<String>,
    ) -> Self {
        let root = root.to_owned();
        let worker = thread::spawn(move || {
            wire_searcher(&root).unwrap().search(&SearchRequest {
                filters: Default::default(),
                queries,
                limit: NonZeroUsize::new(10).unwrap(),
            })
        });
        Self {
            barrier,
            worker: Some(worker),
        }
    }
    fn join(mut self) -> CommandResult<Vec<SearchLink>> {
        self.barrier.release();
        self.worker.take().unwrap().join().unwrap()
    }
}
impl Drop for PausedSearch {
    fn drop(&mut self) {
        self.barrier.release();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn start_paused_last_query(barrier: &ResponseBarrier) -> HttpFixture {
    let failure = FixtureReply::Status {
        status: 500,
        body: String::new(),
    };
    HttpFixture::start_by_text(BTreeMap::from([
        ("alpha".into(), failure.clone()),
        ("beta".into(), failure),
        (
            "gamma".into(),
            FixtureReply::Barrier {
                barrier: barrier.clone(),
                body: r#"{"model":"fixture","embeddings":[[1,0]]}"#.into(),
            },
        ),
    ]))
}

fn start_paused_second_group(barrier: &ResponseBarrier) -> HttpFixture {
    let other = r#"{"model":"fixture","embeddings":[[0,1]]}"#;
    HttpFixture::start_by_text(BTreeMap::from([
        (
            "alpha".into(),
            FixtureReply::Status {
                status: 200,
                body: r#"{"model":"fixture","embeddings":[[1,0]]}"#.into(),
            },
        ),
        (
            "beta".into(),
            FixtureReply::Status {
                status: 500,
                body: String::new(),
            },
        ),
        (
            "delta".into(),
            FixtureReply::Status {
                status: 200,
                body: other.into(),
            },
        ),
        (
            "gamma".into(),
            FixtureReply::Barrier {
                barrier: barrier.clone(),
                body: other.into(),
            },
        ),
        (
            "omega".into(),
            FixtureReply::Status {
                status: 200,
                body: other.into(),
            },
        ),
    ]))
}

fn start_paused(protocol: &str) -> (HttpFixture, ResponseBarrier) {
    let barrier = ResponseBarrier::default();
    let body = if protocol == "ollama" {
        r#"{"model":"fixture","embeddings":[[1,0]]}"#
    } else {
        r#"{"data":[{"index":0,"embedding":[1,0]}]}"#
    };
    (
        HttpFixture::start(FixtureReply::Barrier {
            barrier: barrier.clone(),
            body: body.into(),
        }),
        barrier,
    )
}
fn assert_can_checkpoint(repo: &ReadingRepo) {
    for file in ["cache.db", "vectors.db"] {
        let connection =
            rusqlite::Connection::open(repo.get_root().join(".letopis").join(file)).unwrap();
        let (busy, _, _): (i64, i64, i64) = connection
            .query_row("pragma wal_checkpoint(truncate)", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .unwrap();
        assert_eq!(busy, 0, "leaked read prevented checkpoint of {file}");
    }
}

fn update_source_snapshot(connection: &rusqlite::Connection, snapshot: Option<&str>) {
    assert_eq!(
        connection
            .execute(
                "update nodes set source_snapshot = ?1 where uri = ?2",
                (snapshot, "a.md"),
            )
            .unwrap(),
        1,
    );
}

fn build_axis_reply(axis: [u8; 4]) -> FixtureReply {
    FixtureReply::Status {
        status: 200,
        body: serde_json::json!({"model":"fixture","embeddings":[axis]}).to_string(),
    }
}

fn get_link_ids(links: &[SearchLink]) -> Vec<&str> {
    links.iter().map(map_search_link_to_id).collect()
}

fn map_search_link_to_id(link: &SearchLink) -> &str {
    link.element_id.as_str()
}
