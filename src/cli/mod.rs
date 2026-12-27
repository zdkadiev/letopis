//! Strict CLI transport; application semantics stay behind service traits.

/// Optional spelling retained for explicit embedding invocations.
const EMBED_DRAIN_FLAG: &str = "--drain";

/// `index` mode flag that audits source snapshot closures.
const INDEX_VERIFY_FLAG: &str = "--verify";

/// `index` mode flag that forces a full reparse and closure audit.
const INDEX_FULL_FLAG: &str = "--full";

mod help;
mod input;
mod output;
mod response;

pub(crate) use input::{
    IndexMode, IndexRequest, Request, is_cancellation_handler_required, request_parse,
};
pub(crate) use output::response_write;
/// Owns response serialization and write/flush arbitration for one process.
pub(crate) use response::{CommandResponse, ResponseResult, ResponseWriter};

#[cfg(test)]
#[path = "cli_test.rs"]
mod tests;
