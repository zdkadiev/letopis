//! Runs CLI requests using services from the composition root.

use crate::cli::{
    CommandResponse, IndexMode, IndexRequest, Request, ResponseResult, ResponseWriter,
    build_command_response, is_cancellation_handler_required, request_parse, response_write,
};
use crate::domain::RepoPath;
use crate::git::GitWriteCleanup;
use crate::process::{ProcessInput, SigintListener};
use crate::service::{
    BackgroundRunner, Checker, CommandError, CommandErrorKind, CommandResult, DiffRequest,
    DocumentError, DocumentErrorKind, ElementAddress, Initializer, Inspector, Refresher,
    SearchRequest, Searcher, ServiceError, ServiceErrorKind, SourceDiffer, TraversalRequest,
    Traverser,
};
use crate::{
    open_repository_with_cleanup, wire_background_runner, wire_checker_with_repository,
    wire_document_refresher_with_repository, wire_embedding_executor,
    wire_embedding_executor_at_root, wire_initializer, wire_inspector_with_repository,
    wire_searcher_with_repository, wire_source_differ_with_repository,
    wire_traverser_with_repository, with_configuration_service, with_status_service,
};
use std::{
    env,
    ffi::OsString,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

/// Shared cancellation state for one foreground invocation.
#[derive(Clone, Debug, Default)]
struct CommandCancellation {
    /// Git resources released after the cancellation response.
    cleanup: Arc<GitWriteCleanup>,
    is_cancelled: Arc<AtomicBool>,
}

impl CommandCancellation {
    fn cancel(&self, writer: &ResponseWriter, output: &mut dyn Write) {
        // Output can block while the current group finishes on the foreground thread.
        self.is_cancelled.store(true, Ordering::SeqCst);
        let _ = writer.response_write(output, Err(CommandError::CANCELLED));
        let _ = self.cleanup.shutdown();
    }
}

/// Runs one CLI request and writes one JSON envelope or plain help text.
/// The exact forms `--help`, `<command> --help` and `--version` are ordinary
/// requests that print plain text without reading `input` or touching any service.
/// Returns 0 only when success output is written in full, otherwise 1.
/// Check, diff, search, traverse and inspect refresh the corpus through their services.
/// Index provides incremental, verified and full publication. Index, check, search,
/// traverse and inspect may start a detached embedding drain after success.
///
/// # Arguments
///
/// * `args` — process arguments excluding the executable name.
/// * `input` — reader supplying the command request bytes.
/// * `output` — writer that receives the single response envelope.
///
/// # Returns
/// The process exit code of the executed request.
pub fn run_cli(
    args: impl IntoIterator<Item = OsString>,
    input: impl Read,
    output: impl Write,
) -> u8 {
    let args = args.into_iter().collect::<Vec<_>>();
    response_write(
        output,
        execute_request(&args, input, CommandCancellation::default()),
    )
}

/// Runs the executable entry path with `SIGINT` handling for foreground commands.
///
/// Registers one listener for the exact `search`, `traverse`, `inspect`, `check`, `diff`
/// and supported `index` argument forms before stdin or services are used. Other
/// commands keep their default signal behavior. Terminal stdin and a pipe that
/// sends no bytes within 250 ms are treated as empty requests. After the first
/// byte, non-terminal input is read to EOF. A handled `SIGINT` writes one
/// cancellation envelope through the shared response writer and exits 1.
///
/// # Returns
/// The process exit code of the executed request.
pub fn run_process_cli() -> u8 {
    let args = env::args_os().skip(1).collect::<Vec<_>>();
    let mut output = io::stdout();
    let input = ProcessInput::new(io::stdin());
    run_process_cli_with(
        &args,
        input,
        &mut output,
        SigintListener::signal_listener_install,
    )
}

/// Runs one command with the supplied signal listener installer.
///
/// Registers cancellation for supported commands before reading the request body and uses one
/// response writer for normal completion and cancellation.
///
/// # Arguments
///
/// * `args` — command-line arguments excluding the executable name.
/// * `input` — reader supplying the request body.
/// * `output` — writer for the normal response or an installation failure.
/// * `install` — function that registers the cancellation callback and returns its listener.
///
/// # Returns
/// The command exit code, or `1` when listener installation or response writing fails.
fn run_process_cli_with<F>(
    args: &[OsString],
    input: impl Read,
    output: &mut dyn Write,
    install: F,
) -> u8
where
    F: FnOnce(Box<dyn FnOnce() + Send>) -> io::Result<SigintListener>,
{
    let writer = Arc::new(ResponseWriter::default());
    let cancellation = CommandCancellation::default();
    let Ok(listener) = install_foreground_listener(args, &writer, cancellation.clone(), install)
    else {
        let error = CommandError::new(
            CommandErrorKind::InternalError,
            "cannot install command cancellation",
        );
        return writer.response_write(output, Err(error));
    };
    let exit = writer.response_write(output, execute_request(args, input, cancellation));
    drop(listener);
    exit
}

/// Installs a signal listener for commands that support cancellation. Its callback marks the
/// command cancelled before writing the response and then releases Git write resources.
///
/// # Arguments
///
/// * `args` — command-line arguments excluding the executable name.
/// * `writer` — shared writer that admits only one response.
/// * `cancellation` — state shared with the foreground command.
/// * `install` — function that registers the supplied callback.
///
/// # Returns
/// The installed listener, or `None` when the command uses its default signal handling.
///
/// # Errors
/// Reports failure to register or start the signal listener.
fn install_foreground_listener<F>(
    args: &[OsString],
    writer: &Arc<ResponseWriter>,
    cancellation: CommandCancellation,
    install: F,
) -> io::Result<Option<SigintListener>>
where
    F: FnOnce(Box<dyn FnOnce() + Send>) -> io::Result<SigintListener>,
{
    if !is_cancellation_handler_required(args) {
        return Ok(None);
    }
    let writer = Arc::clone(writer);
    let on_interrupt = Box::new(move || cancellation.cancel(&writer, &mut io::stdout()));
    install(on_interrupt).map(Some)
}

/// Parses and dispatches one command-line request.
///
/// # Arguments
///
/// * `args` — command-line arguments excluding the executable name.
/// * `input` — reader supplying the request body when required.
/// * `cancellation` — state shared with the signal listener.
///
/// # Returns
/// The typed command response.
///
/// # Errors
/// Reports invalid arguments or input and failures returned by the command.
fn execute_request(
    args: &[OsString],
    input: impl Read,
    cancellation: CommandCancellation,
) -> CommandResult<CommandResponse> {
    request_parse(args, input).and_then(|request| run_request(request, cancellation))
}

/// Dispatches a parsed request to its command handler. Help and version can succeed even when
/// locating the current directory or executable fails.
///
/// # Arguments
///
/// * `request` — parsed command and its arguments.
/// * `cancellation` — state shared with the signal listener.
///
/// # Returns
/// The typed command response.
///
/// # Errors
/// Reports required environment information that could not be found and failures returned by
/// the handler.
fn run_request(
    request: Request,
    cancellation: CommandCancellation,
) -> CommandResult<CommandResponse> {
    // A failed lookup only fails the commands that need the environment, so help works anywhere.
    let environment = locate_environment();
    match request {
        Request::Help(text) => Ok(CommandResponse::new(ResponseResult::Help(text))),
        Request::Init => environment.and_then(|(directory, _)| run_init(&directory)),
        Request::Status => environment.and_then(|(directory, _)| run_status(&directory)),
        Request::Config => environment.and_then(|(directory, _)| run_config(&directory)),
        Request::Index(request) => environment.and_then(|(directory, executable)| {
            run_index(&request, &directory, &executable, cancellation.cleanup)
        }),
        Request::Diff(request) => environment
            .and_then(|(directory, _)| run_diff(&request, &directory, cancellation.cleanup)),
        Request::Check(paths) => environment.and_then(|(directory, executable)| {
            run_check(&paths, &directory, &executable, cancellation.cleanup)
        }),
        Request::Drain => {
            environment.and_then(|(directory, executable)| run_drain(&directory, &executable))
        }
        Request::Search(request) => environment.and_then(|(directory, executable)| {
            run_search(&request, &directory, &executable, cancellation)
        }),
        Request::Traverse(request) => environment.and_then(|(directory, executable)| {
            run_traverse(&request, &directory, &executable, cancellation.cleanup)
        }),
        Request::Inspect(ids) => environment.and_then(|(directory, executable)| {
            run_inspect(&ids, &directory, &executable, cancellation.cleanup)
        }),
    }
}

/// Initializes Letopis in the enclosing Git worktree. Existing valid state is preserved.
///
/// # Arguments
///
/// * `directory` — invocation directory from which Git worktree discovery starts.
///
/// # Returns
/// The initialization acknowledgment.
///
/// # Errors
/// Reports repository discovery, service setup or initialization failures.
fn run_init(directory: &Path) -> CommandResult<CommandResponse> {
    wire_initializer(directory)?.initialize()?;
    Ok(CommandResponse::new(ResponseResult::Initialized))
}

/// Publishes the corpus using the requested index mode. After publication it checks whether to
/// start a detached embedding drain.
///
/// # Arguments
///
/// * `request` — index mode and selected owner paths.
/// * `directory` — invocation directory from which Git worktree discovery starts.
/// * `executable` — Letopis executable used for a detached drain.
/// * `cleanup` — owner of Git write resources shared with cancellation.
///
/// # Returns
/// The publication outcome and any nonfatal background warning.
///
/// # Errors
/// Reports setup, corpus publication or embedding readiness failures.
fn run_index(
    request: &IndexRequest,
    directory: &Path,
    executable: &Path,
    cleanup: Arc<GitWriteCleanup>,
) -> CommandResult<CommandResponse> {
    let git = open_repository_with_cleanup(directory, cleanup)?;
    let root = git.worktree_root_get().to_path_buf();
    let mut embedding_executor = wire_embedding_executor_at_root(&root)?;
    let mut background_runner =
        wire_background_runner(&root, executable, Some(&mut embedding_executor))?;
    let mut document_refresher = wire_document_refresher_with_repository(git)
        .map_err(|cause| ServiceError::new_with_cause(ServiceErrorKind::Reindex, cause))?;
    let refresh_outcome = match request.mode {
        IndexMode::Incremental => document_refresher.refresh(&request.paths),
        IndexMode::Verified => document_refresher.refresh_verified(&request.paths),
        IndexMode::Full => document_refresher.reindex(&request.paths),
    }
    .map_err(map_document_error_to_command_error)?;
    let background_warning = background_runner.start_if_needed()?;
    Ok(build_command_response(
        ResponseResult::Index(refresh_outcome),
        background_warning,
    ))
}

/// Reads the latest published status without refreshing the corpus or starting background work.
///
/// # Arguments
///
/// * `directory` — invocation directory from which Git worktree discovery starts.
///
/// # Returns
/// The status report.
///
/// # Errors
/// Reports repository discovery, status setup or observation failures.
fn run_status(directory: &Path) -> CommandResult<CommandResponse> {
    let report = with_status_service(directory, |status| status.get_status())?;
    Ok(CommandResponse::new(ResponseResult::Status(report)))
}

/// Reads the current configuration without creating files or starting background work.
///
/// # Arguments
///
/// * `directory` — invocation directory from which Git worktree discovery starts.
///
/// # Returns
/// The effective configuration, or an empty result when the configuration file is absent.
///
/// # Errors
/// Reports repository discovery, configuration setup, read or validation failures.
fn run_config(directory: &Path) -> CommandResult<CommandResponse> {
    let config = with_configuration_service(directory, |configuration| configuration.get_config())?;
    Ok(CommandResponse::new(ResponseResult::Config(config)))
}

/// Gets the current directory and executable path for command handlers.
///
/// # Returns
/// The invocation directory followed by the executable path.
///
/// # Errors
/// Reports an internal command error if either path cannot be obtained.
fn locate_environment() -> CommandResult<(PathBuf, PathBuf)> {
    let directory = env::current_dir().map_err(|cause| {
        CommandError::new_with_cause(
            CommandErrorKind::InternalError,
            "cannot locate command directory",
            cause,
        )
    })?;
    let executable = env::current_exe().map_err(|cause| {
        CommandError::new_with_cause(
            CommandErrorKind::InternalError,
            "cannot locate command executable",
            cause,
        )
    })?;
    Ok((directory, executable))
}

/// Executes the embedding drain in the current process and waits for it to finish.
///
/// # Arguments
///
/// * `root` — invocation directory from which the executor discovers the Git worktree.
/// * `executable` — Letopis executable path supplied when constructing the runner.
///
/// # Returns
/// The drain acknowledgment.
///
/// # Errors
/// Reports executor setup or drain failures.
fn run_drain(root: &Path, executable: &Path) -> CommandResult<CommandResponse> {
    let mut embedding_executor = wire_embedding_executor(root)?;
    let mut background_runner =
        wire_background_runner(root, executable, Some(&mut embedding_executor))?;
    background_runner.drain()?;
    Ok(CommandResponse::new(ResponseResult::Drained))
}

/// Refreshes the corpus and compares its source bindings across the requested versions. Queued
/// embeddings are left for a separate drain.
///
/// # Arguments
///
/// * `request` — source and owner filters and optional commit boundaries.
/// * `directory` — invocation directory from which Git worktree discovery starts.
/// * `cleanup` — owner of Git write resources shared with cancellation.
///
/// # Returns
/// Confirmed changes and findings for source bindings that could not be compared.
///
/// # Errors
/// Reports invalid filters or boundaries, unknown references and failures setting up or running
/// the comparison.
fn run_diff(
    request: &DiffRequest,
    directory: &Path,
    cleanup: Arc<GitWriteCleanup>,
) -> CommandResult<CommandResponse> {
    let git = open_repository_with_cleanup(directory, cleanup)?;
    let diff_report = wire_source_differ_with_repository(git)?.diff(request)?;
    Ok(CommandResponse::new(ResponseResult::Diff(diff_report)))
}

/// Validates the current corpus and filters the findings by owner path. After validation it
/// checks whether to start a detached embedding drain.
///
/// # Arguments
///
/// * `paths` — exact owner paths to report, with an empty list selecting the whole corpus.
/// * `directory` — invocation directory from which Git worktree discovery starts.
/// * `executable` — Letopis executable used for a detached drain.
/// * `cleanup` — owner of Git write resources shared with cancellation.
///
/// # Returns
/// The validation report and any nonfatal background warning.
///
/// # Errors
/// Reports setup, validation execution or embedding readiness failures.
fn run_check(
    paths: &[RepoPath],
    directory: &Path,
    executable: &Path,
    cleanup: Arc<GitWriteCleanup>,
) -> CommandResult<CommandResponse> {
    let git = open_repository_with_cleanup(directory, cleanup)?;
    let root = git.worktree_root_get().to_path_buf();
    let mut embedding_executor = wire_embedding_executor_at_root(&root)?;
    let mut background_runner =
        wire_background_runner(&root, executable, Some(&mut embedding_executor))?;
    let mut checker = wire_checker_with_repository(git)?;
    let check_report = checker.check(paths)?;
    let background_warning = background_runner.start_if_needed()?;
    Ok(build_command_response(
        ResponseResult::Check(check_report),
        background_warning,
    ))
}

/// Searches the refreshed corpus. After the search it checks whether to start a detached
/// embedding drain.
///
/// # Arguments
///
/// * `request` — independent queries, final result limit and filters.
/// * `directory` — invocation directory from which Git worktree discovery starts.
/// * `executable` — Letopis executable used for a detached drain.
/// * `cancellation` — state shared with the signal listener.
///
/// # Returns
/// The matching links and any nonfatal background warning.
///
/// # Errors
/// Reports cancellation or setup, search or embedding readiness failures.
fn run_search(
    request: &SearchRequest,
    directory: &Path,
    executable: &Path,
    cancellation: CommandCancellation,
) -> CommandResult<CommandResponse> {
    let git = open_repository_with_cleanup(directory, cancellation.cleanup)?;
    let root = git.worktree_root_get().to_path_buf();
    let mut embedding_executor = wire_embedding_executor_at_root(&root)?;
    let mut background_runner =
        wire_background_runner(&root, executable, Some(&mut embedding_executor))?;
    let mut searcher = wire_searcher_with_repository(git, Arc::clone(&cancellation.is_cancelled))?;
    let links = searcher.search(request)?;
    if cancellation.is_cancelled.load(Ordering::SeqCst) {
        return Err(CommandError::CANCELLED);
    }
    let background_warning = background_runner.start_if_needed()?;
    Ok(build_command_response(
        ResponseResult::Search(links),
        background_warning,
    ))
}

/// Traverses the refreshed knowledge graph. After traversal it checks whether to start a
/// detached embedding drain.
///
/// # Arguments
///
/// * `request` — starting elements, traversal selection and result bounds.
/// * `directory` — invocation directory from which Git worktree discovery starts.
/// * `executable` — Letopis executable used for a detached drain.
/// * `cleanup` — owner of Git write resources shared with cancellation.
///
/// # Returns
/// The selected elements and links and any nonfatal background warning.
///
/// # Errors
/// Reports setup, traversal or embedding readiness failures.
fn run_traverse(
    request: &TraversalRequest,
    directory: &Path,
    executable: &Path,
    cleanup: Arc<GitWriteCleanup>,
) -> CommandResult<CommandResponse> {
    let git = open_repository_with_cleanup(directory, cleanup)?;
    let root = git.worktree_root_get().to_path_buf();
    let mut embedding_executor = wire_embedding_executor_at_root(&root)?;
    let mut background_runner =
        wire_background_runner(&root, executable, Some(&mut embedding_executor))?;
    let mut traverser = wire_traverser_with_repository(git)?;
    let traversal = traverser.traverse(request)?;
    let background_warning = background_runner.start_if_needed()?;
    Ok(build_command_response(
        ResponseResult::Traverse(traversal),
        background_warning,
    ))
}

/// Inspects the requested elements in one retained Git tree. After inspection it checks whether
/// to start a detached embedding drain.
///
/// # Arguments
///
/// * `ids` — element addresses to inspect in the same snapshot.
/// * `directory` — invocation directory from which Git worktree discovery starts.
/// * `executable` — Letopis executable used for a detached drain.
/// * `cleanup` — owner of Git write resources shared with cancellation.
///
/// # Returns
/// The element metadata and any nonfatal background warning.
///
/// # Errors
/// Reports setup, inspection or embedding readiness failures.
fn run_inspect(
    ids: &[ElementAddress],
    directory: &Path,
    executable: &Path,
    cleanup: Arc<GitWriteCleanup>,
) -> CommandResult<CommandResponse> {
    let git = open_repository_with_cleanup(directory, cleanup)?;
    let root = git.worktree_root_get().to_path_buf();
    let mut embedding_executor = wire_embedding_executor_at_root(&root)?;
    let mut background_runner =
        wire_background_runner(&root, executable, Some(&mut embedding_executor))?;
    let mut inspector = wire_inspector_with_repository(git)?;
    let inspection = inspector.inspect(ids)?;
    let background_warning = background_runner.start_if_needed()?;
    Ok(build_command_response(
        ResponseResult::Inspect(inspection),
        background_warning,
    ))
}

/// Converts a publication failure to a command error with a fixed message and a private cause.
///
/// # Arguments
///
/// * `cause` — document error whose classification determines the command error code.
fn map_document_error_to_command_error(cause: DocumentError) -> CommandError {
    let kind = match cause.get_kind() {
        DocumentErrorKind::InvalidRequest => CommandErrorKind::InvalidRequest,
        DocumentErrorKind::InternalError => CommandErrorKind::InternalError,
    };
    CommandError::new_with_cause(kind, "cannot rebuild corpus index", cause)
}

#[cfg(test)]
pub(crate) use tests::install_cleanup_test_listener;

#[cfg(test)]
#[path = "commands_test.rs"]
mod tests;
