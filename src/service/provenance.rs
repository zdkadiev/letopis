use super::utils::map_file_error_to_document_path_changed_error;
use super::{
    DocumentError, DocumentErrorKind, DocumentResult, FileErrorKind, FileReader, ProvenanceIssue,
    ProvenanceObservation, ProvenanceRequest, SearchFlag, SnapshotError, SnapshotErrorKind,
    SnapshotFileContent, SnapshotRefsUpdater, SnapshotState, SourceProvenance,
    SourceRevisionComparison, SourceRevisionRequest, VerifiedGitSnapshots,
};
use crate::domain::{
    LocalSource, RepoPath, Sha256, SourceUri, TreeOid, map_line_ranges_to_byte_ranges,
};
use std::path::Path;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

const SNAPSHOT_ENTRY_LIMIT: usize = 4096;
const SNAPSHOT_PLAN_ADDRESS_BYTE_LIMIT: usize = 1024 * 1024;

/// Compares exact addressed bytes and separately retains author-declared bases.
pub(crate) struct ProvenanceService<F> {
    git: Box<dyn VerifiedGitSnapshots>,
    filesystem: F,
}

/// Snapshot roots and source hashes retained for one observation call.
/// Current file contents and failures are never retained.
#[derive(Debug)]
struct SnapshotObservations<'service, 'request, F> {
    provenance: &'service ProvenanceService<F>,
    snapshot_read_plan: Option<SnapshotReadPlan<'request>>,
    available_snapshots: BTreeSet<TreeOid>,
    source_hashes_by_tree_and_source_uri: BTreeMap<(TreeOid, SourceUri), SourceHash>,
}

/// Result of hashing the addressed bytes of a source file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceHash {
    Available(Sha256),
    Missing,
    NonRegular,
}

/// Groups of borrowed source addresses whose roots and cached results fit the call budget.
#[derive(Debug)]
struct SnapshotReadPlan<'request> {
    sources_by_tree_and_path:
        BTreeMap<(&'request TreeOid, &'request RepoPath), Vec<&'request SourceUri>>,
}

impl<F> ProvenanceService<F> {
    /// Creates the service without observing sources or changing Git refs.
    ///
    /// # Arguments
    ///
    /// * `git` — Git snapshots used to verify revisions and read objects.
    /// * `filesystem` — File reader used for live captures.
    pub(crate) fn new(git: Box<dyn VerifiedGitSnapshots>, filesystem: F) -> Self {
        Self { git, filesystem }
    }
}

impl<F: fmt::Debug> fmt::Debug for ProvenanceService<F> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProvenanceService")
            .field("filesystem", &self.filesystem)
            .finish_non_exhaustive()
    }
}

impl<F: FileReader> SourceProvenance for ProvenanceService<F> {
    fn validate_revisions(&self, revisions: &BTreeSet<TreeOid>) -> Result<(), SnapshotError> {
        for revision in revisions {
            self.verify_requested_revision(revision)?;
        }
        Ok(())
    }

    fn observe_sources(
        &self,
        request: ProvenanceRequest<'_>,
    ) -> DocumentResult<ProvenanceObservation> {
        SnapshotObservations::new(self, None).observe_sources(request)
    }

    fn observe_sources_batch(
        &self,
        requests: &[ProvenanceRequest<'_>],
    ) -> DocumentResult<Vec<ProvenanceObservation>> {
        let snapshot_read_plan = SnapshotReadPlan::build_plan(requests);
        let mut snapshot_observations = SnapshotObservations::new(self, snapshot_read_plan);
        requests
            .iter()
            .map(|request| snapshot_observations.observe_sources(*request))
            .collect()
    }

    fn compare_revision(
        &self,
        request: SourceRevisionRequest<'_>,
    ) -> Result<SourceRevisionComparison, SnapshotError> {
        self.verify_requested_revision(request.revision)?;
        let Some(basis) = request.source_snapshot else {
            return Ok(SourceRevisionComparison::BasisUnavailable);
        };
        if basis != request.revision
            && self.git.tree_verify_by_oid(basis)? != SnapshotState::Available
        {
            return Ok(SourceRevisionComparison::BasisUnavailable);
        }
        if request.source.get_local().is_none() {
            return Ok(SourceRevisionComparison::Unfetched);
        }
        let source_hash = self.get_source_hash_by_tree_and_source_uri(basis, request.source)?;
        let requested_source_hash =
            self.get_source_hash_by_tree_and_source_uri(request.revision, request.source)?;
        Ok(match (source_hash, requested_source_hash) {
            (SourceHash::Available(left), SourceHash::Available(right)) if left == right => {
                SourceRevisionComparison::Equal
            }
            (SourceHash::Available(_), SourceHash::Available(_)) => {
                SourceRevisionComparison::Different
            }
            _ => SourceRevisionComparison::SourceNotFound,
        })
    }
}

impl<F> SnapshotRefsUpdater for ProvenanceService<F> {
    fn snapshot_refs_update_by_oids(&self, snapshots: &BTreeSet<TreeOid>) -> DocumentResult<()> {
        for tree in snapshots {
            if self
                .git
                .tree_verify_by_oid(tree)
                .map_err(map_error_to_source_provenance_document_error)?
                == SnapshotState::Available
            {
                self.git
                    .ref_update_by_oid(tree)
                    .map_err(map_error_to_source_provenance_document_error)?;
            }
        }
        Ok(())
    }

