#[expect(
    dead_code,
    reason = "Shared owned-process fixture exposes unrelated CLI runtime helpers"
)]
#[path = "support/cli.rs"]
mod cli;
mod support;

#[path = "support/cancellation.rs"]
mod cancellation;

use cancellation::observation::{observe_index_flock, observe_stdin_wait};
use cancellation::{
    CANCELLED_ENVELOPE, GitReadBarrier, WAIT, assert_cancelled_output, assert_index_lock_held,
    create_stdin_fifo, get_lock_identity, wait_until_index_lock_free,
};
use letopis::{
    open_filesystem,
    service::{FileLocker, Refresher},
    wire_document_refresher,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    io::Write,
    process::{Command, Stdio},
};
use support::{
    embedding::{FixtureReply, HttpFixture, ResponseBarrier},
    git::isolate_command,
    reading::ReadingRepo,
};

const CANCELLATION_CANARY: &str = "TK29_CANCELLATION_CANARY";
const STDIN_PREFIX: &str = r#"{"canary":"TK29_CANCELLATION_CANARY"#;
const INDEX_MODES: &[&[&str]] = &[
    &["index"],
    &["index", "--verify"],
    &["index", "--full"],
    &["index", "--full", "--verify"],
    &["index", "--verify", "--full"],
];
const FOREGROUND_COMMANDS: &[&[&str]] = &[
    &["search"],
    &["traverse"],
    &["inspect"],
    &["check"],
    &["diff"],
    &["index", "--full"],
];

#[test]
fn full_pin_runs_without_executable_helpers() {
    // Given: an author basis requiring full closure verification and no Git executable.
    let repo = ReadingRepo::new();
    let basis = support::provenance::create_basis(repo.get_root(), &[("source", b"bytes")]);
    repo.write(
        "a.md",
        support::provenance::build_note(Some(&basis), &[], "AlphaToken").as_bytes(),
    );
    let mut child = spawn_reading_with_path(&repo, "check", OsStr::new("/nonexistent-letopis-git"));
    // When: the shipped binary performs a whole-corpus audit.
    child.send_input(b"{}");
    let output = child.collect_output(WAIT);
    // Then: the complete audit succeeds without transport children or inherited pipes.
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["ok"],
        true
    );
    assert!(output.stderr.is_empty());
}

#[test]
fn cancels_each_foreground_command_while_reading_stdin() {
    // Given: the shipped binary reads a partial request from a live test FIFO.
    let repo = ReadingRepo::new();
    for args in FOREGROUND_COMMANDS.iter().chain(INDEX_MODES) {
        let fifo = tempfile::tempdir().expect("FIFO directory");
        let (mut stdin, address) = create_stdin_fifo(fifo.path());
        let mut process = Command::new(env!("CARGO_BIN_EXE_letopis"));
        isolate_command(&mut process);
        process
            .current_dir(repo.get_root())
            .args(*args)
            .stdin(Stdio::from(stdin.try_clone().expect("stdin clone")))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cli::OwnedChild::spawn(&mut process);
        stdin
            .write_all(STDIN_PREFIX.as_bytes())
            .expect("partial request");
        // When: cancellation arrives only after the native stdin wait is observed.
        let observation = observe_stdin_wait(child.get_id(), &address);
        assert!(observation.starts_with("inside=stdin"), "{observation}");
        child.send_sigint();
        let output = child.collect_output(WAIT);
        // Then: exactly one cancelled envelope, exit 1 and no request text.
        assert_cancelled_output(&output, args[0], &[CANCELLATION_CANARY, "canary"]);
        assert_eq!(output.stdout, CANCELLED_ENVELOPE);
    }
}

