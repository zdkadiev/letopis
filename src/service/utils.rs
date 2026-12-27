use super::{
    CommandError, CommandErrorKind, CommandProblem, CommandResult, DiscoveryConfig, DocumentError,
    DocumentErrorKind, DocumentResult, EmbeddingConfig, EmbeddingError, EmbeddingErrorKind,
    FileReader, GitIgnoreMode, GitWorktreeListing, GraphDiagnostics, KnowledgeMetadata,
    PROVENANCE_BATCH_SIZE, ParsedFile, ProvenanceIssue, ProvenanceRequest, SourceProvenance,
    StorageError, StorageReader, TransactionError, VectorDatabase, VectorOutcome,
};
use crate::domain::{KnowledgeId, RepoPath, SourceUri};
use crate::service::{FileError, FileErrorKind, FileResult};
use crate::utils::{CONFIG_PATH, IGNORE_PATH, SERVICE_DIRECTORY};
use futures::{
    executor::{ThreadPool, block_on, enter},
    future::{FutureExt, join_all},
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    ffi::OsStr,
    num::NonZeroUsize,
    os::unix::ffi::OsStrExt,
    path::Path,
    thread,
    time::{Duration, Instant},
};

/// Message reported when the document candidate set changed during a refresh.
pub(super) const DOCUMENTS_CHANGED_MESSAGE: &str = "documents changed during refresh";
pub(super) const CONFIG_READ_FAILURE: &str = "cannot read embedding configuration";
const CANDIDATE_LIST_MESSAGE: &str = "cannot list document candidates";
const FILE_OBSERVATION_WAIT: Duration = Duration::from_secs(5);
const FILE_OBSERVATION_RETRY: Duration = Duration::from_millis(1);
const UNSUPPORTED_DOCUMENT_PATH: &str = "unsupported document path";
pub(super) const PATH: &str = "path";
pub(super) const REASON: &str = "reason";
pub(super) const ELEMENT_ID: &str = "element_id";
pub(super) const TARGET: &str = "target";
const TARGETS: &str = "targets";
const MISSING_SNAPSHOT: &str = "missing_source_snapshot";
const UNAVAILABLE_SNAPSHOT: &str = "source_snapshot_unavailable";
const SOURCE_NOT_FOUND: &str = "source_not_found";
const SOURCE_CHANGED: &str = "source_changed";
const REPORTED_PROBLEMS_LIMIT: usize = 100;

/// Runs bounded groups for one invocation and joins all admitted work before returning.
#[derive(Debug)]
pub(super) struct QueryPool {
    pool: Option<ThreadPool>,
}

/// Selects document candidates for one operation using borrowed infrastructure capabilities.
pub(super) struct CandidateSelection<'a> {
    pub(super) git: &'a dyn GitWorktreeListing,
    pub(super) filesystem: &'a dyn FileReader,
}

/// Bytes and presence observed for one corpus-selection policy.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct DiscoveryObservation {
    config_bytes: Option<Vec<u8>>,
    ignore_bytes: Option<Vec<u8>>,
}

/// Selected paths and the policy that must still hold at publication.
#[derive(Debug)]
pub(super) struct CandidateObservation {
    pub(super) paths: Vec<RepoPath>,
    pub(super) discovery: DiscoveryObservation,
}

/// Borrows graph and provenance observers for one pinned check/status operation.
pub(super) struct CheckObservations<'a> {
    pub(super) storage_reader: &'a dyn StorageReader,
    /// Graph-only diagnostics over the same supplied read view.
    pub(super) graph: &'a dyn GraphDiagnostics,
    /// Source observations with bounded batching for the selected knowledge elements.
    pub(super) provenance: &'a dyn SourceProvenance,
}

impl QueryPool {
    /// Creates a local pool unless the caller is already inside a futures executor.
    ///
    /// # Arguments
    ///
    /// * `width` — Maximum worker count, zero when there is no work.
    ///
    /// # Returns
    /// The invocation's pool, using direct calls when nesting would panic.
    ///
    /// # Errors
    /// Reports thread creation failures before submitting any work.
    pub(super) fn new(width: usize) -> std::io::Result<Self> {
        let pool = if width == 0 || enter().is_err() {
            None
        } else {
            Some(ThreadPool::builder().pool_size(width).create()?)
        };
        Ok(Self { pool })
    }

