use super::MAX_SEARCH_LIMIT;
use super::utils::QueryPool;
use super::utils::is_current_knowledge;
use super::utils::map_document_error_to_command_error;
use super::utils::map_file_result_to_document_result;
use super::{
    CacheDatabase, CommandError, CommandErrorKind, CommandResult, ConfigState, DocumentError,
    EmbeddingConfig, FileReader, KnowledgeMetadata, MarkdownCodec, NodeMetadata, ParsedFile,
    ProvenanceRequest, QueryEmbedding, QueryEmbeddingGroup, QueryEmbeddingGroupError, QueryEncoder,
    QueryError, QueryOutcome, RecheckFilter, Refresher, SearchEmbeddings, SearchFilters,
    SearchFlag, SearchIndexReader, SearchLink, SearchRequest, Searcher, SnapshotError,
    SnapshotErrorKind, SourceProvenance, SourceRevisionComparison, SourceRevisionRequest,
    StorageReader, StorageResult, TextMatch, TransactionError, VectorMatch, VectorOutcome,
};
use crate::domain::{EdgeTarget, KnowledgeId, LineRange, RepoPath, Sha256, SourceUri, TreeOid};
use std::{
    collections::{BTreeMap, BTreeSet, btree_map::Entry},
    fmt, mem,
    num::NonZeroUsize,
    path::Path,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

const FTS_WEIGHT: f64 = 0.425;
const SEMANTIC_WEIGHT: f64 = 1.0 - FTS_WEIGHT;
const RRF_K: f64 = 5.0;

const REVISION_COMPARISON_LIMIT: usize = 4096;

const MAX_REUSED_FILE_BYTES: usize = 256 * 1024;
const MAX_REUSED_ELEMENTS: usize = 1024;
const MAX_REUSED_ID_BYTES: usize = 256 * 1024;

/// Observe every binding independently while reusing one bounded pure projection.
struct CurrentKnowledge<'a> {
    filesystem: &'a dyn FileReader,
    markdown: &'a dyn MarkdownCodec,
    last_parsed: Option<ParsedKnowledge>,
}

struct ParsedKnowledge {
    path: RepoPath,
    file_hash: Sha256,
    parsed: ParsedFile,
}

/// Tracks the model available to the next group and the diagnostics for the whole search.
struct SearchInference<'a> {
    storage_reader: &'a dyn StorageReader,
    embeddings: &'a mut dyn SearchEmbeddings,
    active: Option<VectorConfig<'a>>,
    completed: usize,
    last_error: Option<QueryError>,
}

#[derive(Clone, Copy)]
struct VectorConfig<'a> {
    config: &'a EmbeddingConfig,
    dimensions: NonZeroUsize,
}

/// One reader per concurrent task. Each group starts fresh transactions on the same connections.
struct QueryExecutor<R> {
    index_readers: Vec<R>,
    pool: QueryPool,
    revision: u64,
}

#[derive(Clone)]
struct QueryModel {
    identity: Sha256,
    dimensions: NonZeroUsize,
    encode: Arc<QueryEncoder>,
}

struct SearchQuery<R> {
    index_reader: R,
    text: String,
    model: Option<QueryModel>,
    revision: u64,
}

/// An error in one channel must not discard provider failures from other tasks.
struct QueryGroup {
    outcomes: Vec<QueryOutcome>,
    channels: CommandResult<Vec<QueryChannels>>,
}

struct QueryResult<R> {
    index_reader: R,
    outcome: Option<QueryOutcome>,
    channels: CommandResult<QueryChannels>,
}

struct QueryChannels {
    text: Vec<TextMatch>,
    semantic: Vec<VectorMatch>,
}

/// Accumulates one contribution per identity in each complete, ordered channel.
struct SearchRanking<'a> {
    eligibility: SearchEligibility<'a>,
    candidates_by_id: BTreeMap<KnowledgeId, RankedCandidate>,
    channel: usize,
}

#[derive(Default)]
struct RankedCandidate {
    // Full node metadata can wait until link construction. Keep both channel identifiers
    // so a later match or metadata read must agree with the first observation.
    row_id: Option<i64>,
    search_hash: Option<Sha256>,
    decision: SearchDecision,
    last_channel: usize,
    score: f64,
}

#[derive(Clone, Copy)]
enum MatchIdentity {
    Text(i64),
    Vector(Sha256),
}

#[derive(Default)]
enum SearchDecision {
    Excluded,
    #[default]
    Eligible,
    Observed {
        lines: LineRange,
        flags: BTreeSet<SearchFlag>,
    },
}