#[test]
fn cancels_waiting_index_lock_without_killing_holder() {
    // Given: this test owns a real kernel index lock and therefore its recorded PID.
    let repo = ReadingRepo::new();
    let filesystem = open_filesystem(repo.get_root()).expect("filesystem");
    let holder = filesystem
        .lock_acquire_by_path(std::path::Path::new(".letopis/index.lock"))
        .expect("holder lock");
    let lock = repo.get_root().join(".letopis/index.lock");
    let identity = get_lock_identity(&lock);
    let mut child = spawn_reading(&repo, "index");
    child.send_input(b"{}");
    // When: signal only after the product main thread is blocked in flock.
    let observation = observe_index_flock(child.get_id(), &lock);
    assert!(observation.starts_with("inside=flock"), "{observation}");
    child.send_sigint();
    let output = child.collect_output(WAIT);
    // Then: the holder is intact and its lock file is unchanged.
    assert_cancelled_output(&output, "lock waiter", &[CANCELLATION_CANARY]);
    assert_index_lock_held(&lock);
    assert_eq!(get_lock_identity(&lock), identity);
    drop(holder);
    let completed = repo.invoke(&["index", "--full"], b"{}");
    assert_eq!(completed.status.code(), Some(0), "{completed:?}");
    let response: Value = serde_json::from_slice(&completed.stdout).expect("reindex response");
    assert_eq!(response["ok"], true);
}

