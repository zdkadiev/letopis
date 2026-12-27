use super::utils::{get_knowledge_path_by_id, map_document_error_to_command_error};
use super::{
    CacheDatabase, CommandError, CommandErrorKind, CommandProblem, CommandResult, DiffElement,
    DiffReport, DiffRequest, DiffSource, DiffSourceState, DocumentError, FileErrorKind, FileReader,
    GitRevisionError, GitRevisions, KnowledgeMetadata, NodeMetadata, Refresher, ResolvedRevision,
    SnapshotError, SnapshotErrorKind, SnapshotFileContent, SnapshotState, SourceDiffer,
    StorageError, StorageReader, TransactionError, VerifiedGitSnapshots,
};
use crate::domain::{
    CommitOid, Edge, EdgeTarget, KnowledgeId, LocalSource, RepoPath, Sha256, SourceChange,
    SourceDiff, SourceUri, TreeOid,
};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    path::Path,
    rc::Rc,
};

const CHECKOUT_CHANGED_MESSAGE: &str = "checkout changed during diff; retry";
const KNOWLEDGE_NOT_FOUND_MESSAGE: &str = "knowledge element not found";

/// Compares current knowledge bindings against pinned Git trees and captured files.
pub(crate) struct DiffService<C> {
    /// Publishes the current corpus before its bindings are read.
    refresher: Box<dyn Refresher>,
    /// Shares the corpus cache with the refresher.
    cache: Rc<C>,
    /// Resolves commit names and checks ancestry in the local repository.
    revisions: Box<dyn GitRevisions>,
    /// Verifies and reads the Git trees used as comparison inputs.
    snapshots: Box<dyn VerifiedGitSnapshots>,
    /// Captures source files within the current worktree.
    file_reader: Box<dyn FileReader>,
}

struct Comparison {
    from: Option<ResolvedRevision>,
    to: Option<ResolvedRevision>,
    checkout: Option<CommitOid>,
}

struct Binding<'a> {
    owner: &'a KnowledgeMetadata,
    address: &'a SourceUri,
    local: &'a LocalSource,
}

enum SourceFile {
    Observed(SnapshotFileContent),
    MissingBasis,
    UnavailableBasis,
}

#[derive(Default)]
struct Findings {
    elements_by_id: BTreeMap<KnowledgeId, DiffElement>,
    problems_by_id_and_target: BTreeMap<(KnowledgeId, SourceUri), CommandProblem>,
}

impl<C> DiffService<C> {
    pub(crate) fn new(
        refresher: Box<dyn Refresher>,
        cache: Rc<C>,
        revisions: Box<dyn GitRevisions>,
        snapshots: Box<dyn VerifiedGitSnapshots>,
        file_reader: Box<dyn FileReader>,
    ) -> Self {
        Self {
            refresher,
            cache,
            revisions,
            snapshots,
            file_reader,
        }
    }
}

impl<C> fmt::Debug for DiffService<C> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DiffService")
            .finish_non_exhaustive()
    }
}

impl<C: CacheDatabase> SourceDiffer for DiffService<C> {
    fn diff(&mut self, request: &DiffRequest) -> CommandResult<DiffReport> {
        let comparison = self.resolve_comparison(request)?;
        self.refresher
            .refresh(&[])
            .map_err(map_refresh_document_error_to_command_error)?;
        let report = self
            .cache
            .with_read_tx(|| self.compare_sources(request, &comparison))
            .map_err(map_transaction_error_to_command_error)?;
        if let Some(checkout) = comparison.checkout {
            let current = self
                .revisions
                .revision_get_by_name("HEAD")
                .map_err(map_checkout_git_revision_error_to_command_error)?;
            if current.commit_oid != checkout {
                return Err(CommandError::new(
                    CommandErrorKind::InternalError,
                    CHECKOUT_CHANGED_MESSAGE,
                ));
            }
        }
        Ok(report)
    }
}

