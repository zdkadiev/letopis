"""Measure a single publication in a disposable, fully validated Linux fixture copy."""

import argparse
import os
import json
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[4]
sys.path.insert(0, str(ROOT / "tests/performance"))
from report import validate_result
from scenarios import FIRST_ID, build_request, get_environment, hash_file


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", type=Path)
    parser.add_argument("binary", type=Path)
    parser.add_argument("scenario", choices=["clean", "one", "several", "bulk", "full", "first"])
    parser.add_argument("output", type=Path)
    parser.add_argument("--cpu", default="8")
    parser.add_argument("--perf", type=Path)
    args = parser.parse_args()
    fixture = json.loads(args.manifest.read_bytes())
    source = Path(fixture["repository"])
    if not source.is_dir() or source.is_symlink() or any(path.is_symlink() for path in source.rglob("*")):
        raise ValueError("expected a standalone generated fixture without symlinks")
    for name in fixture["input_sha256"]:
        relative = Path(name)
        if relative.is_absolute() or ".." in relative.parts or relative.parts[:1] not in (("sources",), ("knowledge",)):
            raise ValueError("invalid generated fixture path")
    binary = args.binary.resolve()
    evidence = args.output.resolve()
    evidence.mkdir(parents=True)
    with tempfile.TemporaryDirectory(dir=evidence) as directory:
        repo = Path(directory) / "repository"
        subprocess.run(["cp", "--reflink=auto", "-a", source, repo], check=True)
        hashes = {name: hash_file(repo / name) for name in fixture["input_sha256"]}
        if hashes != fixture["input_sha256"]:
            raise ValueError("copied input hashes differ from the corpus manifest")
        files = sorted(name for name in hashes if name.startswith("knowledge/"))
        service = repo / ".letopis"
        config = json.loads((service / "config.json").read_bytes())
        if config["embedding_model"]["enabled"] is not False:
            raise ValueError("expected disabled embedding fixture")
        if args.scenario == "first":
            for path in service.iterdir():
                if path.name != "config.json":
                    path.unlink()
        else:
            # Reflink copies preserve bytes and times, but acquire new inode numbers.
            # Match the pre-existing, idle projection to the copied files before timing.
            with sqlite3.connect(service / "cache.db") as db:
                for name in files:
                    stat = (repo / name).stat()
                    cursor = db.execute("update files set inode=? where path=? and size=? and mtime_ns=? and hash=?",
                                        (stat.st_ino, name, stat.st_size, stat.st_mtime_ns, hashes[name]))
                    if cursor.rowcount != 1:
                        raise ValueError("file differs from its cached projection")
            db.close()
        changed = {"one": 1, "several": 2, "bulk": len(files)}.get(args.scenario, 0)
        for name in files[:changed]:
            path = repo / name
            before = path.read_bytes()
            after = before.replace(b"Synthetic case", b"Altered___case")
            if before == after:
                raise ValueError("edit recipe did not change mark")
            path.write_bytes(after)
        command, request = build_request("refresh_one" if changed else "search")
        argv = [command]
        if args.scenario in ("full", "clean"):
            argv = ["index", "--full"] if args.scenario == "full" else ["index"]
            command, request = "index", {}
        case = dict(repository=repo, expected=dict(command=command, counts=fixture["counts"], id=FIRST_ID))
        prefix = ["taskset", "-c", args.cpu]
        env = get_environment()
        if args.perf:
            perf = args.perf.resolve()
            env.update(LD_LIBRARY_PATH=str(perf.parents[1] / "lib"), DEBUGINFOD_URLS="")
            prefix += [str(perf), "record", "-T", "--per-thread", "--user-callchains", "-e",
                       "cpu-clock:u", "-F", "399", "--call-graph", "dwarf", "-o", str(evidence / "perf.data"), "--"]
        invocation = [*prefix, str(binary), *argv]
        stdin = json.dumps(request).encode()
        (evidence / "stdin").write_bytes(stdin)
        with (evidence / "stdin").open("rb") as input_stream, (evidence / "stdout").open("wb") as stdout, (
                evidence / "stderr").open("wb") as stderr:
            start = time.monotonic()
            with subprocess.Popen(invocation, cwd=repo, env=env, stdin=input_stream,
                                  stdout=stdout, stderr=stderr) as process:
                _, status, usage = os.wait4(process.pid, 0)
                process.returncode = os.waitstatus_to_exitcode(status)
            elapsed = time.monotonic() - start
        stdout_bytes = (evidence / "stdout").read_bytes()
        stderr_bytes = (evidence / "stderr").read_bytes()
        measurement = {"outcome": "success" if process.returncode == 0 else "failed",
                       "stdout": {"capture_hex": stdout_bytes.hex(), "truncated": False}}
        validation = validate_result(case, measurement)
        if validation["valid"] and command == "index":
            outcome = json.loads(stdout_bytes)["result"]
            validation["valid"] = (outcome["files_updated"] == (len(files) if args.scenario == "full" else 0)
                                   and outcome["files_removed"] == 0 and outcome["invalid_files_updated"] == 0)
        row = dict(scenario=args.scenario, counts=fixture["counts"], files=len(files), edits=changed,
                   command=argv, stdin=request, binary_sha256=hash_file(binary), cpu=args.cpu,
                   manifest_sha256=hash_file(args.manifest), config=config, profiled=bool(args.perf),
                   wall_seconds=elapsed, user_seconds=usage.ru_utime, system_seconds=usage.ru_stime,
                   peak_rss_kib=usage.ru_maxrss, status=process.returncode, stdout=stdout_bytes.decode(),
                   stderr=stderr_bytes.decode(), validation=validation)
        (evidence / "sample.json").write_text(json.dumps(row, indent=2) + "\n")
        print(evidence.name, elapsed, validation, flush=True)
        if not validation["valid"]:
            raise RuntimeError("failed publication oracle")


if __name__ == "__main__":
    main()