struct SearchEligibility<'a> {
    storage_reader: &'a dyn StorageReader,
    filters: &'a SearchFilters,
    current: CurrentKnowledge<'a>,
    comparisons: RevisionComparisons<'a>,
}

struct CandidateMetadata {
    row_id: i64,
    metadata: KnowledgeMetadata,
}

/// Refreshes once, then combines complete query channels on one knowledge revision.
///
/// Each task owns its read transaction. Eligibility and link construction share the main read.
pub(crate) struct SearchService<D, E, F, M, P, C, R = C> {
    /// Opens an independent read connection for one query.
    open_search_index_reader: Box<dyn Fn() -> StorageResult<R>>,
    /// Invocation flag checked once at each query group boundary.
    is_cancelled: Arc<AtomicBool>,
    /// Canonical document publication before pinning.
    refresher: D,
    /// Metadata and source bindings used for all filters and returned links.
    cache: Rc<C>,
    /// Prepares model calls and publishes one guarded diagnostic after the reads close.
    embeddings: E,
    /// Confined live knowledge observations.
    filesystem: F,
    /// Shared whole-file knowledge codec.
    markdown: M,
    /// Read-only observations and comparisons of candidate source bindings.
    provenance: P,
}

/// Results demanded by one eligibility computation, after requested-root validation.
struct RevisionComparisons<'a> {
    provenance: &'a dyn SourceProvenance,
    results: BTreeMap<(Option<TreeOid>, SourceUri, TreeOid), SourceRevisionComparison>,
}

impl<D, E, F, M, P, C, R> SearchService<D, E, F, M, P, C, R> {
    #[expect(
        clippy::too_many_arguments,
        reason = "The composition root supplies independent dependencies without a parameter wrapper"
    )]
    pub(crate) fn new(
        open_search_index_reader: Box<dyn Fn() -> StorageResult<R>>,
        is_cancelled: Arc<AtomicBool>,
        refresher: D,
        cache: Rc<C>,
        embeddings: E,
        filesystem: F,
        markdown: M,
        provenance: P,
    ) -> Self {
        Self {
            open_search_index_reader,
            is_cancelled,
            refresher,
            cache,
            embeddings,
            filesystem,
            markdown,
            provenance,
        }
    }
}

impl<D, E, F, M, P, C, R> fmt::Debug for SearchService<D, E, F, M, P, C, R> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SearchService")
            .finish_non_exhaustive()
    }
}

impl<
    D: Refresher,
    E: SearchEmbeddings,
    F: FileReader,
    M: MarkdownCodec,
    P: SourceProvenance,
    C: CacheDatabase,
    R: SearchIndexReader + 'static,
> Searcher for SearchService<D, E, F, M, P, C, R>
{
    fn search(&mut self, request: &SearchRequest) -> CommandResult<Vec<SearchLink>> {
        request.validate_queries()?;
        let queries = get_unique_queries(&request.queries);
        let limit = request.limit.min(MAX_SEARCH_LIMIT);
        self.refresher
            .refresh(&[])
            .map_err(map_document_error_to_search_command_error)?;
        self.provenance
            .validate_revisions(&request.filters.source_revisions)
            .map_err(map_snapshot_error_to_command_error)?;
        let config = self
            .embeddings
            .prepare_model()
            .map_err(map_error_to_search_command_error)?;

        let storage_reader: &dyn StorageReader = self.cache.as_ref();
        let parallelism = self.embeddings.get_query_parallelism().get();
        let mut inference = SearchInference::new(storage_reader, &mut self.embeddings);
        let mut ranking = SearchRanking::new(SearchEligibility {
            storage_reader,
            filters: &request.filters,
            current: CurrentKnowledge {
                filesystem: &self.filesystem,
                markdown: &self.markdown,
                last_parsed: None,
            },
            comparisons: RevisionComparisons::new(&self.provenance),
        });

        let result = self
            .cache
            .with_read_tx(|| {
                inference.capture_vector_config(&config)?;
                let width = parallelism.min(queries.len());
                let mut executor =
                    QueryExecutor::new(&self.open_search_index_reader, storage_reader, width)?;
                for texts in queries.chunks(parallelism) {
                    if self.is_cancelled.load(Ordering::SeqCst) {
                        return Err(CommandError::CANCELLED);
                    }
                    let model = inference.prepare_query_group()?;
                    let group = executor.search_group(texts, model.as_ref())?;
                    let channels = inference.accept_group(group)?;
                    ranking.add_queries(channels)?;
                }
                ranking.into_links(limit)
            })
            .map_err(map_transaction_error_to_search_command_error);
        match &config {
            ConfigState::Ready(config) => inference.finish_search(config, queries.len(), result),
            _ => result,
        }
    }
}

