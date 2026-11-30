use super::{
    cleanup::GitWriteCleanup,
    constants::{
        BLOB_KIND, EXECUTABLE_FILE_MODE, FOREIGN_OID_FORMAT, GITLINK_MODE,
        OBJECT_INTEGRITY_MESSAGE, REGULAR_FILE_MODE, SYMLINK_MODE, TREE_KIND, TREE_MODE,
    },
    durability::{
        StagedObject, loose_object_get_by_content, loose_object_sync_by_oid, ref_lock_is_busy,
    },
    reader::{ObjectReader, VerifiedObject},
    tree::tree_entry_get,
    validation::tree_bytes_validate,
};
use crate::service::{
    CommandError, CommandErrorKind, CommandResult, GitIgnoreMode, GitRevisions, ResolvedRevision,
};
use crate::{
    domain::{BlobOid, CommitOid, RepoPath, TreeOid},
    service::{
        GitError, GitResult, GitSnapshots, GitWorktreeListing, SnapshotEntry, SnapshotError,
        SnapshotErrorKind, SnapshotFile, SnapshotFileContent, SnapshotState, SnapshotVerifier,
    },
};
use gix::{
    bstr::ByteSlice,
    glob::pattern::Case,
    hash::ObjectId,
    ignore::{Search as IgnoreSearch, search::Ignore as IgnoreParse},
    index::{
        State,
        entry::{Flags, Mode},
    },
    worktree::{
        Stack,
        stack::{
            State as StackState,
            state::{Ignore as IgnoreState, ignore::Source as IgnoreSource},
        },
    },
};
use gix_dir::{
    entry::{Kind, Status},
    walk::{Context, Options, delegate::Collect},
};
use gix_pathspec::Search;
use std::{
    borrow::Cow,
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    thread,
    time::Duration,
};

#[cfg(test)]
use std::cell::Cell;

const MISSING_SNAPSHOT_PATH: &str = "snapshot path is missing";
// Retry safe lock contention through the entire confirmation protocol; not a command deadline.
const REF_LOCK_ATTEMPTS: usize = 32;
const REF_RETRY_DELAY: Duration = Duration::from_millis(10);

struct TreeEntryMetadata {
    /// Canonical mode from the verified raw tree.
    mode: u16,
    oid: String,
}

#[cfg(test)]
thread_local! {
    static REPOSITORY_OPEN_COUNT: Cell<usize> = const { Cell::new(0) };
}

/// One foreground-owned repository and uncached raw reader, shared within a command.
#[derive(Clone, Debug)]
pub(crate) struct GitRepository {
    pub(super) repo: Rc<gix::Repository>,
    pub(super) reader: Rc<RefCell<ObjectReader>>,
    pub(super) root: PathBuf,
    pub(super) oid_len: usize,
    pub(super) cleanup: Arc<GitWriteCleanup>,
    alternates: PathBuf,
    pub(super) excluded_roots: &'static [&'static str],
}

impl GitRepository {
    /// Opens a self-contained worktree without executable helpers or environment routing.
    ///
    /// # Arguments
    ///
    /// * `start_path` — path where the command was invoked; discovery walks to its work tree.
    /// * `excluded_roots` — service directories that must stay outside the repository corpus.
    ///
    /// # Errors
    /// Reports unsupported repositories, unsafe service roots or Git open failures.
    pub(crate) fn open(
        start_path: &Path,
        excluded_roots: &'static [&'static str],
    ) -> Result<Self, SnapshotError> {
        Self::open_with_cleanup(start_path, Arc::new(GitWriteCleanup::new()), excluded_roots)
    }

    /// Opens a worktree sharing the command's write-resource owner with the signal callback.
    ///
    /// # Arguments
    ///
    /// * `start_path` — path where the command was invoked; discovery walks to its work tree.
    /// * `cleanup` — write resources shared with the foreground cancellation path.
    /// * `excluded_roots` — service directories that must stay outside the repository corpus.
    ///
    /// # Errors
    /// Reports unsupported repositories, unsafe service roots or Git open failures.
    pub(crate) fn open_with_cleanup(
        start_path: &Path,
        cleanup: Arc<GitWriteCleanup>,
        excluded_roots: &'static [&'static str],
    ) -> Result<Self, SnapshotError> {
        let mut permissions = gix::open::Permissions::default();
        permissions.env = gix::open::permissions::Environment::isolated();
        permissions.env.home = gix::sec::Permission::Allow;
        permissions.env.xdg_config_home = gix::sec::Permission::Allow;
        permissions.config.env = false;
        permissions.config.git_binary = false;
        let options = gix::open::Options::default()
            .permissions(permissions)
            .bail_if_untrusted(true)
            .config_overrides(["core.useReplaceRefs=false"]);
        #[cfg(test)]
        REPOSITORY_OPEN_COUNT.with(|count| count.set(count.get() + 1));
        let mut repo = gix::ThreadSafeRepository::discover_opts(
            start_path,
            Default::default(),
            gix::sec::trust::Mapping {
                full: options.clone(),
                reduced: options,
            },
        )
        .map_err(repository_classify_open_error)?
        .to_thread_local();
        worktree_verify_start_path(&repo, start_path)?;
        repo.objects.unset_object_cache();
        repo.objects.unset_pack_cache();
        let root = repo.workdir().ok_or_else(|| {
            SnapshotError::new(
                SnapshotErrorKind::InvalidRequest,
                "Git working copy required",
            )
        })?;
        let root = fs::canonicalize(root).map_err(|_| {
            SnapshotError::new(SnapshotErrorKind::InternalError, "invalid Git root")
        })?;
        if root.to_str().is_none() {
            return Err(SnapshotError::new(
                SnapshotErrorKind::InternalError,
                "invalid Git root",
            ));
        }
        let oid_len = repo.object_hash().len_in_hex();
        let alternates = repo.common_dir().join("objects/info/alternates");
        alternates_verify_absent(&alternates)?;
        let reader = Rc::new(RefCell::new(ObjectReader::new(&repo, oid_len)?));
        Ok(Self {
            repo: Rc::new(repo),
            reader,
            root,
            oid_len,
            cleanup,
            alternates,
            excluded_roots,
        })
    }

    /// Returns the number of discovery calls on this test thread, excluding clones.
    #[cfg(test)]
    pub(crate) fn repository_get_open_count() -> usize {
        REPOSITORY_OPEN_COUNT.with(Cell::get)
    }

    /// Returns the discovered worktree root.
    pub(crate) fn worktree_root_get(&self) -> &Path {
        &self.root
    }

    /// Verifies that the repository has no object alternates on every operation.
    pub(super) fn objects_verify_self_contained(&self) -> Result<(), SnapshotError> {
        alternates_verify_absent(&self.alternates)
    }
}

