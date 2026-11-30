//! Validated knowledge identities and graph values, independent of adapters.
mod graph;
mod identity;
mod sha256;
mod source;
mod validation;
mod value;
pub use graph::{
    Edge, EdgeTarget, EdgeType, Element, ElementKind, ElementMetadata, Graph, derive_element_kind,
};
pub use identity::{Anchor, KnowledgeId, RepoPath};
pub use sha256::Sha256;
/// Source addresses and conversion from line ranges to byte ranges.
pub use source::{
    LocalSource, SourceChange, SourceDiff, SourceHunk, SourceUri, map_line_ranges_to_byte_ranges,
};
pub(crate) use validation::GraphValidation;
/// Deterministic findings derived from the current knowledge graph.
pub use validation::{GraphProblem, find_graph_problems};
pub use value::{BlobOid, ByteSpan, CommitOid, LineRange, TreeOid, ValueError};
pub(crate) use value::{SHA1_OID_HEX_LEN, SHA256_OID_HEX_LEN};

/// Shared domain spelling for system relations; kept out of the public API.
pub(crate) use graph::{EXTERNAL_EDGE_TYPE, INCLUDES_EDGE_TYPE};
