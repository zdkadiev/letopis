"""Prepare independent survey copies, then compare two pinned binaries on each copy."""
import argparse
import json
from pathlib import Path
import resource
import statistics
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tests/performance"))
from measure import measure_process
from report import validate_result
from scenarios import prepare_scenario, verify_build


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("survey", type=Path, help="root containing small, n10000, n100000-retry")
    parser.add_argument("output", type=Path, help="experiment root containing bin/baseline and bin/candidate")
    parser.add_argument("--prepare", action="store_true")
    parser.add_argument("--pairs", type=int, default=5)
    args = parser.parse_args()
    output = args.output.resolve()
    survey = args.survey.resolve()
    pin = json.loads((survey / "small/build/build.json").read_text())
    verify_build(pin)
    cases = {}
    for size, stage in ((60, "small"), (10000, "n10000"), (100000, "n100000-retry")):
        fixture = json.loads((survey / stage / "corpus.json").read_text())
        fixture["repository"] = Path(fixture["repository"])
        repo = output / f"fixture-{size}"
        if args.prepare:
            prepare_scenario(fixture, "status", repo)
        cases[size] = {"repository": repo, "expected": {"counts": fixture["counts"]}}
    if args.prepare:
        return
    binaries = {name: output / "bin" / name for name in ("baseline", "candidate")}
    receipts = {}
    with (output / "timings.jsonl").open("x") as stream:
        for size, case in cases.items():
            for pair in range(args.pairs + 1):
                for command in ("status", "check"):
                    for name in binaries if pair % 2 else reversed(binaries):
                        row = run_case(case, binaries[name], command)
                        row.update(size=size, pair=pair, phase="conditioning" if not pair else "measured", build=name)
                        print(json.dumps(row), file=stream, flush=True)
                        if not row["validation"]["valid"]:
                            raise ValueError(row)
                        key = (size, command)
                        if receipts.setdefault(key, row["stdout"]["sha256"]) != row["stdout"]["sha256"]:
                            raise ValueError(f"CLI responses differ for {key}")
    summarize(output)


def run_case(case, binary, command):
    before = resource.getrusage(resource.RUSAGE_CHILDREN)
    row = measure_process([str(binary), command], case["repository"], b"{}\n", {"timeout": 120})
    after = resource.getrusage(resource.RUSAGE_CHILDREN)
    row.update(command=command, user_s=after.ru_utime - before.ru_utime,
               system_s=after.ru_stime - before.ru_stime)
    scenario = dict(case, expected=dict(case["expected"], command=command))
    row["validation"] = validate_result(scenario, row)
    return row


def summarize(output):
    rows = [json.loads(line) for line in (output / "timings.jsonl").read_text().splitlines()]
    summary = []
    for size in (60, 10000, 100000):
        for command in ("status", "check"):
            by_build = {}
            for name in ("baseline", "candidate"):
                series = [r for r in rows if r["size"] == size and r["build"] == name
                          and r["phase"] == "measured" and r["command"] == command]
                wall = [r["duration_seconds"] for r in series]
                by_build[name] = {"wall_s": wall, "median_s": statistics.median(wall),
                                  "user_s": statistics.median(r["user_s"] for r in series),
                                  "system_s": statistics.median(r["system_s"] for r in series),
                                  "rss_mib": statistics.median(r["resources"]["peak_rss"]["value"] / 2**20 for r in series)}
            ratios = [b / a for a, b in zip(by_build["baseline"]["wall_s"], by_build["candidate"]["wall_s"], strict=True)]
            summary.append(dict(size=size, command=command, **by_build, paired_ratio=ratios))
    (output / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")


if __name__ == "__main__":
    main()