impl GitSnapshots for GitRepository {
    fn tree_create(&self, files: &[SnapshotFile<'_>]) -> Result<TreeOid, SnapshotError> {
        self.objects_verify_self_contained()?;
        tree_create(self, files)
    }

    fn blob_write(&self, bytes: &[u8]) -> Result<BlobOid, SnapshotError> {
        self.objects_verify_self_contained()?;
        blob_write(self, bytes)
    }

    fn tree_assemble(&self, entries: &[SnapshotEntry]) -> Result<TreeOid, SnapshotError> {
        self.objects_verify_self_contained()?;
        tree_assemble(self, entries)
    }

    fn blob_get_by_tree_oid_and_path(
        &self,
        tree: &TreeOid,
        path: &RepoPath,
    ) -> Result<Vec<u8>, SnapshotError> {
        self.objects_verify_self_contained()?;
        blob_get_by_tree_oid_and_path(self, tree, path)
    }

    /// Reads an addressed regular file from a verified root tree.
    ///
    /// # Arguments
    ///
    /// * `tree` — Exact root identity, since the same path can exist in several versions.
    /// * `path` — Repository-relative path within that tree.
    ///
    /// # Returns
    /// Verified file bytes, a missing path, or a nonregular entry.
    ///
    /// # Errors
    /// Reports invalid or absent roots, unreadable objects and integrity or repository policy failures.
    fn file_get_by_tree_oid_and_path(
        &self,
        tree: &TreeOid,
        path: &RepoPath,
    ) -> Result<SnapshotFileContent, SnapshotError> {
        self.objects_verify_self_contained()?;
        let Some(entry) = tree_entry_get_by_tree_oid_and_path(self, tree, path)? else {
            return Ok(SnapshotFileContent::Missing);
        };
        if matches!(entry.mode, REGULAR_FILE_MODE | EXECUTABLE_FILE_MODE) {
            return blob_get_by_oid(self, &entry.oid).map(SnapshotFileContent::Regular);
        }
        tree_entry_verify(self, &entry)?;
        Ok(SnapshotFileContent::NonRegular)
    }

    fn ref_update_by_oid(&self, tree: &TreeOid) -> Result<(), SnapshotError> {
        self.objects_verify_self_contained()?;
        ref_update_by_oid(self, tree)
    }

    fn tree_sync_by_oid(&self, tree: &TreeOid) -> Result<(), SnapshotError> {
        self.objects_verify_self_contained()?;
        tree_sync_by_oid(self, tree)
    }
}

impl SnapshotVerifier for GitRepository {
    fn tree_verify_by_oid(&self, tree: &TreeOid) -> Result<SnapshotState, SnapshotError> {
        self.objects_verify_self_contained()?;
        match tree_validate_by_oid(self, tree) {
            Ok(()) => Ok(SnapshotState::Available),
            Err(error) => match error.get_kind() {
                SnapshotErrorKind::NotFound => Ok(SnapshotState::Missing),
                SnapshotErrorKind::InvalidRequest => Ok(SnapshotState::Invalid),
                SnapshotErrorKind::InternalError => Err(error),
            },
        }
    }
}

impl GitWorktreeListing for GitRepository {
    fn worktree_paths_get_by_ignore_mode_and_ignore_bytes(
        &self,
        ignore_mode: GitIgnoreMode,
        ignore_bytes: &[u8],
    ) -> GitResult<Vec<u8>> {
        worktree_paths_get_by_ignore_mode_and_ignore_bytes(
            self,
            &self.root,
            ignore_mode,
            ignore_bytes,
        )
    }
}

impl GitRevisions for GitRepository {
    /// Resolves a pinned commit and verifies its root tree using local objects.
    ///
    /// # Arguments
    ///
    /// * `name` — Full commit object ID, `HEAD` or full reference name. References may lead through tags.
    ///
    /// # Returns
    /// The resolved commit and root tree identities.
    ///
    /// # Errors
    /// Reports invalid revision syntax or type, missing revisions, and unreadable or corrupt objects.
    fn revision_get_by_name(&self, name: &str) -> CommandResult<ResolvedRevision> {
        self.objects_verify_self_contained()
            .map_err(map_snapshot_error_to_revision_error)?;
        let is_ref = name == "HEAD" || name.starts_with("refs/");
        let oid = if is_ref {
            self.ref_get_target_by_name(name)?
        } else {
            if name.len() != self.oid_len || CommitOid::parse(name).is_err() {
                return Err(CommandError::new(
                    CommandErrorKind::InvalidRequest,
                    "expected full commit OID, HEAD or full reference",
                ));
            }
            name.to_owned()
        };
        self.revision_get_by_oid(oid, is_ref)
    }

