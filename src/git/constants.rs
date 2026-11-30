// Git wire values shared by object parsing, writing, retention and discovery.
pub(super) const HASH_CHUNK_BYTES: usize = 64 * 1024;
pub(super) const BLOB_KIND: &str = "blob";
pub(super) const TREE_KIND: &str = "tree";

// Canonical modes accepted in a raw Git tree, including the execute bit for regular files.
pub(super) const REGULAR_FILE_MODE: u16 = 0o100644;
pub(super) const EXECUTABLE_FILE_MODE: u16 = 0o100755;
/// A directory entry that names another tree in the repository.
pub(super) const TREE_MODE: u16 = 0o040000;
/// A symbolic link entry whose blob contains the link destination.
pub(super) const SYMLINK_MODE: u16 = 0o120000;
/// A submodule entry that names a commit in another repository.
pub(super) const GITLINK_MODE: u16 = 0o160000;

pub(super) const OBJECT_INTEGRITY_MESSAGE: &str = "Git object integrity failed";

// Shared diagnostics for object identities that do not match the repository hash format.
pub(super) const FOREIGN_OID_FORMAT: &str = "OID does not match repository object format";
