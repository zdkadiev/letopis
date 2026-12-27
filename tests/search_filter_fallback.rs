use letopis::service::StorageError;
use letopis::service::{CacheDatabase, StorageReader};
mod support;

use letopis::{
    domain::TreeOid,
    service::{EmbeddingConfig, NodeMetadata, Refresher, VectorOutcome},
    wire_document_refresher,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use support::{
    embedding::{FixtureReply, HttpFixture},
    provenance::{build_note, create_basis},
    reading::ReadingRepo,
};

#[test]
fn mixed_group_retains_success_and_reports_failure() {
    // Given: the only lexical query fails before or after a successful peer in canonical order.
    for failed in ["alpha needle PRIVATE", "charlie needle PRIVATE"] {
        let (repo, server, basis) = prepare_group_search(failed);
        let mut request = build_input(&basis);
        request["queries"] = json!(["echo PRIVATE", "delta PRIVATE", failed, "bravo PRIVATE"]);

        // When: the second group succeeds completely.
        let links = invoke_search(&repo, &request);
        let status = get_status(&repo);

        // Then: three semantic contributions put the vector leader between the two lexical hits.
        assert_eq!(get_ids(&links), ["a.md", "semantic.md", "b.md"]);
        assert_eq!(get_query_problems(&status), [expected_query_problem()]);
        assert_eq!(server.take_requests().len(), 4);
        let storage = repo.open_storage();
        let failure = storage
            .cache
            .with_read_tx(|| storage.cache.query_error_get_by_id())
            .unwrap()
            .unwrap();
        assert_eq!(failure.error, "embedding provider rejected request");
    }
}

#[test]
fn failed_groups_preserve_one_problem_until_successful_series() {
    // Given: every query fails and only one has lexical results.
    let failed = "alpha needle PRIVATE";
    let (repo, server, basis) = prepare_group_search(failed);
    let mut request = build_input(&basis);
    request["queries"] = json!([failed, "foxtrot PRIVATE", "golf PRIVATE"]);

    // When: both groups fail.
    let links = invoke_search(&repo, &request);

    // Then: only lexical hits survive and status reports one error.
    assert_eq!(get_ids(&links), ["a.md", "b.md"]);
    assert_eq!(server.take_requests().len(), 3);
    assert_eq!(
        get_query_problems(&get_status(&repo)),
        [expected_query_problem()]
    );

    // When: another invocation contains no searchable tokens.
    request["queries"] = json!(["!!!", "---"]);
    let empty = invoke_search(&repo, &request);

    // Then: no inference or diagnostic change takes place.
    assert_eq!(empty, json!([]));
    assert!(server.take_requests().is_empty());
    assert_eq!(
        get_query_problems(&get_status(&repo)),
        [expected_query_problem()]
    );

    // When: all queries succeed under the original identity.
    request["queries"] = json!(["bravo PRIVATE", "delta PRIVATE", "echo PRIVATE"]);
    let recovered = invoke_search(&repo, &request);

    // Then: semantic results return and the error clears.
    assert_eq!(get_ids(&recovered), ["semantic.md", "a.md", "b.md"]);
    assert!(get_query_problems(&get_status(&repo)).is_empty());
    assert_eq!(server.take_requests().len(), 3);
}

#[test]
fn disabled_group_hides_but_preserves_the_previous_problem() {
    // Given: a previous query failure under the active model.
    let failed = "alpha needle PRIVATE";
    let (repo, server, basis) = prepare_group_search(failed);
    let mut request = build_input(&basis);
    request["queries"] = json!([failed, "echo PRIVATE"]);
    invoke_search(&repo, &request);
    assert_eq!(server.take_requests().len(), 2);
    assert_eq!(
        get_query_problems(&get_status(&repo)),
        [expected_query_problem()]
    );

    // When: the model is disabled for a query with lexical hits.
    let path = ".letopis/config.json";
    let config = std::fs::read(repo.get_root().join(path)).unwrap();
    let mut disabled: Value = serde_json::from_slice(&config).unwrap();
    disabled["embedding_model"]["enabled"] = json!(false);
    repo.write(path, disabled.to_string().as_bytes());
    let lexical = invoke_search(&repo, &request);

    // Then: disabled search skips inference and hides the error until reenabled.
    assert_eq!(get_ids(&lexical), ["a.md", "b.md"]);
    assert!(server.take_requests().is_empty());
    assert!(get_query_problems(&get_status(&repo)).is_empty());
    repo.write(path, &config);
    assert_eq!(
        get_query_problems(&get_status(&repo)),
        [expected_query_problem()]
    );
}

#[test]
fn filtered_failure_then_success_clears_query_error_without_identity_reset() {
    // Given: filtered searches with a failure followed by success.
    let repo = ReadingRepo::new();
    let basis = prepare_notes(&repo);
    let server = HttpFixture::start_sequence(vec![
        FixtureReply::Status {
            status: 500,
            body: "PRIVATE provider fixture-secret".into(),
        },
        FixtureReply::Status {
            status: 200,
            body: r#"{"model":"fixture","embeddings":[[1,0]]}"#.into(),
        },
    ]);
    let config = repo.write_config("ollama", &server.get_base_url(), "fixture");
    prepare_vectors(&repo, &config, 2);
    let input = build_input(&basis);

    // When: the provider rejects a query with one matching word.
    let fallback = invoke_search(&repo, &input);

    // Then: filtered text results remain available and the failure is recorded.
    assert_eq!(get_ids(&fallback), ["a.md", "b.md"]);
    let error = {
        let scope_databases = repo.open_storage();
        scope_databases
            .cache
            .with_read_tx(|| Ok::<_, StorageError>(scope_databases.cache.query_error_get_by_id()))
            .unwrap()
    }
    .unwrap()
    .unwrap();
    assert_eq!(error.error, "embedding provider rejected request");
    assert!(!error.error.contains("PRIVATE"));
    assert!(!error.error.contains("fixture-secret"));
    assert_unchanged_vector_state(&repo, &config);

    // When: the same query succeeds under the original identity.
    let recovered = invoke_search(&repo, &input);

    // Then: the semantic-only note joins the results and the error clears.
    assert_eq!(get_ids(&recovered), ["a.md", "b.md", "semantic.md"]);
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
        .is_none()
    );
    assert_unchanged_vector_state(&repo, &config);
    assert_eq!(
        server.take_requests(),
        vec![
            json!({"model":"fixture","input":["needle absent"],"truncate":false}),
            json!({"model":"fixture","input":["needle absent"],"truncate":false}),
        ]
    );
}