impl<'a> SearchRanking<'a> {
    fn new(eligibility: SearchEligibility<'a>) -> Self {
        Self {
            eligibility,
            candidates_by_id: BTreeMap::new(),
            channel: 0,
        }
    }

    // A group bounds concurrent reads only. All queries contribute to the same scores.
    fn add_queries(&mut self, queries: Vec<QueryChannels>) -> CommandResult<()> {
        for query in queries {
            self.add_text_matches(query.text)?;
            self.add_vector_matches(query.semantic)?;
        }
        Ok(())
    }

    fn add_text_matches(&mut self, matches: Vec<TextMatch>) -> CommandResult<()> {
        if matches.iter().any(|hit| !hit.bm25.is_finite()) {
            return Err(build_invalid_search_index_error());
        }
        self.observe_new_candidates(matches.iter().map(map_text_match_to_id))?;
        self.add_channel(
            matches.into_iter().map(map_text_match_to_identity),
            FTS_WEIGHT,
        )
    }

    fn add_vector_matches(&mut self, matches: Vec<VectorMatch>) -> CommandResult<()> {
        if matches.iter().any(|hit| !hit.distance.is_finite()) {
            return Err(build_invalid_search_index_error());
        }
        self.observe_new_candidates(matches.iter().map(map_vector_match_to_id))?;
        self.add_channel(
            matches.into_iter().map(map_vector_match_to_identity),
            SEMANTIC_WEIGHT,
        )
    }

    fn into_links(mut self, limit: NonZeroUsize) -> CommandResult<Vec<SearchLink>> {
        // Keep the sort buffer small. Only winners need owned identifiers and flags.
        let mut ranked: Vec<_> = self
            .candidates_by_id
            .iter_mut()
            .filter(|(_, candidate)| !matches!(candidate.decision, SearchDecision::Excluded))
            .collect();
        ranked.sort_unstable_by(|(left_id, left), (right_id, right)| {
            right
                .score
                .total_cmp(&left.score)
                .then_with(|| left_id.cmp(right_id))
        });
        if ranked.is_empty() {
            return Ok(Vec::new());
        }
        let revision = self
            .eligibility
            .storage_reader
            .project_get_by_id()
            .map_err(map_error_to_search_command_error)?;
        let mut links = Vec::with_capacity(limit.get().min(ranked.len()));
        for (id, candidate) in ranked.into_iter().take(limit.get()) {
            let link = self
                .eligibility
                .build_link(id.clone(), mem::take(candidate), revision)?;
            links.push(link);
        }
        Ok(links)
    }

    fn observe_new_candidates<'b, I>(&mut self, ids: I) -> CommandResult<()>
    where
        I: Iterator<Item = &'b KnowledgeId>,
    {
        if self.eligibility.filters.needs_recheck == RecheckFilter::Any {
            return Ok(());
        }
        // Group sections by file for bounded parse reuse. Each still gets fresh bytes,
        // and only the original channel order determines ranks.
        let mut unseen: Vec<_> = ids
            .filter(|id| !self.candidates_by_id.contains_key(*id))
            .collect();
        unseen.sort_unstable();
        unseen.dedup();
        for id in unseen {
            let candidate = self.eligibility.get_candidate_by_id(id)?;
            self.candidates_by_id.insert(id.clone(), candidate);
        }
        Ok(())
    }

    fn add_channel<I>(&mut self, matches: I, weight: f64) -> CommandResult<()>
    where
        I: Iterator<Item = (KnowledgeId, MatchIdentity)>,
    {
        self.channel = self
            .channel
            .checked_add(1)
            .ok_or_else(build_invalid_search_index_error)?;
        let mut rank = 0usize;
        for (id, identity) in matches {
            let candidate = match self.candidates_by_id.entry(id) {
                Entry::Occupied(existing) => existing.into_mut(),
                Entry::Vacant(vacant) => {
                    let candidate = self.eligibility.get_candidate_by_id(vacant.key())?;
                    vacant.insert(candidate)
                }
            };
            candidate.record_match(identity)?;
            // Storage orders each channel. Only the first eligible occurrence earns a rank.
            if candidate.last_channel == self.channel
                || matches!(candidate.decision, SearchDecision::Excluded)
            {
                continue;
            }
            candidate.last_channel = self.channel;
            let position = rank
                .checked_add(1)
                .and_then(NonZeroUsize::new)
                .ok_or_else(build_invalid_search_index_error)?;
            rank = position.get();
            candidate.score += calculate_rank_weight(position, weight)?;
            if !candidate.score.is_finite() {
                return Err(build_invalid_search_index_error());
            }
        }
        Ok(())
    }
}

