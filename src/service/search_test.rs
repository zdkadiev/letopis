use crate::service::StorageError;
use crate::service::{QueryEncoder, QueryOutcome, SearchEmbeddings};
use crate::storage::get_current;
use std::sync::Arc;

use super::{
    CurrentKnowledge, FTS_WEIGHT, RevisionComparisons, SEMANTIC_WEIGHT, SearchEligibility,
    SearchInference, SearchRanking, VectorConfig, calculate_rank_weight, tokenize_query,
};
use crate::{
    domain::{Edge, EdgeTarget, EdgeType, ElementKind, KnowledgeId, LineRange, Sha256, SourceUri},
    markdown::MarkdownParser,
    service::{
        CacheDatabase, CommandErrorKind, CommandResult, ConfigState, DrainOutcome, Embedder,
        EmbeddingConfig, EmbeddingError, EmbeddingErrorKind, EmbeddingResult, KnowledgeMetadata,
        MockFileReader, MockRefresher, NodeMetadata, QueryEmbedding, QueryEmbeddingGroup,
        QueryEmbeddingGroupError, QueryEmbeddingRequest, QueryError, RefreshOutcome, SearchFilters,
        StorageRead, TextMatch, VectorDatabase, VectorMatch, VectorOutcome,
    },
    storage::open_test_storage as open_storage,
};
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    num::NonZeroUsize,
    rc::Rc,
};
mockall::mock! {
    Query {}

    impl Embedder for Query {

        fn get_configuration(&mut self) -> EmbeddingResult<ConfigState>;

        fn drain(&mut self) -> EmbeddingResult<DrainOutcome>;

        fn embed_query(&mut self, text: &str) -> EmbeddingResult<QueryEmbedding>;

        fn embed_query_with_config<'a>(&mut self, request: QueryEmbeddingRequest<'a>) -> EmbeddingResult<QueryEmbedding>;

        fn embed_query_group<'a>(&mut self, config: &EmbeddingConfig, dimensions: Option<NonZeroUsize>, texts: &[&'a str]) -> Result<QueryEmbeddingGroup, QueryEmbeddingGroupError>;

        fn publish_query_result<'a>(&mut self, identity: &Sha256, failure: Option<&'a QueryError>) -> EmbeddingResult<VectorOutcome<()>>;
    }

    impl SearchEmbeddings for Query {
        fn prepare_query_group(&mut self, config: &EmbeddingConfig, dimensions: NonZeroUsize) -> EmbeddingResult<Option<Arc<QueryEncoder>>>;

        fn build_query_group(&self, config: &EmbeddingConfig, outcomes: Vec<QueryOutcome>) -> Result<QueryEmbeddingGroup, QueryEmbeddingGroupError>;
    }
}

#[test]
fn query_tokenization_preserves_unicode_words_and_operator_names() {
    // Given: Unicode words, operator names and punctuation-only queries.
    for (query, expected) in [
        (
            "SQLite AND OR блокировки",
            &["SQLite", "AND", "OR", "блокировки"][..],
        ),
        (
            "\"NEAR(x*)\" title:café 42",
            &["NEAR", "x", "title", "café", "42"],
        ),
        ("a-b_١２", &["a", "b", "١２"]),
        ("", &[]),
        (" * : () \" ", &[]),
    ] {
        // When: split the original query into literal search tokens.
        let tokens = tokenize_query(query);

        // Then: each token retains its spelling and carries no query syntax.
        assert_eq!(tokens, expected);
    }
}

#[test]
fn signed_zero_metrics_tie_by_identity_in_both_channels() {
    // Given: storage resolves signed zero ties in ascending identity order.
    // When / Then: each channel retains that order despite the negative sign on the second metric.
    assert_eq!(
        rank_ids(
            &[make_text_match("a.md", 0.0), make_text_match("b.md", -0.0)],
            &[],
            2
        ),
        ["a.md", "b.md"]
    );
    assert_eq!(
        rank_ids(
            &[],
            &[
                make_vector_match("a.md", 0.0),
                make_vector_match("b.md", -0.0)
            ],
            2
        ),
        ["a.md", "b.md"]
    );
}

#[test]
fn overlap_below_both_heads_wins() {
    // Given: the only shared identity ranks third in both complete channels.
    let fts = [
        make_text_match("a.md", -3.0),
        make_text_match("b.md", -2.0),
        make_text_match("x.md", -1.0),
    ];
    let vectors = [
        make_vector_match("c.md", 0.0),
        make_vector_match("d.md", 0.1),
        make_vector_match("x.md", 0.2),
    ];

    // When / Then: the overlap beats both leaders despite a two-link limit.
    assert_eq!(rank_ids(&fts, &vectors, 2), ["x.md", "c.md"]);
}

#[test]
fn reciprocal_rank_unions_channels_before_limit() {
    // Given: the second result in each channel is the only overlap.
    let fts = [make_text_match("a.md", -2.0), make_text_match("b.md", -1.0)];
    let vectors = [
        make_vector_match("c.md", 0.0),
        make_vector_match("b.md", 0.5),
    ];

    // When / Then: the overlap precedes the semantic head even at the smaller limit.
    assert_eq!(rank_ids(&fts, &vectors, 3), ["b.md", "c.md", "a.md"]);
    assert_eq!(rank_ids(&fts, &vectors, 2), ["b.md", "c.md"]);
}

#[test]
fn exact_fused_ties_use_identity_but_rounded_scores_keep_numeric_order() {
    // Given: ranks (12,18) and (15,15) tie exactly. Ranks (3,35) and (5,18)
    // differ by one rounding step despite equal mathematical scores.
    for (first, second, expected) in [
        ((12, 18), (15, 15), ["a.md", "z.md"]),
        ((3, 35), (5, 18), ["z.md", "a.md"]),
    ] {
        let mut fts = (1..=15)
            .map(|i| make_text_match(&format!("text{i}.md"), f64::from(i)))
            .collect::<Vec<_>>();
        let mut vectors = (1..=35)
            .map(|i| make_vector_match(&format!("vector{i}.md"), f64::from(i)))
            .collect::<Vec<_>>();
        for ((text, vector), path) in [(first, "z.md"), (second, "a.md")] {
            fts[text - 1].id = KnowledgeId::parse(path).unwrap();
            vectors[vector - 1].id = KnowledgeId::parse(path).unwrap();
        }

        // When: fuse both channels and retain the two candidates under comparison.
        let ranked = rank_ids(&fts, &vectors, 50);
        let pair: Vec<_> = ranked
            .iter()
            .map(String::as_str)
            .filter(|id| expected.contains(id))
            .collect();

        // Then: only the exact tie puts the lexicographically smaller identity first.
        assert_eq!(pair, expected);
    }
}

#[test]
fn ranking_orders_ties_deduplicates_and_keeps_disjoint_channels() {
    // Given: equal metrics within each channel.
    // When / Then: single channels use identity order and the semantic head wins across channels.
    assert_eq!(
        rank_ids(
            &[make_text_match("a.md", 0.0), make_text_match("b.md", 0.0)],
            &[],
            9
        ),
        ["a.md", "b.md"]
    );
    assert_eq!(
        rank_ids(
            &[],
            &[
                make_vector_match("a.md", 0.0),
                make_vector_match("b.md", 0.0)
            ],
            9
        ),
        ["a.md", "b.md"]
    );
    assert_eq!(
        rank_ids(
            &[make_text_match("b.md", 0.0)],
            &[make_vector_match("a.md", 0.0)],
            9
        ),
        ["a.md", "b.md"]
    );
    // Given: two text hits for the same identity.
    let fts = [
        make_text_match("a.md", -3.0),
        make_text_match("a.md", -2.0),
        make_text_match("b.md", -1.0),
    ];
    // When / Then: only its best position contributes to the fused order.
    assert_eq!(
        rank_ids(
            &fts,
            &[
                make_vector_match("c.md", 0.0),
                make_vector_match("b.md", 0.1)
            ],
            9
        ),
        ["b.md", "c.md", "a.md"]
    );
    assert!(rank_ids(&[], &[], 9).is_empty());
}

#[test]
fn ranking_rejects_nonfinite_native_metrics() {
    // Given: either channel can contain a nonfinite metric.
    for metric in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for (fts, vectors) in [
            (vec![make_text_match("a.md", metric)], vec![]),
            (vec![], vec![make_vector_match("a.md", metric)]),
        ] {
            // When / Then: an invalid metric fails the complete ranking.
            assert_eq!(
                rank_matches(&fts, &vectors, None, 1)
                    .unwrap_err()
                    .get_kind(),
                CommandErrorKind::InternalError
            );
        }
    }
}

#[test]
fn reciprocal_ranks_reward_overlap_before_applying_small_limit() {
    // Given: the channels share their second result.
    let fts = [make_text_match("z.md", -2.0), make_text_match("a.md", -1.0)];
    let vectors = [
        make_vector_match("y.md", 0.0),
        make_vector_match("a.md", 1.0),
    ];
    // When / Then: overlap wins the only slot.
    assert_eq!(rank_ids(&fts, &vectors, 1), ["a.md"]);
    // Given: the channels also share their third result.
    let fts = [
        make_text_match("a.md", -3.0),
        make_text_match("b.md", -2.0),
        make_text_match("c.md", -1.0),
    ];
    let vectors = [
        make_vector_match("d.md", 0.0),
        make_vector_match("b.md", 0.5),
        make_vector_match("c.md", 1.0),
    ];
    // When / Then: both overlaps beat single hits and repeated vector hits count once.
    assert_eq!(
        rank_ids(&fts, &vectors, 4),
        ["b.md", "c.md", "d.md", "a.md"]
    );
    assert_eq!(
        rank_ids(
            &[],
            &[
                make_vector_match("b.md", 0.0),
                make_vector_match("b.md", 0.1),
                make_vector_match("a.md", 0.2)
            ],
            9
        ),
        ["b.md", "a.md"]
    );
}

#[test]
fn candidate_metadata_rejects_wrong_rows_and_search_hashes() {
    // Given: candidate rows with mismatched identities or search hashes.
    let root = tempfile::TempDir::new().unwrap();
    let storage = open_storage(&root.path().join("cache"), &root.path().join("vectors")).unwrap();
    let id = KnowledgeId::parse("a.md").unwrap();
    let row = storage
        .cache_storage
        .with_write_tx(|| {
            storage
                .cache_storage
                .nodes_upsert_by_id(&build_ranked_node(&id, b"search"))
        })
        .unwrap();
    let mut bad_row = make_text_match("a.md", 0.0);
    bad_row.row_id = row + 1;
    let mut good_row = make_text_match("a.md", 0.0);
    good_row.row_id = row;
    let mut good_vector = make_vector_match("a.md", 0.0);
    good_vector.search_hash = Sha256::digest(b"search");

    // When / Then: either mismatch in an overlap, or a missing node, fails link construction.
    for (fts, vectors) in [
        (vec![bad_row], vec![good_vector]),
        (vec![good_row], vec![make_vector_match("a.md", 0.0)]),
        (vec![make_text_match("missing.md", 0.0)], vec![]),
    ] {
        let error = storage
            .cache_storage
            .with_read_tx(|| {
                let read = &storage.cache_storage;
                assert_eq!(read.project_get_by_id().unwrap(), 1);
                rank_channel_matches(read, &SearchFilters::default(), fts, vectors, 1)
            })
            .map_err(super::map_transaction_error_to_search_command_error)
            .unwrap_err();
        assert_eq!(error.get_kind(), CommandErrorKind::InternalError);
    }
}

#[test]
fn rank_weight_uses_channel_weights_and_checks_integer_conversion() {
    // Given: the text head and the fourth semantic result.
    let fourth = NonZeroUsize::new(4).unwrap();

    // When: compute each contribution independently.
    let text = calculate_rank_weight(NonZeroUsize::MIN, FTS_WEIGHT).unwrap();
    let semantic = calculate_rank_weight(fourth, SEMANTIC_WEIGHT).unwrap();

    // Then: each channel uses the agreed weight and offset.
    assert_eq!(text, 0.07083333333333333);
    assert_eq!(semantic, 0.06388888888888888);

    // When / Then: a rank outside the conversion range signals invalid index data.
    assert_eq!(
        calculate_rank_weight(NonZeroUsize::MAX, FTS_WEIGHT)
            .unwrap_err()
            .get_kind(),
        CommandErrorKind::InternalError
    );
}

#[test]
fn captured_vector_configuration_requires_matching_identity_and_native_dimensions() {
    // Given: a configuration and an unconfigured native database.
    let root = tempfile::TempDir::new().unwrap();
    let storage = open_storage(&root.path().join("cache"), &root.path().join("vectors")).unwrap();
    let config = build_config(2);
    let ready = ConfigState::Ready(config.clone());
    let capture = |state: &ConfigState| {
        let mut embeddings = MockQuery::new();
        let mut inference = SearchInference::new(&storage.cache_storage, &mut embeddings);
        storage
            .cache_storage
            .with_read_tx(|| inference.capture_vector_config(state))
            .unwrap();
        Some(inference.active?.dimensions.get())
    };
    // When / Then: identity without a native vector table remains unavailable.
    assert_eq!(capture(&ready), None);
    storage
        .vector_storage
        .reset_vectors(None, &config.get_identity())
        .unwrap();
    assert_eq!(capture(&ready), None);
    // Given: matching native dimensions are present.
    seed_dimension(&storage, &config, 2);
    // When / Then: only a valid matching configuration enables vectors.
    assert_eq!(capture(&ready), Some(2));
    for state in [
        ConfigState::Missing,
        ConfigState::Invalid(EmbeddingErrorKind::InvalidConfig),
        ConfigState::Changed,
    ] {
        assert_eq!(capture(&state), None);
    }

    // Given: the stored dimension still matches the old settings after a configuration change.
    let incompatible = build_config(3);
    seed_dimension(&storage, &incompatible, 2);

    // When / Then: neither the old identity nor the new incompatible dimensions permit inference.
    assert_eq!(capture(&ready), None);
    assert_eq!(capture(&ConfigState::Ready(incompatible)), None);
}