#[test]
fn missing_and_invalid_configuration_keep_filtered_fts_without_provider_requests() {
    // Given: missing or invalid embedding configuration.
    let repo = ReadingRepo::new();
    let basis = prepare_notes(&repo);
    let server = HttpFixture::start(FixtureReply::Status {
        status: 500,
        body: "must not call".into(),
    });
    let config = repo.write_config("ollama", &server.get_base_url(), "fixture");
    prepare_vectors(&repo, &config, 2);
    std::fs::remove_file(repo.get_root().join(".letopis/config.json")).unwrap();

    // When / Then: filtered lexical search runs; results remain available without provider requests.
    assert_eq!(
        get_ids(&invoke_search(&repo, &build_input(&basis))),
        ["a.md", "b.md"]
    );
    // Given: missing or invalid embedding configuration.
    repo.write(
        ".letopis/config.json",
        br#"{"embedding_model":null,"discovery":{"respect_gitignore":true}}"#,
    );
    // When / Then: filtered lexical search runs; results remain available without provider requests.
    assert_eq!(
        get_ids(&invoke_search(&repo, &build_input(&basis))),
        ["a.md", "b.md"]
    );

    assert!(server.take_requests().is_empty());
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
        .is_none()
    );
    assert_unchanged_vector_state(&repo, &config);
}

#[test]
fn disabled_configuration_keeps_filtered_fts_without_query_provider() {
    // Given: seeded vectors and a valid configured-disabled document.
    let repo = ReadingRepo::new();
    let basis = prepare_notes(&repo);
    let server = HttpFixture::start(FixtureReply::Status {
        status: 500,
        body: "must not call".into(),
    });
    let config = repo.write_config("ollama", &server.get_base_url(), "fixture");
    prepare_vectors(&repo, &config, 2);
    repo.write(
        ".letopis/config.json",
        json!({"embedding_model": {
            "enabled": false,
            "provider": "ollama",
            "model": "fixture",
            "parameters": {"base_url": server.get_base_url()},
            "max_retries": 0
        }})
        .to_string()
        .as_bytes(),
    );

    // When: filtered search runs.
    let links = invoke_search(&repo, &build_input(&basis));

    // Then: filtered FTS remains and no query inference is attempted.
    assert_eq!(get_ids(&links), ["a.md", "b.md"]);
    assert!(server.take_requests().is_empty());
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
        .is_none()
    );
}

