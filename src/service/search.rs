use super::MAX_SEARCH_LIMIT;
use super::utils::is_current_knowledge;
use super::utils::map_document_error_to_command_error;
use super::utils::map_file_result_to_document_result;
use super::{
    CacheDatabase, CommandError, CommandErrorKind, CommandResult, ConfigState, DocumentError,
    Embedder, EmbeddingConfig, FileReader, KnowledgeMetadata, MarkdownCodec, NodeMetadata,
    ParsedFile, ProvenanceRequest, QueryEmbedding, QueryEmbeddingGroup, QueryError, RecheckFilter,
    Refresher, SearchFilters, SearchFlag, SearchLink, SearchRequest, Searcher, SnapshotError,
    SnapshotErrorKind, SourceProvenance, SourceRevisionComparison, SourceRevisionRequest,
    StorageRead, TextMatch, TransactionError, VectorMatch, VectorOutcome,
};
use crate::domain::{EdgeTarget, KnowledgeId, LineRange, RepoPath, Sha256, SourceUri, TreeOid};
use std::path::Path;
use std::{
    collections::{BTreeMap, BTreeSet, btree_map::Entry},
    num::NonZeroUsize,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use std::{fmt, rc::Rc};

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

/// Infer and validate vector candidates while storage owns the pinned read view.
struct QueryCandidates<'a, E> {
    storage_read: &'a dyn StorageRead,
    embeddings: &'a mut E,
    is_unavailable: bool,
    completed: usize,
    last_error: Option<QueryError>,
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
    storage_read: &'a dyn StorageRead,
    filters: &'a SearchFilters,
    current: CurrentKnowledge<'a>,
    comparisons: RevisionComparisons<'a>,
}

struct CandidateReads<'a> {
    storage_read: &'a dyn StorageRead,
}

struct CandidateMetadata {
    row_id: i64,
    metadata: KnowledgeMetadata,
}

/// Refreshes and ranks complete search channels from one scoped read.
///
/// Boundaries are independently owned; inference cannot upgrade the search read into a write.
pub(crate) struct SearchService<D, E, F, M, P, C> {
    /// Invocation flag checked once at each query group boundary.
    pub(crate) is_cancelled: Arc<AtomicBool>,
    /// Canonical document publication before pinning.
    pub(crate) refresher: D,
    /// Exclusive scoped search read connection.
    pub(crate) cache: Rc<C>,
    /// Query executor owning independent configuration and diagnostic connections.
    pub(crate) embeddings: E,
    /// Confined live knowledge observations.
    pub(crate) filesystem: F,
    /// Shared whole-file knowledge codec.
    pub(crate) markdown: M,
    /// Read-only observations and comparisons of candidate source bindings.
    pub(crate) provenance: P,
}

/// Results demanded by one eligibility computation, after requested-root validation.
struct RevisionComparisons<'a> {
    provenance: &'a dyn SourceProvenance,
    results: BTreeMap<(Option<TreeOid>, SourceUri, TreeOid), SourceRevisionComparison>,
}

impl<D, E, F, M, P, C> fmt::Debug for SearchService<D, E, F, M, P, C> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SearchService")
            .finish_non_exhaustive()
    }
}

impl<
    D: Refresher,
    E: Embedder,
    F: FileReader,
    M: MarkdownCodec,
    P: SourceProvenance,
    C: CacheDatabase,