    /// Runs independent tasks concurrently and collects their results in submission order.
    ///
    /// # Arguments
    ///
    /// * `tasks` — Independent operations with owned resources.
    ///
    /// # Returns
    /// One result per submitted operation, in the same order.
    ///
    /// # Panics
    /// Propagates panics from the submitted operations.
    pub(super) fn run<T, F>(&self, tasks: Vec<F>) -> Vec<T>
    where
        T: Send + 'static,
        F: FnOnce() -> T + Send + 'static,
    {
        let Some(pool) = &self.pool else {
            let mut results = Vec::with_capacity(tasks.len());
            for task in tasks {
                results.push(task());
            }
            return results;
        };
        let mut handles = Vec::with_capacity(tasks.len());
        for task in tasks {
            let (future, handle) = async move { task() }.remote_handle();
            pool.spawn_ok(future);
            handles.push(handle);
        }
        block_on(join_all(handles))
    }
}

impl std::fmt::Debug for CandidateSelection<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CandidateSelection")
            .finish_non_exhaustive()
    }
}

impl CandidateSelection<'_> {
    /// Returns selected normalized document paths with the observed discovery files.
    ///
    /// Final symlinks and irrelevant raw names are filtered before decoding. Structurally
    /// unsafe raw paths skip leaf probes and keep `RepoPath` lexical validation.
    ///
    /// # Arguments
    ///
    /// * `paths` — Optional knowledge paths; empty selects the complete corpus.
    ///
    /// # Errors
    /// Reports document errors for Git, file observation, framing or path failures.
    pub(super) fn get_candidate_observation_by_paths(
        &self,
        paths: &[RepoPath],
    ) -> DocumentResult<CandidateObservation> {
        let discovery = self.get_discovery_observation()?;
        let raw = self.get_raw_candidate_bytes_by_discovery(&discovery)?;
        let entries = parse_candidate_entries(&raw)?;
        self.filesystem
            .directory_get_by_path(Path::new("."))
            .map_err(map_error_to_candidate_list_document_error)?
            .ok_or_else(build_candidate_list_error)?;
        let mut filtered = Vec::new();
        for entry in entries {
            if !paths.is_empty()
                && !map_candidate_bytes_to_normalized_path(entry)
                    .is_some_and(|normalized| is_selected_path(&normalized, paths))
            {
                continue;
            }
            if is_safe_candidate_probe(entry)
                && self
                    .filesystem
                    .symlink_is_exist(Path::new(OsStr::from_bytes(entry)))
                    .map_err(map_error_to_candidate_list_document_error)?
            {
                continue;
            }
            filtered.extend_from_slice(entry);
            filtered.push(0);
        }
        Ok(CandidateObservation {
            paths: parse_candidates(&filtered)?,
            discovery,
        })
    }

    /// Rejects a discovery policy edit made after the candidate observation.
    ///
    /// A same-stat replacement is also rejected.
    ///
    /// # Arguments
    ///
    /// * `previous` — Config and ignore bytes observed before selection or publication.
    ///
    /// # Errors
    /// Reports unreadable policy files or an observation that no longer matches.
    pub(super) fn verify_discovery_unchanged(
        &self,
        previous: &DiscoveryObservation,
    ) -> DocumentResult<()> {
        if self.get_discovery_observation()? != *previous {
            return Err(DocumentError::new(
                DocumentErrorKind::InternalError,
                DOCUMENTS_CHANGED_MESSAGE,
            ));
        }
        Ok(())
    }

    /// Returns raw Git candidate paths for this selection.
    ///
    /// The observed config and ignore bytes set the exclusion mode.
    ///
    /// # Arguments
    ///
    /// * `discovery` — Config and ignore bytes captured for this selection.
    ///
    /// # Errors
    /// Reports invalid discovery configuration or Git enumeration failures.
    fn get_raw_candidate_bytes_by_discovery(
        &self,
        discovery: &DiscoveryObservation,
    ) -> DocumentResult<Vec<u8>> {
        let configuration = discovery
            .config_bytes
            .as_deref()
            .map(DiscoveryConfig::parse)
            .transpose()
            .map_err(map_error_to_invalid_discovery_configuration_document_error)?
            .unwrap_or_default();
        let mode = if configuration.is_gitignore_respected() {
            GitIgnoreMode::Standard
        } else {
            GitIgnoreMode::Disabled
        };
        self.git
            .worktree_paths_get_by_ignore_mode_and_ignore_bytes(
                mode,
                discovery.ignore_bytes.as_deref().unwrap_or_default(),
            )
            .map_err(map_error_to_candidate_list_document_error)
    }

    /// Reads the config and ignore bytes.
    ///
    /// The two files define the current discovery policy.
    ///
    /// # Errors
    /// Reports unreadable or unsafe files; absence is not an error.
    fn get_discovery_observation(&self) -> DocumentResult<DiscoveryObservation> {
        retry_changed_file_observation(|| {
            self.filesystem
                .directory_get_by_path(Path::new(SERVICE_DIRECTORY))?;
            Ok(DiscoveryObservation {
                config_bytes: self
                    .filesystem
                    .file_get_bytes_by_path(Path::new(CONFIG_PATH))?,
                ignore_bytes: self
                    .filesystem
                    .file_get_bytes_by_path(Path::new(IGNORE_PATH))?,
            })
        })
        .map_err(map_error_to_candidate_list_document_error)
    }
}

