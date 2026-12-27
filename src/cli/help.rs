//! Plain-text `--help` and `--version`, recognised before any input is read.
use super::{EMBED_DRAIN_FLAG, INDEX_FULL_FLAG, INDEX_VERIFY_FLAG};
use std::ffi::OsString;

const HELP_FLAG: &str = "--help";
const VERSION_FLAG: &str = "--version";

/// Public commands in display order.
pub(super) const COMMANDS: [CommandHelp; 10] = [
    CommandHelp {
        name: "init",
        summary: "initialize service state in this repository",
        flags: &[],
        details: INIT_DETAILS,
        example: "{}",
    },
    CommandHelp {
        name: "check",
        summary: "validate the Markdown corpus",
        flags: &[],
        details: CHECK_DETAILS,
        example: "{}",
    },
    CommandHelp {
        name: "diff",
        summary: "show source changes affecting current knowledge",
        flags: &[],
        details: DIFF_DETAILS,
        example: r#"{"source_paths":["src/index.rs"],"from":"HEAD"}"#,
    },
    CommandHelp {
        name: "inspect",
        summary: "read current metadata of elements",
        flags: &[],
        details: INSPECT_DETAILS,
        example: r#"{"element_ids":["knowledge/decisions.md#cache"]}"#,
    },
    CommandHelp {
        name: "search",
        summary: "search knowledge, returning links without text",
        flags: &[],
        details: SEARCH_DETAILS,
        example: r#"{"queries":["retry policy","PublishEvent"],"limit":10}"#,
    },
    CommandHelp {
        name: "traverse",
        summary: "walk relations and containment from elements",
        flags: &[],
        details: TRAVERSE_DETAILS,
        example: r#"{"element_ids":["knowledge/decisions.md#cache"],"mode":"both","direction":"both","depth":2,"limit":20,"edge_limit":40}"#,
    },
    CommandHelp {
        name: "index",
        summary: "publish current Markdown into the index",
        flags: &[
            CommandFlag {
                name: INDEX_VERIFY_FLAG,
                details: &[
                    "audit complete source snapshot closures without",
                    "reparsing unchanged files",
                ],
            },
            CommandFlag {
                name: INDEX_FULL_FLAG,
                details: &[
                    "force a costly reparse and publication, including",
                    "unchanged files; includes verification",
                ],
            },
        ],
        details: INDEX_DETAILS,
        example: "{}",
    },
    CommandHelp {
        name: "embed",
        summary: "compute missing document vectors from the published index",
        flags: &[CommandFlag {
            name: EMBED_DRAIN_FLAG,
            details: &["equivalent to running embed without flags"],
        }],
        details: EMBED_DETAILS,
        example: "{}",
    },
    CommandHelp {
        name: "status",
        summary: "show the current index state",
        flags: &[],
        details: STATUS_DETAILS,
        example: "{}",
    },
    CommandHelp {
        name: "config",
        summary: "show the current embedding configuration",
        flags: &[],
        details: CONFIG_DETAILS,
        example: "{}",
    },
];

const INIT_DETAILS: &str = r#"Input (JSON object): {} (no fields)

Result: {}
  Creates the private service directory, cache and vector database schemas,
  and .letopis/config.json when absent. Requires an initialized non-bare Git
  work tree. Repeating it preserves an existing valid configuration and data.
"#;

const CHECK_DETAILS: &str = r#"Input (JSON object):
  paths  array of repo-relative paths; optional, default is the whole corpus

Result:
  {"problems": [{"code", "message", "details"}]}
  Reports up to 100 current findings. An empty array means no findings.
  Changed source bytes produce one source_changed finding per knowledge
  element with all changed addresses in details.targets. A symlink or directory
  at a bound source path produces details.reason not_regular_file.
  For every request, check refreshes the index cache for the whole corpus.
  Run letopis embed separately to compute missing document vectors.
  Nonempty paths filter findings by owner file and skip the full snapshot
  audit. Empty or omitted paths audit complete source snapshots.
  A report with findings still exits 0. Command failure exits 1.
"#;

const DIFF_DETAILS: &str = r#"Input (JSON object):
  source_paths, element_ids  optional arrays; empty or omitted selects all
  from, to                  optional full commit OID, HEAD or full refs/... name
  to requires from. The two filters intersect when both are supplied.
  With both revisions, from must be a strict ancestor of to. With from alone,
  compare HEAD or one of its ancestors to working files. With neither, compare
  each knowledge element's source_snapshot to the working tree.

