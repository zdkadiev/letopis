use super::run_process_cli_with;
use std::{
    ffi::OsString,
    io,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

const INTERNAL_ERROR_ENVELOPE: &[u8] =
    b"{\"ok\":false,\"error\":{\"code\":\"internal_error\",\"message\":\"cannot install command cancellation\",\"details\":{}}}\n";
const INVALID_INPUT_ENVELOPE: &[u8] =
    b"{\"ok\":false,\"error\":{\"code\":\"invalid_request\",\"message\":\"invalid command input\",\"details\":{}}}\n";

#[test]
fn listener_installation_failure_returns_one_safe_internal_error() {
    // Given: a request body that must never be read.
    let mut output = Vec::new();
    // When: the signal listener installer fails before the request can be read.
    let exit = run_process_cli_with(&[OsString::from("check")], PanicOnRead, &mut output, |_| {
        Err(io::Error::other("SECRET_SIGNAL_FAILURE"))
    });
    // Then: the process reports one internal error and omits the private cause.
    assert_eq!(exit, 1);
    assert_eq!(output, INTERNAL_ERROR_ENVELOPE);
    assert!(!String::from_utf8_lossy(&output).contains("SECRET_SIGNAL_FAILURE"));
}

#[test]
fn status_config_and_drain_skip_cancellation_registration() {
    for args in [vec!["status"], vec!["config"], vec!["embed", "--drain"]] {
        // Given: a command that uses default signal handling and an installer that counts calls.
        let installs = Arc::new(AtomicUsize::new(0));
        let mut output = Vec::new();
        let installer = {
            let installs = Arc::clone(&installs);
            move |_listener| {
                installs.fetch_add(1, Ordering::SeqCst);
                Err(io::Error::other("must not install"))
            }
        };
        // When: the command receives an invalid request body.
        let parsed_args = args.iter().map(OsString::from).collect::<Vec<_>>();
        let exit = run_process_cli_with(&parsed_args, &b"null"[..], &mut output, installer);
        // Then: input is rejected without registering a cancellation listener.
        assert_eq!(exit, 1);
        assert_eq!(installs.load(Ordering::SeqCst), 0);
        assert_eq!(output, INVALID_INPUT_ENVELOPE);
    }
}

mod construction_tests {
    use super::super::{
        run_check, run_config, run_diff, run_drain, run_index, run_init, run_inspect, run_search,
        run_status, run_traverse,
    };
    use crate::{
        cli::{Request, request_parse},
        git::{GitRepository, GitWriteCleanup},
        process_test_support::{ObjectFormat, TempRepo},
    };
    use std::{ffi::OsString, fs, path::Path, sync::Arc};

    #[test]
    fn repository_open_check() {
        // Given: an initialized repository with one knowledge file and disabled embeddings.
        let repo = create_repository();
        let before = GitRepository::repository_get_open_count();
        // When: a command executes from a subdirectory.
        run_command("check", r#"{}"#, repo.get_subdir());
        // Then: all collaborators share exactly one library discovery.
        assert_eq!(GitRepository::repository_get_open_count() - before, 1);
        // When: an independent invocation executes the same command.
        run_command("check", r#"{}"#, repo.get_subdir());
        // Then: the new command opens fresh state instead of sharing a global cache.
        assert_eq!(GitRepository::repository_get_open_count() - before, 2);
    }

    #[test]
    fn repository_open_search() {
        // Given: an initialized repository with one knowledge file and disabled embeddings.
        let repo = create_repository();
        let before = GitRepository::repository_get_open_count();
        // When: a command executes from a subdirectory.
        run_command(
            "search",
            r#"{"queries":["fixture"],"limit":10}"#,
            repo.get_subdir(),
        );
        // Then: all collaborators share exactly one library discovery.
        assert_eq!(GitRepository::repository_get_open_count() - before, 1);
        // When: an independent invocation executes the same command.
        run_command(
            "search",
            r#"{"queries":["fixture"],"limit":10}"#,
            repo.get_subdir(),
        );
        // Then: the new command opens fresh state instead of sharing a global cache.
        assert_eq!(GitRepository::repository_get_open_count() - before, 2);
    }

    #[test]
    fn repository_open_inspect() {
        // Given: an initialized repository with one knowledge file and disabled embeddings.
        let repo = create_repository();
        let before = GitRepository::repository_get_open_count();
        // When: a command executes from a subdirectory.
        run_command(
            "inspect",
            r#"{"element_ids":["knowledge.md"]}"#,
            repo.get_subdir(),
        );
        // Then: all collaborators share exactly one library discovery.
        assert_eq!(GitRepository::repository_get_open_count() - before, 1);
        // When: an independent invocation executes the same command.
        run_command(
            "inspect",
            r#"{"element_ids":["knowledge.md"]}"#,
            repo.get_subdir(),
        );
        // Then: the new command opens fresh state instead of sharing a global cache.
        assert_eq!(GitRepository::repository_get_open_count() - before, 2);
    }

    #[test]
    fn repository_open_traverse() {
        // Given: an initialized repository with one knowledge file and disabled embeddings.
        let repo = create_repository();
        let before = GitRepository::repository_get_open_count();
        // When: a command executes from a subdirectory.
        run_command(
            "traverse",
            r#"{"element_ids":["knowledge.md"],"mode":"both","direction":"both","depth":1,"limit":10}"#,
            repo.get_subdir(),
        );
        // Then: all collaborators share exactly one library discovery.
        assert_eq!(GitRepository::repository_get_open_count() - before, 1);
        // When: an independent invocation executes the same command.
        run_command(
            "traverse",
            r#"{"element_ids":["knowledge.md"],"mode":"both","direction":"both","depth":1,"limit":10}"#,
            repo.get_subdir(),
        );
        // Then: the new command opens fresh state instead of sharing a global cache.
        assert_eq!(GitRepository::repository_get_open_count() - before, 2);
    }

    #[test]
    fn repository_open_index_full() {
        // Given: an initialized repository with one knowledge file and disabled embeddings.
        let repo = create_repository();
        let before = GitRepository::repository_get_open_count();
        // When: a command executes from a subdirectory.
        run_command("index", r#"{}"#, repo.get_subdir());
        // Then: all collaborators share exactly one library discovery.
        assert_eq!(GitRepository::repository_get_open_count() - before, 1);
        // When: an independent invocation executes the same command.
        run_command("index", r#"{}"#, repo.get_subdir());
        // Then: the new command opens fresh state instead of sharing a global cache.
        assert_eq!(GitRepository::repository_get_open_count() - before, 2);
    }

    #[test]
    fn repository_open_config() {
        // Given: an initialized repository with one knowledge file and disabled embeddings.
        let repo = create_repository();
        let before = GitRepository::repository_get_open_count();
        // When: a command executes from a subdirectory.
        run_command("config", r#"{}"#, repo.get_subdir());
        // Then: all collaborators share exactly one library discovery.
        assert_eq!(GitRepository::repository_get_open_count() - before, 1);
        // When: an independent invocation executes the same command.
        run_command("config", r#"{}"#, repo.get_subdir());
        // Then: the new command opens fresh state instead of sharing a global cache.
        assert_eq!(GitRepository::repository_get_open_count() - before, 2);
    }

    #[test]
    fn repository_open_status() {
        // Given: an initialized repository with one knowledge file and disabled embeddings.
        let repo = create_repository();
        let before = GitRepository::repository_get_open_count();
        // When: a command executes from a subdirectory.
        run_command("status", r#"{}"#, repo.get_subdir());
        // Then: all collaborators share exactly one library discovery.
        assert_eq!(GitRepository::repository_get_open_count() - before, 1);
        // When: an independent invocation executes the same command.
        run_command("status", r#"{}"#, repo.get_subdir());
        // Then: the new command opens fresh state instead of sharing a global cache.
        assert_eq!(GitRepository::repository_get_open_count() - before, 2);
    }

    #[test]
    fn repository_open_init() {
        // Given: an initialized repository with one knowledge file and disabled embeddings.
        let repo = create_repository();
        let before = GitRepository::repository_get_open_count();
        // When: a command executes from a subdirectory.
        run_command("init", r#"{}"#, repo.get_subdir());
        // Then: all collaborators share exactly one library discovery.
        assert_eq!(GitRepository::repository_get_open_count() - before, 1);
        // When: an independent invocation executes the same command.
        run_command("init", r#"{}"#, repo.get_subdir());
        // Then: the new command opens fresh state instead of sharing a global cache.
        assert_eq!(GitRepository::repository_get_open_count() - before, 2);
    }

    #[test]
    fn repository_open_direct_drain() {
        // Given: an initialized repository with one knowledge file and disabled embeddings.
        let repo = create_repository();
        let before = GitRepository::repository_get_open_count();
        // When: a command executes from a subdirectory.
        run_command("embed", r#"{}"#, repo.get_subdir());
        // Then: all collaborators share exactly one library discovery.
        assert_eq!(GitRepository::repository_get_open_count() - before, 1);
        // When: an independent invocation executes the same command.
        run_command("embed", r#"{}"#, repo.get_subdir());
        // Then: the new command opens fresh state instead of sharing a global cache.
        assert_eq!(GitRepository::repository_get_open_count() - before, 2);
    }

    #[test]
    fn repository_open_public_constructors_are_independent() {
        // Given: one initialized root used by each independent public constructor.
        let repo = TempRepo::new(ObjectFormat::Sha1);
        run_init(repo.get_root()).unwrap();
        let root = repo.get_subdir();
        // When / Then: every public entry opens once, including repeated calls.
        for _ in 0..2 {
            for constructor in [
                "check",
                "diff",
                "search",
                "inspect",
                "traverse",
                "refresh",
                "provenance",
                "embed",
            ] {
                let before = GitRepository::repository_get_open_count();
                match constructor {
                    "diff" => drop(crate::wire_source_differ(root).unwrap()),
                    "check" => drop(crate::wire_checker(root).unwrap()),
                    "search" => drop(crate::wire_searcher(root).unwrap()),
                    "inspect" => drop(crate::wire_inspector(root).unwrap()),
                    "traverse" => drop(crate::wire_traverser(root).unwrap()),
                    "refresh" => drop(crate::wire_document_refresher(root).unwrap()),
                    "provenance" => drop(crate::wire_source_provenance(root).unwrap()),
                    "embed" => drop(crate::wire_embedding_executor(root).unwrap()),
                    _ => unreachable!(),
                }
                assert_eq!(
                    GitRepository::repository_get_open_count() - before,
                    1,
                    "{constructor}"
                );
            }
        }
    }

    fn create_repository() -> TempRepo {
        let repo = TempRepo::new(ObjectFormat::Sha1);
        run_init(repo.get_root()).unwrap();
        let tree = repo.get_oid(&["rev-parse", "HEAD^{tree}"], None);
        fs::write(
            repo.get_root().join("knowledge.md"),
            format!("<!-- letopis: {{\"created_at\":1,\"source_snapshot\":\"{tree}\"}} -->\n# Fixture\n[source](live.md \"letopis:type=external;path=live.md\")\n"),
        )
        .unwrap();
        repo
    }

    fn run_command(command: &str, input: &str, directory: &Path) {
        let mut args = vec![OsString::from(command)];
        if command == "embed" {
            args.push(OsString::from("--drain"));
        } else if command == "index" {
            args.push(OsString::from("--full"));
        }
        let request = request_parse(&args, input.as_bytes()).unwrap();
        let cleanup = Arc::new(GitWriteCleanup::new());
        let executable = Path::new("/nonexistent-letopis-disabled-drain");
        match request {
            Request::Init => run_init(directory),
            Request::Status => run_status(directory),
            Request::Config => run_config(directory),
            Request::Index(request) => run_index(&request, directory, executable, cleanup),
            Request::Diff(request) => run_diff(&request, directory, cleanup),
            Request::Check(paths) => run_check(&paths, directory, executable, cleanup),
            Request::Inspect(ids) => run_inspect(&ids, directory, executable, cleanup),
            Request::Search(request) => run_search(&request, directory, executable, cleanup),
            Request::Traverse(request) => run_traverse(&request, directory, executable, cleanup),
            Request::Drain => run_drain(directory, executable),
            Request::Help(_) => panic!("construction test requires a repository command"),
        }
        .unwrap();
    }
}

struct PanicOnRead;

impl io::Read for PanicOnRead {
    fn read(&mut self, _buffer: &mut [u8]) -> io::Result<usize> {
        panic!("request body must not be read");
    }
}
