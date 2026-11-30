mod support;

use letopis::domain::TreeOid;
use serde_json::{Value, json};
use std::{net::TcpListener, process::Command};
use support::{provenance::build_note, reading::ReadingRepo};

#[test]
fn committed_and_live_edits_select_only_the_bound_lines_in_the_current_corpus() {
    // Given: two unchanged notes address different lines of a source edited after their basis.
    let repo = ReadingRepo::new();
    repo.write(".gitignore", b".letopis/\n");
    repo.write("code.rs", b"first\nsecond\n");
    let old = commit(&repo, "source");
    let basis = TreeOid::parse(&git(&repo, &["rev-parse", "HEAD^{tree}"])).unwrap();
    for (owner, address) in [("a.md", "code.rs#L1-L1"), ("b.md", "code.rs#L2-L2")] {
        repo.write(
            owner,
            build_note(Some(&basis), &[address], "claim").as_bytes(),
        );
    }
    repo.write("code.rs", b"first\nchanged\n");
    let new = commit(&repo, "change second line");
    // When: an empty request compares individual bases with a clean worktree.
    let report = success(&repo, b"");
    // Then: only the second note is included, with literal changed lines and exact coordinates.
    assert_eq!(git(&repo, &["status", "--porcelain"]), "");
    assert_eq!(
        report["comparison"],
        json!({"from":"source_snapshot","to":"working_tree"})
    );
    assert_eq!(report["elements"].as_array().unwrap().len(), 1);
    let element = &report["elements"][0];
    assert_eq!(element["element_id"], "b.md");
    assert_eq!(element["source_snapshot"], basis.as_str());
    assert_eq!(
        element["sources"][0]["hunks"],
        json!([{
            "old_line_num":2,"new_line_num":2,"old_lines":["second\n"],"new_lines":["changed\n"]
        }])
    );
    for empty in [
        "{}",
        " \n\t",
        r#"{"source_paths":[]}"#,
        r#"{"element_ids":[]}"#,
        r#"{"source_paths":[],"element_ids":[]}"#,
    ] {
        assert_eq!(success(&repo, empty.as_bytes()), report, "{empty:?}");
    }
    assert_eq!(success(&repo, br#"{"from":"HEAD"}"#)["elements"], json!([]));
    // When: the first line also changes on disk after the newer commit.
    repo.write("code.rs", b"live\nchanged\n");
    let history = success(
        &repo,
        &serde_json::to_vec(&json!({"from":old,"to":new})).unwrap(),
    );
    let live = success(&repo, br#"{"from":"HEAD"}"#);
    // Then: the commit pair is immutable and the worktree comparison finds the later edit.
    assert_eq!(history["elements"], report["elements"]);
    assert_eq!(history["comparison"], json!({"from":old,"to":new}));
    assert_eq!(live["elements"][0]["element_id"], "a.md");
    assert_eq!(live["elements"].as_array().unwrap().len(), 1);
}

#[test]
fn each_note_uses_its_own_basis_and_network_sources_remain_opaque() {
    // Given: two notes about the same local file have different bases and one also references HTTP.
    let repo = ReadingRepo::new();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let url = format!("http://{}/remote", server.local_addr().unwrap());
    repo.write("code.rs", b"old");
    commit(&repo, "old");
    let old = TreeOid::parse(&git(&repo, &["rev-parse", "HEAD^{tree}"])).unwrap();
    repo.write("code.rs", b"new");
    commit(&repo, "new");
    let new = TreeOid::parse(&git(&repo, &["rev-parse", "HEAD^{tree}"])).unwrap();
    repo.write(
        "old.md",
        build_note(Some(&old), &["code.rs", &url], "claim").as_bytes(),
    );
    repo.write(
        "new.md",
        build_note(Some(&new), &["code.rs"], "claim").as_bytes(),
    );
    // When: one source path selects bindings across both notes.
    let result = success(&repo, br#"{"source_paths":["code.rs","./code.rs"]}"#);
    // Then: only the note with the old basis is selected, and HTTP never received a connection.
    assert_eq!(result["elements"].as_array().unwrap().len(), 1);
    assert_eq!(result["elements"][0]["element_id"], "old.md");
    assert_eq!(
        result["elements"][0]["sources"].as_array().unwrap().len(),
        1
    );
    assert_eq!(
        server.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert_eq!(
        success(&repo, br#"{"element_ids":["new.md"],"source_paths":[]}"#)["elements"],
        json!([])
    );
}

#[test]
fn unavailable_bindings_use_shared_finding_envelope() {
    // Given: knowledge with no historical basis points at a missing working file.
    let repo = ReadingRepo::new();
    repo.write(
        "note.md",
        build_note(None, &["gone.txt#L2-L5"], "claim").as_bytes(),
    );
    // When: the default comparison observes both unavailable sides.
    let result = success(&repo, b"{}");
    // Then: the standard finding identifies the owner, source and both observations.
    assert_eq!(result["elements"], json!([]));
    assert_eq!(
        result["problems"],
        json!([{"code":"validation_failed","message":"knowledge source is unavailable","details":{
            "element_id":"note.md","target":"gone.txt#L2-L5","source_snapshot":null,
            "before":{"state":"missing_source_snapshot"},"after":{"state":"file_missing"},"reason":"source_unavailable"
        }}])
    );
}

#[test]
fn invalid_diff_requests_use_shared_error_envelope() {
    // Given: a Git repository without knowledge files.
    let repo = ReadingRepo::new();

    // When / Then: invalid requests produce a fixed error even with an empty source selection.
    for (input, code, message) in [
        (
            r#"{"to":"HEAD"}"#,
            "invalid_request",
            "diff to requires from",
        ),
        (
            r#"{"from":"HEAD","to":"HEAD","source_paths":["unused"]}"#,
            "invalid_request",
            "from must be a strict ancestor of to",
        ),
        (
            r#"{"from":"refs/heads/no-such-ref"}"#,
            "not_found",
            "Git reference is missing",
        ),
        (
            r#"{"element_ids":["unknown.md"],"source_paths":["unused"]}"#,
            "not_found",
            "knowledge element not found",
        ),
        (
            r#"{"source_paths":null}"#,
            "invalid_request",
            "invalid command input",
        ),
        (
            r#"{"from":null}"#,
            "invalid_request",
            "invalid command input",
        ),
        (
            r#"{"source_paths":[],"source_paths":[]}"#,
            "invalid_request",
            "invalid command input",
        ),
    ] {
        let out = repo.invoke(&["diff"], input.as_bytes());
        assert_eq!(out.status.code(), Some(1), "{input}");
        let value: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(value["error"]["code"], code, "{input}");
        assert_eq!(value["error"]["message"], message, "{input}");
        assert_eq!(value["ok"], false);
        assert!(value.get("result").is_none());
    }
}

#[test]
fn source_path_selectors_require_concrete_local_file_paths() {
    // Given: source filters containing a pattern, a line fragment, an escape or a remote URL.
    let repo = ReadingRepo::new();
    for path in [
        "src/*.rs",
        "src/?.rs",
        "src/[ab].rs",
        "https://example.invalid/a",
        "code.rs#L1-L2",
        "../escape",
    ] {
        // When: a caller supplies an invalid path selector.
        let out = repo.invoke(
            &["diff"],
            &serde_json::to_vec(&json!({"source_paths":[path]})).unwrap(),
        );
        // Then: the shared command error identifies invalid input.
        assert_eq!(out.status.code(), Some(1), "{path}");
        let value: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(value["error"]["code"], "invalid_request", "{path}");
    }
}

#[test]
fn source_and_owner_filters_intersect_and_deduplicate_changed_bindings() {
    // Given: one owner refers twice to a deleted source and once to a modified one.
    let repo = ReadingRepo::new();
    let basis = support::provenance::create_basis(
        repo.get_root(),
        &[("a.txt", b"deleted"), ("z.txt", b"old")],
    );
    repo.write("z.txt", b"new");
    repo.write(
        "a.md",
        build_note(Some(&basis), &["z.txt", "a.txt", "a.txt"], "first").as_bytes(),
    );
    repo.write(
        "b.md",
        build_note(Some(&basis), &["z.txt"], "second").as_bytes(),
    );

    // When: the filters independently select the deleted path and the first owner.
    let selected = success(
        &repo,
        br#"{"source_paths":["a.txt","./a.txt"],"element_ids":["a.md","a.md"]}"#,
    );
    // Then: one owner contains only the deleted binding, with its full old text and missing new side.
    assert_eq!(selected["elements"].as_array().unwrap().len(), 1);
    let sources = selected["elements"][0]["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0]["address"], "a.txt");
    assert_eq!(sources[0]["after"], json!({"state":"file_missing"}));
    assert_eq!(
        sources[0]["hunks"],
        json!([{"old_line_num":1,"new_line_num":1,"old_lines":["deleted"],"new_lines":[]}])
    );
    assert_eq!(selected["problems"], json!([]));

    // When / Then: the requested owner and path have no shared binding.
    let disjoint = success(
        &repo,
        br#"{"source_paths":["a.txt"],"element_ids":["b.md"]}"#,
    );
    assert_eq!(disjoint["elements"], json!([]));
    assert_eq!(disjoint["problems"], json!([]));
}

#[test]
fn missing_referenced_git_object_aborts_after_an_earlier_confirmed_change() {
    // Given: two committed source files changed and the current knowledge has no declared basis.
    let repo = ReadingRepo::new();
    repo.write("a.txt", b"first old");
    repo.write("z.txt", b"last old");
    let from = commit(&repo, "old sources");
    let blob = git(&repo, &["rev-parse", "HEAD:z.txt"]);
    repo.write("a.txt", b"first new");
    repo.write("z.txt", b"last new");
    let to = commit(&repo, "new sources");
    repo.write(
        "claim.md",
        build_note(None, &["a.txt", "z.txt"], "claim").as_bytes(),
    );
    let request = serde_json::to_vec(&json!({"from":from,"to":to})).unwrap();
    let observed = success(&repo, &request);
    assert_eq!(
        observed["elements"][0]["sources"].as_array().unwrap().len(),
        2
    );
    assert_eq!(observed["elements"][0]["source_snapshot"], Value::Null);

    // When: the old tree still names the second blob but its loose object disappears.
    let object = repo
        .get_root()
        .join(".git/objects")
        .join(&blob[..2])
        .join(&blob[2..]);
    std::fs::remove_file(object).unwrap();
    let out = repo.invoke(&["diff"], &request);

    // Then: the global failure suppresses both the partial change list and raw source bytes.
    assert_eq!(out.status.code(), Some(1));
    let failure: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        failure,
        json!({"ok":false,"error":{
            "code":"internal_error","message":"cannot read Git snapshot for diff","details":{}
        }})
    );
}

#[test]
fn historical_comparison_uses_knowledge_present_in_the_current_corpus() {
    // Given: the commit pair changes only code.txt; both commits contain the original owner.
    let repo = ReadingRepo::new();
    repo.write("code.txt", b"old");
    repo.write("stable.txt", b"stable");
    repo.write(
        "gone.md",
        build_note(None, &["code.txt"], "old owner").as_bytes(),
    );
    repo.write(
        "edited.md",
        build_note(None, &["stable.txt"], "first statement").as_bytes(),
    );
    let from = commit(&repo, "first");
    repo.write("code.txt", b"new");
    let to = commit(&repo, "second");
    let request = serde_json::to_vec(&json!({"from":from,"to":to})).unwrap();
    let first = success(&repo, &request);
    assert_eq!(first["elements"][0]["element_id"], "gone.md");

    // When: a new uncommitted owner replaces the original, and an unrelated note changes text.
    std::fs::remove_file(repo.get_root().join("gone.md")).unwrap();
    repo.write(
        "new.md",
        build_note(None, &["code.txt"], "current owner").as_bytes(),
    );
    repo.write(
        "edited.md",
        build_note(None, &["stable.txt"], "updated statement").as_bytes(),
    );
    let current = success(&repo, &request);

    // Then: the same commit pair affects only the new owner in the refreshed corpus.
    assert_eq!(current["elements"].as_array().unwrap().len(), 1);
    assert_eq!(current["elements"][0]["element_id"], "new.md");
    assert_eq!(current["problems"], json!([]));
}

#[test]
fn diff_publishes_without_starting_an_embedding_drain() {
    // Given: a new note and a configured embedding model.
    let repo = ReadingRepo::new();
    repo.write_config("ollama", "http://127.0.0.1:9", "fixture");
    repo.write_knowledge("note.md", "Published knowledge");
    let embed_lock = repo.get_root().join(".letopis/embed.lock");
    assert!(!embed_lock.exists());

    // When: diff refreshes the repository and computes its report.
    let result = success(&repo, b"{}");

    // Then: the new knowledge is queued and diff never probes the drain lock.
    assert_eq!(result["elements"], json!([]));
    assert!(
        !embed_lock.exists(),
        "diff touched the embedding drain lock"
    );
    let status = repo.invoke(&["status"], b"{}");
    assert!(status.status.success(), "{status:?}");
    let status: Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(status["result"]["embedding_backlog"], 1);
    assert_eq!(status["result"]["embedding_failed"], 0);
}

fn success(repo: &ReadingRepo, input: &[u8]) -> Value {
    let out = repo.invoke(&["diff"], input);
    let response: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(0), "{response}");
    assert_eq!(response["ok"], true);
    response["result"].clone()
}

fn commit(repo: &ReadingRepo, message: &str) -> String {
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-qm", message]);
    git(repo, &["rev-parse", "HEAD"])
}

fn git(repo: &ReadingRepo, args: &[&str]) -> String {
    let mut cmd = Command::new("git");
    support::git::isolate_command(&mut cmd);
    let out = cmd
        .current_dir(repo.get_root())
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}