Result:
  {"comparison":{"from","to"},"elements":[{"element_id","path","lines",
   "source_snapshot","sources":[{"address","before","after","hunks",
   "hunks_omitted"?}]}],
   "problems":[]}
  Hunks contain old_line_num, new_line_num, old_lines and new_lines. Whole-file
  bindings match changed bytes. Line bindings match edits inside the range.
  Binary changes return hunks:[] and hunks_omitted:"binary".
  before and after contain state and, when available, a SHA-256 hash.
  Unavailable bindings produce findings (exit 0).
  diff refreshes the index. Run letopis embed separately for document vectors.
  A command failure returns one error (exit 1).
"#;

const INSPECT_DETAILS: &str = r#"Input (JSON object):
  element_ids  required, non-empty array of element addresses:
               path.md, path.md#anchor, src/file.rs, src/file.rs#L2-L4,
               or an http(s) URL

Result:
  {"snapshot": "<git tree oid>",
   "elements": {"<id>": {"path", "lines"?, "hash": <sha256 hex or null>}}}
  Metadata only, never file text. An unknown id rejects the whole batch.
  inspect refreshes the index and retains a Git snapshot.
  Run letopis embed separately for document vectors.
"#;

const SEARCH_DETAILS: &str = r#"Input (JSON object):
  queries  required non-empty array of nonblank strings
  limit    optional integer >= 1; default 100, values above 100 use 100
  filters  optional object:
    needs_recheck     true: only results with flags; false: only without
    sources           array of source URIs: path, path#Lstart-Lend or
                      an http(s) URL
    source_revisions  array of full Git tree OIDs

  Use queries even for one string. The old query field is invalid.
  search refreshes the index and may send query strings to the configured
  provider. Only letopis embed sends document text for embedding.
  Model changes may reset cached vectors. Check letopis status for failures.
  Each distinct string contributes once. Strings without letters or numbers
  are skipped. A model failure drops only that string's semantic matches.
  Filters apply before ranking. One limit covers all results without quotas.

Result: array of links
  {"element_id", "path", "lines", "revision", "flags"}
  flags: stale, source_changed, source_not_found
  Read the returned paths and line ranges for evidence.
  Metadata only, never file text. An empty result is not proof of absence.
"#;

const TRAVERSE_DETAILS: &str = r#"Input (JSON object):
  element_ids  required, non-empty array of element addresses
  mode         required: "relations", "containment" or "both"
  direction    required: "outgoing", "incoming" or "both"
  depth        required integer >= 0 (0 returns nothing)
  limit        required integer >= 1, maximum elements returned
  edge_types   optional array of edge type names, [a-z][a-z0-9_]*; built-in
               types are "includes" and "external"
  edge_limit   optional integer >= 1; edges are returned only when it is set

Result:
  {"elements": [link], "edges"?: [{"source", "target", "type"}]}
  link: {"element_id", "path", "lines"?, "revision", "flags"}
  The starting ids are excluded from the result.
  traverse refreshes the index and checks the model configuration.
  Model changes may reset cached vectors. Run letopis embed separately.
"#;

const INDEX_DETAILS: &str = r#"Input (JSON object):
  paths  optional array of repository-relative file or directory paths;
         omitted or empty selects the entire corpus. Example:
         {"paths":["letopis/architecture","letopis/development"]}

Result:
  {"revision", "published", "files_updated", "files_removed",
   "invalid_files_updated"}
  Default mode publishes changed files incrementally and retains source roots.
  A scoped run leaves outside file projections and removals untouched; source
  closure auditing remains global. Use check for findings: check paths filter
  findings only and never scope its refresh.
  Run letopis embed separately to compute missing document vectors.
"#;

const EMBED_DETAILS: &str = r#"Input (JSON object): {} (no fields)

Result: {}
  Sends eligible document text to the configured provider and stores vectors.
  Uses the published index and does not refresh it. Run letopis index first
  to include recent edits. The command waits for its own work to finish.
  If embeddings are disabled, no work is eligible or another worker holds
  embed.lock, the command succeeds without processing documents.
  Each run covers the whole published index, even after a scoped index.
  Check letopis status for pending work and provider failures.
"#;

const STATUS_DETAILS: &str = r#"Input (JSON object): {} (no fields)

Result:
  {"revision": <integer or null>, "embedding_backlog", "embedding_failed",
   "locks": [{"name": "index" or "embed", "pid"}], "problems": [...]}
  Read-only: does not refresh or rebuild the index. Checks current source
  files using the last published bindings.
  Reports up to 100 current problems, or an empty array when there are none.
  Changed source bytes produce one source_changed finding per knowledge
  element with all changed addresses in details.targets. A symlink or directory
  at a bound source path produces details.reason not_regular_file.
"#;

const CONFIG_DETAILS: &str = r#"Input (JSON object): {} (no fields)