    /// Verifies strict ancestry using all local parent links.
    ///
    /// # Arguments
    ///
    /// * `ancestor` — Resolved commit required to be reachable through at least one parent link.
    /// * `descendant` — Resolved commit at which to start the search.
    ///
    /// # Errors
    /// Reports unordered commits, an inconclusive search at a shallow boundary, or a repository failure.
    fn ancestry_verify_by_commit_oids(
        &self,
        ancestor: &CommitOid,
        descendant: &CommitOid,
    ) -> CommandResult<()> {
        self.objects_verify_self_contained()
            .map_err(map_snapshot_error_to_revision_error)?;
        if ancestor == descendant {
            return Err(CommandError::new(
                CommandErrorKind::InvalidRequest,
                "from must be a strict ancestor of to",
            ));
        }
        let shallow = self
            .repo
            .shallow_commits()
            .map_err(map_git_error_to_revision_error)?;
        let mut is_shallow = false;
        let mut visited = BTreeSet::new();
        let ancestor = ObjectId::from_hex(ancestor.as_str().as_bytes())
            .map_err(map_git_error_to_revision_error)?;
        let descendant = ObjectId::from_hex(descendant.as_str().as_bytes())
            .map_err(map_git_error_to_revision_error)?;
        let mut pending = vec![descendant];
        while let Some(id) = pending.pop() {
            if !visited.insert(id) {
                continue;
            }
            let parents = self.commit_get_parents_by_oid(id)?;
            if shallow
                .as_ref()
                .is_some_and(|ids| ids.binary_search(&id).is_ok())
            {
                is_shallow |= !parents.is_empty();
                continue;
            }
            if parents.contains(&ancestor) {
                return Ok(());
            }
            pending.extend(parents);
        }
        if is_shallow {
            return Err(CommandError::new(
                CommandErrorKind::ValidationFailed,
                "shallow history prevents ancestry verification",
            ));
        }
        Err(CommandError::new(
            CommandErrorKind::InvalidRequest,
            "from must be a strict ancestor of to",
        ))
    }
}

impl GitRepository {
    /// Reads the parent identities from a verified commit.
    ///
    /// # Arguments
    ///
    /// * `id` — Object ID of a commit named by the history walk.
    ///
    /// # Returns
    /// Parent commit identities in the order stored in the commit.
    ///
    /// # Errors
    /// Reports absent, malformed or unreadable commits and failures verifying their identity or type.
    fn commit_get_parents_by_oid(&self, id: ObjectId) -> CommandResult<Vec<ObjectId>> {
        let bytes = self
            .reader
            .borrow_mut()
            .object_bytes_get_by_oid(
                &id.to_string(),
                "commit",
                SnapshotErrorKind::InternalError,
                SnapshotErrorKind::InternalError,
            )
            .map_err(map_snapshot_error_to_revision_error)?;
        let commit = gix::objs::CommitRef::from_bytes(&bytes, self.repo.object_hash())
            .map_err(map_git_error_to_revision_error)?;
        Ok(commit.parents().collect())
    }

    /// Reads the object ID at the end of a reference chain.
    ///
    /// # Arguments
    ///
    /// * `name` — `HEAD` or a full reference name beginning with `refs/`.
    ///
    /// # Returns
    /// The target object ID before any annotated tag is opened.
    ///
    /// # Errors
    /// Reports invalid names, missing references, an unborn `HEAD` and reference storage failures.
    fn ref_get_target_by_name(&self, name: &str) -> CommandResult<String> {
        if name == "HEAD" {
            let head = self.repo.head().map_err(map_git_error_to_revision_error)?;
            if let Some(id) = head.id() {
                return Ok(id.to_string());
            }
            let mut referent = head.try_into_referent().ok_or_else(|| {
                CommandError::new(CommandErrorKind::NotFound, "HEAD has no commit")
            })?;
            return Ok(referent
                .follow_to_object()
                .map_err(map_git_error_to_revision_error)?
                .to_string());
        }
        let full_name: &gix::refs::FullNameRef = name.try_into().map_err(|_| {
            CommandError::new(
                CommandErrorKind::InvalidRequest,
                "invalid full Git reference",
            )
        })?;
        let reference = self
            .repo
            .try_find_reference(full_name.as_partial_name())
            .map_err(map_git_error_to_revision_error)?;
        let mut reference = reference
            .filter(|reference| reference.name() == full_name)
            .ok_or_else(|| {
                CommandError::new(CommandErrorKind::NotFound, "Git reference is missing")
            })?;
        let id = reference
            .follow_to_object()
            .map_err(map_git_error_to_revision_error)?;
        Ok(id.to_string())
    }

    /// Reads a commit and its root tree, following annotated tags for named references.
    ///
    /// # Arguments
    ///
    /// * `oid` — Initial object ID in the repository's hash format.
    /// * `is_ref` — Whether a reference supplied the object ID and permits tag traversal.
    ///
    /// # Returns
    /// The resolved commit and root tree identities.
    ///
    /// # Errors
    /// Reports missing objects, unexpected types, broken tag targets and verification failures.
    fn revision_get_by_oid(
        &self,
        mut oid: String,
        is_ref: bool,
    ) -> CommandResult<ResolvedRevision> {
        use gix::objs::{Kind, TagRef};
        let mut missing = if is_ref {
            SnapshotErrorKind::InternalError
        } else {
            SnapshotErrorKind::NotFound
        };
        let mut expected = None;
        loop {
            let (kind, bytes) = self
                .reader
                .borrow_mut()
                .revision_object_get_by_oid(&oid, missing)
                .map_err(map_snapshot_error_to_revision_error)?;
            if expected.is_some_and(|expected| expected != kind) {
                return Err(CommandError::new(
                    CommandErrorKind::InternalError,
                    "incorrect Git tag target type",
                ));
            }
            if kind == Kind::Tag && is_ref {
                let tag = TagRef::from_bytes(&bytes, self.repo.object_hash())
                    .map_err(map_git_error_to_revision_error)?;
                oid = tag.target().to_string();
                expected = Some(tag.target_kind);
                missing = SnapshotErrorKind::InternalError;
                continue;
            }
            if kind != Kind::Commit {
                return Err(CommandError::new(
                    CommandErrorKind::InvalidRequest,
                    "revision must identify a commit",
                ));
            }
            return self.revision_get_by_commit_bytes(&oid, &bytes);
        }
    }

    /// Reads the root tree identity from verified commit bytes and verifies the tree.
    ///
    /// # Arguments
    ///
    /// * `oid` — Object ID already verified against the commit bytes.
    /// * `bytes` — Bytes of that commit.
    ///
    /// # Returns
    /// The commit identity and its verified root tree identity.
    ///
    /// # Errors
    /// Reports malformed commit data and unavailable or invalid root trees.
    fn revision_get_by_commit_bytes(
        &self,
        oid: &str,
        bytes: &[u8],
    ) -> CommandResult<ResolvedRevision> {
        let commit = gix::objs::CommitRef::from_bytes(bytes, self.repo.object_hash())
            .map_err(map_git_error_to_revision_error)?;
        let tree_oid =
            TreeOid::parse(&commit.tree().to_string()).map_err(map_git_error_to_revision_error)?;
        self.reader
            .borrow_mut()
            .tree_bytes_get_by_oid(
                tree_oid.as_str(),
                SnapshotErrorKind::InternalError,
                SnapshotErrorKind::InternalError,
            )
            .map_err(map_snapshot_error_to_revision_error)?;
        let commit_oid = CommitOid::parse(oid).map_err(map_git_error_to_revision_error)?;
        Ok(ResolvedRevision {
            commit_oid,
            tree_oid,
        })
    }
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "map_err passes the error by value to the mapper"
)]
fn repository_classify_open_error(error: gix::Error) -> SnapshotError {
    if error
        .downcast_any_ref::<gix::discover::upwards::Error>()
        .is_some()
    {
        SnapshotError::new(
            SnapshotErrorKind::InvalidRequest,
            "Git working repository required",
        )
    } else {
        SnapshotError::new(
            SnapshotErrorKind::InternalError,
            "cannot open Git repository",
        )
    }
}