#[test]
fn malformed_query_vectors_and_embedding_infrastructure_errors_fail_closed() {
    // Given: the final model check can reject the attempt or return malformed vectors.
    let root = tempfile::TempDir::new().unwrap();
    let storage = open_storage(&root.path().join("cache"), &root.path().join("vectors")).unwrap();
    let config = build_config(2);
    let active = VectorConfig {
        config: &config,
        dimensions: NonZeroUsize::new(2).unwrap(),
    };
    let mut provider = MockQuery::new();
    let mut inference = SearchInference::new(&storage.cache_storage, &mut provider);
    for (identity, vector) in [
        (Sha256::digest(b"wrong model"), vec![1.0, 0.0]),
        (config.get_identity(), vec![1.0]),
        (config.get_identity(), vec![f32::NAN, 0.0]),
    ] {
        let group = QueryEmbeddingGroup::Ready {
            embeddings: vec![QueryEmbedding::Available { identity, vector }],
            last_error: None,
        };

        // When: the caller accepts an invalid result for a single task.
        let error = inference
            .accept_embeddings(active, 1, Ok(group))
            .unwrap_err();

        // Then: no malformed vector can contribute to the result.
        assert_eq!(error.get_kind(), CommandErrorKind::InternalError);
        assert_eq!(error.get_message(), "invalid search index data");
    }

    // When / Then: an infrastructure interruption also fails the search.
    let error =
        QueryEmbeddingGroupError::from(EmbeddingError::new(EmbeddingErrorKind::InternalError));
    assert!(inference.accept_embeddings(active, 1, Err(error)).is_err());
}

#[test]
fn unavailable_or_changed_vector_channel_keeps_fts_fallback() {
    // Given: a lexical document in a database without the requested vector identity.
    let root = tempfile::TempDir::new().unwrap();
    let storage = open_storage(&root.path().join("cache"), &root.path().join("vectors")).unwrap();
    let cache = &storage.cache_storage;
    let id = KnowledgeId::parse("a.md").unwrap();
    let revision = cache
        .with_write_tx(|| {
            cache.nodes_upsert_by_id(&build_ranked_node(&id, b"query"))?;
            cache.replace_text(&id, "query")?;
            cache.project_get_revision()
        })
        .unwrap();
    let reader = crate::service::test_utils::build_query_reader(root.path(), "cache", "vectors");
    let ready = super::QueryModel {
        identity: build_config(2).get_identity(),
        dimensions: NonZeroUsize::new(2).unwrap(),
        encode: Arc::new(|_| QueryOutcome::Vector(vec![1.0, 0.0])),
    };
    let failed = super::QueryModel {
        encode: Arc::new(|_| {
            QueryOutcome::ProviderFailure(QueryError {
                at: 42,
                error: "failed".into(),
            })
        }),
        ..ready.clone()
    };
    for model in [Some(ready), Some(failed), None] {
        let query = super::SearchQuery {
            cache: reader().unwrap(),
            text: "query".into(),
            revision,
            model,
        };

        // When: the task reads its own channels under the changed identity.
        let channels = query.run().channels.unwrap();

        // Then: the lexical match survives without a semantic contribution.
        assert_eq!(channels.text.len(), 1);
        assert_eq!(channels.text[0].id, id);
        assert!(channels.semantic.is_empty());
    }
}

#[test]
fn malformed_second_embedding_rejects_the_entire_group() {
    // Given: a valid first result and a missing, invalid or unexplained second result.
    let root = tempfile::TempDir::new().unwrap();
    let storage = open_storage(&root.path().join("cache"), &root.path().join("vectors")).unwrap();
    let config = build_config(2);
    let active = VectorConfig {
        config: &config,
        dimensions: NonZeroUsize::new(2).unwrap(),
    };
    let identity = config.get_identity();
    for second in [
        None,
        Some(QueryEmbedding::Available {
            identity: Sha256::digest(b"other"),
            vector: vec![1.0, 0.0],
        }),
        Some(QueryEmbedding::Available {
            identity,
            vector: vec![1.0],
        }),
        Some(QueryEmbedding::Available {
            identity,
            vector: vec![1.0, f32::INFINITY],
        }),
        Some(QueryEmbedding::Unavailable),
    ] {
        let mut query = MockQuery::new();
        let mut embeddings = vec![QueryEmbedding::Available {
            identity,
            vector: vec![0.0, 1.0],
        }];
        embeddings.extend(second);
        let group = QueryEmbeddingGroup::Ready {
            embeddings,
            last_error: None,
        };
        let mut inference = SearchInference::new(&storage.cache_storage, &mut query);

        // When: the coordinator validates the pair before accepting either channel.
        let error = inference
            .accept_embeddings(active, 2, Ok(group))
            .unwrap_err();

        // Then: neither text counts as complete.
        assert_eq!(error.get_message(), "invalid search index data");
        assert_eq!(inference.completed, 0);
    }
}

#[test]
fn unavailable_group_stops_inference_and_skips_publication() {
    // Given: the captured configuration becomes unusable at the first group.
    let root = tempfile::TempDir::new().unwrap();
    let storage = open_storage(&root.path().join("cache"), &root.path().join("vectors")).unwrap();
    let config = build_config(2);
    let active = Some(VectorConfig {
        config: &config,
        dimensions: NonZeroUsize::new(2).unwrap(),
    });
    let mut embeddings = MockQuery::new();
    embeddings
        .expect_prepare_query_group()
        .times(1)
        .return_once(|_, _| Ok(None));
    let mut inference = SearchInference::new(&storage.cache_storage, &mut embeddings);
    inference.active = active;

    // When: another group is requested and the search finishes.
    let first = inference.prepare_query_group().unwrap();
    let second = inference.prepare_query_group().unwrap();
    let links = inference.finish_search(&config, 2, Ok(Vec::new())).unwrap();

    // Then: neither group attempts inference or writes a diagnostic.
    assert!(first.is_none() && second.is_none());
    assert!(links.is_empty());
}

#[test]
fn interrupted_group_publishes_last_known_failure_once() {
    // Given: the second group fails with or without a more recent diagnostic in text order.
    let root = tempfile::TempDir::new().unwrap();
    let storage = open_storage(&root.path().join("cache"), &root.path().join("vectors")).unwrap();
    let config = build_config(2);
    let active = VectorConfig {
        config: &config,
        dimensions: NonZeroUsize::new(2).unwrap(),
    };
    let first = QueryError {
        at: 41,
        error: "first".into(),
    };
    let second = QueryError {
        at: 39,
        error: "second".into(),
    };
    for last_error in [None, Some(second)] {
        let mut embeddings = MockQuery::new();
        let expected = last_error.clone().unwrap_or_else(|| first.clone());
        embeddings
            .expect_publish_query_result()
            .times(1)
            .return_once(move |_, failure| {
                assert_eq!(failure, Some(&expected));
                Ok(VectorOutcome::Current(()))
            });
        let mut inference = SearchInference::new(&storage.cache_storage, &mut embeddings);
        let group = QueryEmbeddingGroup::Ready {
            embeddings: vec![QueryEmbedding::Unavailable],
            last_error: Some(first.clone()),
        };
        let interruption = QueryEmbeddingGroupError {
            cause: EmbeddingError::new(EmbeddingErrorKind::InternalError),
            last_error,
        };

        // When: accepting the second group fails after the first group finished.
        let unavailable = inference.accept_embeddings(active, 1, Ok(group)).unwrap();
        let error = inference
            .accept_embeddings(active, 1, Err(interruption))
            .unwrap_err();
        let result = inference.finish_search(&config, 2, Err(error));

        // Then: publication follows text order and the primary failure is returned.
        assert_eq!(unavailable, [QueryEmbedding::Unavailable]);
        assert_eq!(result.unwrap_err().get_message(), "cannot search knowledge");
    }
}