    fn snapshot_sync_by_oids(&self, snapshots: &BTreeSet<TreeOid>) -> DocumentResult<()> {
        for tree in snapshots {
            if self
                .git
                .tree_verify_by_oid(tree)
                .map_err(map_error_to_source_provenance_document_error)?
                == SnapshotState::Available
            {
                self.git
                    .tree_sync_by_oid(tree)
                    .map_err(map_error_to_source_provenance_document_error)?;
            }
        }
        Ok(())
    }
}

impl<F: FileReader> ProvenanceService<F> {
    fn verify_requested_revision(&self, revision: &TreeOid) -> Result<(), SnapshotError> {
        match self.git.tree_verify_by_oid(revision)? {
            SnapshotState::Available => Ok(()),
            SnapshotState::Missing => Err(SnapshotError::new(
                SnapshotErrorKind::NotFound,
                "requested source revision is missing",
            )),
            SnapshotState::Invalid => Err(SnapshotError::new(
                SnapshotErrorKind::InvalidRequest,
                "requested source revision is not a valid tree",
            )),
        }
    }

    fn get_source_hash_by_tree_and_source_uri(
        &self,
        tree: &TreeOid,
        source_uri: &SourceUri,
    ) -> Result<SourceHash, SnapshotError> {
        let Some(local) = source_uri.get_local() else {
            return Ok(SourceHash::Missing);
        };
        Ok(
            match self
                .git
                .file_get_by_tree_oid_and_path(tree, local.get_path())?
            {
                SnapshotFileContent::Regular(bytes) => {
                    hash_source_bytes(local.select_bytes(&bytes))
                }
                SnapshotFileContent::Missing => SourceHash::Missing,
                SnapshotFileContent::NonRegular => SourceHash::NonRegular,
            },
        )
    }

    /// Gets all planned line range hashes from one verified snapshot file read.
    ///
    /// # Arguments
    ///
    /// * `tree` — Root of the planned group.
    /// * `source_uris` — Nonempty, unique local source addresses sharing the group's path.
    ///
    /// # Returns
    /// No outer value for a missing path, otherwise one hash or unavailability reason per address.
    ///
    /// # Errors
    /// Propagates object integrity, repository policy, object type and input or output
    /// failures other than a missing blob.
    fn get_source_hashes_by_tree_and_source_uris(
        &self,
        tree: &TreeOid,
        source_uris: &[&SourceUri],
    ) -> Result<Option<Vec<SourceHash>>, SnapshotError> {
        #[expect(
            clippy::expect_used,
            reason = "SnapshotReadPlan groups contain at least one local source"
        )]
        let local = source_uris
            .first()
            .and_then(|source| source.get_local())
            .expect("planned local group");
        let bytes = match self
            .git
            .file_get_by_tree_oid_and_path(tree, local.get_path())?
        {
            SnapshotFileContent::Regular(bytes) => bytes,
            SnapshotFileContent::Missing => return Ok(None),
            SnapshotFileContent::NonRegular => {
                return Ok(Some(vec![SourceHash::NonRegular; source_uris.len()]));
            }
        };
        let line_ranges: Vec<_> = source_uris
            .iter()
            .filter_map(|source| source.get_local())
            .map(LocalSource::get_lines)
            .collect();
        let byte_ranges = map_line_ranges_to_byte_ranges(&bytes, &line_ranges);
        let mut hashes = Vec::with_capacity(byte_ranges.len());
        for byte_range in byte_ranges {
            let bytes = byte_range.and_then(|range| bytes.get(range));
            hashes.push(hash_source_bytes(bytes));
        }
        Ok(Some(hashes))
    }

    fn get_current_source_hash_by_source_uri(
        &self,
        source_uri: &SourceUri,
    ) -> DocumentResult<SourceHash> {
        let Some(local) = source_uri.get_local() else {
            return Ok(SourceHash::Missing);
        };
        match self
            .filesystem
            .file_get_by_path(Path::new(local.get_path().as_str()))
        {
            Ok(Some(file)) => Ok(hash_source_bytes(local.select_bytes(&file.bytes))),
            Ok(None) => Ok(SourceHash::Missing),
            Err(error) if error.get_kind() == FileErrorKind::NonRegular => {
                Ok(SourceHash::NonRegular)
            }
            Err(error) => Err(map_file_error_to_document_path_changed_error(error)),
        }
    }
}