impl RankedCandidate {
    fn record_match(&mut self, identity: MatchIdentity) -> CommandResult<()> {
        let is_consistent = match identity {
            MatchIdentity::Text(row_id) => *self.row_id.get_or_insert(row_id) == row_id,
            MatchIdentity::Vector(hash) => *self.search_hash.get_or_insert(hash) == hash,
        };
        if !is_consistent {
            return Err(build_invalid_search_index_error());
        }
        Ok(())
    }
}

impl SearchEligibility<'_> {
    fn get_candidate_by_id(&mut self, id: &KnowledgeId) -> CommandResult<RankedCandidate> {
        if self.filters.sources.is_empty()
            && self.filters.source_revisions.is_empty()
            && self.filters.needs_recheck == RecheckFilter::Any
        {
            return Ok(RankedCandidate::default());
        }
        let CandidateMetadata { row_id, metadata } = self.get_candidate_metadata_by_id(id)?;
        let sources = self.get_source_bindings_by_id(id)?;
        let decision = self.get_decision(&metadata, &sources)?;
        Ok(RankedCandidate {
            row_id: Some(row_id),
            search_hash: Some(metadata.search_hash),
            decision,
            ..RankedCandidate::default()
        })
    }

    fn build_link(
        &mut self,
        id: KnowledgeId,
        mut candidate: RankedCandidate,
        revision: u64,
    ) -> CommandResult<SearchLink> {
        let path = get_knowledge_path(&id)?;
        let (lines, flags) = match candidate.decision {
            SearchDecision::Excluded => return Err(build_invalid_search_index_error()),
            SearchDecision::Observed { lines, flags } => (lines, flags),
            SearchDecision::Eligible => {
                let CandidateMetadata { row_id, metadata } =
                    self.get_candidate_metadata_by_id(&id)?;
                candidate.record_match(MatchIdentity::Text(row_id))?;
                candidate.record_match(MatchIdentity::Vector(metadata.search_hash))?;
                let sources = self.get_source_bindings_by_id(&id)?;
                let flags = self.observe_flags(&metadata, &path, &sources)?;
                (metadata.lines, flags)
            }
        };
        Ok(SearchLink {
            element_id: id,
            path,
            lines,
            revision,
            flags,
        })
    }

    fn get_decision(
        &mut self,
        node: &KnowledgeMetadata,
        sources: &BTreeSet<SourceUri>,
    ) -> CommandResult<SearchDecision> {
        if !self.is_matched_by_sources(node, sources)? {
            return Ok(SearchDecision::Excluded);
        }
        if self.filters.needs_recheck == RecheckFilter::Any {
            return Ok(SearchDecision::Eligible);
        }
        let flags = self.observe_flags(node, &get_knowledge_path(&node.id)?, sources)?;
        if !self.filters.is_matched_by_flags(&flags) {
            return Ok(SearchDecision::Excluded);
        }
        Ok(SearchDecision::Observed {
            lines: node.lines,
            flags,
        })
    }

    fn observe_flags(
        &mut self,
        node: &KnowledgeMetadata,
        path: &RepoPath,
        sources: &BTreeSet<SourceUri>,
    ) -> CommandResult<BTreeSet<SearchFlag>> {
        let mut flags = self.current.get_flags(node, path)?;
        let observed = self
            .comparisons
            .provenance
            .observe_sources(ProvenanceRequest {
                source_snapshot: node.source_snapshot.as_ref(),
                sources,
            })
            .map_err(map_error_to_search_command_error)?;
        flags.extend(observed.flags);
        Ok(flags)
    }

    fn is_matched_by_sources(
        &mut self,
        node: &KnowledgeMetadata,
        sources: &BTreeSet<SourceUri>,
    ) -> CommandResult<bool> {
        let filters = self.filters;
        if filters.sources.is_empty() && filters.source_revisions.is_empty() {
            return Ok(true);
        }
        for source in sources {
            if !filters.sources.is_empty() && !filters.sources.contains(source) {
                continue;
            }
            if filters.source_revisions.is_empty() {
                return Ok(true);
            }
            if self.is_matched_by_revision(node, source)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn is_matched_by_revision(
        &mut self,
        node: &KnowledgeMetadata,
        source: &SourceUri,
    ) -> CommandResult<bool> {
        let filters = self.filters;
        for revision in &filters.source_revisions {
            let comparison = self
                .comparisons
                .compare_revision(SourceRevisionRequest {
                    source_snapshot: node.source_snapshot.as_ref(),
                    source,
                    revision,
                })
                .map_err(map_snapshot_error_to_command_error)?;
            if comparison == SourceRevisionComparison::Equal {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn get_candidate_metadata_by_id(&self, id: &KnowledgeId) -> CommandResult<CandidateMetadata> {
        let stored = self
            .storage_reader
            .nodes_get_by_uri(&EdgeTarget::Knowledge(id.clone()))
            .map_err(map_error_to_search_command_error)?
            .ok_or_else(build_invalid_search_index_error)?;
        let NodeMetadata::Knowledge(node) = stored.metadata else {
            return Err(build_invalid_search_index_error());
        };
        if node.id != *id || node.uri != *id {
            return Err(build_invalid_search_index_error());
        }
        Ok(CandidateMetadata {
            row_id: stored.row_id,
            metadata: node,
        })
    }

    fn get_source_bindings_by_id(&self, id: &KnowledgeId) -> CommandResult<BTreeSet<SourceUri>> {
        Ok(self
            .storage_reader
            .edges_get_by_source_id(Some(id))
            .map_err(map_error_to_search_command_error)?
            .into_iter()
            .filter_map(|edge| match edge.get_target() {
                EdgeTarget::Source(source) => Some(source.clone()),
                EdgeTarget::Knowledge(_) => None,
            })
            .collect())
    }
}

impl CurrentKnowledge<'_> {
    fn get_flags(
        &mut self,
        node: &KnowledgeMetadata,
        path: &RepoPath,
    ) -> CommandResult<BTreeSet<SearchFlag>> {
        let file = map_file_result_to_document_result(
            self.filesystem.file_get_by_path(Path::new(path.as_str())),
        )
        .map_err(map_error_to_search_command_error)?;
        let is_current = if let Some(file) = file {
            self.is_current(node, path, &file.bytes)
        } else {
            self.last_parsed = None;
            false
        };
        if is_current {
            Ok(BTreeSet::new())
        } else {
            Ok(BTreeSet::from([SearchFlag::Stale]))
        }
    }

    /// Reuse only successful parsing after hashing bytes from this binding's fresh capture.
    /// Missing, invalid, unmarked and oversized observations never leave reusable state.
    ///
    /// # Arguments
    ///
    /// * `node` — metadata whose identity is compared with the last parsed observation.
    /// * `path` — root-relative path whose bytes were captured.
    /// * `bytes` — freshly captured file bytes hashed for reuse detection.
    fn is_current(&mut self, node: &KnowledgeMetadata, path: &RepoPath, bytes: &[u8]) -> bool {
        let file_hash = Sha256::digest(bytes);
        if let Some(last) = &self.last_parsed
            && last.path == *path
            && last.file_hash == file_hash
        {
            return is_current_knowledge(node, Some(&last.parsed));
        }
        self.last_parsed = None;
        let Some(mut parsed) = self.markdown.file_parse(path, bytes).ok().flatten() else {
            return false;
        };
        let current = is_current_knowledge(node, Some(&parsed));
        let id_bytes = parsed
            .elements
            .iter()
            .fold(path.as_str().len(), |size, item| {
                size.saturating_add(item.element.id.as_str().len())
            });
        if bytes.len() <= MAX_REUSED_FILE_BYTES
            && parsed.elements.len() <= MAX_REUSED_ELEMENTS
            && id_bytes <= MAX_REUSED_ID_BYTES
        {
            // Eligibility needs no graph or search payload; retain only its existing pure predicate inputs.
            parsed.edges.clear();
            for element in &mut parsed.elements {
                element.search_text = String::new();
            }
            parsed.elements.shrink_to_fit();
            self.last_parsed = Some(ParsedKnowledge {
                path: path.clone(),
                file_hash,
                parsed,
            });
        }
        current
    }
}

impl<'a> SearchInference<'a> {
    fn new(
        storage_reader: &'a dyn StorageReader,
        embeddings: &'a mut dyn SearchEmbeddings,
    ) -> Self {
        Self {
            storage_reader,
            embeddings,
            active: None,
            completed: 0,
            last_error: None,
        }
    }

    fn capture_vector_config(&mut self, state: &'a ConfigState) -> CommandResult<()> {
        self.active = None;
        let ConfigState::Ready(config) = state else {
            return Ok(());
        };
        let VectorOutcome::Current(Some(dimensions)) = self
            .storage_reader
            .vector_index_config_get_by_id(&config.get_identity())
            .map_err(map_error_to_search_command_error)?
        else {
            return Ok(());
        };
        if config
            .get_dimensions_by_parameters()
            .is_some_and(|size| size != dimensions)
        {
            return Ok(());
        }
        self.active = Some(VectorConfig { config, dimensions });
        Ok(())
    }

    fn prepare_query_group(&mut self) -> CommandResult<Option<QueryModel>> {
        let Some(active) = self.active else {
            return Ok(None);
        };
        let Some(encode) = self
            .embeddings
            .prepare_query_group(active.config, active.dimensions)
            .map_err(map_error_to_search_command_error)?
        else {
            self.active = None;
            return Ok(None);
        };
        Ok(Some(QueryModel {
            identity: active.config.get_identity(),
            dimensions: active.dimensions,
            encode,
        }))
    }

    fn accept_group(&mut self, group: QueryGroup) -> CommandResult<Vec<QueryChannels>> {
        let Some(active) = self.active.filter(|_| !group.outcomes.is_empty()) else {
            return group.channels;
        };
        // Account for every completed attempt before propagating a failed channel read.
        let completed = group.outcomes.len();
        let accepted = self
            .embeddings
            .build_query_group(active.config, group.outcomes);
        let embeddings = self.accept_embeddings(active, completed, accepted)?;
        let mut channels = group.channels?;
        if channels.len() != embeddings.len() {
            return Err(build_invalid_search_index_error());
        }
        for (channel, embedding) in channels.iter_mut().zip(embeddings) {
            if matches!(embedding, QueryEmbedding::Unavailable) {
                channel.semantic.clear();
            }
        }
        Ok(channels)
    }

    fn accept_embeddings(
        &mut self,
        active: VectorConfig<'_>,
        expected: usize,
        group: Result<QueryEmbeddingGroup, QueryEmbeddingGroupError>,
    ) -> CommandResult<Vec<QueryEmbedding>> {
        let (embeddings, last_error) = match group {
            Ok(QueryEmbeddingGroup::Ready {
                embeddings,
                last_error,
            }) => (embeddings, last_error),
            Ok(QueryEmbeddingGroup::Unavailable) => {
                self.active = None;
                return Ok(std::iter::repeat_with(|| QueryEmbedding::Unavailable)
                    .take(expected)
                    .collect());
            }
            Err(error) => {
                if error.last_error.is_some() {
                    self.last_error = error.last_error;
                }
                return Err(map_error_to_search_command_error(error.cause));
            }
        };
        if embeddings.len() != expected
            || embeddings.contains(&QueryEmbedding::Unavailable) != last_error.is_some()
        {
            return Err(build_invalid_search_index_error());
        }
        for embedding in &embeddings {
            active.verify_embedding(embedding)?;
        }
        self.completed += embeddings.len();
        if last_error.is_some() {
            self.last_error = last_error;
        }
        Ok(embeddings)
    }

    /// Publishes completed inference independently of later search failures.
    ///
    /// # Arguments
    ///
    /// * `config` — Configuration captured before opening the search read.
    /// * `expected` — Number of texts requiring inference.
    /// * `result` — Search result after the worker and metadata reads have closed.
    fn finish_search(
        self,
        config: &EmbeddingConfig,
        expected: usize,
        result: CommandResult<Vec<SearchLink>>,
    ) -> CommandResult<Vec<SearchLink>> {
        if self.last_error.is_none() && (self.completed == 0 || self.completed != expected) {
            return result;
        }
        let publication = self
            .embeddings
            .publish_query_result(&config.get_identity(), self.last_error.as_ref());
        let links = result?;
        publication.map_err(map_error_to_search_command_error)?;
        Ok(links)
    }
}

impl VectorConfig<'_> {
    fn verify_embedding(&self, embedding: &QueryEmbedding) -> CommandResult<()> {
        let QueryEmbedding::Available { identity, vector } = embedding else {
            return Ok(());
        };
        if *identity != self.config.get_identity() {
            return Err(build_invalid_search_index_error());
        }
        verify_query_vector(vector, self.dimensions)
    }
}

impl<R: SearchIndexReader + 'static> QueryExecutor<R> {
    fn new(
        open_search_index_reader: &dyn Fn() -> StorageResult<R>,
        storage_reader: &dyn StorageReader,
        width: usize,
    ) -> CommandResult<Self> {
        let revision = storage_reader
            .project_get_by_id()
            .map_err(map_error_to_search_command_error)?;
        let pool = QueryPool::new(width).map_err(map_error_to_search_command_error)?;
        let mut index_readers = Vec::with_capacity(width);
        for _ in 0..width {
            index_readers
                .push(open_search_index_reader().map_err(map_error_to_search_command_error)?);
        }
        Ok(Self {
            index_readers,
            pool,
            revision,
        })
    }

    fn search_group(
        &mut self,
        texts: &[&str],
        model: Option<&QueryModel>,
    ) -> CommandResult<QueryGroup> {
        let mut tasks = Vec::with_capacity(texts.len());
        for &text in texts {
            let index_reader = self
                .index_readers
                .pop()
                .ok_or_else(build_invalid_search_index_error)?;
            let query = SearchQuery {
                index_reader,
                text: text.to_owned(),
                model: model.cloned(),
                revision: self.revision,
            };
            tasks.push(move || query.run());
        }
        let mut outcomes = Vec::with_capacity(tasks.len());
        let mut channels = Vec::with_capacity(tasks.len());
        for result in self.pool.run(tasks) {
            self.index_readers.push(result.index_reader);
            outcomes.extend(result.outcome);
            channels.push(result.channels);
        }
        Ok(QueryGroup {
            outcomes,
            channels: channels.into_iter().collect(),
        })
    }
}

impl<R: SearchIndexReader> SearchQuery<R> {
    /// Pins both channels before inference and returns the reader after closing its transaction.
    ///
    /// The caller can still publish a provider failure if the later text lookup failed.
    fn run(self) -> QueryResult<R> {
        let mut outcome = None;
        let channels = self
            .index_reader
            .with_read_tx(|| {
                self.verify_revision()?;
                if let Some(model) = &self.model {
                    outcome = Some((model.encode)(&self.text));
                }
                let tokens = tokenize_query(&self.text);
                let text = self
                    .index_reader
                    .text_index_get_by_any_token(&tokens)
                    .map_err(map_error_to_search_command_error)?;
                let semantic = self.get_vector_matches(outcome.as_ref())?;
                Ok(QueryChannels { text, semantic })
            })
            .map_err(map_transaction_error_to_search_command_error);
        QueryResult {
            index_reader: self.index_reader,
            outcome,
            channels,
        }
    }

    fn verify_revision(&self) -> CommandResult<()> {
        let revision = self
            .index_reader
            .project_get_by_id()
            .map_err(map_error_to_search_command_error)?;
        if revision != self.revision {
            return Err(CommandError::new(
                CommandErrorKind::InternalError,
                "knowledge revision changed during search",
            ));
        }
        Ok(())
    }

    fn get_vector_matches(
        &self,
        outcome: Option<&QueryOutcome>,
    ) -> CommandResult<Vec<VectorMatch>> {
        let (Some(model), Some(QueryOutcome::Vector(vector))) = (&self.model, outcome) else {
            return Ok(Vec::new());
        };
        verify_query_vector(vector, model.dimensions)?;
        match self
            .index_reader
            .vector_index_get_by_vector(&model.identity, vector, model.dimensions.get())
            .map_err(map_error_to_search_command_error)?
        {
            VectorOutcome::Current(matches) => Ok(matches),
            VectorOutcome::ConfigChanged => Ok(Vec::new()),
        }
    }
}

impl<'a> RevisionComparisons<'a> {
    /// Creates an empty comparison history without performing I/O.
    ///
    /// # Arguments
    ///
    /// * `provenance` — Source provenance used to compare requested revisions.
    fn new(provenance: &'a dyn SourceProvenance) -> Self {
        Self {
            provenance,
            results: BTreeMap::new(),
        }
    }

    /// Returns the comparison for one source revision, reusing stored results.
    ///
    /// Unavailable bases are compared again because an object can appear before the next call.
    ///
    /// # Arguments
    ///
    /// * `request` — Source address, basis and requested revision to compare.
    ///
    /// # Errors
    /// Reports comparison failures without storing them.
    fn compare_revision(
        &mut self,
        request: SourceRevisionRequest<'_>,
    ) -> Result<SourceRevisionComparison, SnapshotError> {
        let key = (
            request.source_snapshot.cloned(),
            request.source.clone(),
            request.revision.clone(),
        );
        if let Some(result) = self.results.get(&key) {
            return Ok(*result);
        }
        let result = self.provenance.compare_revision(request)?;
        if result != SourceRevisionComparison::BasisUnavailable
            && self.results.len() < REVISION_COMPARISON_LIMIT
        {
            self.results.insert(key, result);
        }
        Ok(result)
    }
}

impl fmt::Debug for RevisionComparisons<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RevisionComparisons")
            .finish_non_exhaustive()
    }
}