/// Repeats a file observation that reports a transient change.
///
/// A presence flip between two observations is a transient `Changed` error.
/// A stable replacement or another failure is returned without retrying.
///
/// # Arguments
///
/// * `operation` — File observation retried while it reports a transient change.
///
/// # Errors
/// Reports the final file observation failure.
pub(crate) fn retry_changed_file_observation<T>(
    mut operation: impl FnMut() -> FileResult<T>,
) -> FileResult<T> {
    let started = Instant::now();
    loop {
        match operation() {
            Ok(value) => return Ok(value),
            Err(error)
                if error.get_kind() == FileErrorKind::Changed
                    && started.elapsed() < FILE_OBSERVATION_WAIT =>
            {
                thread::sleep(FILE_OBSERVATION_RETRY);
            }
            Err(error) => return Err(error),
        }
    }
}

/// Resolves raw dot components for scope matching.
///
/// Names are not decoded.
///
/// # Arguments
///
/// * `entry` — raw root-relative path bytes whose `.` and `..` components are resolved.
fn map_candidate_bytes_to_normalized_path(entry: &[u8]) -> Option<Vec<u8>> {
    if entry.starts_with(b"/") {
        return None;
    }
    let mut parts = Vec::new();
    for part in entry.split(|byte| *byte == b'/') {
        match part {
            b"" | b"." => {}
            b".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    (!parts.is_empty()).then(|| parts.join(&b"/"[..]))
}

/// Returns whether the path is selected or lies under a selected path.
///
/// # Arguments
///
/// * `path` — Normalized root-relative path to test.
/// * `paths` — Owner selectors; empty selects every path.
pub(super) fn is_selected_path(path: &[u8], paths: &[RepoPath]) -> bool {
    paths.is_empty()
        || paths.iter().any(|selector| {
            let prefix = selector.as_str().as_bytes();
            path == prefix
                || path
                    .strip_prefix(prefix)
                    .is_some_and(|rest| rest.starts_with(b"/"))
        })
}

impl std::fmt::Debug for CheckObservations<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CheckObservations")
            .finish_non_exhaustive()
    }
}

impl CheckObservations<'_> {
    /// Collects graph and source findings from one read view.
    ///
    /// # Arguments
    ///
    /// * `paths` — Owner paths to collect findings for; empty collects from the whole corpus.
    ///
    /// # Errors
    /// Reports graph diagnostics, storage or provenance failures without publishing changes.
    pub(super) fn collect_check_problems(
        &self,
        paths: &[RepoPath],
    ) -> CommandResult<Vec<CommandProblem>> {
        let mut problems = self.graph.find_problems(paths)?;
        problems.extend(self.find_source_problems(paths)?);
        Ok(problems)
    }

    fn find_source_problems(&self, paths: &[RepoPath]) -> CommandResult<Vec<CommandProblem>> {
        let knowledge_provenance = self
            .storage_reader
            .nodes_get_provenance_by_kind()
            .map_err(map_storage_error_to_check_corpus_command_error)?;
        let source_uris_by_source_id = self
            .storage_reader
            .edges_get_by_type()
            .map_err(map_storage_error_to_check_corpus_command_error)?;
        let selected: BTreeSet<&str> = paths.iter().map(RepoPath::as_str).collect();
        let mut problems = Vec::new();
        let mut selected_knowledge = knowledge_provenance.iter().filter(|knowledge| {
            selected.is_empty() || selected.contains(get_knowledge_path_by_id(&knowledge.id))
        });
        loop {
            let batch: Vec<_> = selected_knowledge
                .by_ref()
                .take(PROVENANCE_BATCH_SIZE)
                .collect();
            if batch.is_empty() {
                break;
            }
            let source_sets: Vec<BTreeSet<_>> = batch
                .iter()
                .map(|knowledge| {
                    source_uris_by_source_id
                        .get(&knowledge.id)
                        .into_iter()
                        .flatten()
                        .cloned()
                        .collect()
                })
                .collect();
            let requests: Vec<_> = batch
                .iter()
                .zip(&source_sets)
                .map(|(knowledge, sources)| ProvenanceRequest {
                    source_snapshot: knowledge.source_snapshot.as_ref(),
                    sources,
                })
                .collect();
            let observations = self
                .provenance
                .observe_sources_batch(&requests)
                .map_err(map_document_error_to_observe_sources_command_error)?;
            for (knowledge, observation) in batch.into_iter().zip(observations) {
                problems.extend(
                    observation
                        .issues
                        .iter()
                        .map(|issue| format_source_problem(&knowledge.id, issue)),
                );
                problems.extend(format_changed_sources_problem(
                    &knowledge.id,
                    &observation.changed_sources,
                ));
            }
        }
        Ok(problems)
    }
}