fn build_config(dimensions: usize) -> EmbeddingConfig {
    EmbeddingConfig::parse(format!(r#"{{"provider":"ollama","model":"fixture","parameters":{{"base_url":"http://localhost/api","dimensions":{dimensions}}},"max_retries":0}}"#).as_bytes()).unwrap()
}

fn seed_dimension(
    storage: &crate::storage::TestDatabases,
    config: &EmbeddingConfig,
    dimensions: usize,
) {
    let observed = storage
        .cache_storage
        .with_read_tx(|| Ok::<_, StorageError>(storage.cache_storage.meta_get_by_id()))
        .unwrap()
        .unwrap();
    storage
        .vector_storage
        .reset_vectors(observed.as_ref(), &config.get_identity())
        .unwrap();
    storage
        .vector_storage
        .with_write_tx(&config.get_identity(), || {
            let write = &storage.vector_storage;
            write
                .store_vector(&Sha256::digest(b"seed"), &vec![1.0; dimensions], dimensions)
                .unwrap();

            Ok::<_, StorageError>(())
        })
        .map(get_current)
        .unwrap();
}

fn rank_ids(fts: &[TextMatch], vectors: &[VectorMatch], limit: usize) -> Vec<String> {
    rank_matches(fts, vectors, None, limit).unwrap()
}

fn rank_matches(
    fts: &[TextMatch],
    vectors: &[VectorMatch],
    eligible: Option<&[&str]>,
    limit: usize,
) -> CommandResult<Vec<String>> {
    let root = tempfile::tempdir().unwrap();
    let storage = open_storage(&root.path().join("cache"), &root.path().join("vectors")).unwrap();
    let cache = &storage.cache_storage;
    let source = SourceUri::parse("code.rs").unwrap();
    let mut filters = SearchFilters::default();
    if eligible.is_some() {
        filters.sources.insert(source.clone());
    }
    let ids: BTreeSet<_> = fts
        .iter()
        .map(|hit| &hit.id)
        .chain(vectors.iter().map(|hit| &hit.id))
        .collect();
    let rows_by_id = cache
        .with_write_tx(|| {
            let mut rows_by_id = BTreeMap::new();
            for id in ids {
                let row = cache.nodes_upsert_by_id(&build_ranked_node(id, b"shared"))?;
                rows_by_id.insert(id, row);
                if eligible.is_some_and(|paths| paths.contains(&id.as_str())) {
                    let edge = Edge::new(
                        id.clone(),
                        EdgeTarget::Source(source.clone()),
                        EdgeType::parse("external").unwrap(),
                    )
                    .unwrap();
                    cache.edges_save_by_source_id_and_target_id_and_type(&edge)?;
                }
            }
            Ok::<_, StorageError>(rows_by_id)
        })
        .unwrap();
    let mut fts = fts.to_vec();
    for hit in &mut fts {
        hit.row_id = rows_by_id[&hit.id];
    }
    cache
        .with_read_tx(|| rank_channel_matches(cache, &filters, fts, vectors.to_vec(), limit))
        .map_err(super::map_transaction_error_to_search_command_error)
}

fn rank_channel_matches(
    storage_read: &dyn StorageRead,
    filters: &SearchFilters,
    fts: Vec<TextMatch>,
    vectors: Vec<VectorMatch>,
    limit: usize,
) -> CommandResult<Vec<String>> {
    let mut files = MockFileReader::new();
    files.expect_file_get_by_path().returning(|_| Ok(None));
    let markdown = MarkdownParser::new();
    let mut ranking = SearchRanking::new(SearchEligibility {
        storage_read,
        filters,
        current: CurrentKnowledge {
            filesystem: &files,
            markdown: &markdown,
            last_parsed: None,
        },
        comparisons: RevisionComparisons::new(&parse_reuse::NoSources),
    });
    ranking.add_text_matches(fts)?;
    ranking.add_vector_matches(vectors)?;
    let links = ranking.into_links(NonZeroUsize::new(limit).unwrap())?;
    Ok(links
        .into_iter()
        .map(|link| link.element_id.as_str().to_owned())
        .collect())
}

fn build_ranked_node(id: &KnowledgeId, text: &[u8]) -> NodeMetadata {
    NodeMetadata::Knowledge(KnowledgeMetadata {
        id: id.clone(),
        uri: id.clone(),
        kind: ElementKind::Vertex,
        hash: Sha256::digest(b"body"),
        created_at: 1,
        source_snapshot: None,
        lines: LineRange::new(1, 2).unwrap(),
        search_hash: Sha256::digest(text),
    })
}

fn make_text_match(id: &str, bm25: f64) -> TextMatch {
    TextMatch {
        id: KnowledgeId::parse(id).unwrap(),
        row_id: 1,
        bm25,
    }
}

fn make_vector_match(id: &str, distance: f64) -> VectorMatch {
    VectorMatch {
        id: KnowledgeId::parse(id).unwrap(),
        search_hash: Sha256::digest(b"shared"),
        distance,
    }
}

mod scoped {
    use crate::service::StorageError;
    use crate::service::TransactionError;

    mod revisions {
        use crate::service::StorageError;

        use super::{
            ProvenanceFailure, RecheckFilter, ScopedFixture, build_filtered_request, open_storage,
        };
        use crate::{
            domain::{Edge, EdgeTarget, EdgeType, KnowledgeId, Sha256, SourceUri, TreeOid},
            service::{
                CacheDatabase, CommandErrorKind, NodeMetadata, Searcher, StorageRead,
                VectorDatabase,
            },
        };
        use std::{num::NonZeroUsize, path::Path};

        #[test]
        fn revision_cache_keeps_demand_order_and_resets_between_searches() {
            // Given: two candidates share one exact basis/source/revision comparison.
            let fixture = ScopedFixture::new();
            add_candidate(fixture.root.path(), "b.md", 'a');
            let mut search = fixture.build_search(None, None);
            // When: the same service executes two searches.
            let first = search.search(&build_filtered_request()).unwrap();
            fixture.views.set(0);
            let second = search.search(&build_filtered_request()).unwrap();
            // Then: comparison is shared only within each search; every live binding is observed.
            assert_eq!(first.len(), 2);
            assert_eq!(second.len(), 2);
            assert_eq!(
                *search.provenance.events.borrow(),
                [
                    "validate", "compare", "observe", "observe", "validate", "compare", "observe",
                    "observe"
                ]
            );
        }

        #[test]
        fn recheck_filter_observes_candidates_beyond_limit() {
            // Given: two equally ranked candidates share one source comparison.
            let fixture = ScopedFixture::new();
            add_candidate(fixture.root.path(), "b.md", 'a');
            let mut search = fixture.build_search(None, None);
            let mut request = build_filtered_request();
            request.limit = NonZeroUsize::MIN;
            // When: freshness determines eligibility at limit one.
            let links = search.search(&request).unwrap();
            // Then: both candidates are checked before selecting one.
            assert_eq!(links.len(), 1);
            assert_eq!(links[0].element_id.as_str(), "a.md");
            assert_eq!(fixture.views.get(), 1);
            assert_eq!(
                *search.provenance.events.borrow(),
                ["validate", "compare", "observe", "observe"]
            );
        }

        #[test]
        fn only_recheck_filters_observe_all_seven_hybrid_matches() {
            // Given: seven equally ranked nodes occur in both channels.
            let fixture = ScopedFixture::new();
            for candidate in ["b.md", "c.md", "d.md", "e.md", "f.md", "g.md"] {
                add_candidate(fixture.root.path(), candidate, 'a');
            }
            let storage = open_storage(fixture.root.path());
            let identity = fixture.config.get_identity();
            storage
                .vector_storage
                .with_write_tx(&identity, || {
                    storage
                        .vector_storage
                        .store_vector(&Sha256::digest(b"query"), &[1.0, 0.0], 2)
                        .map(|_| ())
                })
                .unwrap();
            let mut search = fixture.build_search(None, None);
            let mut request = build_filtered_request();
            request.filters = Default::default();
            request.limit = NonZeroUsize::new(5).unwrap();
            // When: five links are requested without filters.
            let links = search.search(&request).unwrap();
            // Then: only the winners are observed once each.
            assert_eq!(
                links
                    .iter()
                    .map(|link| link.element_id.as_str())
                    .collect::<Vec<_>>(),
                ["a.md", "b.md", "c.md", "d.md", "e.md"]
            );
            assert_eq!(fixture.reads.get(), 5);
            assert_eq!(fixture.observed.borrow().len(), 5);
            assert_eq!(
                *search.provenance.events.borrow(),
                [
                    "validate", "observe", "observe", "observe", "observe", "observe"
                ]
            );
            // When: the same search requires current knowledge without any flags.
            fixture.views.set(0);
            fixture.reads.set(0);
            fixture.observed.borrow_mut().clear();
            request.filters.needs_recheck = RecheckFilter::NotRequired;
            let links = search.search(&request).unwrap();

            // Then: each stale identity is checked once across both channels and excluded.
            assert!(links.is_empty());
            assert_eq!(fixture.reads.get(), 7);
            assert_eq!(fixture.observed.borrow().len(), 7);
        }

        #[test]
        fn unfiltered_search_defers_losing_metadata_until_selected() {
            // Given: an intact matching address whose full metadata is corrupt.
            let fixture = ScopedFixture::new();
            add_candidate(fixture.root.path(), "b.md", 'a');
            let connection =
                rusqlite::Connection::open(fixture.root.path().join("cache.db")).unwrap();
            assert_eq!(
                connection
                    .execute("update nodes set created_at = -1 where uri = 'b.md'", [])
                    .unwrap(),
                1
            );
            let mut search = fixture.build_search(None, None);
            let mut request = super::build_request();
            request.limit = NonZeroUsize::MIN;

            // When: only the first result is requested.
            let links = search.search(&request).unwrap();

            // Then: the unselected metadata is never loaded.
            assert_eq!(links.len(), 1);
            assert_eq!(links[0].element_id.as_str(), "a.md");
            assert_eq!(fixture.reads.get(), 1);

            // When: both links must be constructed.
            fixture.views.set(0);
            request.limit = NonZeroUsize::new(2).unwrap();
            let error = search.search(&request).unwrap_err();

            // Then: the required metadata read propagates corruption.
            assert_eq!(error.get_kind(), CommandErrorKind::InternalError);
        }

        #[test]
        fn first_observation_failure_precedes_later_candidate_comparison() {
            // Given: two candidates and a first-observation failure.
            let fixture = ScopedFixture::new();
            add_candidate(fixture.root.path(), "b.md", 'b');
            let mut search = fixture.build_search(None, Some(ProvenanceFailure::Observation));
            // When: the first candidate cannot be observed.
            let error = search.search(&build_filtered_request()).unwrap_err();
            // Then: no later candidate comparison or observation is demanded.
            assert_eq!(error.get_kind(), CommandErrorKind::InternalError);
            assert_eq!(
                *search.provenance.events.borrow(),
                ["validate", "compare", "observe"]
            );
        }

        fn add_candidate(root: &Path, candidate: &str, basis: char) {
            let storage = open_storage(root);
            let stored = storage
                .cache_storage
                .with_read_tx(|| {
                    let read = &storage.cache_storage;
                    let stored = read
                        .nodes_get_by_uri(&EdgeTarget::Knowledge(
                            KnowledgeId::parse("a.md").unwrap(),
                        ))
                        .unwrap()
                        .unwrap();

                    Ok::<_, StorageError>(stored)
                })
                .unwrap();

            let NodeMetadata::Knowledge(mut node) = stored.metadata else {
                panic!("knowledge fixture")
            };
            let id = KnowledgeId::parse(candidate).unwrap();
            node.source_snapshot = Some(TreeOid::parse(&basis.to_string().repeat(40)).unwrap());
            node.id = id.clone();
            node.uri = id.clone();
            storage
                .cache_storage
                .with_write_tx(|| {
                    let write = &storage.cache_storage;
                    write
                        .nodes_upsert_by_id(&NodeMetadata::Knowledge(node))
                        .unwrap();
                    write.replace_text(&id, "query").unwrap();
                    write
                        .edges_save_by_source_id_and_target_id_and_type(
                            &Edge::new(
                                id,
                                EdgeTarget::Source(SourceUri::parse("old.rs").unwrap()),
                                EdgeType::parse("external").unwrap(),
                            )
                            .unwrap(),
                        )
                        .unwrap();

                    write.project_get_revision()
                })
                .unwrap();
        }
    }

    use super::{
        QueryEncoder, QueryOutcome, SearchEmbeddings, SearchInference, build_config,
        build_noop_refresher, seed_dimension,
    };
    use crate::{
        domain::{
            Edge, EdgeTarget, EdgeType, ElementKind, KnowledgeId, LineRange, Sha256, SourceUri,
            TreeOid,
        },
        filesystem::LocalFileSystem,
        markdown::MarkdownParser,
        service::{
            CacheDatabase, CommandErrorKind, ConfigState, DocumentError, DocumentErrorKind,
            DocumentResult, DrainOutcome, Embedder, EmbeddingConfig, EmbeddingError,
            EmbeddingErrorKind, EmbeddingResult, FileReader, KnowledgeMetadata, MockFileReader,
            MockRefresher, NodeMetadata, ProvenanceObservation, ProvenanceRequest, QueryEmbedding,
            QueryEmbeddingGroup, QueryEmbeddingGroupError, QueryEmbeddingRequest, QueryError,
            RecheckFilter, SearchFilters, SearchFlag, SearchRequest, Searcher, SnapshotError,
            SourceProvenance, SourceRevisionComparison, SourceRevisionRequest, StorageRead,
            VectorOutcome, search::SearchService,
        },
        storage::TestDatabases,
    };
    use std::sync::{Mutex, atomic::AtomicUsize};
    use std::{
        cell::{Cell, RefCell},
        collections::BTreeSet,
        num::NonZeroUsize,
        path::Path,
        rc::Rc,
        sync::{Arc, atomic::Ordering},
    };

    struct Query {
        config: EmbeddingConfig,
        state: Option<ConfigState>,
        failure: Option<QueryError>,
        stored: Option<QueryError>,
        publications: usize,
        is_publication_rejected: bool,
        calls: Arc<AtomicUsize>,
        provider_texts_mutex: Arc<Mutex<Vec<String>>>,
        configuration_reads: usize,
        hook: Option<Box<dyn FnOnce() + Send>>,
    }
    type RecordedSources = Vec<(Option<TreeOid>, BTreeSet<SourceUri>)>;
    #[derive(Clone, Copy)]
    enum ProvenanceFailure {
        Observation,
        Comparison,
    }
    struct Observations {
        events: RefCell<Vec<String>>,
        observed: Rc<RefCell<RecordedSources>>,
        failure: Option<ProvenanceFailure>,
    }
    struct ReadOnlyStorage {
        inner: crate::storage::CacheStorage,
        views: Rc<Cell<usize>>,
    }

    type ScopedSearch = SearchService<
        MockRefresher,
        Query,
        MockFileReader,
        MarkdownParser,
        Observations,
        ReadOnlyStorage,
        crate::storage::CacheStorage,
    >;
    struct ScopedFixture {
        reads: Rc<Cell<usize>>,
        refresh_count: Rc<Cell<usize>>,
        root: tempfile::TempDir,
        config: EmbeddingConfig,
        calls: Arc<AtomicUsize>,
        views: Rc<Cell<usize>>,
        observed: Rc<RefCell<RecordedSources>>,
    }

    #[test]
    fn three_third_places_beat_disjoint_heads() {
        // Given: equal-length documents put x.md third for every term, with disjoint leaders.
        let fixture = ScopedFixture::new();
        let storage = open_storage(fixture.root.path());
        let cache = &storage.cache_storage;
        cache
            .with_write_tx(|| {
                for (path, text) in [
                    ("a.md", "one pad pad"),
                    ("b.md", "one pad pad"),
                    ("c.md", "two pad pad"),
                    ("d.md", "two pad pad"),
                    ("e.md", "three pad pad"),
                    ("f.md", "three pad pad"),
                    ("x.md", "one two three"),
                ] {
                    let id = KnowledgeId::parse(path).unwrap();
                    cache.nodes_upsert_by_id(&super::build_ranked_node(&id, text.as_bytes()))?;
                    cache.replace_text(&id, text)?;
                }
                Ok::<_, StorageError>(())
            })
            .unwrap();
        let expected = ["x.md", "a.md", "c.md", "e.md", "b.md", "d.md", "f.md"];
        for limit in [7, 1, 2, 5] {
            fixture.views.set(0);
            let mut search = fixture.build_search(None, None);
            search.embeddings.state = Some(ConfigState::Missing);
            let request = SearchRequest {
                queries: vec!["three".into(), "two".into(), "one".into(), "two".into()],
                limit: NonZeroUsize::new(limit).unwrap(),
                ..build_request()
            };

            // When: one search ranks all three independent terms, including a duplicate.
            let links = search.search(&request).unwrap();

            // Then: each limit selects the same global prefix, with exact ties ordered by identity.
            let ids: Vec<_> = links.iter().map(|link| link.element_id.as_str()).collect();
            assert_eq!(ids, expected[..limit]);
            assert_eq!(fixture.views.get(), 1);
        }
    }

    #[test]
    fn exact_query_duplicates_preserve_original_text() {
        // Given: decoded duplicates, case and spacing variants, and punctuation in both orders.
        for body in [
            r#"["x","\u0078","X"," x ","!!!"]"#,
            r#"["!!!"," x ","X","x"]"#,
        ] {
            let fixture = ScopedFixture::new();
            let storage = open_storage(fixture.root.path());
            let cache = &storage.cache_storage;
            cache
                .with_write_tx(|| cache.replace_text(&KnowledgeId::parse("a.md").unwrap(), "x"))
                .unwrap();
            let mut search = fixture.build_search(None, None);
            let request = SearchRequest {
                queries: serde_json::from_str(body).unwrap(),
                ..build_request()
            };

            // When: one command runs all distinct texts.
            let links = search.search(&request).unwrap();

            // Then: only exact duplicates and tokenless texts are skipped in canonical order.
            assert_eq!(
                *search.embeddings.provider_texts_mutex.lock().unwrap(),
                [" x ", "X", "x"]
            );
            assert_eq!(fixture.refresh_count.get(), 1);
            assert_eq!(search.embeddings.configuration_reads, 1);
            assert_eq!(fixture.views.get(), 1);
            assert_eq!(search.embeddings.publications, 1);
            assert_eq!(links.len(), 1);
            assert_eq!(links[0].element_id.as_str(), "a.md");
        }
    }

    #[test]
    fn invalid_queries_fail_before_refresh() {
        // Given: a direct service request with no texts or a blank among valid texts.
        for queries in [vec![], vec!["query".into(), " \n".into()]] {
            let fixture = ScopedFixture::new();
            let mut search = fixture.build_search(None, None);
            let request = SearchRequest {
                queries,
                ..build_request()
            };

            // When: a caller bypasses transport validation.
            let error = search.search(&request).unwrap_err();

            // Then: no refresh, read or inference occurs.
            assert_eq!(error.get_kind(), CommandErrorKind::InvalidRequest);
            assert_eq!(fixture.refresh_count.get(), 0);
            assert_eq!(search.embeddings.configuration_reads, 0);
            assert_eq!(fixture.views.get(), 0);
            assert_eq!(fixture.calls.load(Ordering::SeqCst), 0);
        }
    }

    #[test]
    fn partial_failure_keeps_successful_vectors_and_publishes_once() {
        // Given: the first text fails and only a later semantic match can find the note.
        use crate::service::VectorDatabase;
        let fixture = ScopedFixture::new();
        let storage = open_storage(fixture.root.path());
        storage
            .vector_storage
            .with_write_tx(&fixture.config.get_identity(), || {
                storage
                    .vector_storage
                    .store_vector(&Sha256::digest(b"query"), &[1.0, 0.0], 2)
            })
            .unwrap();
        let mut search = fixture.build_search(None, None);
        let failure = QueryError {
            at: 7,
            error: "embedding connection failed".into(),
        };
        search.embeddings.failure = Some(failure.clone());
        let request = SearchRequest {
            queries: vec!["b".into(), "a".into(), "c".into()],
            ..build_request()
        };

        // When: successful inference follows the failed attempt.
        let links = search.search(&request).unwrap();

        // Then: the successful vector contributes and the original failure survives once.
        assert_eq!(
            *search.embeddings.provider_texts_mutex.lock().unwrap(),
            ["a", "b", "c"]
        );
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].element_id.as_str(), "a.md");
        assert_eq!(search.embeddings.publications, 1);
        assert_eq!(search.embeddings.stored, Some(failure));
    }

    #[test]
    fn cancellation_before_first_group_skips_inference() {
        // Given: cancellation has been requested before a single model call.
        let fixture = ScopedFixture::new();
        let mut search = fixture.build_search(None, None);
        search.is_cancelled.store(true, Ordering::SeqCst);

        // When: search reaches the first group.
        let error = search.search(&build_request()).unwrap_err();

        // Then: no provider attempt or diagnostic write is made.
        assert_eq!(error.get_kind(), CommandErrorKind::Cancelled);
        assert!(
            search
                .embeddings
                .provider_texts_mutex
                .lock()
                .unwrap()
                .is_empty()
        );
        assert_eq!(search.embeddings.publications, 0);
    }

    #[test]
    fn cancellation_precedes_failure_to_publish_an_earlier_provider_error() {
        // Given: cancellation during a failing first group and a rejected diagnostic write.
        let fixture = ScopedFixture::new();
        let mut search = fixture.build_search(None, None);
        let is_cancelled = Arc::clone(&search.is_cancelled);
        search.embeddings.hook = Some(Box::new(move || is_cancelled.store(true, Ordering::SeqCst)));
        search.embeddings.failure = Some(QueryError {
            at: 7,
            error: "embedding connection failed".into(),
        });
        search.embeddings.is_publication_rejected = true;
        let request = SearchRequest {
            queries: vec!["a".into(), "b".into()],
            ..build_request()
        };

        // When: search reaches the next group and closes the pinned read.
        let error = search.search(&request).unwrap_err();

        // Then: the known failure is offered once and cancellation stays the primary error.
        assert_eq!(error.get_kind(), CommandErrorKind::Cancelled);
        assert_eq!(
            *search.embeddings.provider_texts_mutex.lock().unwrap(),
            ["a"]
        );
        assert_eq!(search.embeddings.publications, 1);
    }

    #[test]
    fn interrupted_search_only_publishes_known_failures() {
        // Given: the first text reaches a broken text index before the next inference.
        let previous = QueryError {
            at: 1,
            error: "previous".into(),
        };
        let failure = QueryError {
            at: 7,
            error: "embedding connection failed".into(),
        };
        for first_error in [None, Some(failure)] {
            let fixture = ScopedFixture::new();
            let mut search = fixture.build_search(None, None);
            search.embeddings.stored = Some(previous.clone());
            search.embeddings.failure = first_error.clone();
            rusqlite::Connection::open(fixture.root.path().join("cache.db"))
                .unwrap()
                .execute("drop table text_index", [])
                .unwrap();
            let request = SearchRequest {
                queries: vec!["a".into(), "b".into()],
                ..build_request()
            };

            // When: the text lookup aborts the search after one provider attempt.
            let error = search.search(&request).unwrap_err();

            // Then: incomplete success keeps the previous diagnostic and failure replaces it.
            assert_eq!(error.get_kind(), CommandErrorKind::InternalError);
            assert_eq!(
                *search.embeddings.provider_texts_mutex.lock().unwrap(),
                ["a"]
            );
            assert_eq!(
                search.embeddings.publications,
                usize::from(first_error.is_some())
            );
            assert_eq!(
                search.embeddings.stored,
                first_error.or_else(|| Some(previous.clone()))
            );
        }
    }

    #[test]
    fn non_ready_configuration_preserves_fts_and_one_pinned_consumer_view() {
        for state in [
            ConfigState::Missing,
            ConfigState::Invalid(EmbeddingErrorKind::InvalidConfig),
            ConfigState::Changed,
        ] {
            // Given: vectors exist, but readiness must still disable query inference.
            let fixture = ScopedFixture::new();
            let mut search = fixture.build_search(None, None);
            search.embeddings.state = Some(state);
            // When: search runs with the unavailable configuration.
            let links = search.search(&build_request()).unwrap();
            // Then: lexical matches still use a single pinned view without inference.
            assert_eq!(links.len(), 1);
            assert_eq!(links[0].element_id.as_str(), "a.md");
            assert_eq!(fixture.calls.load(Ordering::SeqCst), 0);
            assert_eq!(search.embeddings.publications, 0);
            assert_eq!(fixture.views.get(), 1);
            assert_can_checkpoint(fixture.root.path());
        }
    }

    #[test]
    fn late_search_failure_preserves_query_diagnostic_policy() {
        // Given: the stored diagnostic predates this search and reading the winner will fail.
        let fixture = ScopedFixture::new();
        let previous = QueryError {
            at: 1,
            error: "previous".into(),
        };
        let failure = QueryError {
            at: 42,
            error: "embedding connection failed".into(),
        };
        let mut search = fixture.build_search_with_invalid_metadata();
        search.embeddings.stored = Some(previous.clone());
        search.embeddings.failure = Some(failure.clone());

        // When: inference fails and reading the lexical winner fails afterwards.
        let error = search.search(&build_request()).unwrap_err();

        // Then: the provider failure replaces the old diagnostic exactly once.
        assert_eq!(error.get_message(), "cannot search knowledge");
        assert_eq!(search.embeddings.publications, 1);
        let stored = search.embeddings.stored;
        assert_eq!(stored, Some(failure));

        // Given: only one of two planned attempts succeeds before the search stops.
        let mut search = fixture.build_search(None, None);
        search.embeddings.stored = Some(previous.clone());
        let mut inference = SearchInference::new(search.cache.as_ref(), &mut search.embeddings);
        let config = &fixture.config;
        inference.completed = 1;
        let result = Err(super::super::build_invalid_search_index_error());

        // When: the incomplete search finalizes without a provider failure.
        let error = inference.finish_search(config, 2, result).unwrap_err();

        // Then: the old diagnostic remains untouched.
        assert_eq!(error.get_message(), "invalid search index data");
        assert_eq!(search.embeddings.publications, 0);
        let stored = search.embeddings.stored;
        assert_eq!(stored, Some(previous));

        // Given: all planned attempts succeed before reading the winner fails.
        let fixture = ScopedFixture::new();
        let mut search = fixture.build_search_with_invalid_metadata();
        search.embeddings.stored = stored;

        // When: the same invalid metadata interrupts the search.
        let error = search.search(&build_request()).unwrap_err();

        // Then: full inference success clears the old diagnostic exactly once.
        assert_eq!(error.get_message(), "cannot search knowledge");
        assert_eq!(search.embeddings.publications, 1);
        let stored = search.embeddings.stored;
        assert_eq!(stored, None);
    }

    #[test]
    fn failed_publication_only_replaces_successful_search_results() {
        for is_search_failed in [true, false] {
            // Given: publication will fail after a completed attempt.
            let fixture = ScopedFixture::new();
            let mut search = fixture.build_search(None, None);
            search.embeddings.is_publication_rejected = true;
            let mut inference = SearchInference::new(search.cache.as_ref(), &mut search.embeddings);
            let config = &fixture.config;
            inference.completed = 1;
            let result = if is_search_failed {
                Err(super::super::build_invalid_search_index_error())
            } else {
                Ok(Vec::new())
            };

            // When: search finalizes with a failing diagnostic write.
            let error = inference.finish_search(config, 1, result).unwrap_err();

            // Then: the original failure takes precedence over the publication failure.
            assert_eq!(search.embeddings.publications, 1);
            let expected = if is_search_failed {
                "invalid search index data"
            } else {
                "cannot search knowledge"
            };
            assert_eq!(error.get_message(), expected);
        }
    }

    #[test]
    fn metadata_failure_after_query_releases_pinned_view() {
        // Given: a metadata failure after query embedding.
        let fixture = ScopedFixture::new();
        let root = fixture.root.path();
        let connection = rusqlite::Connection::open(root.join("cache.db")).unwrap();
        assert_eq!(
            connection
                .execute("update nodes set created_at = -1 where uri = ?1", ["a.md"])
                .unwrap(),
            1
        );
        let mut search = fixture.build_search(None, None);

        // When: search executes the query.
        let error = search.search(&build_request()).unwrap_err();

        // Then: the pinned view is released after failure.
        assert_eq!(fixture.calls.load(Ordering::SeqCst), 1);
        assert_eq!(fixture.views.get(), 1);
        assert!(fixture.observed.borrow().is_empty());
        assert_eq!(error.get_kind(), CommandErrorKind::InternalError);
        assert_eq!(error.get_message(), "cannot search knowledge");
        assert!(std::error::Error::source(&error).is_some());
        assert!(!format!("{error:?} {error}").contains("created_at"));
        // Keep the service alive: returning the error itself must release its reader.
        assert_can_checkpoint(root);
        assert_eq!(
            connection
                .execute("update nodes set created_at = 1 where uri = ?1", ["a.md"])
                .unwrap(),
            1
        );
        publish_candidate(&open_storage(root), "b", "new.rs");
        assert_eq!(
            {
                let scope_databases = open_storage(root);
                scope_databases
                    .cache_storage
                    .with_read_tx(|| {
                        Ok::<_, StorageError>(scope_databases.cache_storage.project_get_by_id())
                    })
                    .unwrap()
            }
            .unwrap(),
            2
        );
        assert_can_checkpoint(root);
        drop(search);
    }

    #[test]
    fn search_observes_metadata_and_bindings_from_original_pinned_view() {
        // Given: an original publication and a writer changing metadata.
        let fixture = ScopedFixture::new();
        let root = fixture.root.path();
        let writer = open_storage(root);
        let mut search = fixture.build_search(
            Some(Box::new(move || {
                publish_candidate(&writer, "b", "new.rs");
            })),
            None,
        );

        // When: filtered search observes the pinned view.
        let links = search.search(&build_filtered_request()).unwrap();

        // Then: metadata and bindings retain the original revision.
        assert_eq!(fixture.calls.load(Ordering::SeqCst), 1);
        assert_eq!(fixture.views.get(), 1);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].revision, 1);
        assert_eq!(
            links[0].flags,
            BTreeSet::from([SearchFlag::Stale, SearchFlag::SourceChanged])
        );
        assert_eq!(
            *fixture.observed.borrow(),
            vec![(
                Some(TreeOid::parse(&"a".repeat(40)).unwrap()),
                BTreeSet::from([SourceUri::parse("old.rs").unwrap()])
            )]
        );
        assert_eq!(
            {
                let scope_databases = open_storage(root);
                scope_databases
                    .cache_storage
                    .with_read_tx(|| {
                        Ok::<_, StorageError>(scope_databases.cache_storage.project_get_by_id())
                    })
                    .unwrap()
            }
            .unwrap(),
            2
        );
        assert_can_checkpoint(root);
        drop(search);
    }

    #[test]
    fn late_provenance_failure_releases_pinned_view_while_service_stays_alive() {
        // Given: late source-observation or provenance failures.
        for failure in [
            ProvenanceFailure::Observation,
            ProvenanceFailure::Comparison,
        ] {
            let fixture = ScopedFixture::new();
            let root = fixture.root.path();
            let mut search = fixture.build_search(None, Some(failure));

            // When: filtered search reaches the failing observation.
            let error = search.search(&build_filtered_request()).unwrap_err();

            // Then: the pinned view is released while the service remains alive.
            assert_eq!(fixture.calls.load(Ordering::SeqCst), 1);
            assert_eq!(fixture.views.get(), 1);
            assert_eq!(error.get_kind(), CommandErrorKind::InternalError);
            assert!(std::error::Error::source(&error).is_some());
            assert!(!format!("{error:?} {error}").contains("PRIVATE"));
            assert_can_checkpoint(root);
            publish_candidate(&open_storage(root), "b", "new.rs");
            assert_eq!(
                {
                    let scope_databases = open_storage(root);
                    scope_databases
                        .cache_storage
                        .with_read_tx(|| {
                            Ok::<_, StorageError>(scope_databases.cache_storage.project_get_by_id())
                        })
                        .unwrap()
                }
                .unwrap(),
                2
            );
            assert_can_checkpoint(root);
            // Ownership must release the read before the still-live service is dropped.
            drop(search);
        }
    }

    impl ScopedFixture {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let storage = open_storage(root.path());
            publish_candidate(&storage, "a", "old.rs");
            let config = build_config(2);
            seed_dimension(&storage, &config, 2);
            Self {
                reads: Rc::new(Cell::new(0)),
                refresh_count: Rc::new(Cell::new(0)),
                root,
                config,
                calls: Arc::default(),
                views: Rc::new(Cell::new(0)),
                observed: Rc::new(RefCell::new(Vec::new())),
            }
        }

        fn build_search_with_invalid_metadata(&self) -> ScopedSearch {
            let connection = rusqlite::Connection::open(self.root.path().join("cache.db")).unwrap();
            connection
                .execute("update nodes set created_at = -1 where uri = ?1", ["a.md"])
                .unwrap();
            self.build_search(None, None)
        }

        fn build_search(
            &self,
            hook: Option<Box<dyn FnOnce() + Send>>,
            failure: Option<ProvenanceFailure>,
        ) -> ScopedSearch {
            let reads = self.reads.clone();
            let local = LocalFileSystem::new(self.root.path()).unwrap();
            let mut filesystem = MockFileReader::new();
            filesystem
                .expect_file_get_by_path()
                .returning_st(move |path| {
                    reads.set(reads.get() + 1);
                    local.file_get_by_path(path)
                });
            SearchService {
                open_reader: crate::service::test_utils::build_query_reader(
                    self.root.path(),
                    "cache.db",
                    "vectors.db",
                ),
                is_cancelled: Default::default(),
                refresher: build_noop_refresher(self.refresh_count.clone()),
                cache: Rc::new(ReadOnlyStorage {
                    inner: open_storage(self.root.path()).cache_storage,
                    views: self.views.clone(),
                }),
                embeddings: Query {
                    config: self.config.clone(),
                    state: None,
                    failure: None,
                    stored: None,
                    publications: 0,
                    is_publication_rejected: false,
                    calls: self.calls.clone(),
                    provider_texts_mutex: Arc::default(),
                    configuration_reads: 0,
                    hook,
                },
                filesystem,
                markdown: MarkdownParser::new(),
                provenance: Observations {
                    events: RefCell::new(Vec::new()),
                    observed: self.observed.clone(),
                    failure,
                },
            }
        }
    }

    impl Embedder for Query {
        fn get_configuration(&mut self) -> EmbeddingResult<ConfigState> {
            self.configuration_reads += 1;
            Ok(self
                .state
                .take()
                .unwrap_or_else(|| ConfigState::Ready(self.config.clone())))
        }

        fn drain(&mut self) -> EmbeddingResult<DrainOutcome> {
            panic!("search cannot drain")
        }

        fn embed_query(&mut self, _: &str) -> EmbeddingResult<QueryEmbedding> {
            panic!("use captured configuration")
        }

        fn embed_query_with_config(
            &mut self,
            _: QueryEmbeddingRequest<'_>,
        ) -> EmbeddingResult<QueryEmbedding> {
            panic!("search uses grouped inference")
        }

        fn embed_query_group(
            &mut self,
            _: &EmbeddingConfig,
            _: Option<NonZeroUsize>,
            _: &[&str],
        ) -> Result<QueryEmbeddingGroup, QueryEmbeddingGroupError> {
            panic!("search executes inference inside each task")
        }

        fn publish_query_result(
            &mut self,
            identity: &Sha256,
            failure: Option<&QueryError>,
        ) -> EmbeddingResult<VectorOutcome<()>> {
            assert_eq!(*identity, self.config.get_identity());
            self.publications += 1;
            if self.is_publication_rejected {
                return Err(EmbeddingError::new(EmbeddingErrorKind::InternalError));
            }
            self.stored = failure.cloned();
            Ok(VectorOutcome::Current(()))
        }
    }

    impl SearchEmbeddings for Query {
        fn prepare_query_group(
            &mut self,
            config: &EmbeddingConfig,
            dimensions: NonZeroUsize,
        ) -> EmbeddingResult<Option<Arc<QueryEncoder>>> {
            assert_eq!(dimensions.get(), 2);
            assert_eq!(config.get_identity(), self.config.get_identity());
            let provider_texts_mutex = Arc::clone(&self.provider_texts_mutex);
            let calls = Arc::clone(&self.calls);
            let hook_mutex = Mutex::new(self.hook.take());
            let failure = self.failure.take();
            Ok(Some(Arc::new(move |text| {
                calls.fetch_add(1, Ordering::SeqCst);
                provider_texts_mutex.lock().unwrap().push(text.to_owned());
                if let Some(hook) = hook_mutex.lock().unwrap().take() {
                    hook();
                }
                match &failure {
                    Some(error) => QueryOutcome::ProviderFailure(error.clone()),
                    None => QueryOutcome::Vector(vec![1.0, 0.0]),
                }
            })))
        }

        fn build_query_group(
            &self,
            config: &EmbeddingConfig,
            outcomes: Vec<QueryOutcome>,
        ) -> Result<QueryEmbeddingGroup, QueryEmbeddingGroupError> {
            let Ok([outcome]) = <[_; 1]>::try_from(outcomes) else {
                panic!("expected one attempt")
            };
            Ok(match outcome {
                QueryOutcome::Vector(vector) => QueryEmbeddingGroup::Ready {
                    embeddings: vec![QueryEmbedding::Available {
                        identity: config.get_identity(),
                        vector,
                    }],
                    last_error: None,
                },
                QueryOutcome::ProviderFailure(failure) => QueryEmbeddingGroup::Ready {
                    embeddings: vec![QueryEmbedding::Unavailable],
                    last_error: Some(failure),
                },
                QueryOutcome::Interrupted(_) => panic!("unexpected interruption"),
            })
        }
    }

    impl SourceProvenance for Observations {
        fn validate_revisions(&self, revisions: &BTreeSet<TreeOid>) -> Result<(), SnapshotError> {
            self.events.borrow_mut().push("validate".into());
            assert!(revisions.is_empty() || *revisions == BTreeSet::from([build_revision()]));
            Ok(())
        }

        fn observe_sources(
            &self,
            request: ProvenanceRequest<'_>,
        ) -> DocumentResult<ProvenanceObservation> {
            self.events.borrow_mut().push("observe".into());
            if matches!(self.failure, Some(ProvenanceFailure::Observation)) {
                return Err(DocumentError::new_with_cause(
                    DocumentErrorKind::InternalError,
                    "cannot observe sources",
                    std::io::Error::other("PRIVATE provenance payload"),
                ));
            }
            self.observed
                .borrow_mut()
                .push((request.source_snapshot.cloned(), request.sources.clone()));
            Ok(ProvenanceObservation {
                changed_sources: BTreeSet::new(),
                flags: BTreeSet::from([SearchFlag::SourceChanged]),
                issues: BTreeSet::new(),
            })
        }

        fn compare_revision(
            &self,
            request: SourceRevisionRequest<'_>,
        ) -> Result<SourceRevisionComparison, SnapshotError> {
            self.events.borrow_mut().push("compare".into());
            assert_eq!(
                request.source_snapshot,
                Some(&TreeOid::parse(&"a".repeat(40)).unwrap())
            );
            assert_eq!(request.source.as_str(), "old.rs");
            assert_eq!(request.revision, &build_revision());
            if matches!(self.failure, Some(ProvenanceFailure::Comparison)) {
                return Err(SnapshotError::new_with_cause(
                    "cannot compare sources",
                    std::io::Error::other("PRIVATE comparison payload"),
                ));
            }
            Ok(SourceRevisionComparison::Equal)
        }
    }
    use crate::service::test_utils::{
        delegate_cache_reads, delegate_cache_writes, delegate_graph_reads,
    };

    impl crate::service::StorageRead for ReadOnlyStorage {
        delegate_cache_reads!();
    }

    impl crate::service::GraphRead for ReadOnlyStorage {
        delegate_graph_reads!();
    }

    impl crate::service::CacheDatabase for ReadOnlyStorage {
        delegate_cache_writes!();

        fn with_read_tx<T, E, F>(&self, operation: F) -> Result<T, TransactionError<E>>
        where
            F: FnOnce() -> Result<T, E>,
        {
            self.views.set(self.views.get() + 1);
            assert_eq!(self.views.get(), 1, "search opened a second view");
            self.inner.with_read_tx(operation)
        }

        fn with_write_tx<T, E, F>(&self, operation: F) -> Result<T, TransactionError<E>>
        where
            F: FnOnce() -> Result<T, E>,
        {
            self.inner.with_write_tx(operation)
        }

        fn with_status_read_tx<T, E, F>(
            &self,
            operation: F,
        ) -> Result<Option<T>, TransactionError<E>>
        where
            F: FnOnce() -> Result<T, E>,
        {
            self.inner.with_status_read_tx(operation)
        }
    }

    fn open_storage(root: &Path) -> TestDatabases {
        crate::storage::open_test_storage(&root.join("cache.db"), &root.join("vectors.db")).unwrap()
    }
    fn publish_candidate(storage: &TestDatabases, oid: &str, source: &str) {
        let id = KnowledgeId::parse("a.md").unwrap();
        storage
            .cache_storage
            .with_write_tx(|| {
                let unit = &storage.cache_storage;
                unit.nodes_upsert_by_id(&NodeMetadata::Knowledge(KnowledgeMetadata {
                    id: id.clone(),
                    uri: id.clone(),
                    kind: ElementKind::Vertex,
                    hash: Sha256::digest(b"body"),
                    created_at: 1,
                    source_snapshot: Some(TreeOid::parse(&oid.repeat(40)).unwrap()),
                    lines: LineRange::new(1, 2).unwrap(),
                    search_hash: Sha256::digest(b"query"),
                }))
                .unwrap();
                unit.replace_text(&id, "query").unwrap();
                unit.edges_delete_by_source_id(&id).unwrap();
                unit.edges_save_by_source_id_and_target_id_and_type(
                    &Edge::new(
                        id,
                        EdgeTarget::Source(SourceUri::parse(source).unwrap()),
                        EdgeType::parse("external").unwrap(),
                    )
                    .unwrap(),
                )
                .unwrap();

                unit.project_get_revision()
            })
            .unwrap();
    }
    fn build_filtered_request() -> SearchRequest {
        SearchRequest {
            filters: SearchFilters {
                needs_recheck: RecheckFilter::Required,
                sources: BTreeSet::from([SourceUri::parse("old.rs").unwrap()]),
                source_revisions: BTreeSet::from([build_revision()]),
            },
            ..build_request()
        }
    }
    fn build_request() -> SearchRequest {
        SearchRequest {
            filters: Default::default(),
            queries: vec!["query".into()],
            limit: NonZeroUsize::new(10).unwrap(),
        }
    }
    fn build_revision() -> TreeOid {
        TreeOid::parse(&"c".repeat(40)).unwrap()
    }
    fn assert_can_checkpoint(root: &Path) {
        for name in ["cache.db", "vectors.db"] {
            let connection = rusqlite::Connection::open(root.join(name)).unwrap();
            let busy: i64 = connection
                .query_row("pragma wal_checkpoint(truncate)", [], |row| row.get(0))
                .unwrap();
            assert_eq!(busy, 0, "leaked read prevented checkpoint of {name}");
        }
    }
}