impl<'service, 'request, F: FileReader> SnapshotObservations<'service, 'request, F> {
    /// Creates an empty snapshot observation state without reading sources.
    ///
    /// # Arguments
    ///
    /// * `provenance` — Service whose Git and filesystem access observes bindings.
    /// * `snapshot_read_plan` — Complete bounded source groups, or sequential reading without a plan.
    fn new(
        provenance: &'service ProvenanceService<F>,
        snapshot_read_plan: Option<SnapshotReadPlan<'request>>,
    ) -> Self {
        Self {
            provenance,
            snapshot_read_plan,
            available_snapshots: BTreeSet::new(),
            source_hashes_by_tree_and_source_uri: BTreeMap::new(),
        }
    }

    /// Observes one binding, reusing only successful snapshot results.
    ///
    /// # Arguments
    ///
    /// * `request` — Element basis and sources to observe.
    ///
    /// # Errors
    /// Reports the first root, object read or live capture failure.
    fn observe_sources(
        &mut self,
        request: ProvenanceRequest<'_>,
    ) -> DocumentResult<ProvenanceObservation> {
        let state = request
            .source_snapshot
            .map(|tree| self.get_snapshot_state_by_tree(tree))
            .transpose()?;
        let mut observation = build_observation(request, state);
        let basis = request
            .source_snapshot
            .filter(|_| state == Some(SnapshotState::Available));
        for source in request.sources {
            if source.get_local().is_none() {
                continue;
            }
            let source_hash = basis
                .map(|tree| self.get_source_hash_by_tree_and_source_uri(tree, source))
                .transpose()?;
            let current_source_hash = self
                .provenance
                .get_current_source_hash_by_source_uri(source)?;
            let issue = if current_source_hash == SourceHash::NonRegular
                || source_hash == Some(SourceHash::NonRegular)
            {
                Some(ProvenanceIssue::NonRegularFile {
                    source: source.clone(),
                })
            } else if current_source_hash == SourceHash::Missing
                || source_hash == Some(SourceHash::Missing)
            {
                Some(ProvenanceIssue::SourceNotFound {
                    source: source.clone(),
                })
            } else {
                None
            };
            if let Some(issue) = issue {
                observation.issues.insert(issue);
                observation.flags.insert(SearchFlag::SourceNotFound);
            } else if source_hash.is_some_and(|hash| hash != current_source_hash) {
                observation.flags.insert(SearchFlag::SourceChanged);
                observation.changed_sources.insert(source.clone());
            }
        }
        Ok(observation)
    }

    fn get_snapshot_state_by_tree(&mut self, tree: &TreeOid) -> DocumentResult<SnapshotState> {
        if self.available_snapshots.contains(tree) {
            return Ok(SnapshotState::Available);
        }
        let state = self
            .provenance
            .git
            .tree_verify_by_oid(tree)
            .map_err(map_error_to_source_provenance_document_error)?;
        if state == SnapshotState::Available && self.is_capacity_available() {
            self.available_snapshots.insert(tree.clone());
        }
        Ok(state)
    }

