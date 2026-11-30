"""Collect CPU profiles from the pinned product and verify each CLI workload."""
import argparse
from collections import Counter
import gzip
import json
from pathlib import Path
import subprocess

from supplement import ClosingHandler, build_version
from contention import assert_embed_released, configure_provider, embed_lease
from provider import start_provider
from scenarios import get_environment, run_git, verify_build, write_json


def execute(argv, repo, data=b""):
    return subprocess.run(argv, cwd=repo, input=data, capture_output=True,
                          env=get_environment(), timeout=120, check=True)


def capture(options, binary, repo, directory, args):
    directory.mkdir()
    perf = ["/lib/ld-linux-aarch64.so.1", "--library-path", options.tools / "perf-root/usr/lib",
            options.tools / "perf-root/usr/bin/perf"]
    raw = directory / "cpu.data"
    record = [*perf, "record", "-T", "--per-thread", "--user-callchains", "-e", "cpu-clock:u",
              "-c", "50000", "--call-graph", "dwarf", "-o", raw, "--", binary, *args]
    process = execute(record, repo, b"{}\n" if args[0] == "embed" else b"")
    (directory / "stdout").write_bytes(process.stdout)
    (directory / "stderr").write_bytes(process.stderr)
    stack = execute([*perf, "script", "--no-inline", "-i", raw, "-F", "comm,period,ip,sym,dso"], repo)
    (directory / "stacks.txt").write_bytes(stack.stdout)
    (directory / "unwind.log").write_bytes(stack.stderr)
    imported = execute([options.tools / "bin/samply", "import", "--save-only", "--unstable-presymbolicate",
                        "-o", directory / "cpu.json.gz", raw], repo)
    (directory / "import.log").write_bytes(imported.stdout + imported.stderr)
    return process.stdout


def run(args, binary, repo, request=None):
    result = json.loads(execute([binary, *args], repo, json.dumps(request or {}).encode()).stdout)
    assert result["ok"] and not result.get("warnings"), result
    return result["result"]


def drain(options, binary, repo, evidence):
    for name, body in (("a.md", "document alpha"), ("b.md", "document beta")):
        (repo / name).write_text('<!-- letopis: {"created_at":1} -->\n# Fixture\n' + body + "\n")
    run_git(repo, "add", "a.md", "b.md")
    query = {"query": "vectorprobe", "limit": 1}
    assert run(["search"], binary, repo, query) == []
    with start_provider(evidence / "provider") as provider:
        provider.server.RequestHandlerClass = ClosingHandler
        configure_provider(repo, provider.url, True)
        with embed_lease(repo):
            run(["embed", "--drain"], binary, repo)
        assert provider.get_counters()["requests"] == 0
        before = run(["status"], binary, repo)
        assert before["embedding_backlog"] == 2
        payload = capture(options, binary, repo, evidence / "drain", ["embed", "--drain"])
        requests = provider.get_counters()["requests"]
        after = run(["status"], binary, repo)
        search = run(["search"], binary, repo, query)
        checked = run(["check"], binary, repo)
        assert_embed_released(repo)
        assert json.loads(payload) == {"ok": True, "result": {}}
        assert requests == 2 and provider.get_counters()["requests"] == 3
        assert after["embedding_backlog"] == after["embedding_failed"] == 0
        assert [row["element_id"] for row in search] == ["b.md"] and checked == {"problems": []}
        write_json(evidence / "drain" / "validation.json", dict(
            before=before, after=after, drain_requests=requests, query=search, final_check=checked))


def main(options):
    build = json.loads(options.build.read_text())
    verify_build(build)
    binary = Path(build["executable"])
    options.output.mkdir()
    for i in range(options.runs):
        prefix = options.output / str(i)
        prefix.mkdir()
        repo = prefix / "repo"
        repo.mkdir()
        run_git(repo, "init", "-q", "--template=", "--initial-branch=main")
        assert not (repo / ".letopis").exists()
        response = capture(options, binary, repo, prefix / "init", ["init"])
        assert json.loads(response) == {"ok": True, "result": {}}
        files = ["cache.db", "config.json", "vectors.db", "ignore"]
        assert all((repo / ".letopis" / name).is_file() for name in files)
        config = json.loads((repo / ".letopis/config.json").read_text())
        write_json(prefix / "init/validation.json", {"created": files})
        for name, args in [("version", ["--version"]), ("help", ["--help"]), ("config", ["config"])]:
            expected = execute([binary, *args], repo).stdout
            if name == "version":
                assert expected.decode().strip() == f"letopis {build_version()}"
            elif name == "help":
                assert expected.startswith(b"Usage:") and b"Commands:" in expected and b"embed" in expected
            else:
                assert json.loads(expected) == {"ok": True, "result": config}
            observed = capture(options, binary, repo, prefix / name, args)
            assert observed == expected
            write_json(prefix / name / "validation.json", {"matched_reference_output": True})
        drain(options, binary, repo, prefix)
    verify_build(build)
    write_json(options.output / "verification.json", {"sha256": build["sha256"], "runs": options.runs,
               "collector": "perf record + samply import", "valid": True})


def summarize(output):
    summary = {}
    for command in ("version", "help", "config", "init", "drain"):
        leaves, objects, paths = Counter(), Counter(), Counter()
        counts = []
        for stacks in sorted(output.glob(f"[0-9]*/{command}/stacks.txt")):
            profile = json.loads(gzip.decompress(stacks.with_name("cpu.json.gz").read_bytes()))
            samples = [row for row in stacks.read_text().strip().split("\n\n") if row]
            assert len(samples) == sum(t["samples"]["length"] for t in profile["threads"])
            counts.append(len(samples))
            for sample in samples:
                header, *frames = sample.splitlines()
                assert header.split() == ["letopis", "50000"]
                symbols = []
                for frame in frames:
                    symbol, dso = frame.strip().split(maxsplit=1)[1].rsplit(" (", 1)
                    symbols.append((symbol, Path(dso[:-1]).name))
                leaf, obj = symbols[0] if symbols else ("[unresolved]", "[unresolved]")
                leaves[f"{leaf} ({obj})"] += 1
                objects[obj] += 1
                paths.update(set(name for name, _ in symbols))
        summary[command] = {"captures": len(counts), "samples": sum(counts),
                            "range": [min(counts), max(counts)], "objects": dict(objects.most_common()),
                            "leaves": dict(leaves.most_common()), "inclusive": dict(paths.most_common())}
    write_json(output / "summary.json", summary)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("build", "output", "tools"):
        parser.add_argument(arg, type=lambda path: Path(path).resolve())
    parser.add_argument("--runs", type=int, default=8)
    options = parser.parse_args()
    main(options)
    summarize(options.output)