/// Returns whether the pinned knowledge matches the parsed file.
///
/// Returns false when no parsed file is available or its element differs.
///
/// # Arguments
///
/// * `node` — Pinned knowledge metadata to compare against.
/// * `parsed` — Current parsed projection of the owning file, if available.
pub(super) fn is_current_knowledge(node: &KnowledgeMetadata, parsed: Option<&ParsedFile>) -> bool {
    parsed.is_some_and(|parsed| {
        parsed.elements.iter().any(|current| {
            current.element.id == node.id
                && current.element.hash == node.hash
                && current.element.lines == node.lines
        })
    })
}

/// Sorts findings by path, reason, element ID and target.
///
/// Returns at most the first 100 distinct findings.
///
/// # Arguments
///
/// * `problems` — Findings to sort and deduplicate.
pub(super) fn get_reported_problems(mut problems: Vec<CommandProblem>) -> Vec<CommandProblem> {
    problems.sort_by(|left, right| get_sort_key(left).cmp(&get_sort_key(right)));
    problems.dedup_by(|left, right| get_sort_key(left) == get_sort_key(right));
    problems.truncate(REPORTED_PROBLEMS_LIMIT);
    problems
}

fn format_source_problem(knowledge_id: &KnowledgeId, issue: &ProvenanceIssue) -> CommandProblem {
    let (reason, message, target) = match issue {
        ProvenanceIssue::MissingSnapshot => (
            MISSING_SNAPSHOT,
            "knowledge source snapshot is missing",
            None,
        ),
        ProvenanceIssue::SnapshotUnavailable { snapshot } => (
            UNAVAILABLE_SNAPSHOT,
            "knowledge source snapshot is unavailable",
            Some(snapshot.as_str()),
        ),
        ProvenanceIssue::NonRegularFile { source } => (
            "not_regular_file",
            "knowledge source is not a regular file",
            Some(source.as_str()),
        ),
        ProvenanceIssue::SourceNotFound { source } => (
            SOURCE_NOT_FOUND,
            "knowledge source is not found",
            Some(source.as_str()),
        ),
    };
    let mut details = BTreeMap::from([
        (
            PATH.into(),
            Value::from(get_knowledge_path_by_id(knowledge_id)),
        ),
        (REASON.into(), Value::from(reason)),
        (ELEMENT_ID.into(), Value::from(knowledge_id.as_str())),
    ]);
    if let Some(target) = target {
        details.insert(TARGET.into(), Value::from(target));
    }
    CommandProblem {
        code: CommandErrorKind::ValidationFailed,
        message,
        details,
    }
}

fn format_changed_sources_problem(
    knowledge_id: &KnowledgeId,
    changed_sources: &BTreeSet<SourceUri>,
) -> Option<CommandProblem> {
    if changed_sources.is_empty() {
        return None;
    }
    let targets: Vec<_> = changed_sources.iter().map(SourceUri::as_str).collect();
    Some(CommandProblem {
        code: CommandErrorKind::ValidationFailed,
        message: "knowledge source changed",
        details: BTreeMap::from([
            (
                PATH.into(),
                Value::from(get_knowledge_path_by_id(knowledge_id)),
            ),
            (REASON.into(), Value::from(SOURCE_CHANGED)),
            (ELEMENT_ID.into(), Value::from(knowledge_id.as_str())),
            (TARGETS.into(), Value::from(targets)),
        ]),
    })
}