impl<C: CacheDatabase> DiffService<C> {
    fn resolve_comparison(&self, request: &DiffRequest) -> CommandResult<Comparison> {
        let Some(name) = request.from.as_deref() else {
            if request.to.is_some() {
                return Err(CommandError::new(
                    CommandErrorKind::InvalidRequest,
                    "diff to requires from",
                ));
            }
            return Ok(Comparison {
                from: None,
                to: None,
                checkout: None,
            });
        };
        let from = self
            .revisions
            .revision_get_by_name(name)
            .map_err(map_git_revision_error_to_command_error)?;
        let end_name = request.to.as_deref().unwrap_or("HEAD");
        let end = if name == end_name {
            from.clone()
        } else {
            self.revisions
                .revision_get_by_name(end_name)
                .map_err(map_git_revision_error_to_command_error)?
        };
        if request.to.is_some() || from.commit_oid != end.commit_oid {
            self.revisions
                .ancestry_verify_by_commit_oids(&from.commit_oid, &end.commit_oid)
                .map_err(map_git_revision_error_to_command_error)?;
        }
        let (to, checkout) = if request.to.is_some() {
            (Some(end), None)
        } else {
            (None, Some(end.commit_oid))
        };
        Ok(Comparison {
            from: Some(from),
            to,
            checkout,
        })
    }

    fn compare_sources(
        &self,
        request: &DiffRequest,
        comparison: &Comparison,
    ) -> CommandResult<DiffReport> {
        let owners_by_id = self.get_owners_by_id(&request.element_ids)?;
        let edges = self
            .cache
            .edges_get_by_source_id(None)
            .map_err(map_storage_error_to_command_error)?;
        let bindings_by_path = get_bindings_by_path(&owners_by_id, &edges, &request.source_paths);
        let mut findings = Findings::default();
        for (path, bindings) in bindings_by_path {
            let after = match &comparison.to {
                Some(revision) => self.get_snapshot_file(&revision.tree_oid, path)?,
                None => self.get_current_file(path)?,
            };
            let mut bindings_by_tree = BTreeMap::new();
            for binding in bindings {
                let tree = if let Some(revision) = &comparison.from {
                    Some(&revision.tree_oid)
                } else {
                    binding.owner.source_snapshot.as_ref()
                };
                bindings_by_tree
                    .entry(tree)
                    .or_insert_with(Vec::new)
                    .push(binding);
            }
            for (tree, group) in bindings_by_tree {
                let before = self.get_basis_file(tree, path, comparison.from.is_some())?;
                findings.compare_bindings(&before, &after, group);
            }
        }
        Ok(findings.into_report(comparison))
    }

    fn get_owners_by_id(
        &self,
        ids: &BTreeSet<KnowledgeId>,
    ) -> CommandResult<BTreeMap<KnowledgeId, KnowledgeMetadata>> {
        let storage_reader: &dyn StorageReader = self.cache.as_ref();
        let nodes = if ids.is_empty() {
            storage_reader
                .nodes_get()
                .map_err(map_storage_error_to_command_error)?
        } else {
            let mut selected = Vec::with_capacity(ids.len());
            for id in ids {
                let node = storage_reader
                    .nodes_get_by_uri(&EdgeTarget::Knowledge(id.clone()))
                    .map_err(map_storage_error_to_command_error)?
                    .ok_or_else(|| {
                        CommandError::new(CommandErrorKind::NotFound, KNOWLEDGE_NOT_FOUND_MESSAGE)
                    })?;
                if !matches!(node.metadata, NodeMetadata::Knowledge(_)) {
                    return Err(CommandError::new(
                        CommandErrorKind::NotFound,
                        KNOWLEDGE_NOT_FOUND_MESSAGE,
                    ));
                }
                selected.push(node);
            }
            selected
        };
        Ok(nodes
            .into_iter()
            .filter_map(|node| match node.metadata {
                NodeMetadata::Knowledge(owner) => Some((owner.id.clone(), owner)),
                NodeMetadata::Source(_) => None,
            })
            .collect())
    }

    fn get_basis_file(
        &self,
        tree: Option<&TreeOid>,
        path: &RepoPath,
        is_explicit: bool,
    ) -> CommandResult<SourceFile> {
        let Some(tree) = tree else {
            return Ok(SourceFile::MissingBasis);
        };
        if !is_explicit
            && self
                .snapshots
                .tree_verify_by_oid(tree)
                .map_err(map_snapshot_error_to_command_error)?
                != SnapshotState::Available
        {
            return Ok(SourceFile::UnavailableBasis);
        }
        self.get_snapshot_file(tree, path)
    }