/// Rejects a start path that resolves inside Git metadata instead of the working copy.
///
/// # Arguments
///
/// * `repo` — opened repository whose metadata directories are compared.
/// * `start_path` — canonicalized command invocation path to verify.
///
/// # Errors
/// Reports unreadable paths or a start path inside repository metadata.
fn worktree_verify_start_path(
    repo: &gix::Repository,
    start_path: &Path,
) -> Result<(), SnapshotError> {
    let start_path = fs::canonicalize(start_path).map_err(|_| {
        SnapshotError::new(
            SnapshotErrorKind::InternalError,
            "invalid Git start directory",
        )
    })?;
    for metadata in [repo.git_dir(), repo.common_dir()] {
        let metadata = fs::canonicalize(metadata).map_err(|_| {
            SnapshotError::new(
                SnapshotErrorKind::InternalError,
                "invalid Git metadata directory",
            )
        })?;
        if start_path.starts_with(metadata) {
            return Err(SnapshotError::new(
                SnapshotErrorKind::InvalidRequest,
                "Git working copy required",
            ));
        }
    }
    Ok(())
}

fn alternates_verify_absent(path: &Path) -> Result<(), SnapshotError> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Ok(_) => Err(SnapshotError::new(
            SnapshotErrorKind::InternalError,
            "Git object alternates are unsupported; use a self-contained clone",
        )),
        Err(_) => Err(SnapshotError::new(
            SnapshotErrorKind::InternalError,
            "cannot inspect Git object alternates",
        )),
    }
}