fn verify_query_vector(vector: &[f32], dimensions: NonZeroUsize) -> CommandResult<()> {
    if vector.len() != dimensions.get() || vector.iter().any(|component| !component.is_finite()) {
        return Err(build_invalid_search_index_error());
    }
    Ok(())
}

fn get_unique_queries(queries: &[String]) -> Vec<&str> {
    let mut texts: Vec<_> = queries
        .iter()
        .map(String::as_str)
        .filter(|text| text.chars().any(char::is_alphanumeric))
        .collect();
    texts.sort_unstable();
    texts.dedup();
    texts
}

fn tokenize_query(query: &str) -> Vec<&str> {
    query
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .collect()
}

fn map_snapshot_error_to_command_error(cause: SnapshotError) -> CommandError {
    let kind = match cause.get_kind() {
        SnapshotErrorKind::NotFound => CommandErrorKind::NotFound,
        SnapshotErrorKind::InvalidRequest => CommandErrorKind::InvalidRequest,
        SnapshotErrorKind::InternalError => CommandErrorKind::InternalError,
    };
    CommandError::new_with_cause(kind, "cannot search source revisions", cause)
}

fn map_text_match_to_id(hit: &TextMatch) -> &KnowledgeId {
    &hit.id
}

fn map_vector_match_to_id(hit: &VectorMatch) -> &KnowledgeId {
    &hit.id
}