    fn get_snapshot_file(&self, tree: &TreeOid, path: &RepoPath) -> CommandResult<SourceFile> {
        self.snapshots
            .file_get_by_tree_oid_and_path(tree, path)
            .map(SourceFile::Observed)
            .map_err(map_snapshot_error_to_command_error)
    }

    fn get_current_file(&self, path: &RepoPath) -> CommandResult<SourceFile> {
        let content = match self.file_reader.file_get_by_path(Path::new(path.as_str())) {
            Ok(Some(file)) => SnapshotFileContent::Regular(file.bytes),
            Ok(None) => SnapshotFileContent::Missing,
            Err(error) if error.get_kind() == FileErrorKind::NonRegular => {
                SnapshotFileContent::NonRegular
            }
            Err(error) => {
                return Err(CommandError::new_with_cause(
                    CommandErrorKind::InternalError,
                    "cannot read working source file",
                    error,
                ));
            }
        };
        Ok(SourceFile::Observed(content))
    }
}

impl Findings {
    fn compare_bindings(
        &mut self,
        before: &SourceFile,
        after: &SourceFile,
        bindings: Vec<Binding<'_>>,
    ) {
        let diff = before
            .get_diff_bytes()
            .zip(after.get_diff_bytes())
            .map(|(old, new)| SourceDiff::new(old, new));
        for binding in bindings {
            let change = diff.as_ref().map_or(SourceChange::Unavailable, |diff| {
                diff.get_change(binding.local)
            });
            let (hunks, is_non_text) = match change {
                SourceChange::Unchanged => continue,
                SourceChange::Unavailable => {
                    let problem = build_source_problem(
                        &binding,
                        &before.get_source_state(binding.local),
                        &after.get_source_state(binding.local),
                    );
                    self.problems_by_id_and_target
                        .insert((binding.owner.id.clone(), binding.address.clone()), problem);
                    continue;
                }
                SourceChange::Text(hunks) => (hunks, false),
                SourceChange::NonText => (Vec::new(), true),
            };
            self.add_source(
                &binding,
                DiffSource {
                    address: binding.address.clone(),
                    before: before.get_source_state(binding.local),
                    after: after.get_source_state(binding.local),
                    hunks,
                    is_non_text,
                },
            );
        }
    }

    fn add_source(&mut self, binding: &Binding<'_>, source: DiffSource) {
        let owner = binding.owner;
        self.elements_by_id
            .entry(owner.id.clone())
            .or_insert_with(|| DiffElement {
                element_id: owner.id.clone(),
                path: get_knowledge_path_by_id(&owner.id).to_owned(),
                lines: owner.lines,
                source_snapshot: owner.source_snapshot.clone(),
                sources: Vec::new(),
            })
            .sources
            .push(source);
    }

    fn into_report(self, comparison: &Comparison) -> DiffReport {
        let mut elements: Vec<_> = self.elements_by_id.into_values().collect();
        for element in &mut elements {
            element
                .sources
                .sort_unstable_by(|a, b| a.address.cmp(&b.address));
        }
        DiffReport {
            from: comparison
                .from
                .as_ref()
                .map(map_resolved_revision_to_commit_oid),
            to: comparison
                .to
                .as_ref()
                .map(map_resolved_revision_to_commit_oid),
            elements,
            problems: self.problems_by_id_and_target.into_values().collect(),
        }
    }
}

impl SourceFile {
    // The inner option distinguishes a confirmed absent path from an unavailable comparison.
    fn get_diff_bytes(&self) -> Option<Option<&[u8]>> {
        match self {
            Self::Observed(SnapshotFileContent::Regular(bytes)) => Some(Some(bytes)),
            Self::Observed(SnapshotFileContent::Missing) => Some(None),
            _ => None,
        }
    }

    fn get_source_state(&self, source: &LocalSource) -> DiffSourceState {
        match self {
            Self::MissingBasis => DiffSourceState::MissingSourceSnapshot,
            Self::UnavailableBasis => DiffSourceState::SourceSnapshotUnavailable,
            Self::Observed(SnapshotFileContent::Missing) => DiffSourceState::FileMissing,
            Self::Observed(SnapshotFileContent::NonRegular) => DiffSourceState::NotRegularFile,
            Self::Observed(SnapshotFileContent::Regular(bytes)) => match source.select_bytes(bytes)
            {
                Some(slice) => DiffSourceState::Available {
                    source_hash: Sha256::digest(slice),
                },
                None => DiffSourceState::RangeUnavailable,
            },
        }
    }
}