mod filters {
    use super::{
        build_config, build_noop_refresher, make_text_match, make_vector_match, seed_dimension,
    };
    use crate::{
        domain::{
            Edge, EdgeTarget, EdgeType, ElementKind, KnowledgeId, RepoPath, Sha256, SourceUri,
            TreeOid,
        },
        filesystem::LocalFileSystem,
        markdown::MarkdownParser,
        service::{
            CacheDatabase, CommandErrorKind, ConfigState, DocumentResult, DrainOutcome, Embedder,
            EmbeddingConfig, EmbeddingResult, KnowledgeMetadata, MarkdownCodec, MockRefresher,
            NodeMetadata, ProvenanceObservation, ProvenanceRequest, QueryEmbedding,
            QueryEmbeddingGroup, QueryEmbeddingGroupError, QueryEmbeddingRequest, QueryError,
            RecheckFilter, SearchFilters, SearchFlag, SearchRequest, Searcher, SnapshotError,
            SnapshotErrorKind, SourceProvenance, SourceRevisionComparison, SourceRevisionRequest,
            TextMatch, VectorMatch, VectorOutcome, search::SearchService,
        },
        storage::TestDatabases,
    };
    use std::{cell::Cell, collections::BTreeSet, num::NonZeroUsize, path::Path, rc::Rc};

