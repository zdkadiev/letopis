"""Compare immutable release binaries on initialized, disposable survey copies."""
import argparse
import json
from pathlib import Path
import resource
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tests/performance"))
from measure import measure_process
from report import validate_result, verify_projection_counts
from scenarios import FIRST_ID, build_request, encode_json, get_environment, prepare_scenario


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("survey", type=Path)
    parser.add_argument("fixtures", type=Path)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--sizes", type=int, nargs="+", default=[60, 10000, 100000])
    parser.add_argument("--commands", nargs="+", choices=["search", "check", "status"],
                        default=["status", "check"])
    parser.add_argument("--pairs", type=int, default=5)
    parser.add_argument("--prepare", action="store_true")
    args = parser.parse_args()
    stages = {60: "small", 10000: "n10000", 100000: "n100000-retry"}
    binaries = [p.resolve() for p in (args.before, args.after)]
    args.fixtures.mkdir(exist_ok=True)
    if args.prepare:
        for size in args.sizes:
            fixture = json.loads((args.survey / stages[size] / "corpus.json").read_text())
            fixture["repository"] = Path(fixture["repository"])
            fixture.pop("binary", None)
            repo = (args.fixtures / str(size)).resolve()
            scenario = prepare_scenario(fixture, "status", repo)
            if scenario["state_hashes"] != fixture["input_sha256"]:
                raise ValueError("copied corpus differs from the survey")
            # The first publication of a large copy can take several minutes.
            setup = subprocess.run([binaries[0], "search"], cwd=repo, env=get_environment(),
                                   input=b'{"query":"","limit":1}\n', capture_output=True,
                                   timeout=600, check=True)
            if json.loads(setup.stdout) != {"ok": True, "result": []}:
                raise ValueError("fixture initialization returned an unexpected result")
            verify_projection_counts(scenario)
        return
    receipts = {}
    with args.output.open("x") as stream:
        for size in args.sizes:
            metadata = json.loads((args.survey / stages[size] / "corpus.json").read_text())
            repo = (args.fixtures / str(size)).resolve()
            for pair in range(args.pairs + 1):
                for command in args.commands:
                    _, request = build_request(command)
                    stdin = encode_json(request)
                    for index in ((0, 1) if pair % 2 else (1, 0)):
                        binary = binaries[index]
                        before = resource.getrusage(resource.RUSAGE_CHILDREN)
                        row = measure_process([str(binary), command], repo, stdin, {"timeout": 120})
                        after = resource.getrusage(resource.RUSAGE_CHILDREN)
                        valid = validate_result({"repository": repo, "expected": {
                            "counts": metadata["counts"], "command": command, "id": FIRST_ID}}, row)
                        digest = row["stdout"]["sha256"]
                        observation = dict(size=size, command=command, pair=pair, side=index,
                                           binary=str(binary), wall=row["duration_seconds"],
                                           user=after.ru_utime-before.ru_utime,
                                           system=after.ru_stime-before.ru_stime,
                                           rss=row["resources"].get("peak_rss"), exit=row["exit_code"],
                                           validation=valid, stdout_sha256=digest)
                        print(json.dumps(observation), file=stream, flush=True)
                        if not valid["valid"] or receipts.setdefault((size, command), digest) != digest:
                            raise ValueError(observation)


if __name__ == "__main__":
    main()