/// Creates a tree from exact snapshot file bytes after validating every path.
///
/// # Arguments
///
/// * `git` — repository whose excluded roots and object store are used.
/// * `files` — complete snapshot files whose exact bytes and paths form the tree.
///
/// # Errors
/// Reports invalid, duplicate or colliding paths and repository object failures.
fn tree_create(git: &GitRepository, files: &[SnapshotFile<'_>]) -> Result<TreeOid, SnapshotError> {
    paths_validate(
        git.excluded_roots,
        &files.iter().map(|file| file.path).collect::<Vec<_>>(),
    )?;
    let entries = files
        .iter()
        .map(|file| Ok((file.path, blob_write(git, file.bytes)?)))
        .collect::<Result<Vec<_>, SnapshotError>>()?;
    tree_build(git, &entries)
}

/// Creates a tree from existing blobs after validating every path and each distinct blob.
///
/// # Arguments
///
/// * `git` — repository whose excluded roots, reader and object store are used.
/// * `entries` — snapshot entries whose declared paths and existing blobs form the tree.
///
/// # Errors
/// Reports invalid, duplicate or colliding paths, foreign identities, missing blobs and
/// repository object failures.
fn tree_assemble(git: &GitRepository, entries: &[SnapshotEntry]) -> Result<TreeOid, SnapshotError> {
    paths_validate(
        git.excluded_roots,
        &entries.iter().map(|entry| &entry.path).collect::<Vec<_>>(),
    )?;
    let mut verified = BTreeSet::new();
    for entry in entries {
        if entry.oid.as_str().len() != git.oid_len {
            return Err(SnapshotError::new(
                SnapshotErrorKind::InvalidRequest,
                FOREIGN_OID_FORMAT,
            ));
        }
        if verified.insert(entry.oid.as_str()) {
            git.reader.borrow_mut().object_get_by_oid(
                entry.oid.as_str(),
                BLOB_KIND,
                SnapshotErrorKind::InvalidRequest,
                SnapshotErrorKind::InvalidRequest,
            )?;
        }
    }
    let entries: Vec<_> = entries
        .iter()
        .map(|entry| (&entry.path, entry.oid.clone()))
        .collect();
    tree_build(git, &entries)
}

/// Returns one blob's bytes after verifying the root and addressed objects without auditing
/// unrelated descendants. Symbolic links have blobs containing their targets, so this method can read
/// those bytes. Directories and submodules refer to other object types.
///
/// # Arguments
///
/// * `git` — repository whose reader and object format are used.
/// * `oid` — root tree identity whose addressed path is read.
/// * `path` — repository-relative path of the blob within the tree.
///
/// # Returns
/// The addressed blob bytes.
///
/// # Errors
/// Reports missing paths, non-blob leaves, foreign identities and object or decoding failures.
fn blob_get_by_tree_oid_and_path(
    git: &GitRepository,
    oid: &TreeOid,
    path: &RepoPath,
) -> Result<Vec<u8>, SnapshotError> {
    let Some(entry) = tree_entry_get_by_tree_oid_and_path(git, oid, path)? else {
        return Err(SnapshotError::new(
            SnapshotErrorKind::NotFound,
            MISSING_SNAPSHOT_PATH,
        ));
    };
    if matches!(entry.mode, TREE_MODE | GITLINK_MODE) {
        return Err(SnapshotError::new(
            SnapshotErrorKind::InvalidRequest,
            "snapshot path is not a blob",
        ));
    }
    blob_get_by_oid(git, &entry.oid)
}

/// Looks up a path by following directory entries in verified trees.
///
/// # Arguments
///
/// * `git` — Repository that owns the trees and their object reader.
/// * `oid` — Exact root tree identity.
/// * `path` — Repository-relative path inside that root.
///
/// # Returns
/// The final entry's mode and object identity, or absence if the path cannot be reached.
/// The caller verifies the final entry's object before using it.
///
/// # Errors
/// Reports unavailable roots, unreadable objects and integrity failures along the path.
fn tree_entry_get_by_tree_oid_and_path(
    git: &GitRepository,
    oid: &TreeOid,
    path: &RepoPath,
) -> Result<Option<TreeEntryMetadata>, SnapshotError> {
    tree_validate_by_oid(git, oid)?;
    let mut current = oid.as_str().to_owned();
    let mut parts = path.as_str().split('/').peekable();
    while let Some(part) = parts.next() {
        let bytes = tree_get_by_oid(
            git,
            &current,
            SnapshotErrorKind::InternalError,
            SnapshotErrorKind::InternalError,
        )?;
        let Some(entry) = tree_entry_get_by_name(git, &bytes, part.as_bytes())? else {
            return Ok(None);
        };
        if parts.peek().is_none() {
            return Ok(Some(entry));
        }
        if entry.mode != TREE_MODE {
            tree_entry_verify(git, &entry)?;
            return Ok(None);
        }
        current = entry.oid;
    }
    Ok(None)
}

/// Verifies the local object named by a tree entry.
///
/// # Arguments
///
/// * `git` — Repository that owns the tree and object reader.
/// * `entry` — Entry whose mode determines the expected object type.
///
/// # Errors
/// Reports a missing, unreadable or corrupt local object, or an unexpected object type.
/// A submodule entry names a commit in another repository and requires no local object.
fn tree_entry_verify(git: &GitRepository, entry: &TreeEntryMetadata) -> Result<(), SnapshotError> {
    let integrity = SnapshotErrorKind::InternalError;
    match entry.mode {
        TREE_MODE => {
            tree_get_by_oid(git, &entry.oid, integrity, integrity)?;
        }
        GITLINK_MODE => {}
        _ => {
            git.reader
                .borrow_mut()
                .object_get_by_oid(&entry.oid, BLOB_KIND, integrity, integrity)?;
        }
    }
    Ok(())
}

/// Reads the verified bytes of a blob named by a tree entry.
///
/// # Arguments
///
/// * `git` — Repository that owns the object reader.
/// * `oid` — Blob identity from the tree entry.
///
/// # Returns
/// The blob contents.
///
/// # Errors
/// Reports missing or unreadable blobs and failures verifying identity or type.
fn blob_get_by_oid(git: &GitRepository, oid: &str) -> Result<Vec<u8>, SnapshotError> {
    git.reader.borrow_mut().object_bytes_get_by_oid(
        oid,
        BLOB_KIND,
        SnapshotErrorKind::InternalError,
        SnapshotErrorKind::InternalError,
    )
}

/// Finds an exact entry name in a verified tree body.
///
/// # Arguments
///
/// * `git` — Repository whose object identity length determines the entry format.
/// * `bytes` — Verified raw tree body.
/// * `name` — One path component as stored in Git.
///
/// # Returns
/// The matching mode and object identity, or absence.
///
/// # Errors
/// Reports malformed tree entries or object identities.
fn tree_entry_get_by_name(
    git: &GitRepository,
    mut bytes: &[u8],
    name: &[u8],
) -> Result<Option<TreeEntryMetadata>, SnapshotError> {
    while !bytes.is_empty() {
        let (entry, rest) = tree_entry_get(bytes, git.oid_len)?;
        if entry.name == name {
            let oid = ObjectId::try_from(entry.oid)
                .map_err(|_| {
                    SnapshotError::new(SnapshotErrorKind::InternalError, OBJECT_INTEGRITY_MESSAGE)
                })?
                .to_string();
            return Ok(Some(TreeEntryMetadata {
                mode: entry.mode,
                oid,
            }));
        }
        bytes = rest;
    }
    Ok(None)
}

/// Verifies the root tree's hash, type and own structure without claiming closure integrity.
///
/// # Arguments
///
/// * `git` — repository whose reader and object format are used.
/// * `oid` — tree identity whose hash, type and own structure are checked.
///
/// # Errors
/// Reports a foreign identity as an invalid request and missing or corrupt objects as snapshot
/// failures.
fn tree_validate_by_oid(git: &GitRepository, oid: &TreeOid) -> Result<(), SnapshotError> {
    if oid.as_str().len() != git.oid_len {
        return Err(SnapshotError::new(
            SnapshotErrorKind::InvalidRequest,
            FOREIGN_OID_FORMAT,
        ));
    }
    tree_get_by_oid(
        git,
        oid.as_str(),
        SnapshotErrorKind::NotFound,
        SnapshotErrorKind::InvalidRequest,
    )
    .map(|_| ())
}

/// Returns one verified tree body without traversing its children.
///
/// # Arguments
///
/// * `git` — repository whose reader and object format are used.
/// * `oid` — hexadecimal object identity of the tree to read.
/// * `missing` — error kind used when the object is absent.
/// * `wrong` — error kind used when the object is not a tree.
///
/// # Errors
/// Returns the caller-selected missing or wrong-type error and reports decoding or integrity
/// failures as internal errors.
fn tree_get_by_oid(
    git: &GitRepository,
    oid: &str,
    missing: SnapshotErrorKind,
    wrong: SnapshotErrorKind,
) -> Result<Vec<u8>, SnapshotError> {
    git.reader
        .borrow_mut()
        .tree_bytes_get_by_oid(oid, missing, wrong)
}

fn tree_build(
    git: &GitRepository,
    entries: &[(&RepoPath, BlobOid)],
) -> Result<TreeOid, SnapshotError> {
    let mut root = Directory::default();
    for (path, oid) in entries {
        root.entry_insert_by_path(path.as_str(), oid.clone());
    }
    root.tree_write(git)
}

/// Verifies the root and durably confirms its exact direct ref without loading descendants.
///
/// # Arguments
///
/// * `git` — repository that verifies the root and updates the snapshot ref.
/// * `oid` — identity of the root tree to validate and update its ref.
///
/// # Errors
/// Reports an invalid or missing root and ref lock, write, sync or confirmation failures.
fn ref_update_by_oid(git: &GitRepository, oid: &TreeOid) -> Result<(), SnapshotError> {
    tree_validate_by_oid(git, oid)?;
    ref_upsert_by_oid(git, oid)
}

/// Verifies the entire closure on every call and then updates the snapshot ref.
///
/// # Arguments
///
/// * `git` — repository that verifies the closure and updates the snapshot ref.
/// * `oid` — identity of the root tree to verify and update its ref.
///
/// # Errors
/// Reports an invalid or missing root, a corrupt reachable object or closure type conflict,
/// and ref lock, write, sync or confirmation failures.
fn tree_sync_by_oid(git: &GitRepository, oid: &TreeOid) -> Result<(), SnapshotError> {
    tree_validate_by_oid(git, oid)?;
    tree_verify_closure_by_oid(git, oid)?;
    ref_upsert_by_oid(git, oid)?;
    Ok(())
}

fn ref_upsert_by_oid(git: &GitRepository, oid: &TreeOid) -> Result<(), SnapshotError> {
    let oid = ObjectId::from_hex(oid.as_str().as_bytes()).map_err(|_| {
        SnapshotError::new(SnapshotErrorKind::InternalError, "invalid Git identity")
    })?;
    for attempt in 0..REF_LOCK_ATTEMPTS {
        match super::durability::ref_update_by_oid(&git.repo, oid, &git.cleanup) {
            Err(error) if ref_lock_is_busy(&error) && attempt + 1 < REF_LOCK_ATTEMPTS => {
                thread::sleep(REF_RETRY_DELAY);
            }
            result => return result,
        }
    }
    unreachable!("bounded retry always returns on the last attempt")
}

/// Verifies every object reachable from `root`, ignoring gitlinks, and rejects type conflicts.
///
/// # Arguments
///
/// * `git` — repository whose reader and object format verify the closure.
/// * `root` — identity of the root tree whose reachable objects are checked.
///
/// # Errors
/// Reports missing or corrupt reachable objects and conflicting object types.
fn tree_verify_closure_by_oid(git: &GitRepository, root: &TreeOid) -> Result<(), SnapshotError> {
    let mut reader = git.reader.borrow_mut();
    let mut pending = vec![(root.as_str().to_owned(), TREE_KIND.to_owned())];
    let mut visited = BTreeMap::new();
    while let Some((oid, kind)) = pending.pop() {
        if let Some(previous) = visited.insert(oid.clone(), kind.clone()) {
            if previous != kind {
                return Err(SnapshotError::new(
                    SnapshotErrorKind::InternalError,
                    "conflicting Git object types",
                ));
            }
            continue;
        }
        let object = reader.object_get_by_oid(
            &oid,
            &kind,
            SnapshotErrorKind::InternalError,
            SnapshotErrorKind::InternalError,
        )?;
        if let VerifiedObject::Tree(bytes) = object {
            tree_bytes_validate(&bytes, git.oid_len)?;
            pending.extend(tree_children_get(&bytes, git.oid_len)?);
        }
    }
    Ok(())
}

/// Returns the direct child object identities and kinds from a verified tree body.
///
/// # Arguments
///
/// * `bytes` — verified tree body whose direct children are decoded.
/// * `oid_len` — hexadecimal object ID length used to frame each entry.
///
/// # Returns
/// The identities and types of local child objects. A submodule commit belongs to another repository.
///
/// # Errors
/// Returns `InternalError` for malformed entry boundaries or octal modes.
fn tree_children_get(
    mut bytes: &[u8],
    oid_len: usize,
) -> Result<Vec<(String, String)>, SnapshotError> {
    let mut children = Vec::new();
    while !bytes.is_empty() {
        let (entry, remaining) = tree_entry_get(bytes, oid_len)?;
        let kind = match entry.mode {
            REGULAR_FILE_MODE | EXECUTABLE_FILE_MODE | SYMLINK_MODE => Some(BLOB_KIND),
            TREE_MODE => Some(TREE_KIND),
            _ => None,
        };
        if let Some(kind) = kind {
            let oid: String = entry.oid.iter().map(|byte| format!("{byte:02x}")).collect();
            children.push((oid, kind.into()));
        }
        bytes = remaining;
    }
    Ok(children)
}

#[derive(Default)]
struct Directory<'a> {
    files: BTreeMap<&'a str, BlobOid>,
    dirs: BTreeMap<&'a str, Directory<'a>>,
}

