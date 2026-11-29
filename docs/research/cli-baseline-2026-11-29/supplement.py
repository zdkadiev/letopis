"""Measure CLI calls outside the ordinary survey on isolated fixtures."""
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tests/performance"))
from contention import assert_embed_released, configure_provider, embed_lease, invoke_cli
from measure import measure_process
from provider import Handler, start_provider
from scenarios import run_git, verify_build, write_json


def main(build_path, output):
    build = json.loads(build_path.read_text())
    verify_build(build)
    binary = Path(build["executable"])
    output.mkdir()
    with (output / "samples.jsonl").open("x") as stream:
        for index in range(3):
            repo = output / f"empty-{index}"
            repo.mkdir()
            run_git(repo, "init", "-q", "--template=", "--initial-branch=main")
            for command in ("--version", "init", "config"):
                record = measure_process([str(binary), command], repo, b"", {"timeout": 30})
                raw = bytes.fromhex(record["stdout"]["capture_hex"])
                if command == "--version":
                    valid = raw.decode().strip() == f"letopis {build_version()}"
                else:
                    response = json.loads(raw)
                    if command == "init":
                        valid = response == {"ok": True, "result": {}} and all(
                            (repo / ".letopis" / name).is_file()
                            for name in ("cache.db", "config.json", "vectors.db", "ignore"))
                    else:
                        valid = response == {"ok": True, "result": json.loads(
                            (repo / ".letopis/config.json").read_text())}
                save(stream, command, record, valid)
            measure_drain(binary, repo, output / f"canary-{index}", stream)


class ClosingHandler(Handler):
    def end_headers(self):
        # Match the HTTP/1.0 fixture's socket lifetime for pooled CLI connections.
        self.send_header("Connection", "close")
        super().end_headers()


def measure_drain(binary, repo, evidence, stream):
    evidence.mkdir()
    for filename, text in (("a.md", "document alpha"), ("b.md", "document beta")):
        (repo / filename).write_text('<!-- letopis: {"created_at":1} -->\n# Fixture\n' + text + "\n")
    run_git(repo, "add", "a.md", "b.md")

    def call(args, request=None):
        _, result = invoke_cli(binary, repo, {"args": args, "request": request or {}})
        return result

    query = {"query": "vectorprobe", "limit": 1}
    fts = call(["search"], query)
    with start_provider(evidence / "provider") as provider:
        provider.server.RequestHandlerClass = ClosingHandler
        configure_provider(repo, provider.url, True)
        with embed_lease(repo):
            call(["embed", "--drain"])
            locked_requests = provider.get_counters()["requests"]
        before = call(["status"])
        record = measure_process([str(binary), "embed", "--drain"], repo, b"{}\n", {"timeout": 30})
        drain_requests = provider.get_counters()["requests"] - locked_requests
        after = call(["status"])
        vector = call(["search"], query)
        query_requests = provider.get_counters()["requests"] - locked_requests - drain_requests
        checked = call(["check"])
        assert_embed_released(repo)
        receipt = dict(before=before, after=after, fts=fts, vector=vector, final_check=checked,
                       locked_requests=locked_requests, drain_requests=drain_requests,
                       query_requests=query_requests, drain=record)
        write_json(evidence / "receipt.json", receipt)
        valid = (json.loads(bytes.fromhex(record["stdout"]["capture_hex"])) == {"ok": True, "result": {}}
                 and not fts and before["embedding_backlog"] == 2 and locked_requests == 0
                 and after["embedding_backlog"] == after["embedding_failed"] == 0
                 and drain_requests == 2 and query_requests == 1
                 and [item["element_id"] for item in vector] == ["b.md"]
                 and checked == {"problems": []})
        save(stream, "embed --drain", record, valid)


def build_version():
    import tomllib
    manifest = Path(__file__).resolve().parents[3] / "Cargo.toml"
    return tomllib.loads(manifest.read_text())["package"]["version"]


def save(stream, name, record, valid):
    valid = valid and record["outcome"] == "success"
    print(json.dumps(dict(record, name=name, validation={"valid": valid})), file=stream, flush=True)
    if not valid:
        raise ValueError(f"{name} failed validation")


if __name__ == "__main__":
    main(*(Path(arg).resolve() for arg in sys.argv[1:]))