    #[derive(Clone, Copy)]
    enum Candidate {
        Present,
        Absent,
    }
    struct Fixture {
        search: TestSearch,
        queries: Rc<Cell<usize>>,
        validations: Rc<Cell<usize>>,
        observations: Rc<Cell<usize>>,
    }
    struct Query(Rc<Cell<usize>>);
    struct Probe {
        failure: Option<SnapshotErrorKind>,
        compare_failure: Option<SnapshotErrorKind>,
        observations: Rc<Cell<usize>>,
        validations: Rc<Cell<usize>>,
    }
    type TestSearch = SearchService<
        MockRefresher,
        Query,
        LocalFileSystem,
        MarkdownParser,
        Probe,
        crate::storage::CacheStorage,
    >;

    #[test]
    fn eligible_channel_ranks_are_recomputed_before_fusion() {
        // Given: the excluded candidate ranks first in text and third in vectors.
        let fts = [
            make_text_match("excluded.md", -4.0),
            make_text_match("a.md", -3.0),
            make_text_match("b.md", -2.0),
            make_text_match("c.md", -1.0),
        ];
        let vectors = [
            make_vector_match("b.md", 0.0),
            make_vector_match("c.md", 0.5),
            make_vector_match("excluded.md", 1.0),
            make_vector_match("a.md", 1.5),
        ];

        // When: filter before assigning one-based ranks in each channel.
        let ranked = rank_filtered(&fts, &vectors, &["a.md", "b.md", "c.md"], 3);

        // Then: closing the gaps moves the text head above the second vector hit.
        assert_eq!(ranked, ["b.md", "a.md", "c.md"]);
    }

    #[test]
    fn excluded_channel_heads_do_not_consume_limit() {
        // Given: the channel starts with an excluded identity.
        let fts = [
            make_text_match("excluded.md", -3.0),
            make_text_match("a.md", -2.0),
        ];
        let vectors = [
            make_vector_match("excluded.md", 0.0),
            make_vector_match("b.md", 1.0),
        ];
        // When / Then: the next eligible result fills the only slot.
        assert_eq!(rank_filtered(&fts, &[], &["a.md"], 1), ["a.md"]);
        assert_eq!(rank_filtered(&[], &vectors, &["b.md"], 1), ["b.md"]);
    }

    #[test]
    fn eligible_ties_and_duplicates_keep_identity_order() {
        // Given: equal scores and repeated matches arrive in storage order.
        let fts = [
            make_text_match("excluded.md", -3.0),
            make_text_match("a.md", -2.0),
            make_text_match("b.md", -2.0),
            make_text_match("a.md", -1.0),
        ];
        // When / Then: the eligible tie keeps identity order without duplicates.
        assert_eq!(
            rank_filtered(&fts, &[], &["a.md", "b.md"], 2),
            ["a.md", "b.md"]
        );
        // Given: equal scores and repeated matches arrive in storage order.
        let vectors = [
            make_vector_match("a.md", 0.0),
            make_vector_match("b.md", 0.0),
            make_vector_match("b.md", 1.0),
        ];
        // When / Then: the eligible tie keeps identity order without duplicates.
        assert_eq!(
            rank_filtered(&[], &vectors, &["a.md", "b.md"], 2),
            ["a.md", "b.md"]
        );
    }