impl<'a> Directory<'a> {
    fn entry_insert_by_path(&mut self, path: &'a str, oid: BlobOid) {
        match path.split_once('/') {
            Some((dir, rest)) => self
                .dirs
                .entry(dir)
                .or_default()
                .entry_insert_by_path(rest, oid),
            None => {
                self.files.insert(path, oid);
            }
        }
    }

    fn tree_write(&self, git: &GitRepository) -> Result<TreeOid, SnapshotError> {
        // Git compares directory names with a virtual '/' terminator.
        let mut entries = BTreeMap::new();
        for (name, oid) in &self.files {
            entries.insert(
                (*name).to_owned(),
                ("100644", *name, oid.as_str().to_owned()),
            );
        }
        for (name, dir) in &self.dirs {
            entries.insert(
                format!("{name}/"),
                ("40000", *name, dir.tree_write(git)?.as_str().to_owned()),
            );
        }
        let mut bytes = Vec::new();
        for (mode, name, oid) in entries.values() {
            bytes.extend_from_slice(format!("{mode} {name}\0").as_bytes());
            let oid = ObjectId::from_hex(oid.as_bytes()).map_err(|_| {
                SnapshotError::new(SnapshotErrorKind::InternalError, OBJECT_INTEGRITY_MESSAGE)
            })?;
            bytes.extend_from_slice(oid.as_bytes());
        }
        tree_bytes_validate(&bytes, git.oid_len)?;
        TreeOid::parse(&object_write(git, gix::objs::Kind::Tree, &bytes)?).map_err(|_| {
            SnapshotError::new(SnapshotErrorKind::InternalError, OBJECT_INTEGRITY_MESSAGE)
        })
    }
}

/// Writes exact bytes durably without filters or newline normalization.
///
/// # Arguments
///
/// * `git` — repository whose object store receives the blob.
/// * `bytes` — exact payload written without filters or newline normalization.
///
/// # Errors
/// Reports object identity, staging, synchronization or publication failures.
fn blob_write(git: &GitRepository, bytes: &[u8]) -> Result<BlobOid, SnapshotError> {
    BlobOid::parse(&object_write(git, gix::objs::Kind::Blob, bytes)?)
        .map_err(|_| SnapshotError::new(SnapshotErrorKind::InternalError, OBJECT_INTEGRITY_MESSAGE))
}

fn object_write(
    git: &GitRepository,
    kind: gix::objs::Kind,
    bytes: &[u8],
) -> Result<String, SnapshotError> {
    if let Some(oid) = loose_object_get_by_content(&git.repo, kind, bytes, &git.cleanup)? {
        loose_object_sync_by_oid(&git.repo, oid, &git.cleanup)?;
        return Ok(oid.to_string());
    }
    let object = StagedObject::new_with_cleanup(&git.repo, kind, bytes, &git.cleanup)?;
    let oid = object.object_get_oid().to_string();
    object.object_publish()?;
    Ok(oid)
}

