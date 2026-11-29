"""Time two stock binaries on already conditioned, private survey fixture copies."""
import argparse
import csv
import hashlib
import json
import os
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[4] / "tests/performance"))
from report import validate_command, verify_projection_counts


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("fixtures", type=Path, help="parent of fixture-60, fixture-10000, fixture-100000")
    parser.add_argument("survey", type=Path, help="original survey root with corpus manifests")
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--pairs", type=int, default=3)
    args = parser.parse_args()
    builds = {"baseline": args.baseline.resolve(), "candidate": args.candidate.resolve()}
    with args.output.open("x") as stream:
        writer = csv.writer(stream, lineterminator="\n")
        writer.writerow(["size", "command", "pair", "build", "wall_s", "user_s", "system_s",
                         "max_rss_kib", "response_sha256"])
        for size, name in ((60, "small"), (10000, "n10000"), (100000, "n100000-retry")):
            repo = args.fixtures.resolve() / f"fixture-{size}"
            manifest = json.loads((args.survey / name / "corpus.json").read_text())
            for path, digest in manifest["input_sha256"].items():
                assert hashlib.sha256((repo / path).read_bytes()).hexdigest() == digest
            seen = {}
            for pair in range(args.pairs + 1):
                for command in ("status", "check"):
                    for label in builds if pair % 2 else reversed(builds):
                        wall, usage, stdout = measure(builds[label], command, repo)
                        reply = json.loads(stdout)
                        assert reply["ok"] and not reply.get("warnings"), reply
                        assert seen.setdefault(command, stdout) == stdout
                        scenario = {"repository": repo, "expected": {"command": command,
                                                                     "counts": manifest["counts"]}}
                        validate_command(scenario, reply["result"])
                        verify_projection_counts(scenario)
                        writer.writerow([size, command, pair, label, f"{wall:.6f}",
                                         f"{usage.ru_utime:.6f}", f"{usage.ru_stime:.6f}",
                                         usage.ru_maxrss, hashlib.sha256(stdout).hexdigest()])
                        stream.flush()


def measure(binary, command, repo):
    # wait4 supplies each fresh child's CPU times and lifetime peak RSS on Linux.
    started = time.perf_counter()
    process = subprocess.Popen([binary, command], cwd=repo, stdin=subprocess.PIPE,
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    process.stdin.write(b"{}\n")
    process.stdin.close()
    stdout = process.stdout.read()
    stderr = process.stderr.read()
    _, status, usage = os.wait4(process.pid, 0)
    process.returncode = os.waitstatus_to_exitcode(status)
    wall = time.perf_counter() - started
    assert process.returncode == 0 and not stderr, (process.returncode, stderr)
    return wall, usage, stdout


if __name__ == "__main__":
    main()