    #[test]
    fn excluded_nonfinite_metrics_remain_integrity_errors() {
        // Given: the excluded candidate has a nonfinite metric.
        for metric in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            for (fts, vectors) in [
                (vec![make_text_match("excluded.md", metric)], vec![]),
                (vec![], vec![make_vector_match("excluded.md", metric)]),
            ] {
                // When / Then: filtering cannot hide invalid metrics.
                assert_eq!(
                    super::rank_matches(&fts, &vectors, Some(&[]), 1)
                        .unwrap_err()
                        .get_kind(),
                    CommandErrorKind::InternalError
                );
            }
        }
    }

    #[test]
    fn punctuation_only_search_validates_all_revisions_without_matching_or_inference() {
        // Given: two requested revisions and no tokens, with an unusable text index.
        let root = tempfile::tempdir().unwrap();
        let Fixture {
            mut search,
            queries,
            validations,
            ..
        } = build_search(root.path(), Candidate::Present, None);
        rusqlite::Connection::open(root.path().join("cache.db"))
            .unwrap()
            .execute("drop table text_index", [])
            .unwrap();
        let mut request = build_request("!!!");
        request.queries.push(" ? ".into());
        request.filters.source_revisions = BTreeSet::from([parse_tree("1"), parse_tree("f")]);

        // When: the service processes the punctuation-only request.
        let links = search.search(&request).unwrap();

        // Then: both revisions reach preflight and only configuration is read from the embedder.
        assert!(links.is_empty());
        assert_eq!(validations.get(), 1);
        assert_eq!(queries.get(), 1);
    }

    #[test]
    fn revision_preflight_precedes_provider_and_candidate_dependent_exits() {
        // Given: missing, malformed or unreadable revisions and queries with or without matches.
        for (snapshot, command) in [
            (SnapshotErrorKind::NotFound, CommandErrorKind::NotFound),
            (
                SnapshotErrorKind::InvalidRequest,
                CommandErrorKind::InvalidRequest,
            ),
            (
                SnapshotErrorKind::InternalError,
                CommandErrorKind::InternalError,
            ),
        ] {
            for (query, candidate, unmatched) in [
                ("!!!", Candidate::Present, false),
                (" * : ", Candidate::Present, false),
                ("absent", Candidate::Present, false),
                ("query", Candidate::Absent, false),
                ("query", Candidate::Present, true),
            ] {
                let root = tempfile::tempdir().unwrap();
                let Fixture {
                    mut search,
                    queries,
                    validations,
                    ..
                } = build_search(root.path(), candidate, Some(snapshot));
                let mut request = build_request(query);
                request.filters.source_revisions =
                    BTreeSet::from([parse_tree("1"), parse_tree("f")]);
                if unmatched {
                    request
                        .filters
                        .sources
                        .insert(SourceUri::parse("missing.rs").unwrap());
                }

                // When: search validates both revisions before examining candidates.
                let result = search.search(&request);

                // Then: the original failure remains visible without provider access.
                assert_eq!(result.unwrap_err().get_kind(), command, "{query:?}");
                assert_eq!(
                    queries.get(),
                    0,
                    "provider/config invoked before root validation"
                );
                assert_eq!(validations.get(), 1);
            }
        }
    }

    #[test]
    fn revision_comparison_errors_preserve_typed_codes() {
        // Given
        for (snapshot, command) in [
            (SnapshotErrorKind::NotFound, CommandErrorKind::NotFound),
            (
                SnapshotErrorKind::InvalidRequest,
                CommandErrorKind::InvalidRequest,
            ),
            (
                SnapshotErrorKind::InternalError,
                CommandErrorKind::InternalError,
            ),
        ] {
            let root = tempfile::tempdir().unwrap();
            let Fixture { mut search, .. } = build_search(root.path(), Candidate::Present, None);
            search.provenance.compare_failure = Some(snapshot);
            let mut request = build_request("query");
            request.filters.source_revisions.insert(parse_tree("1"));

            // When / Then
            assert_eq!(search.search(&request).unwrap_err().get_kind(), command);
        }
    }

    #[test]
    fn distinct_queries_retain_the_first_flags_admitted_by_the_filter() {
        // Given: the source changes back after the first observation of one matching note.
        let root = tempfile::tempdir().unwrap();
        let Fixture {
            mut search,
            observations,
            ..
        } = build_search(root.path(), Candidate::Present, None);
        let mut request = build_request("query");
        request
            .queries
            .extend(["query first".into(), "query second".into()]);
        request.filters.needs_recheck = RecheckFilter::Required;

        // When: all three queries find the note.
        let links = search.search(&request).unwrap();

        // Then: filtering and rendering share one observation across queries.
        let observations = observations.get();
        assert_eq!(observations, 1);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].element_id.as_str(), "note.md");
        assert_eq!(links[0].flags, BTreeSet::from([SearchFlag::SourceChanged]));
    }

    #[test]
    fn changing_observer_is_called_once_and_retained_flags_drive_rendering() {
        // Given
        let root = tempfile::tempdir().unwrap();
        let Fixture {
            mut search,
            observations,
            ..
        } = build_search(root.path(), Candidate::Present, None);
        let mut request = build_request("query");
        request.filters.needs_recheck = RecheckFilter::Required;

        // When
        let links = search.search(&request).unwrap();

        // Then
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].element_id.as_str(), "note.md");
        assert_eq!(links[0].flags, BTreeSet::from([SearchFlag::SourceChanged]));
        assert_eq!(observations.get(), 1);
        assert!(search.search(&request).unwrap().is_empty());
        assert_eq!(observations.get(), 2);
        request.filters.needs_recheck = RecheckFilter::NotRequired;
        assert_eq!(search.search(&request).unwrap().len(), 1);
        assert_eq!(observations.get(), 3);
    }

    impl Embedder for Query {
        fn get_configuration(&mut self) -> EmbeddingResult<ConfigState> {
            self.0.set(self.0.get() + 1);
            Ok(ConfigState::Ready(build_config(2)))
        }

        fn drain(&mut self) -> EmbeddingResult<DrainOutcome> {
            panic!("no drain")
        }

        fn embed_query(&mut self, _: &str) -> EmbeddingResult<QueryEmbedding> {
            self.0.set(self.0.get() + 1);
            Ok(QueryEmbedding::Unavailable)
        }

        fn embed_query_with_config(
            &mut self,
            _: QueryEmbeddingRequest<'_>,
        ) -> EmbeddingResult<QueryEmbedding> {
            self.0.set(self.0.get() + 1);
            Ok(QueryEmbedding::Unavailable)
        }

        fn embed_query_group(
            &mut self,
            _: &EmbeddingConfig,
            _: Option<NonZeroUsize>,
            _: &[&str],
        ) -> Result<QueryEmbeddingGroup, QueryEmbeddingGroupError> {
            self.0.set(self.0.get() + 1);
            Ok(QueryEmbeddingGroup::Unavailable)
        }

        fn publish_query_result(
            &mut self,
            _: &Sha256,
            _: Option<&QueryError>,
        ) -> EmbeddingResult<VectorOutcome<()>> {
            panic!("unexpected query publication")
        }
    }

    impl super::SearchEmbeddings for Query {
        fn prepare_query_group(
            &mut self,
            _: &EmbeddingConfig,
            _: NonZeroUsize,
        ) -> EmbeddingResult<Option<std::sync::Arc<super::QueryEncoder>>> {
            self.0.set(self.0.get() + 1);
            Ok(None)
        }

        fn build_query_group(
            &self,
            _: &EmbeddingConfig,
            _: Vec<super::QueryOutcome>,
        ) -> Result<QueryEmbeddingGroup, QueryEmbeddingGroupError> {
            panic!("no model calls were admitted")
        }
    }

    impl SourceProvenance for Probe {
        fn validate_revisions(&self, revisions: &BTreeSet<TreeOid>) -> Result<(), SnapshotError> {
            self.validations.set(self.validations.get() + 1);
            assert!(
                revisions.is_empty()
                    || revisions == &BTreeSet::from([parse_tree("1"), parse_tree("f")])
                    || revisions == &BTreeSet::from([parse_tree("1")])
            );
            if let Some(kind) = self.failure {
                return Err(SnapshotError::new(kind, "cannot validate requested tree"));
            }
            Ok(())
        }

        fn observe_sources(
            &self,
            _: ProvenanceRequest<'_>,
        ) -> DocumentResult<ProvenanceObservation> {
            self.observations.set(self.observations.get() + 1);
            let flags = if self.observations.get() == 1 {
                BTreeSet::from([SearchFlag::SourceChanged])
            } else {
                BTreeSet::new()
            };
            Ok(ProvenanceObservation {
                changed_sources: BTreeSet::new(),
                flags,
                issues: BTreeSet::new(),
            })
        }

        fn compare_revision(
            &self,
            _: SourceRevisionRequest<'_>,
        ) -> Result<SourceRevisionComparison, SnapshotError> {
            if let Some(kind) = self.compare_failure {
                return Err(SnapshotError::new(kind, "cannot compare requested tree"));
            }
            Ok(SourceRevisionComparison::Equal)
        }
    }
    fn build_search(
        root: &Path,
        candidate: Candidate,
        failure: Option<SnapshotErrorKind>,
    ) -> Fixture {
        let mut storage =
            crate::storage::open_test_storage(&root.join("cache.db"), &root.join("vectors.db"))
                .unwrap();
        if matches!(candidate, Candidate::Present) {
            publish_note(root, &mut storage);
        }
        seed_dimension(&storage, &build_config(2), 2);
        let queries = Rc::new(Cell::new(0));
        let validations = Rc::new(Cell::new(0));
        let observations = Rc::new(Cell::new(0));
        let search = SearchService {
            open_reader: crate::service::test_utils::build_query_reader(
                root,
                "cache.db",
                "vectors.db",
            ),
            is_cancelled: Default::default(),
            refresher: build_noop_refresher(Rc::default()),
            cache: Rc::new(storage.cache_storage),
            embeddings: Query(queries.clone()),
            filesystem: LocalFileSystem::new(root).unwrap(),
            markdown: MarkdownParser::new(),
            provenance: Probe {
                failure,
                compare_failure: None,
                observations: observations.clone(),
                validations: validations.clone(),
            },
        };
        Fixture {
            search,
            queries,
            validations,
            observations,
        }
    }
    fn publish_note(root: &Path, storage: &mut TestDatabases) {
        let bytes = b"<!-- letopis: {\"created_at\":1} -->\nquery\n";
        std::fs::write(root.join("note.md"), bytes).unwrap();
        let parsed = MarkdownParser::new()
            .file_parse(&RepoPath::parse("note.md").unwrap(), bytes)
            .unwrap()
            .unwrap();
        let element = &parsed.elements[0].element;
        let id = KnowledgeId::parse("note.md").unwrap();
        storage
            .cache_storage
            .with_write_tx(|| {
                let unit = &storage.cache_storage;
                unit.nodes_upsert_by_id(&NodeMetadata::Knowledge(KnowledgeMetadata {
                    id: id.clone(),
                    uri: id.clone(),
                    kind: ElementKind::Vertex,
                    hash: element.hash,
                    created_at: 1,
                    source_snapshot: Some(parse_tree("1")),
                    lines: element.lines,
                    search_hash: Sha256::digest(b"query"),
                }))
                .unwrap();
                unit.replace_text(&id, "query").unwrap();
                unit.edges_save_by_source_id_and_target_id_and_type(
                    &Edge::new(
                        id,
                        EdgeTarget::Source(SourceUri::parse("code.rs").unwrap()),
                        EdgeType::parse("external").unwrap(),
                    )
                    .unwrap(),
                )
                .unwrap();

                unit.project_get_revision()
            })
            .unwrap();
    }
    fn build_request(query: &str) -> SearchRequest {
        SearchRequest {
            filters: SearchFilters::default(),
            queries: vec![query.into()],
            limit: NonZeroUsize::new(10).unwrap(),
        }
    }
    fn parse_tree(digit: &str) -> TreeOid {
        TreeOid::parse(&digit.repeat(40)).unwrap()
    }
    fn rank_filtered(
        fts: &[TextMatch],
        vectors: &[VectorMatch],
        eligible: &[&str],
        limit: usize,
    ) -> Vec<String> {
        super::rank_matches(fts, vectors, Some(eligible), limit).unwrap()
    }
}

fn build_noop_refresher(refresh_count: Rc<Cell<usize>>) -> MockRefresher {
    let mut refresher = MockRefresher::new();
    refresher.expect_reindex().times(0);
    refresher.expect_refresh().returning_st(move |_| {
        refresh_count.set(refresh_count.get() + 1);
        Ok(RefreshOutcome {
            revision: 1,
            is_published: false,
            files_updated: 0,
            files_removed: 0,
            invalid_files_updated: 0,
        })
    });
    refresher
}

mod comparisons {
    use super::super::RevisionComparisons;

    mod tests {
        use super::RevisionComparisons;
        use crate::{
            domain::{SourceUri, TreeOid},
            service::{
                DocumentResult, ProvenanceObservation, ProvenanceRequest, SnapshotError,
                SnapshotErrorKind, SourceProvenance, SourceRevisionComparison,
                SourceRevisionRequest,
            },
        };
        use std::{
            cell::{Cell, RefCell},
            collections::BTreeSet,
        };

        type ComparisonKey = (Option<TreeOid>, SourceUri, TreeOid);
        #[derive(Default)]
        struct Recorded {
            calls: RefCell<Vec<ComparisonKey>>,
            failure: Cell<bool>,
            result: Cell<Option<SourceRevisionComparison>>,
        }