#[test]
fn cancels_each_index_mode_while_waiting_for_lock() {
    // Given: an independent holder of the real index lock.
    let repo = ReadingRepo::new();
    let filesystem = open_filesystem(repo.get_root()).expect("filesystem");
    let holder = filesystem
        .lock_acquire_by_path(std::path::Path::new(".letopis/index.lock"))
        .expect("holder lock");
    let lock = repo.get_root().join(".letopis/index.lock");
    let identity = get_lock_identity(&lock);
    for args in INDEX_MODES {
        let mut process = Command::new(env!("CARGO_BIN_EXE_letopis"));
        isolate_command(&mut process);
        process
            .current_dir(repo.get_root())
            .args(*args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cli::OwnedChild::spawn(&mut process);
        child.send_input(b"{}");

        // When: SIGINT arrives after this mode blocks on the holder's lock.
        let observation = observe_index_flock(child.get_id(), &lock);
        assert!(observation.starts_with("inside=flock"), "{observation}");
        child.send_sigint();
        let output = child.collect_output(WAIT);

        // Then: it emits one cancellation while the holder and lock identity survive.
        assert_cancelled_output(&output, "index lock waiter", &[CANCELLATION_CANARY]);
        assert_index_lock_held(&lock);
        assert_eq!(get_lock_identity(&lock), identity);
    }
    drop(holder);
    wait_until_index_lock_free(&lock);
}

#[test]
fn cancels_during_in_process_git_read() {
    // Given: the native ignore-file read blocks while the product holds index.lock.
    let repo = ReadingRepo::new();
    let barrier = GitReadBarrier::new(repo.get_root());
    let mut child = spawn_reading_with_path(&repo, "index", OsStr::new("/nonexistent-letopis-git"));
    child.send_input(b"{}");
    // When
    barrier.observe(child.get_id());
    let lock = repo.get_root().join(".letopis/index.lock");
    assert_index_lock_held(&lock);
    child.send_sigint();
    let output = child.collect_output(WAIT);
    // Then: cancellation releases the index lock and preserves the foreign FIFO owner.
    assert_cancelled_output(&output, "git waiter", &["ls-files", CANCELLATION_CANARY]);
    wait_until_index_lock_free(&lock);
    barrier.assert_owned();
    barrier.release();
}

#[test]
fn cancels_while_provider_request_is_pending() {
    // Given: a published node, a ready vector identity and a provider that holds the request.
    let repo = ReadingRepo::new();
    repo.write_knowledge("knowledge.md", CANCELLATION_CANARY);
    let published = repo.invoke(&["index", "--full"], b"{}");
    assert_eq!(published.status.code(), Some(0), "{published:?}");
    let barrier = ResponseBarrier::default();
    let provider = HttpFixture::start(FixtureReply::Barrier {
        barrier: barrier.clone(),
        body: r#"{"model":"fixture","embeddings":[[1,0]]}"#.into(),
    });
    let config = repo.write_config("ollama", &provider.get_base_url(), "fixture");
    repo.seed_vectors(&config, &[("knowledge.md", &[1.0, 0.0])]);
    let mut child = spawn_reading(&repo, "search");
    let request = json!({"queries":[CANCELLATION_CANARY], "limit": 1}).to_string();
    child.send_input(request.as_bytes());
    // When: the fixture acknowledges the complete request before signalling.
    barrier.wait_until_entered();
    let captured = provider.take_requests();
    assert_eq!(captured.len(), 1);
    assert_eq!(captured[0]["input"], json!([CANCELLATION_CANARY]));
    child.send_sigint();
    let output = child.collect_output(WAIT);
    // Then: no request text is echoed and no second provider request starts.
    assert_cancelled_output(
        &output,
        "provider wait",
        &[CANCELLATION_CANARY, "knowledge.md"],
    );
    barrier.release();
    assert!(provider.take_requests().is_empty());
}

#[test]
fn cancels_parallel_queries_before_next_group() {
    // Given: three queries with both responses of the first group held by the provider.
    let repo = ReadingRepo::new();
    repo.write_knowledge("knowledge.md", CANCELLATION_CANARY);
    let mut refresher = wire_document_refresher(repo.get_root()).unwrap();
    let revision = refresher.refresh(&[]).unwrap().revision;
    let first = ResponseBarrier::default();
    let second = ResponseBarrier::default();
    let provider = start_held_queries(&first, &second);
    let config = repo.write_config("ollama", &provider.get_base_url(), "fixture");
    repo.seed_vectors(&config, &[("knowledge.md", &[1.0, 0.0])]);
    let mut child = spawn_reading(&repo, "search");
    let request = json!({"queries":["gamma","beta",CANCELLATION_CANARY]}).to_string();
    child.send_input(request.as_bytes());

    // When: interrupt the actual process while both requests are in flight.
    first.wait_until_entered();
    second.wait_until_entered();
    child.send_sigint();
    let output = child.collect_output(WAIT);

    // Then: one cancellation is emitted before either response and the last query never starts.
    assert_cancelled_output(
        &output,
        "parallel search",
        &[CANCELLATION_CANARY, "beta", "gamma"],
    );
    assert_eq!(output.stdout, CANCELLED_ENVELOPE);
    first.release();
    second.release();
    let requests = provider.take_requests();
    assert_eq!(requests.len(), 2);

    // When / Then: a new publication succeeds immediately after cancellation.
    repo.write_knowledge("new.md", "new");
    assert!(refresher.refresh(&[]).unwrap().revision > revision);
}

fn start_held_queries(first: &ResponseBarrier, second: &ResponseBarrier) -> HttpFixture {
    let body = r#"{"model":"fixture","embeddings":[[1,0]]}"#;
    HttpFixture::start_by_text(BTreeMap::from([
        (
            CANCELLATION_CANARY.into(),
            FixtureReply::Barrier {
                barrier: first.clone(),
                body: body.into(),
            },
        ),
        (
            "beta".into(),
            FixtureReply::Barrier {
                barrier: second.clone(),
                body: body.into(),
            },
        ),
        (
            "gamma".into(),
            FixtureReply::Status {
                status: 200,
                body: body.into(),
            },
        ),
    ]))
}

fn spawn_reading(repo: &ReadingRepo, command: &str) -> cli::OwnedChild {
    let path = std::env::var_os("PATH").unwrap_or_default();
    spawn_reading_with_path(repo, command, &path)
}

fn spawn_reading_with_path(repo: &ReadingRepo, command: &str, path: &OsStr) -> cli::OwnedChild {
    let mut process = Command::new(env!("CARGO_BIN_EXE_letopis"));
    isolate_command(&mut process);
    process
        .current_dir(repo.get_root())
        .arg(command)
        .env("PATH", path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cli::OwnedChild::spawn(&mut process)
}