> Searcher for SearchService<D, E, F, M, P, C>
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
            .get_configuration()
            .map_err(map_error_to_search_command_error)?;
        let read: &dyn StorageRead = self.cache.as_ref();
        let parallelism = self.embeddings.get_query_parallelism();
        let mut query = QueryCandidates::new(read, &mut self.embeddings);
        let result = self
            .cache
            .with_read_tx(|| {
                let candidates = CandidateReads { storage_read: read };
                let captured = candidates.capture_vector_config(&config)?;
                let mut ranking = SearchRanking::new(SearchEligibility {
                    storage_read: read,
                    filters: &request.filters,
                    current: CurrentKnowledge {
                        filesystem: &self.filesystem,
                        markdown: &self.markdown,
                        last_parsed: None,
                    },
                    comparisons: RevisionComparisons::new(&self.provenance),
                });
                for texts in queries.chunks(parallelism.get()) {
                    if self.is_cancelled.load(Ordering::SeqCst) {
                        return Err(CommandError::CANCELLED);
                    }
                    let embeddings = query.get_query_embeddings(captured, texts)?;
                    for (text, embedding) in texts.iter().zip(embeddings) {
                        let tokens = tokenize_query(text);
                        let text_matches = read
                            .text_index_get_by_any_token(&tokens)
                            .map_err(map_error_to_search_command_error)?;
                        ranking.add_text_matches(text_matches)?;
                        ranking.add_vector_matches(query.get_vector_matches(embedding)?)?;
                    }
                }
                ranking.into_links(limit)
            })
            .map_err(map_transaction_error_to_search_command_error);
        match config {
            ConfigState::Ready(config) => query.finish_search(&config, queries.len(), result),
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
        let mut ranked: Vec<_> = self
            .candidates_by_id
            .into_iter()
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
            .storage_read
            .project_get_by_id()
            .map_err(map_error_to_search_command_error)?;
        let mut links = Vec::with_capacity(limit.get().min(ranked.len()));
        for (id, candidate) in ranked.into_iter().take(limit.get()) {
            links.push(self.eligibility.build_link(id, candidate, revision)?);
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
            .storage_read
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
            .storage_read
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

impl<'a, E: Embedder> QueryCandidates<'a, E> {
    fn new(storage_read: &'a dyn StorageRead, embeddings: &'a mut E) -> Self {
        Self {
            storage_read,
            embeddings,
            is_unavailable: false,
            completed: 0,
            last_error: None,
        }
    }

    fn get_query_embeddings(
        &mut self,
        captured: Option<(&EmbeddingConfig, NonZeroUsize)>,
        texts: &[&str],
    ) -> CommandResult<Vec<QueryEmbedding>> {
        let unavailable = || {
            std::iter::repeat_with(|| QueryEmbedding::Unavailable)
                .take(texts.len())
                .collect()
        };
        let Some((config, dimensions)) = captured.filter(|_| !self.is_unavailable) else {
            return Ok(unavailable());
        };
        let group = self
            .embeddings
            .embed_query_group(config, Some(dimensions), texts);
        let group = match group {
            Ok(group) => group,
            Err(error) => {
                if error.last_error.is_some() {
                    self.last_error = error.last_error;
                }
                return Err(map_error_to_search_command_error(error.cause));
            }
        };
        let QueryEmbeddingGroup::Ready {
            embeddings,
            last_error,
        } = group
        else {
            self.is_unavailable = true;
            return Ok(unavailable());
        };
        if embeddings.len() != texts.len()
            || embeddings.contains(&QueryEmbedding::Unavailable) != last_error.is_some()
        {
            return Err(build_invalid_search_index_error());
        }
        for embedding in &embeddings {
            if let QueryEmbedding::Available { identity, vector } = embedding
                && (*identity != config.get_identity()
                    || vector.len() != dimensions.get()
                    || vector.iter().any(|component| !component.is_finite()))
            {
                return Err(build_invalid_search_index_error());
            }
        }
        self.completed += embeddings.len();
        if last_error.is_some() {
            self.last_error = last_error;
        }
        Ok(embeddings)
    }

    fn get_vector_matches(&self, embedding: QueryEmbedding) -> CommandResult<Vec<VectorMatch>> {
        let QueryEmbedding::Available { identity, vector } = embedding else {
            return Ok(Vec::new());
        };
        match self
            .storage_read
            .vector_index_get_by_vector(&identity, &vector, vector.len())
            .map_err(map_error_to_search_command_error)?
        {
            VectorOutcome::Current(matches) => Ok(matches),
            VectorOutcome::ConfigChanged => Ok(Vec::new()),
        }
    }

    /// Publishes completed inference independently of later search failures.
    ///
    /// # Arguments
    ///
    /// * `config` — Configuration captured before opening the search read.
    /// * `expected` — Number of texts requiring inference.
    /// * `result` — Search result after the pinned read has closed.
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

impl CandidateReads<'_> {
    fn capture_vector_config<'a>(
        &self,
        state: &'a ConfigState,
    ) -> CommandResult<Option<(&'a EmbeddingConfig, NonZeroUsize)>> {
        let ConfigState::Ready(config) = state else {
            return Ok(None);
        };
        if self
            .storage_read
            .meta_get_by_id()
            .map_err(map_error_to_search_command_error)?
            != Some(config.get_identity())
        {
            return Ok(None);
        }
        let VectorOutcome::Current(Some(dimensions)) = self
            .storage_read
            .vector_index_config_get_by_id(&config.get_identity())
            .map_err(map_error_to_search_command_error)?
        else {
            return Ok(None);
        };
        if config
            .get_dimensions_by_parameters()
            .is_some_and(|size| size != dimensions)
        {
            return Ok(None);
        }
        Ok(Some((config, dimensions)))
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