        #[test]
        fn exact_basis_address_range_and_revision_are_distinct() {
            // Given: requests differ in exactly one key component, including an absent basis.
            let provenance = Recorded::default();
            let mut comparisons = RevisionComparisons::new(&provenance);
            let first = TreeOid::parse(&"a".repeat(40)).unwrap();
            let second = TreeOid::parse(&"b".repeat(40)).unwrap();
            let whole = SourceUri::parse("a").unwrap();
            let range = SourceUri::parse("a#L1-L1").unwrap();
            let other = SourceUri::parse("b").unwrap();
            let requests = [
                (None, &whole, &first),
                (Some(&first), &whole, &first),
                (Some(&second), &whole, &first),
                (Some(&first), &range, &first),
                (Some(&first), &other, &first),
                (Some(&first), &whole, &second),
            ];
            // When: each request is repeated, without changing their exact identities.
            for (basis, source, revision) in requests {
                let request = SourceRevisionRequest {
                    source_snapshot: basis,
                    source,
                    revision,
                };
                let left = comparisons.compare_revision(request).unwrap();
                let right = comparisons.compare_revision(request).unwrap();
                assert_eq!(left, right);
            }
            // Then: each exact key is demanded once, in its first-use order.
            assert_eq!(provenance.calls.borrow().len(), 6);
            assert_eq!(
                provenance.calls.borrow()[0],
                (None, whole.clone(), first.clone())
            );
            assert_eq!(provenance.calls.borrow()[5], (Some(first), whole, second));
        }

        #[test]
        fn revision_failures_are_retried_and_overflow_recomputes() {
            // Given: one failing comparison is retried after repair.
            let provenance = Recorded::default();
            let mut comparisons = RevisionComparisons::new(&provenance);
            let tree = TreeOid::parse(&"a".repeat(40)).unwrap();
            let source = SourceUri::parse("a").unwrap();
            let request = SourceRevisionRequest {
                source_snapshot: Some(&tree),
                source: &source,
                revision: &tree,
            };
            provenance.failure.set(true);
            assert_eq!(
                comparisons
                    .compare_revision(request)
                    .unwrap_err()
                    .get_kind(),
                SnapshotErrorKind::InternalError
            );
            provenance.failure.set(false);
            // When: the repaired result and 4096 additional distinct addresses are demanded.
            assert_eq!(
                comparisons.compare_revision(request).unwrap(),
                SourceRevisionComparison::Equal
            );
            for n in 0..4096 {
                let source = SourceUri::parse(&format!("source{n}")).unwrap();
                comparisons
                    .compare_revision(SourceRevisionRequest {
                        source: &source,
                        ..request
                    })
                    .unwrap();
            }
            let overflow = SourceUri::parse("source4095").unwrap();
            comparisons.compare_revision(request).unwrap();
            comparisons
                .compare_revision(SourceRevisionRequest {
                    source: &overflow,
                    ..request
                })
                .unwrap();
            // Then: the failure was retried, a cached success reused and overflow recomputed.
            assert_eq!(provenance.calls.borrow().len(), 4099);
        }

        #[test]
        fn successful_comparison_variants_are_preserved() {
            for expected in [
                SourceRevisionComparison::Different,
                SourceRevisionComparison::SourceNotFound,
                SourceRevisionComparison::Unfetched,
            ] {
                // Given: a demanded typed result, independent of the later collaborator value.
                let provenance = Recorded::default();
                provenance.result.set(Some(expected));
                let tree = TreeOid::parse(&"a".repeat(40)).unwrap();
                let source = SourceUri::parse("a").unwrap();
                let request = SourceRevisionRequest {
                    source_snapshot: Some(&tree),
                    source: &source,
                    revision: &tree,
                };
                let mut comparisons = RevisionComparisons::new(&provenance);
                // When: the successful exact comparison is requested again.
                assert_eq!(comparisons.compare_revision(request).unwrap(), expected);
                provenance.result.set(Some(SourceRevisionComparison::Equal));
                let result = comparisons.compare_revision(request).unwrap();
                // Then: the original typed result is returned without more historical work.
                assert_eq!(result, expected);
                assert_eq!(provenance.calls.borrow().len(), 1);
            }
        }

        #[test]
        fn unavailable_basis_is_rechecked_when_the_same_key_becomes_available() {
            // Given: a declared basis is unavailable on the first demanded comparison.
            let provenance = Recorded::default();
            provenance
                .result
                .set(Some(SourceRevisionComparison::BasisUnavailable));
            let tree = TreeOid::parse(&"a".repeat(40)).unwrap();
            let source = SourceUri::parse("a").unwrap();
            let request = SourceRevisionRequest {
                source_snapshot: Some(&tree),
                source: &source,
                revision: &tree,
            };
            let mut comparisons = RevisionComparisons::new(&provenance);
            assert_eq!(
                comparisons.compare_revision(request).unwrap(),
                SourceRevisionComparison::BasisUnavailable
            );
            // When: the same basis appears before its next demand.
            provenance.result.set(Some(SourceRevisionComparison::Equal));
            let result = comparisons.compare_revision(request).unwrap();
            // Then: the negative classification cannot hide the now available bytes.
            assert_eq!(result, SourceRevisionComparison::Equal);
            assert_eq!(provenance.calls.borrow().len(), 2);
        }

        impl SourceProvenance for Recorded {
            fn validate_revisions(&self, _: &BTreeSet<TreeOid>) -> Result<(), SnapshotError> {
                panic!("caller validates roots before eligibility")
            }

            fn observe_sources(
                &self,
                _: ProvenanceRequest<'_>,
            ) -> DocumentResult<ProvenanceObservation> {
                panic!("comparisons never observe live bytes")
            }

            fn compare_revision(
                &self,
                request: SourceRevisionRequest<'_>,
            ) -> Result<SourceRevisionComparison, SnapshotError> {
                self.calls.borrow_mut().push((
                    request.source_snapshot.cloned(),
                    request.source.clone(),
                    request.revision.clone(),
                ));
                if self.failure.get() {
                    return Err(SnapshotError::new(
                        SnapshotErrorKind::InternalError,
                        "comparison failure",
                    ));
                }
                Ok(self.result.get().unwrap_or(SourceRevisionComparison::Equal))
            }
        }
    }
}

mod parse_reuse {
    use crate::{
        domain::{ElementKind, KnowledgeId, LineRange, RepoPath, Sha256, TreeOid},
        markdown::{Diagnostic, MarkdownParser},
        service::{
            CacheDatabase, CapturedFile, CommandError, CommandErrorKind, CommandResult,
            DocumentResult, FileError, FileErrorKind, FileStat, KnowledgeMetadata, MarkdownCodec,
            MockFileReader, NodeMetadata, ParsedFile, ProvenanceObservation, ProvenanceRequest,
            RecheckFilter, SearchFilters, SearchFlag, SearchLink, SnapshotError, SourceProvenance,
            SourceRevisionComparison, SourceRevisionRequest, StorageError, TransactionError,
            VectorMatch,
            search::{
                CurrentKnowledge, RankedCandidate, RevisionComparisons, SearchEligibility,
                SearchRanking,
            },
        },
        storage::{TestDatabases, open_test_storage},
    };
    use std::{
        cell::Cell,
        collections::{BTreeMap, BTreeSet},
        num::NonZeroUsize,
        path::Path,
    };

    struct CountedParser(Cell<usize>);
    pub(super) struct NoSources;

    #[test]
    fn interleaved_vector_hits_reuse_parses_without_reordering_ranks() {
        // Given: distance order alternates files and the leading section has changed.
        let bytes = build_sections(2);
        let mut nodes_by_id = build_metadata("a.md", &bytes);
        nodes_by_id.extend(build_metadata("b.md", &bytes));
        let changed = KnowledgeId::parse("a.md#s0000").unwrap();
        nodes_by_id.get_mut(&changed).unwrap().hash = Sha256::digest(b"old");
        let parser = CountedParser(Cell::new(0));
        let files = build_files(vec![Some(bytes); 4]);
        let root = tempfile::tempdir().unwrap();
        let storage =
            open_test_storage(&root.path().join("cache"), &root.path().join("vectors")).unwrap();
        let cache = &storage.cache_storage;
        cache
            .with_write_tx(|| {
                for node in nodes_by_id.values() {
                    cache.nodes_upsert_by_id(&NodeMetadata::Knowledge(node.clone()))?;
                }
                Ok::<_, StorageError>(())
            })
            .unwrap();
        let matches = build_interleaved_matches(&nodes_by_id);
        let filters = SearchFilters {
            needs_recheck: RecheckFilter::NotRequired,
            ..Default::default()
        };

        // When: two queries match the same sections with freshness filtering.
        let links = cache
            .with_read_tx(|| {
                let mut ranking = SearchRanking::new(SearchEligibility {
                    storage_read: cache,
                    filters: &filters,
                    current: CurrentKnowledge {
                        filesystem: &files,
                        markdown: &parser,
                        last_parsed: None,
                    },
                    comparisons: RevisionComparisons::new(&NoSources),
                });
                ranking.add_vector_matches(matches.clone())?;
                ranking.add_vector_matches(matches)?;
                ranking.into_links(NonZeroUsize::new(4).unwrap())
            })
            .unwrap();

        // Then: four captures need two parses and surviving ranks follow distance.
        assert_eq!(parser.0.get(), 2);
        assert_eq!(links.len(), 3);
        assert_eq!(links[0].element_id.as_str(), "b.md#s0000");
        assert_eq!(links[1].element_id.as_str(), "a.md#s0001");
        assert_eq!(links[2].element_id.as_str(), "b.md#s0001");
    }

    #[test]
    fn repeated_bindings_capture_every_time_but_parse_once_per_operation() {
        // Given: eight published sections of one unchanged current file.
        let bytes = build_sections(8);
        let nodes = build_metadata("note.md", &bytes);
        let parser = CountedParser(Cell::new(0));
        let root = tempfile::tempdir().unwrap();
        let storage =
            open_test_storage(&root.path().join("cache"), &root.path().join("vectors")).unwrap();
        let files = build_files(vec![Some(bytes.clone()); 16]);
        // When: the same live collaborators serve two independent eligibility operations.
        let first = get_links(&storage, &files, &parser, &nodes);
        let second = get_links(&storage, &files, &parser, &nodes);
        // Then: all links remain current, all sixteen captures occur, and neither parse survives its operation.
        assert_eq!(first.len(), 8);
        assert_eq!(second.len(), 8);
        assert!(
            first
                .values()
                .chain(second.values())
                .all(|link| link.flags.is_empty())
        );
        assert_eq!(parser.0.get(), 2);
    }

    #[test]
    fn changed_invalid_missing_and_restored_captures_retain_their_flags() {
        // Given: eight section bindings encounter same-size edits, invalid bytes, absence, and restoration.
        let original = build_sections(8);
        let edited = String::from_utf8(original.clone())
            .unwrap()
            .replace("body", "edit")
            .into_bytes();
        let invalid = b"<!-- letopis: {} -->\ninvalid\n".to_vec();
        let files = build_files(vec![
            Some(original.clone()),
            Some(edited),
            Some(original.clone()),
            Some(invalid.clone()),
            Some(invalid),
            None,
            Some(original.clone()),
            Some(original.clone()),
        ]);
        let nodes = build_metadata("note.md", &original);
        let parser = CountedParser(Cell::new(0));
        let root = tempfile::tempdir().unwrap();
        let storage =
            open_test_storage(&root.path().join("cache"), &root.path().join("vectors")).unwrap();
        // When: eligibility follows sorted bindings while every capture independently changes.
        let links = get_links(&storage, &files, &parser, &nodes);
        // Then: exact current-byte changes are visible, and invalid parses are retried rather than retained.
        let stale: Vec<_> = links
            .values()
            .map(|link| link.flags.contains(&SearchFlag::Stale))
            .collect();
        assert_eq!(stale, [false, true, false, true, true, true, false, false]);
        assert_eq!(parser.0.get(), 6);
    }

    #[test]
    fn equal_bytes_at_distinct_paths_need_distinct_parses() {
        // Given: two files contain identical section bytes but have distinct knowledge identities.
        let bytes = build_sections(2);
        let mut nodes = build_metadata("a.md", &bytes);
        nodes.extend(build_metadata("b.md", &bytes));
        let files = build_files(vec![Some(bytes); 4]);
        let parser = CountedParser(Cell::new(0));
        let root = tempfile::tempdir().unwrap();
        let storage =
            open_test_storage(&root.path().join("cache"), &root.path().join("vectors")).unwrap();
        // When: sorted demand moves from a.md to b.md.
        let links = get_links(&storage, &files, &parser, &nodes);
        // Then: each file is parsed once and no path-specific identity leaks to the next file.
        assert_eq!(links.len(), 4);
        assert!(links.values().all(|link| link.flags.is_empty()));
        assert_eq!(parser.0.get(), 2);
    }

    #[test]
    fn oversized_inputs_and_entry_sets_bypass_retention() {
        // Given: byte and entry budgets are independently exceeded by valid files.
        let long_path = format!("{}.md", "n".repeat(300));
        for (path, bytes) in [
            (
                "note.md",
                [build_sections(2), vec![b'x'; 256 * 1024]].concat(),
            ),
            ("note.md", build_sections(1025)),
            (long_path.as_str(), build_sections(1024)),
        ] {
            let mut nodes = build_metadata(path, &bytes);
            nodes.retain(|id, _| id.as_str().ends_with("s0000") || id.as_str().ends_with("s0001"));
            let files = build_files(vec![Some(bytes); 2]);
            let parser = CountedParser(Cell::new(0));
            let root = tempfile::tempdir().unwrap();
            let storage =
                open_test_storage(&root.path().join("cache"), &root.path().join("vectors"))
                    .unwrap();
            // When: both bindings are evaluated using the ordinary path.
            let links = get_links(&storage, &files, &parser, &nodes);
            // Then: bypass changes no flags and retains no reusable parse.
            assert_eq!(links.len(), 2);
            assert!(links.values().all(|link| link.flags.is_empty()));
            assert_eq!(parser.0.get(), 2);
        }
    }