Result: {"embedding_model": {"enabled", "provider", "model",
                             "parameters", "max_retries"},
         "discovery": {"respect_gitignore"}}, or null.
  Reads .letopis/config.json without changing it. The old flat format must be
  migrated manually under embedding_model. Disabled settings are still
  validated locally. Discovery defaults to respect_gitignore:true; false also
  admits untracked paths hidden by standard Git ignores. .letopis/ignore applies
  root-relative Gitignore patterns to tracked and untracked candidates.
  Edit the files directly; there is no setter command.
"#;

const CONTRACT: &str = r#"
Document vectors:
  Only letopis embed computes missing document vectors. No command starts a
  background worker automatically. Run letopis index before letopis embed
  to include current Markdown changes.

Input and output:
  Input is one JSON object on stdin. A terminal means {}.
  A pipe that sends no data within 250 ms also means {}.
  Once data arrives, the command reads through EOF; empty input means {}.
  To supply fields, pipe a JSON object into the command.
  Unknown fields are rejected. Run inside a Git repository.
  Output is one JSON line on stdout:
    {"ok":true,"result":...}   (may also carry a "warnings" array)
    {"ok":false,"error":{"code":"...","message":"...","details":{}}}
  The exit code is 0 when ok is true and 1 otherwise.
  Error codes: invalid_request, not_found, validation_failed,
  embedding_failed, internal_error, cancelled.

Examples:
  printf '%s\n' '{"queries":["retry"]}' | letopis search
  printf '%s\n' '{}' | letopis check
  letopis traverse --help
"#;

/// One optional argv flag shown in a command's help.
#[derive(Debug)]
pub(super) struct CommandFlag {
    pub(super) name: &'static str,
    pub(super) details: &'static [&'static str],
}

/// Help for one public command. `flags` are optional argv flags shown in its
/// usage line; `example` is the bare JSON request body.
#[derive(Debug)]
pub(super) struct CommandHelp {
    pub(super) name: &'static str,
    pub(super) summary: &'static str,
    pub(super) flags: &'static [CommandFlag],
    pub(super) details: &'static str,
    pub(super) example: &'static str,
}

/// Returns the plain-text help or version for the exact `--help`, `--version`
/// and `<command> --help` arguments.
///
/// Only these exact forms match; every other invocation, including non-UTF-8
/// arguments, returns `None` and keeps its existing request handling. Reads no
/// input and touches no repository or service.
///
/// # Arguments
///
/// * `args` — the full argv slice; only the exact `--help`, `--version` and
///   `<command> --help` forms are recognized.
pub(crate) fn help_get_by_args(args: &[OsString]) -> Option<String> {
    let args = args
        .iter()
        .map(|arg| arg.to_str())
        .collect::<Option<Vec<_>>>()?;
    match args.as_slice() {
        [VERSION_FLAG] => Some(version_format()),
        [HELP_FLAG] => Some(general_help_format()),
        [name, HELP_FLAG] => COMMANDS
            .iter()
            .find(|command| command.name == *name)
            .map(command_help_format),
        _ => None,
    }
}

fn version_format() -> String {
    format!("{} {}\n", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"))
}

fn general_help_format() -> String {
    let commands = COMMANDS
        .iter()
        .map(|command| format!("  {:<9}{}\n", command.name, command.summary))
        .collect::<String>();
    format!(
        "Usage:\n  letopis <command> < request.json\n  letopis <command> {HELP_FLAG}\n  letopis \
         {VERSION_FLAG}\n\nCommands:\n{commands}{CONTRACT}"
    )
}

fn command_help_format(command: &CommandHelp) -> String {
    let CommandHelp {
        name,
        summary,
        flags,
        details,
        example,
    } = command;
    let flags_usage = flags
        .iter()
        .map(|flag| format!(" [{}]", flag.name))
        .collect::<String>();
    let flags_details = command_flags_format(flags);
    format!(
        "Usage: letopis {name}{flags_usage} < request.json\n\n{summary}\n\n{flags_details}{details}\nExample:\n  \
         printf '%s\\n' '{example}' | letopis {name}\n"
    )
}

fn command_flags_format(flags: &[CommandFlag]) -> String {
    if flags.is_empty() {
        return String::new();
    }
    let mut text = String::from("Flags (argv, in any order, each at most once):\n");
    for flag in flags {
        let Some(first) = flag.details.first() else {
            continue;
        };
        text.push_str(&format!("  {:<8}  {first}\n", flag.name));
        for line in &flag.details[1..] {
            text.push_str(&format!("            {line}\n"));
        }
    }
    text.push('\n');
    text
}