    fn get_source_hash_by_tree_and_source_uri(
        &mut self,
        tree: &TreeOid,
        source_uri: &SourceUri,
    ) -> DocumentResult<SourceHash> {
        let key = (tree.clone(), source_uri.clone());
        if let Some(hash) = self.source_hashes_by_tree_and_source_uri.get(&key) {
            return Ok(*hash);
        }
        if let Some(group) = self
            .snapshot_read_plan
            .as_ref()
            .and_then(|snapshot_read_plan| {
                let local = source_uri.get_local()?;
                snapshot_read_plan
                    .sources_by_tree_and_path
                    .get(&(tree, local.get_path()))
            })
        {
            let hashes = self
                .provenance
                .get_source_hashes_by_tree_and_source_uris(tree, group)
                .map_err(map_error_to_source_provenance_document_error)?;
            if let Some(hashes) = hashes {
                for (source_uri, hash) in group.iter().zip(hashes) {
                    // Earlier exact absence survives a later successful group recovery.
                    self.source_hashes_by_tree_and_source_uri
                        .entry((tree.clone(), (*source_uri).clone()))
                        .or_insert(hash);
                }
                return Ok(self
                    .source_hashes_by_tree_and_source_uri
                    .get(&key)
                    .copied()
                    .unwrap_or(SourceHash::Missing));
            }
            if self.is_capacity_available() {
                self.source_hashes_by_tree_and_source_uri
                    .insert(key, SourceHash::Missing);
            }
            return Ok(SourceHash::Missing);
        }
        let hash = self
            .provenance
            .get_source_hash_by_tree_and_source_uri(tree, source_uri)
            .map_err(map_error_to_source_provenance_document_error)?;
        if self.is_capacity_available() {
            self.source_hashes_by_tree_and_source_uri.insert(key, hash);
        }
        Ok(hash)
    }

    fn is_capacity_available(&self) -> bool {
        self.available_snapshots.len() + self.source_hashes_by_tree_and_source_uri.len()
            < SNAPSHOT_ENTRY_LIMIT
    }
}

impl<'request> SnapshotReadPlan<'request> {
    fn build_plan(requests: &'request [ProvenanceRequest<'_>]) -> Option<Self> {
        let mut roots = BTreeSet::new();
        let mut addresses = BTreeSet::new();
        let mut address_bytes = 0;
        for request in requests {
            let Some(tree) = request.source_snapshot else {
                continue;
            };
            if !roots.contains(tree) {
                if roots.len() + addresses.len() == SNAPSHOT_ENTRY_LIMIT {
                    return None;
                }
                address_bytes = get_address_byte_count(address_bytes, tree.as_str().len(), 0)?;
                roots.insert(tree);
            }
            for source in request.sources {
                if source.get_local().is_none() || addresses.contains(&(tree, source)) {
                    continue;
                }
                if roots.len() + addresses.len() == SNAPSHOT_ENTRY_LIMIT {
                    return None;
                }
                address_bytes = get_address_byte_count(
                    address_bytes,
                    tree.as_str().len(),
                    source.as_str().len(),
                )?;
                addresses.insert((tree, source));
            }
        }
        let mut sources_by_tree_and_path: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for (tree, source) in addresses {
            if let Some(local) = source.get_local() {
                sources_by_tree_and_path
                    .entry((tree, local.get_path()))
                    .or_default()
                    .push(source);
            }
        }
        // Admission reserves logical capacity for every root and exact result together.
        Some(Self {
            sources_by_tree_and_path,
        })
    }
}

fn hash_source_bytes(source_bytes: Option<&[u8]>) -> SourceHash {
    match source_bytes {
        Some(source_bytes) => SourceHash::Available(Sha256::digest(source_bytes)),
        None => SourceHash::Missing,
    }
}

fn get_address_byte_count(
    current_byte_count: usize,
    tree_length: usize,
    source_length: usize,
) -> Option<usize> {
    let bytes = current_byte_count
        .checked_add(tree_length)?
        .checked_add(source_length)?;
    (bytes <= SNAPSHOT_PLAN_ADDRESS_BYTE_LIMIT).then_some(bytes)
}

fn build_observation(
    request: ProvenanceRequest<'_>,
    state: Option<SnapshotState>,
) -> ProvenanceObservation {
    let issue = match request.source_snapshot {
        Some(tree) if state != Some(SnapshotState::Available) => {
            Some(ProvenanceIssue::SnapshotUnavailable {
                snapshot: tree.clone(),
            })
        }
        None if !request.sources.is_empty() => Some(ProvenanceIssue::MissingSnapshot),
        _ => None,
    };
    ProvenanceObservation {
        flags: issue
            .as_ref()
            .map(|_| SearchFlag::SourceChanged)
            .into_iter()
            .collect(),
        issues: issue.into_iter().collect(),
        changed_sources: BTreeSet::new(),
    }
}

/// Converts a Git failure to a source provenance document error.
///
/// # Arguments
///
/// * `cause` — Git failure from a provenance operation.
fn map_error_to_source_provenance_document_error<E: std::error::Error + Send + Sync + 'static>(
    cause: E,
) -> DocumentError {
    DocumentError::new_with_cause(
        DocumentErrorKind::InternalError,
        "source provenance Git operation failed",
        cause,
    )
}

#[cfg(test)]
#[path = "provenance_test.rs"]
mod tests;