/// Rejects duplicate, colliding, Git-metadata and excluded-root snapshot paths.
///
/// # Arguments
///
/// * `excluded_roots` — root-relative names that a snapshot path must not start with.
/// * `paths` — complete snapshot paths checked as one set.
///
/// # Errors
/// Reports invalid, duplicate or file-directory colliding paths as invalid requests.
fn paths_validate(excluded_roots: &[&str], paths: &[&RepoPath]) -> Result<(), SnapshotError> {
    let mut unique = BTreeSet::new();
    for path in paths {
        let path = path.as_str();
        let mut parts = path.split('/');
        if parts.clone().any(|part| part.eq_ignore_ascii_case(".git"))
            || parts
                .next()
                .is_some_and(|root| excluded_roots.contains(&root))
            || !unique.insert(path)
        {
            return Err(SnapshotError::new(
                SnapshotErrorKind::InvalidRequest,
                "invalid snapshot paths",
            ));
        }
    }
    for path in &unique {
        for (offset, character) in path.char_indices() {
            if character == '/' && unique.contains(&path[..offset]) {
                return Err(SnapshotError::new(
                    SnapshotErrorKind::InvalidRequest,
                    "snapshot file and directory collide",
                ));
            }
        }
    }
    Ok(())
}

/// Returns index and untracked paths after Git ignore filtering and pattern pruning.
///
/// Steps:
/// 1. Expand sparse-index metadata in a private copy, so the exclude-file stack and the walk
///    observe one tracked view without touching the user's index.
/// 2. Collect every index entry path, retaining deleted tracked paths and duplicate stages.
/// 3. Build the walk exclusions: standard Git sources only when `ignore_mode` requests them,
///    always with the ignore bytes as highest-priority overrides so excluded directories are
///    pruned before their contents are read.
/// 4. Walk the worktree under `root`, skipping ignored entries and Git metadata, and append each
///    untracked regular file and symlink as a NUL-terminated path.
/// 5. Apply the ignore bytes to the complete union as a safety net, using the repository's case
///    mode.
///
/// The result holds nonempty NUL-terminated paths in walk/index order; duplicates are preserved.
///
/// # Arguments
///
/// * `git` — opened repository whose index, objects and configuration are read.
/// * `root` — canonical worktree root used as the walk boundary.
/// * `ignore_mode` — selects standard Git exclusion sources or their absence.
/// * `ignore_bytes` — root-relative Gitignore bytes applied to the complete path union.
///
/// # Errors
/// Reports index, ignore, sparse-object, worktree traversal or repository-policy failures.
fn worktree_paths_get_by_ignore_mode_and_ignore_bytes(
    git: &GitRepository,
    root: &Path,
    ignore_mode: GitIgnoreMode,
    ignore_bytes: &[u8],
) -> GitResult<Vec<u8>> {
    let repo = &git.repo;
    let index = repo.index_or_empty().map_err(GitError::new)?;
    let index = index_expand_sparse(git, &index)?;
    let mut raw = index_paths_get(&index);
    let caps = repo.filesystem_options().map_err(GitError::new)?;
    let case = if caps.ignore_case {
        Case::Fold
    } else {
        Case::Sensitive
    };
    let mut exclude_stack = exclude_stack_get_by_ignore_mode_and_ignore_bytes(
        git,
        &index,
        ignore_mode,
        ignore_bytes,
        case,
    )?;
    let mut pathspec = Search::from_specs(std::iter::empty(), None, root).map_err(GitError::new)?;
    let lookup = caps.ignore_case.then(|| index.prepare_icase_backing());
    let git_dir = repo.git_dir().canonicalize().map_err(GitError::new)?;
    let mut found = Collect::default();
    gix_dir::walk(
        root,
        Context {
            should_interrupt: None,
            git_dir_realpath: &git_dir,
            current_dir: root,
            index: &index,
            ignore_case_index_lookup: lookup.as_ref(),
            pathspec: &mut pathspec,
            pathspec_attributes: &mut |_, _, _, _| false,
            excludes: exclude_stack.as_mut(),
            objects: &repo.objects,
            explicit_traversal_root: Some(root),
        },
        Options {
            ignore_case: caps.ignore_case,
            precompose_unicode: caps.precompose_unicode,
            ..Options::default()
        },
        &mut found,
    )
    .map_err(GitError::new)?;
    for (entry, _) in found.unorded_entries {
        if entry.status == Status::Untracked
            && matches!(entry.disk_kind, Some(Kind::File | Kind::Symlink))
        {
            raw.extend_from_slice(&entry.rela_path);
            raw.push(0);
        }
    }
    paths_filter_by_ignore_bytes(&raw, ignore_bytes, case)
}

/// Returns the exclude stack used by the worktree walk for one ignore mode and ignore bytes.
///
/// Standard mode also loads the repository's Git exclusion sources. Disabled mode uses only
/// `ignore_bytes`, so excluded directories are pruned without re-enabling `.gitignore` handling.
///
/// # Arguments
///
/// * `git` — opened repository supplying exclusion sources and the worktree root.
/// * `index` — index state used to locate tracked ignore files.
/// * `ignore_mode` — selects standard Git exclusion sources or their absence.
/// * `ignore_bytes` — root-relative Gitignore bytes added as highest-priority overrides.
/// * `case` — repository case policy applied to exclusion matching.
///
/// # Errors
/// Reports unreadable standard exclusion sources or a buffer that cannot be parsed.
fn exclude_stack_get_by_ignore_mode_and_ignore_bytes(
    git: &GitRepository,
    index: &State,
    ignore_mode: GitIgnoreMode,
    ignore_bytes: &[u8],
    case: Case,
) -> GitResult<Option<Stack>> {
    let repo = &git.repo;
    if ignore_mode == GitIgnoreMode::Disabled && ignore_bytes.is_empty() {
        return Ok(None);
    }
    let ignore_search = search_get_by_ignore_bytes(ignore_bytes)?;
    if ignore_mode == GitIgnoreMode::Standard {
        let stack = repo
            .excludes(index, Some(ignore_search), Default::default())
            .map_err(GitError::new)?
            .detach();
        return Ok(Some(stack));
    }
    let empty_index = State::new(repo.object_hash());
    let ignore = IgnoreState::new(
        ignore_search,
        IgnoreSearch::default(),
        None,
        IgnoreSource::IdMapping,
        IgnoreParse::default(),
    );
    let state = StackState::IgnoreStack(ignore);
    let id_mappings = state.id_mappings_from_index(&empty_index, empty_index.path_backing(), case);
    Ok(Some(Stack::new(
        repo.workdir().unwrap_or(repo.git_dir()),
        state,
        case,
        Vec::with_capacity(512),
        id_mappings,
    )))
}