pub(super) fn get_knowledge_path_by_id(knowledge_id: &KnowledgeId) -> &str {
    knowledge_id
        .as_str()
        .split_once('#')
        .map_or(knowledge_id.as_str(), |(path, _)| path)
}

pub(super) fn get_detail_by_key<'a>(problem: &'a CommandProblem, key: &str) -> &'a str {
    problem
        .details
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
}

pub(super) fn get_sort_key(problem: &CommandProblem) -> [&str; 4] {
    [PATH, REASON, ELEMENT_ID, TARGET].map(|key| get_detail_by_key(problem, key))
}

/// Converts a document error to a command error.
///
/// # Arguments
///
/// * `cause` — Document failure to convert.
/// * `message` — Command-level message describing the operation.
pub(super) fn map_document_error_to_command_error(
    cause: DocumentError,
    message: &'static str,
) -> CommandError {
    let kind = match cause.get_kind() {
        DocumentErrorKind::InvalidRequest => CommandErrorKind::InvalidRequest,
        DocumentErrorKind::InternalError => CommandErrorKind::InternalError,
    };
    CommandError::new_with_cause(kind, message, cause)
}

/// Returns `None` for a stable nonregular final entry.
///
/// Other file errors become document errors.
///
/// # Arguments
///
/// * `result` — File observation to convert.
pub(super) fn map_file_result_to_document_result<T>(
    result: FileResult<Option<T>>,
) -> DocumentResult<Option<T>> {
    match result {
        Err(error) if error.get_kind() == FileErrorKind::NonRegular => Ok(None),
        result => result.map_err(map_file_error_to_document_path_changed_error),
    }
}

/// Converts a file failure observed after a change to a document error.
///
/// # Arguments
///
/// * `cause` — File failure reported during observation.
pub(super) fn map_file_error_to_document_path_changed_error(cause: FileError) -> DocumentError {
    DocumentError::new_with_cause(
        DocumentErrorKind::InternalError,
        "document path changed during observation",
        cause,
    )
}

/// Converts an error to a document error reported while listing candidates.
///
/// # Arguments
///
/// * `cause` — Failure from candidate listing or Git policy application.
pub(super) fn map_error_to_candidate_list_document_error<
    E: std::error::Error + Send + Sync + 'static,
>(
    cause: E,
) -> DocumentError {
    DocumentError::new_with_cause(
        DocumentErrorKind::InternalError,
        CANDIDATE_LIST_MESSAGE,
        cause,
    )
}

/// Converts an error to a request error for an unsupported document path.
///
/// # Arguments
///
/// * `cause` — Failure to decode or parse the raw candidate path.
pub(super) fn map_error_to_unsupported_document_path_document_error<
    E: std::error::Error + Send + Sync + 'static,
>(
    cause: E,
) -> DocumentError {
    DocumentError::new_with_cause(
        DocumentErrorKind::InvalidRequest,
        UNSUPPORTED_DOCUMENT_PATH,
        cause,
    )
}

/// Converts an error to a request error for invalid discovery configuration.
///
/// # Arguments
///
/// * `cause` — Configuration parse failure.
pub(super) fn map_error_to_invalid_discovery_configuration_document_error<
    E: std::error::Error + Send + Sync + 'static,
>(
    cause: E,
) -> DocumentError {
    DocumentError::new_with_cause(
        DocumentErrorKind::InvalidRequest,
        "invalid discovery configuration",
        cause,
    )
}

/// Converts a storage failure to the corpus read command error used by check.
///
/// # Arguments
///
/// * `cause` — Storage failure from a pinned read.
pub(super) fn map_storage_error_to_check_corpus_command_error(cause: StorageError) -> CommandError {
    CommandError::new_with_cause(
        CommandErrorKind::InternalError,
        "cannot read corpus for check",
        cause,
    )
}

/// Converts a document failure to the source observation command error.
///
/// # Arguments
///
/// * `cause` — Source observation failure.
pub(super) fn map_document_error_to_observe_sources_command_error(
    cause: DocumentError,
) -> CommandError {
    CommandError::new_with_cause(
        CommandErrorKind::InternalError,
        "cannot observe knowledge sources",
        cause,
    )
}

/// Converts a document transaction failure to a document error.
///
/// # Arguments
///
/// * `error` — Transaction failure from a storage read.
pub(super) fn map_document_transaction_error_to_document_error(
    error: TransactionError<DocumentError>,
) -> DocumentError {
    match error {
        TransactionError::Operation(error) => error,
        TransactionError::Storage(error) => DocumentError::from(error),
    }
}