#[test]
fn incompatible_vectors_keep_filtered_fts_without_query_provider_misuse() {
    // Given: incompatible vector configuration with a lexical filter.
    let repo = ReadingRepo::new();
    let basis = prepare_notes(&repo);
    let server = HttpFixture::start(FixtureReply::Status {
        status: 500,
        body: "must not call".into(),
    });
    let configured = json!({"provider":"ollama","model":"fixture",
        "parameters":{"base_url":server.get_base_url(),"dimensions":3},"max_retries":0});
    let raw = json!({"embedding_model":{"enabled":true,"provider":"ollama","model":"fixture",
        "parameters":{"base_url":server.get_base_url(),"dimensions":3},"max_retries":0}})
    .to_string();
    let config = EmbeddingConfig::parse(configured.to_string().as_bytes()).unwrap();
    repo.write(".letopis/config.json", raw.as_bytes());
    prepare_vectors(&repo, &config, 2);

    // When: filtered search runs.
    let links = invoke_search(&repo, &build_input(&basis));

    // Then: lexical results survive without misusing the provider.
    assert_eq!(get_ids(&links), ["a.md", "b.md"]);
    assert!(server.take_requests().is_empty());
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
        .is_none()
    );
    assert_unchanged_vector_state(&repo, &config);
}

#[test]
fn query_failure_keeps_fts_and_appears_in_status() {
    // Given: one failing provider reply.
    let (repo, server, input) = prepare_query_scenario(vec![FixtureReply::Status {
        status: 500,
        body: "PRIVATE provider fixture-secret".into(),
    }]);

    // When: the query embedding fails.
    let links = invoke_search(&repo, &input);

    // Then: FTS results remain and status reports one current problem.
    assert_eq!(get_ids(&links), ["a.md", "b.md"]);
    assert_eq!(
        get_query_problems(&get_status(&repo)),
        vec![expected_query_problem()]
    );
    assert_eq!(server.take_requests().len(), 1);
}

#[test]
fn repeated_query_failure_keeps_one_current_problem() {
    // Given: two failing provider replies.
    let (repo, server, input) = prepare_query_scenario(vec![
        FixtureReply::Status {
            status: 500,
            body: "PRIVATE provider fixture-secret".into(),
        },
        FixtureReply::Status {
            status: 500,
            body: "PRIVATE provider fixture-secret".into(),
        },
    ]);

    // When: two query embeddings fail in separate processes.
    assert_eq!(get_ids(&invoke_search(&repo, &input)), ["a.md", "b.md"]);
    assert_eq!(get_ids(&invoke_search(&repo, &input)), ["a.md", "b.md"]);

    // Then: the one current record is replaced, not accumulated.
    assert_eq!(
        get_query_problems(&get_status(&repo)),
        vec![expected_query_problem()]
    );
    assert_eq!(server.take_requests().len(), 2);
}

#[test]
fn successful_query_clears_the_query_problem() {
    // Given: a failing reply followed by one successful reply.
    let (repo, server, input) = prepare_query_scenario(vec![
        FixtureReply::Status {
            status: 500,
            body: "PRIVATE provider fixture-secret".into(),
        },
        FixtureReply::Status {
            status: 200,
            body: r#"{"model":"fixture","embeddings":[[1,0]]}"#.into(),
        },
    ]);

    // When: a failed query is followed by a successful one.
    assert_eq!(get_ids(&invoke_search(&repo, &input)), ["a.md", "b.md"]);
    assert_eq!(
        get_query_problems(&get_status(&repo)),
        vec![expected_query_problem()]
    );
    // When: the same query succeeds under the original identity.
    let recovered = invoke_search(&repo, &input);

    // Then: semantic results appear and status no longer reports the problem.
    assert_eq!(get_ids(&recovered), ["a.md", "b.md", "semantic.md"]);
    assert!(get_query_problems(&get_status(&repo)).is_empty());
    assert_eq!(server.take_requests().len(), 2);
}

fn prepare_group_search(failed: &str) -> (ReadingRepo, HttpFixture, TreeOid) {
    let repo = ReadingRepo::new();
    let basis = prepare_notes(&repo);
    let failure = FixtureReply::Status {
        status: 500,
        body: "PRIVATE provider fixture-secret".into(),
    };
    let success = FixtureReply::Status {
        status: 200,
        body: r#"{"model":"fixture","embeddings":[[1,0]]}"#.into(),
    };
    let server = HttpFixture::start_by_text(BTreeMap::from([
        (failed.into(), failure.clone()),
        ("foxtrot PRIVATE".into(), failure.clone()),
        ("golf PRIVATE".into(), failure),
        ("bravo PRIVATE".into(), success.clone()),
        ("delta PRIVATE".into(), success.clone()),
        ("echo PRIVATE".into(), success),
    ]));
    let config = repo.write_config("ollama", &server.get_base_url(), "fixture");
    wire_document_refresher(repo.get_root())
        .unwrap()
        .refresh(&[])
        .unwrap();
    repo.seed_vectors(
        &config,
        &[
            ("a.md", &[0.0, 1.0]),
            ("b.md", &[0.0, 1.0]),
            ("excluded.md", &[0.0, 1.0]),
            ("semantic.md", &[1.0, 0.0]),
        ],
    );
    (repo, server, basis)
}