fn map_text_match_to_identity(hit: TextMatch) -> (KnowledgeId, MatchIdentity) {
    (hit.id, MatchIdentity::Text(hit.row_id))
}

fn map_vector_match_to_identity(hit: VectorMatch) -> (KnowledgeId, MatchIdentity) {
    (hit.id, MatchIdentity::Vector(hit.search_hash))
}

fn get_knowledge_path(id: &KnowledgeId) -> CommandResult<RepoPath> {
    RepoPath::parse(id.as_str().split('#').next().unwrap_or_default())
        .map_err(map_error_to_search_command_error)
}

/// Calculates the contribution of one channel to weighted reciprocal rank fusion.
///
/// Ranks that do not fit a `u32` are rejected.
///
/// # Arguments
///
/// * `rank` — One-based position after filtering and deduplication.
/// * `channel_weight` — Relative weight of this channel.
fn calculate_rank_weight(rank: NonZeroUsize, channel_weight: f64) -> CommandResult<f64> {
    let rank = u32::try_from(rank.get()).map_err(map_error_to_search_command_error)?;
    Ok(channel_weight / (RRF_K + f64::from(rank)))
}

/// Converts a failure raised while searching knowledge to a command error.
///
/// # Arguments
///
/// * `cause` — Failure from a search step.
fn map_error_to_search_command_error<E: std::error::Error + Send + Sync + 'static>(
    cause: E,
) -> CommandError {
    CommandError::new_with_cause(
        CommandErrorKind::InternalError,
        "cannot search knowledge",
        cause,
    )
}

/// Converts a document failure to a search command error.
///
/// # Arguments
///
/// * `cause` — Document failure from a search step.
fn map_document_error_to_search_command_error(cause: DocumentError) -> CommandError {
    map_document_error_to_command_error(cause, "cannot search knowledge")
}

/// Converts a transaction failure from the search read to a command error.
///
/// # Arguments
///
/// * `error` — Transaction failure from the pinned read.
fn map_transaction_error_to_search_command_error(
    error: TransactionError<CommandError>,
) -> CommandError {
    match error {
        TransactionError::Operation(error) => error,
        TransactionError::Storage(error) => map_error_to_search_command_error(error),
    }
}

/// Builds the error reported for inconsistent search index data.
fn build_invalid_search_index_error() -> CommandError {
    CommandError::new(CommandErrorKind::InternalError, "invalid search index data")
}

#[cfg(test)]
#[path = "search_test.rs"]
mod tests;