/// Converts an error to the command error for reading the embedding configuration.
///
/// # Arguments
///
/// * `cause` — Configuration read failure.
pub(super) fn map_error_to_config_read_command_error<
    E: std::error::Error + Send + Sync + 'static,
>(
    cause: E,
) -> CommandError {
    CommandError::new_with_cause(CommandErrorKind::InternalError, CONFIG_READ_FAILURE, cause)
}

/// Returns the decoded, normalized and deduplicated candidate paths.
///
/// # Arguments
///
/// * `raw` — NUL-terminated raw candidate paths to decode and normalize.
pub(super) fn parse_candidates(raw: &[u8]) -> DocumentResult<Vec<RepoPath>> {
    let mut candidates = BTreeSet::new();
    for entry in parse_candidate_entries(raw)? {
        let text = std::str::from_utf8(entry)
            .map_err(map_error_to_unsupported_document_path_document_error)?;
        let path =
            RepoPath::parse(text).map_err(map_error_to_unsupported_document_path_document_error)?;
        candidates.insert(path);
    }
    Ok(candidates.into_iter().collect())
}

/// Returns whether a raw path is safe to probe before normalization.
///
/// # Arguments
///
/// * `entry` — Raw path whose components are checked for safe probing.
fn is_safe_candidate_probe(entry: &[u8]) -> bool {
    entry
        .split(|byte| *byte == b'/')
        .all(|part| !part.is_empty() && part != b"." && part != b"..")
}

/// Returns the raw candidate entries after checking NUL framing.
///
/// Entries are filtered without being decoded.
///
/// # Arguments
///
/// * `raw` — NUL-framed raw Git response to validate and split.
fn parse_candidate_entries(raw: &[u8]) -> DocumentResult<Vec<&[u8]>> {
    if !raw.is_empty() && !raw.ends_with(&[0]) {
        return Err(DocumentError::new(
            DocumentErrorKind::InternalError,
            "invalid Git candidate response",
        ));
    }
    Ok(raw
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty() && is_corpus_entry(entry))
        .collect())
}

fn is_corpus_entry(entry: &[u8]) -> bool {
    (entry.ends_with(b".md") || entry.ends_with(b".markdown"))
        && !entry
            .split(|byte| *byte == b'/')
            .any(|part| part == b".git" || part == crate::utils::SERVICE_DIRECTORY.as_bytes())
}

/// Builds the error reported when document candidates cannot be listed.
fn build_candidate_list_error() -> DocumentError {
    DocumentError::new(DocumentErrorKind::InternalError, CANDIDATE_LIST_MESSAGE)
}

pub(super) fn get_embedding_dimensions<V: VectorDatabase>(
    vector_database: &V,
    config: &EmbeddingConfig,
) -> super::EmbeddingResult<VectorOutcome<Option<NonZeroUsize>>> {
    vector_database
        .with_read_tx(&config.get_identity(), || {
            vector_database.vector_index_config_get_by_id()
        })
        .map_err(map_storage_transaction_error_to_embedding_error)
}

pub(super) fn map_storage_transaction_error_to_embedding_error(
    error: TransactionError<StorageError>,
) -> EmbeddingError {
    match error {
        TransactionError::Operation(error) | TransactionError::Storage(error) => {
            EmbeddingError::new_with_cause(EmbeddingErrorKind::InternalError, error)
        }
    }
}

pub(super) fn map_file_error_to_embedding_error(cause: FileError) -> EmbeddingError {
    // Legacy captures classify invalid/stale input separately from failed OS calls.
    // The file boundary retains OS causes even when a syscall reports deletion or NOFOLLOW.
    let kind = match cause.get_kind() {
        FileErrorKind::NonRegular | FileErrorKind::Changed | FileErrorKind::UnsafePath
            if cause.source().is_none() =>
        {
            EmbeddingErrorKind::Input
        }
        _ => EmbeddingErrorKind::InternalError,
    };
    EmbeddingError::new_with_cause(kind, cause)
}

/// Converts an error to an internal embedding error.
///
/// # Arguments
///
/// * `cause` — Failure from an embedding step.
pub(super) fn map_error_to_embedding_internal_error<
    E: std::error::Error + Send + Sync + 'static,
>(
    cause: E,
) -> EmbeddingError {
    EmbeddingError::new_with_cause(EmbeddingErrorKind::InternalError, cause)
}

#[cfg(test)]
#[path = "utils_test.rs"]
mod tests;