/// Expands only metadata in a private copy so the exclude-file stack and the walk use the same tracked view.
///
/// # Arguments
///
/// * `git` — repository whose self-containment policy and objects supply missing entries.
/// * `index` — index state whose sparse entries are expanded in a private copy.
fn index_expand_sparse<'a>(git: &GitRepository, index: &'a State) -> GitResult<Cow<'a, State>> {
    if !index.is_sparse() {
        return Ok(Cow::Borrowed(index));
    }
    git.objects_verify_self_contained().map_err(GitError::new)?;
    let mut pending: Vec<_> = index
        .entries()
        .iter()
        .filter(|entry| entry.mode.is_sparse())
        .map(|entry| (entry.path(index).to_vec(), entry.id, entry.mode))
        .collect();
    let mut expanded = index.clone();
    expanded.remove_entries(|_, _, entry| entry.mode.is_sparse());
    while let Some((path, id, mode)) = pending.pop() {
        if mode.is_sparse() {
            pending.extend(tree_children_get_by_prefix_and_oid(git, &path, id)?);
            continue;
        }
        expanded.dangerously_push_entry(
            Default::default(),
            id,
            Flags::SKIP_WORKTREE,
            mode,
            path.as_bstr(),
        );
    }
    expanded.sort_entries();
    Ok(Cow::Owned(expanded))
}

/// Returns the direct children of a tree, keeping only child metadata between reads.
///
/// # Arguments
///
/// * `git` — repository whose reader and object format decode the tree.
/// * `prefix` — repository-relative path prefix prepended to each returned child path.
/// * `oid` — identity of the tree whose direct children are returned.
fn tree_children_get_by_prefix_and_oid(
    git: &GitRepository,
    prefix: &[u8],
    oid: ObjectId,
) -> GitResult<Vec<(Vec<u8>, ObjectId, Mode)>> {
    let bytes = tree_get_by_oid(
        git,
        &oid.to_string(),
        SnapshotErrorKind::InternalError,
        SnapshotErrorKind::InternalError,
    )
    .map_err(GitError::new)?;
    let mut remaining = bytes.as_slice();
    let mut children = Vec::new();
    while !remaining.is_empty() {
        let (entry, rest) = tree_entry_get(remaining, git.oid_len).map_err(GitError::new)?;
        let mut path = prefix.to_vec();
        path.extend_from_slice(entry.name);
        let id = ObjectId::try_from(entry.oid).map_err(GitError::new)?;
        let mode = Mode::from_bits(u32::from(entry.mode))
            .ok_or_else(|| GitError::new(std::io::Error::other("invalid Git index mode")))?;
        if mode.is_sparse() {
            path.push(b'/');
        }
        children.push((path, id, mode));
        remaining = rest;
    }
    Ok(children)
}

fn index_paths_get(index: &State) -> Vec<u8> {
    let mut raw = Vec::new();
    for entry in index.entries() {
        raw.extend_from_slice(entry.path(index));
        raw.push(0);
    }
    raw
}

/// Filters NUL-framed paths by root-relative ignore bytes without interpreting document roles.
///
/// # Arguments
///
/// * `raw` — NUL-terminated repository paths, including tracked and deleted entries.
/// * `ignore_bytes` — root-relative Gitignore bytes; the parser skips invalid lines.
/// * `case` — repository case policy applied to pattern matching.
///
/// # Errors
/// Reports a pattern buffer that cannot be attached to the fresh in-memory search.
fn paths_filter_by_ignore_bytes(raw: &[u8], ignore_bytes: &[u8], case: Case) -> GitResult<Vec<u8>> {
    let search = search_get_by_ignore_bytes(ignore_bytes)?;
    let mut filtered = Vec::new();
    for path in raw.split(|byte| *byte == 0).filter(|path| !path.is_empty()) {
        if !path_is_excluded(&search, path, case) {
            filtered.extend_from_slice(path);
            filtered.push(0);
        }
    }
    Ok(filtered)
}

/// Returns an in-memory exclusion search holding the root-relative ignore bytes.
///
/// # Arguments
///
/// * `ignore_bytes` — root-relative Gitignore bytes; the parser skips invalid lines.
///
/// # Errors
/// Reports a buffer that cannot be attached to the fresh in-memory search.
fn search_get_by_ignore_bytes(ignore_bytes: &[u8]) -> GitResult<IgnoreSearch> {
    let mut search = IgnoreSearch::default();
    search
        .add_patterns_buffer(ignore_bytes, "ignore", None, Default::default())
        .map_err(GitError::new)?;
    Ok(search)
}

/// Returns whether a lexical ancestor or the leaf itself matches an excluding pattern.
///
/// # Arguments
///
/// * `search` — root-relative pattern set attached to this enumeration.
/// * `path` — repository-relative path bytes without a trailing separator.
/// * `case` — repository case policy applied to pattern matching.
fn path_is_excluded(search: &IgnoreSearch, path: &[u8], case: Case) -> bool {
    for (index, _) in path.iter().enumerate().filter(|(_, byte)| **byte == b'/') {
        if search
            .pattern_matching_relative_path(path[..index].as_bstr(), Some(true), case)
            .is_some_and(|matched| !matched.pattern.is_negative())
        {
            return true;
        }
    }
    search
        .pattern_matching_relative_path(path.as_bstr(), Some(false), case)
        .is_some_and(|matched| !matched.pattern.is_negative())
}

/// Maps a Git error from revision resolution or history traversal.
///
/// # Arguments
///
/// * `error` — Underlying Git failure retained for diagnostics.
///
/// # Returns
/// An internal command error with its cause.
fn map_git_error_to_revision_error<E: std::error::Error + Send + Sync + 'static>(
    error: E,
) -> CommandError {
    CommandError::new_with_cause(
        CommandErrorKind::InternalError,
        "Git revision data is unavailable or invalid",
        error,
    )
}

/// Maps an object reader failure encountered while resolving a revision.
///
/// # Arguments
///
/// * `error` — Snapshot failure with its existing classification and cause.
///
/// # Returns
/// A command error with the corresponding classification and retained cause.
fn map_snapshot_error_to_revision_error(error: SnapshotError) -> CommandError {
    let kind = match error.get_kind() {
        SnapshotErrorKind::NotFound => CommandErrorKind::NotFound,
        SnapshotErrorKind::InvalidRequest => CommandErrorKind::InvalidRequest,
        SnapshotErrorKind::InternalError => CommandErrorKind::InternalError,
    };
    CommandError::new_with_cause(kind, "Git revision object is missing or invalid", error)
}

#[cfg(test)]
#[path = "repository_test.rs"]
mod tests;