fn prepare_query_scenario(replies: Vec<FixtureReply>) -> (ReadingRepo, HttpFixture, Value) {
    let repo = ReadingRepo::new();
    let basis = prepare_notes(&repo);
    let server = HttpFixture::start_sequence(replies);
    let config = repo.write_config("ollama", &server.get_base_url(), "fixture");
    prepare_vectors(&repo, &config, 2);
    let input = build_input(&basis);
    (repo, server, input)
}

fn expected_query_problem() -> Value {
    json!({
        "code": "embedding_failed",
        "message": "query embedding failed",
        "details": {"reason": "query_embedding_failed"}
    })
}

fn prepare_notes(repo: &ReadingRepo) -> TreeOid {
    repo.write("code.rs", b"stable\n");
    let basis = create_basis(repo.get_root(), &[("code.rs", b"stable\n")]);
    for (id, sources, text) in [
        ("a.md", vec!["code.rs"], "needle"),
        ("b.md", vec!["code.rs"], "needle"),
        ("excluded.md", vec!["other.rs"], "needle needle needle"),
        ("semantic.md", vec!["code.rs"], "semantic"),
    ] {
        repo.write(id, build_note(Some(&basis), &sources, text).as_bytes());
    }
    basis
}
fn prepare_vectors(repo: &ReadingRepo, config: &EmbeddingConfig, dimensions: usize) {
    wire_document_refresher(repo.get_root())
        .unwrap()
        .refresh(&[])
        .unwrap();
    let vector = vec![1.0; dimensions];
    repo.seed_vectors(
        config,
        &[
            ("a.md", &vector),
            ("b.md", &vector),
            ("excluded.md", &vector),
            ("semantic.md", &vector),
        ],
    );
}
fn build_input(basis: &TreeOid) -> Value {
    json!({"queries":["needle absent"],"limit":10,"filters":{
        "sources":["code.rs"],"source_revisions":[basis.as_str()],"needs_recheck":false}})
}
fn invoke_search(repo: &ReadingRepo, input: &Value) -> Value {
    let output = repo.invoke(&["search"], input.to_string().as_bytes());
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    for text in [&stdout, &stderr] {
        assert!(!text.contains("PRIVATE"));
        assert!(!text.contains("fixture-secret"));
        assert!(!text.contains("stable"));
    }
    let response: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(response["ok"], true, "{response}");
    assert!(response.get("warnings").is_none());
    response["result"].clone()
}
fn get_ids(links: &Value) -> Vec<String> {
    links
        .as_array()
        .unwrap()
        .iter()
        .map(|link| link["element_id"].as_str().unwrap().to_owned())
        .collect()
}
fn get_status(repo: &ReadingRepo) -> Value {
    let output = repo.invoke(&["status"], b"{}");
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    for canary in ["PRIVATE", "fixture-secret", "stable"] {
        assert!(!stdout.contains(canary), "{stdout}");
    }
    serde_json::from_str(&stdout).unwrap()
}

fn get_query_problems(status: &Value) -> Vec<Value> {
    status["result"]["problems"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|problem| problem["details"]["reason"] == "query_embedding_failed")
        .cloned()
        .collect()
}

fn assert_unchanged_vector_state(repo: &ReadingRepo, config: &EmbeddingConfig) {
    let storage = repo.open_storage();
    storage
        .cache
        .with_read_tx(|| {
            let read = &storage.cache;
            assert_eq!(read.meta_get_by_id().unwrap(), Some(config.get_identity()));
            assert_eq!(
                read.nodes_get_by_kind_and_search_hash_and_attempts_and_uri(
                    &config.get_identity(),
                    1,
                    None
                )
                .unwrap(),
                VectorOutcome::Current(None)
            );
            for node in read.nodes_get().unwrap() {
                let NodeMetadata::Knowledge(node) = node.metadata else {
                    continue;
                };
                assert_eq!(
                    read.embed_failures_get_by_search_hash(
                        &config.get_identity(),
                        &node.search_hash
                    )
                    .unwrap(),
                    VectorOutcome::Current(None)
                );
            }
            Ok::<_, StorageError>(())
        })
        .unwrap();
}