fn get_bindings_by_path<'a>(
    owners_by_id: &'a BTreeMap<KnowledgeId, KnowledgeMetadata>,
    edges: &'a [Edge],
    paths: &BTreeSet<RepoPath>,
) -> BTreeMap<&'a RepoPath, Vec<Binding<'a>>> {
    let mut bindings_by_path = BTreeMap::new();
    for edge in edges {
        let EdgeTarget::Source(address) = edge.get_target() else {
            continue;
        };
        let Some(local) = address.get_local() else {
            continue;
        };
        let Some(owner) = owners_by_id.get(edge.get_source()) else {
            continue;
        };
        if paths.is_empty() || paths.contains(local.get_path()) {
            bindings_by_path
                .entry(local.get_path())
                .or_insert_with(Vec::new)
                .push(Binding {
                    owner,
                    address,
                    local,
                });
        }
    }
    bindings_by_path
}

fn build_source_problem(
    binding: &Binding<'_>,
    before: &DiffSourceState,
    after: &DiffSourceState,
) -> CommandProblem {
    CommandProblem {
        code: CommandErrorKind::ValidationFailed,
        message: "knowledge source is unavailable",
        details: BTreeMap::from([
            ("element_id".into(), json!(binding.owner.id.as_str())),
            ("target".into(), json!(binding.address.as_str())),
            (
                "source_snapshot".into(),
                json!(binding.owner.source_snapshot.as_ref().map(TreeOid::as_str)),
            ),
            ("before".into(), json!(before)),
            ("after".into(), json!(after)),
            ("reason".into(), json!("source_unavailable")),
        ]),
    }
}

fn map_resolved_revision_to_commit_oid(revision: &ResolvedRevision) -> CommitOid {
    revision.commit_oid.clone()
}

fn map_refresh_document_error_to_command_error(cause: DocumentError) -> CommandError {
    map_document_error_to_command_error(cause, "cannot refresh corpus for diff")
}

fn map_transaction_error_to_command_error(cause: TransactionError<CommandError>) -> CommandError {
    match cause {
        TransactionError::Operation(error) => error,
        TransactionError::Storage(error) => map_storage_error_to_command_error(error),
    }
}

fn map_storage_error_to_command_error(cause: StorageError) -> CommandError {
    CommandError::new_with_cause(
        CommandErrorKind::InternalError,
        "cannot read corpus for diff",
        cause,
    )
}

fn map_checkout_git_revision_error_to_command_error(cause: GitRevisionError) -> CommandError {
    CommandError::new_with_cause(
        CommandErrorKind::InternalError,
        CHECKOUT_CHANGED_MESSAGE,
        cause,
    )
}

fn map_git_revision_error_to_command_error(cause: GitRevisionError) -> CommandError {
    let kind = match &cause {
        GitRevisionError::InvalidName
        | GitRevisionError::InvalidReference
        | GitRevisionError::NotCommit
        | GitRevisionError::NotAncestor => CommandErrorKind::InvalidRequest,
        GitRevisionError::MissingHead | GitRevisionError::MissingReference => {
            CommandErrorKind::NotFound
        }
        GitRevisionError::ShallowHistory => CommandErrorKind::ValidationFailed,
        GitRevisionError::UnexpectedTagTarget | GitRevisionError::Repository(_) => {
            CommandErrorKind::InternalError
        }
        GitRevisionError::Object(error) => match error.get_kind() {
            SnapshotErrorKind::NotFound => CommandErrorKind::NotFound,
            SnapshotErrorKind::InvalidRequest => CommandErrorKind::InvalidRequest,
            SnapshotErrorKind::InternalError => CommandErrorKind::InternalError,
        },
    };
    let message = if matches!(cause, GitRevisionError::NotAncestor) {
        "from must be a strict ancestor of to"
    } else {
        cause.get_message()
    };
    CommandError::new_with_cause(kind, message, cause)
}

fn map_snapshot_error_to_command_error(cause: SnapshotError) -> CommandError {
    CommandError::new_with_cause(
        CommandErrorKind::InternalError,
        "cannot read Git snapshot for diff",
        cause,
    )
}

#[cfg(test)]
#[path = "diff_test.rs"]
mod tests;