    #[test]
    fn missing_capture_discards_the_previous_success() {
        // Given: a valid file disappears between its three bindings and then returns unchanged.
        let bytes = build_sections(3);
        let nodes = build_metadata("note.md", &bytes);
        let files = build_files(vec![Some(bytes.clone()), None, Some(bytes)]);
        let parser = CountedParser(Cell::new(0));
        let root = tempfile::tempdir().unwrap();
        let storage =
            open_test_storage(&root.path().join("cache"), &root.path().join("vectors")).unwrap();
        // When: each binding captures its own current file state.
        let links = get_links(&storage, &files, &parser, &nodes);
        // Then: absence marks only its binding stale and restoration is parsed again.
        assert_eq!(
            links
                .values()
                .map(|link| link.flags.contains(&SearchFlag::Stale))
                .collect::<Vec<_>>(),
            [false, true, false]
        );
        assert_eq!(parser.0.get(), 2);
    }

    #[test]
    fn every_binding_still_checks_its_own_hash_and_lines() {
        // Given: three pinned bindings include a wrong hash and wrong line range.
        let bytes = build_sections(3);
        let mut nodes = build_metadata("note.md", &bytes);
        nodes
            .get_mut(&KnowledgeId::parse("note.md#s0001").unwrap())
            .unwrap()
            .hash = Sha256::digest(b"wrong");
        nodes
            .get_mut(&KnowledgeId::parse("note.md#s0002").unwrap())
            .unwrap()
            .lines = LineRange::new(1, 2).unwrap();
        let files = build_files(vec![Some(bytes); 3]);
        let parser = CountedParser(Cell::new(0));
        let root = tempfile::tempdir().unwrap();
        let storage =
            open_test_storage(&root.path().join("cache"), &root.path().join("vectors")).unwrap();
        // When: all bindings reuse one successful parse after their fresh captures.
        let links = get_links(&storage, &files, &parser, &nodes);
        // Then: stale predicates use each pinned node rather than the first node's answer.
        assert_eq!(
            links
                .values()
                .map(|link| link.flags.contains(&SearchFlag::Stale))
                .collect::<Vec<_>>(),
            [false, true, true]
        );
        assert_eq!(parser.0.get(), 1);
    }

    #[test]
    fn retained_projection_releases_search_and_graph_payloads() {
        // Given: a valid whole-file element contains searchable text and a graph link.
        let bytes = b"<!-- letopis: {\"created_at\":1} -->\nbody [source](code.rs \"letopis:type=external;path=code.rs\")\n";
        let nodes = build_metadata("note.md", bytes);
        let files = build_files(vec![Some(bytes.to_vec())]);
        let parser = CountedParser(Cell::new(0));
        let mut current = CurrentKnowledge {
            filesystem: &files,
            markdown: &parser,
            last_parsed: None,
        };
        // When: one current binding leaves a reusable eligibility projection.
        let flags = current
            .get_flags(
                nodes.values().next().unwrap(),
                &RepoPath::parse("note.md").unwrap(),
            )
            .unwrap();
        let parsed = &current.last_parsed.as_ref().unwrap().parsed;
        // Then: only bounded element metadata is retained, while text buffers and graph allocations are released.
        assert!(flags.is_empty());
        assert!(parsed.edges.is_empty());
        assert_eq!(parsed.elements.len(), 1);
        assert_eq!(parsed.elements[0].search_text.capacity(), 0);
    }

    #[test]
    fn fresh_capture_errors_abort_without_retaining_state_for_retry() {
        // Given: a safe first capture is followed by an I/O error at the second binding.
        let bytes = build_sections(2);
        let nodes = build_metadata("note.md", &bytes);
        let mut files = MockFileReader::new();
        let mut demand = 0;
        files
            .expect_file_get_by_path()
            .times(4)
            .returning(move |_| {
                demand += 1;
                if demand == 2 {
                    return Err(FileError::new(FileErrorKind::Io));
                }
                Ok(Some(build_capture(bytes.clone())))
            });
        let parser = CountedParser(Cell::new(0));
        let root = tempfile::tempdir().unwrap();
        let storage =
            open_test_storage(&root.path().join("cache"), &root.path().join("vectors")).unwrap();
        // When: the failed operation is retried using the same collaborators.
        let error = get_links_result(&storage, &files, &parser, &nodes).unwrap_err();
        let links = get_links(&storage, &files, &parser, &nodes);
        // Then: I/O remains an error rather than stale or partial success, and the retry parses afresh.
        assert_eq!(error.get_kind(), CommandErrorKind::InternalError);
        assert_eq!(links.len(), 2);
        assert!(links.values().all(|link| link.flags.is_empty()));
        assert_eq!(parser.0.get(), 2);
    }

    impl MarkdownCodec for CountedParser {
        fn file_parse(
            &self,
            path: &RepoPath,
            bytes: &[u8],
        ) -> Result<Option<ParsedFile>, Vec<Diagnostic>> {
            self.0.set(self.0.get() + 1);
            MarkdownParser::new().file_parse(path, bytes)
        }
    }
    impl SourceProvenance for NoSources {
        fn validate_revisions(&self, _: &BTreeSet<TreeOid>) -> Result<(), SnapshotError> {
            Ok(())
        }
        fn observe_sources(
            &self,
            _: ProvenanceRequest<'_>,
        ) -> DocumentResult<ProvenanceObservation> {
            Ok(ProvenanceObservation {
                changed_sources: BTreeSet::new(),
                flags: BTreeSet::new(),
                issues: BTreeSet::new(),
            })
        }
        fn compare_revision(
            &self,
            _: SourceRevisionRequest<'_>,
        ) -> Result<SourceRevisionComparison, SnapshotError> {
            panic!("unfiltered search cannot compare revisions")
        }
    }

    fn build_interleaved_matches(
        nodes_by_id: &BTreeMap<KnowledgeId, KnowledgeMetadata>,
    ) -> Vec<VectorMatch> {
        let mut matches = Vec::new();
        for (name, distance) in [
            ("a.md#s0000", 0.1),
            ("b.md#s0000", 0.2),
            ("a.md#s0001", 0.3),
            ("b.md#s0001", 0.4),
        ] {
            let id = KnowledgeId::parse(name).unwrap();
            matches.push(VectorMatch {
                search_hash: nodes_by_id[&id].search_hash,
                id,
                distance,
            });
        }
        matches
    }

    fn get_links(
        storage: &TestDatabases,
        files: &MockFileReader,
        parser: &CountedParser,
        nodes: &BTreeMap<KnowledgeId, KnowledgeMetadata>,
    ) -> BTreeMap<KnowledgeId, SearchLink> {
        get_links_result(storage, files, parser, nodes).unwrap()
    }
    fn get_links_result(
        storage: &TestDatabases,
        files: &MockFileReader,
        parser: &CountedParser,
        nodes: &BTreeMap<KnowledgeId, KnowledgeMetadata>,
    ) -> CommandResult<BTreeMap<KnowledgeId, SearchLink>> {
        let cache = &storage.cache_storage;
        cache
            .with_write_tx(|| {
                for node in nodes.values() {
                    cache.nodes_upsert_by_id(&NodeMetadata::Knowledge(node.clone()))?;
                }
                Ok::<_, crate::service::StorageError>(())
            })
            .unwrap();
        cache
            .with_read_tx(|| {
                let mut eligibility = SearchEligibility {
                    storage_read: cache,
                    filters: &SearchFilters::default(),
                    current: CurrentKnowledge {
                        filesystem: files,
                        markdown: parser,
                        last_parsed: None,
                    },
                    comparisons: RevisionComparisons::new(&NoSources),
                };
                let mut links = BTreeMap::new();
                for id in nodes.keys() {
                    let link = eligibility.build_link(id.clone(), RankedCandidate::default(), 1)?;
                    links.insert(id.clone(), link);
                }
                Ok(links)
            })
            .map_err(|error| match error {
                TransactionError::Operation(error) => error,
                TransactionError::Storage(error) => CommandError::new_with_cause(
                    CommandErrorKind::InternalError,
                    "cannot search knowledge",
                    error,
                ),
            })
    }
    fn build_files(captures: Vec<Option<Vec<u8>>>) -> MockFileReader {
        let mut files = MockFileReader::new();
        let count = captures.len();
        let mut captures = captures.into_iter();
        files
            .expect_file_get_by_path()
            .times(count)
            .returning(move |_: &Path| {
                Ok(captures.next().expect("extra live read").map(build_capture))
            });
        files
    }
    fn build_capture(bytes: Vec<u8>) -> CapturedFile {
        CapturedFile {
            bytes,
            stat: FileStat {
                size: 1,
                mtime_ns: 1,
                inode: 1,
                device: 1,
            },
            checked_at_ns: 1,
        }
    }
    fn build_sections(count: usize) -> Vec<u8> {
        (0..count)
            .map(|index| {
                format!(
                    "## Section {{#s{index:04}}}\n<!-- letopis: {{\"created_at\":1}} -->\nbody\n"
                )
            })
            .collect::<String>()
            .into_bytes()
    }
    fn build_metadata(path: &str, bytes: &[u8]) -> BTreeMap<KnowledgeId, KnowledgeMetadata> {
        MarkdownParser::new()
            .file_parse(&RepoPath::parse(path).unwrap(), bytes)
            .unwrap()
            .unwrap()
            .elements
            .into_iter()
            .map(|parsed| {
                let element = parsed.element;
                (
                    element.id.clone(),
                    KnowledgeMetadata {
                        uri: element.id.clone(),
                        id: element.id,
                        kind: ElementKind::Vertex,
                        hash: element.hash,
                        created_at: 1,
                        source_snapshot: None,
                        lines: element.lines,
                        search_hash: parsed.search_hash,
                    },
                )
            })
            .collect()
    }
}

mod query_workers {
    use super::super::{QueryExecutor, QueryModel};
    use super::{build_config, build_ranked_node, open_storage, seed_dimension};
    use crate::domain::KnowledgeId;
    use crate::service::{
        CacheDatabase, GraphRead, QueryOutcome, StorageError, StorageRead, TransactionError,
        test_utils::{
            build_query_reader, delegate_cache_reads, delegate_cache_writes, delegate_graph_reads,
        },
    };
    use crate::storage::CacheStorage;
    use std::{
        num::NonZeroUsize,
        sync::{
            Arc, Mutex,
            mpsc::{self, Receiver, Sender},
        },
        time::Duration,
    };

    #[test]
    fn both_channels_finish_while_another_query_is_still_waiting_for_its_vector() {
        // Given: two documents share a vector and each has a different lexical match.
        let root = tempfile::TempDir::new().unwrap();
        let storage =
            open_storage(&root.path().join("cache"), &root.path().join("vectors")).unwrap();
        let config = build_config(2);
        seed_dimension(&storage, &config, 2);
        let cache = &storage.cache_storage;
        cache
            .with_write_tx(|| {
                for (path, text) in [("a.md", "alpha"), ("b.md", "beta")] {
                    let id = KnowledgeId::parse(path).unwrap();
                    cache.nodes_upsert_by_id(&build_ranked_node(&id, b"seed"))?;
                    cache.replace_text(&id, text)?;
                }
                Ok::<_, StorageError>(())
            })
            .unwrap();
        let (finished, completed) = mpsc::channel();
        let open = build_query_reader(root.path(), "cache", "vectors");
        let open_reader = || {
            Ok(QueryReader {
                inner: open()?,
                finished: finished.clone(),
            })
        };
        let model = QueryModel {
            identity: config.get_identity(),
            dimensions: NonZeroUsize::new(2).unwrap(),
            encode: build_waiting_encoder(completed),
        };

        // When: alpha waits inside the model until beta has closed its database read.
        let group = cache
            .with_read_tx(|| {
                let mut executor = QueryExecutor::new(&open_reader, cache, 2)?;
                executor.search_group(&["alpha", "beta"], Some(&model))
            })
            .unwrap();
        let channels = group.channels.unwrap();

        // Then: both lists for each task are complete and submission order survives.
        assert_eq!(channels.len(), 2);
        for (channel, expected) in channels.iter().zip(["a.md", "b.md"]) {
            assert_eq!(channel.text.len(), 1);
            assert_eq!(channel.text[0].id.as_str(), expected);
            let semantic: Vec<_> = channel.semantic.iter().map(|hit| hit.id.as_str()).collect();
            assert_eq!(semantic, ["a.md", "b.md"]);
        }
    }

    fn build_waiting_encoder(completed: Receiver<()>) -> Arc<super::QueryEncoder> {
        let (started, waiting) = mpsc::channel();
        let waiting_mutex = Mutex::new(waiting);
        let completed_mutex = Mutex::new(completed);
        Arc::new(move |text| {
            let timeout = Duration::from_secs(5);
            if text == "alpha" {
                started.send(()).unwrap();
                completed_mutex
                    .lock()
                    .unwrap()
                    .recv_timeout(timeout)
                    .unwrap();
            } else {
                waiting_mutex.lock().unwrap().recv_timeout(timeout).unwrap();
            }
            QueryOutcome::Vector(vec![1.0, 0.0])
        })
    }

    struct QueryReader {
        inner: CacheStorage,
        finished: Sender<()>,
    }

    impl StorageRead for QueryReader {
        delegate_cache_reads!();
    }

    impl GraphRead for QueryReader {
        delegate_graph_reads!();
    }

    impl CacheDatabase for QueryReader {
        delegate_cache_writes!();

        fn with_status_read_tx<T, E, F>(&self, _: F) -> Result<Option<T>, TransactionError<E>>
        where
            F: FnOnce() -> Result<T, E>,
        {
            panic!("unexpected status read")
        }

        fn with_read_tx<T, E, F>(&self, operation: F) -> Result<T, TransactionError<E>>
        where
            F: FnOnce() -> Result<T, E>,
        {
            let result = self.inner.with_read_tx(operation)?;
            self.finished.send(()).unwrap();
            Ok(result)
        }

        fn with_write_tx<T, E, F>(&self, _: F) -> Result<T, TransactionError<E>>
        where
            F: FnOnce() -> Result<T, E>,
        {
            panic!("unexpected write")
        }
    }
}
