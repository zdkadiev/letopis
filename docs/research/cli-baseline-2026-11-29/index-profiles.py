"""Capture and validate index modes and search-triggered publication on private fixture copies."""
import argparse
import json
from pathlib import Path
import sys
import subprocess

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tests/performance"))
from measure import measure_process
from profile import record_profile
from report import validate_result
from scenarios import get_environment, prepare_fixture, prepare_scenario, verify_build, write_json


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("samply", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--gprofng", action="store_true")
    parser.add_argument("--perf", type=Path)
    parser.add_argument("--first-use-100k", action="store_true")
    parser.add_argument("--clean-only", action="store_true",
                        help="capture the short unchanged index modes at higher frequency")
    args = parser.parse_args()
    if args.first_use_100k and not args.perf:
        parser.error("--first-use-100k requires --perf")
    base = args.baseline.resolve()
    output = args.output.resolve()
    output.mkdir()
    build = json.loads((base / "small/build/build.json").read_text())
    verify_build(build)
    build["samply"] = str(args.samply.resolve())
    if args.first_use_100k:
        fixture = prepare_fixture(output / "fixture", 100000)
        scenario = {"repository": fixture["repository"], "argv": ["search"],
                    "stdin": json.dumps({"query": '"case 000000"', "limit": 10}).encode(),
                    "expected": {"command": "search", "id": "knowledge/part-0000.md#node-000000",
                                 "counts": fixture["counts"]}}
        evidence = output / "search-first"
        receipt = record_perf(scenario, build, evidence, args.perf.resolve(), rate=199)
        validation = validate_result(scenario, receipt["measurement"])
        write_json(evidence / "validation.json", validation)
        if not validation["valid"]:
            raise RuntimeError(f"inspect {evidence} for validation failure")
        return
    fixture = json.loads((base / "n10000/corpus.json").read_text())
    fixture["repository"] = Path(fixture["repository"])

    for label, recipe, argv, updates in (
        ("index-clean", "reindex", ["index"], 0),
        ("index-verify", "reindex", ["index", "--verify"], 0),
        ("index-one", "refresh_one", ["index"], 1),
        ("index-full", "reindex", ["index", "--full"], 334),
        ("search-one", "refresh_one", ["search"], None),
        ("search-bulk", "refresh_bulk", ["search"], None),
    ):
        if args.clean_only and label not in ("index-clean", "index-verify"):
            continue
        scenario = prepare_scenario(fixture, recipe, output / (label + "-repo"))
        scenario["argv"] = argv
        if updates is not None:
            scenario["expected"]["command"] = "index"
            scenario["stdin"] = b"{}\n"
        evidence = output / label
        if args.perf:
            receipt = record_perf(scenario, build, evidence, args.perf.resolve(), rate=9999 if args.clean_only else 999)
        elif args.gprofng:
            receipt = record_gprofng(scenario, build, evidence)
        else:
            receipt = record_profile(scenario, build, evidence)
        validation = validate_result(scenario, receipt["measurement"])
        if validation["valid"] and updates is not None:
            raw = bytes.fromhex(receipt["measurement"]["stdout"]["capture_hex"])
            result = json.loads(raw)["result"]
            validation.update(result=result, valid=(
                result["files_updated"] == updates and result["files_removed"] == 0
                and result["invalid_files_updated"] == 0))
        write_json(evidence / "validation.json", validation)
        if receipt["outcome"] != "recorded" or not validation["valid"]:
            raise RuntimeError(f"inspect {evidence} for collection or validation failure")


def record_perf(scenario, build, evidence, perf, rate=999):
    evidence.mkdir()
    environment = get_environment()
    environment["LD_LIBRARY_PATH"] = str(perf.parents[1] / "lib")
    environment["DEBUGINFOD_URLS"] = ""
    data = str(evidence / "perf.data")
    argv = [str(perf), "record", "-T", "--per-thread", "--user-callchains", "-e",
            "cpu-clock:u", "-F", str(rate), "--call-graph", "dwarf", "-o", data,
            "--", build["executable"], *scenario["argv"]]
    measurement = measure_process(argv, scenario["repository"], scenario["stdin"],
                                  {"timeout": 600, "environment": environment})
    write_json(evidence / "collection.json", dict(argv=argv, measurement=measurement))
    if measurement["outcome"] != "success":
        raise RuntimeError(f"inspect {evidence} for recording failure")
    command = [build["samply"], "import", "--save-only", "-o", str(evidence / "profile.json.gz"), data]
    subprocess.run(command, env=environment, check=True)
    return {"outcome": "recorded", "measurement": measurement}


def record_gprofng(scenario, build, evidence):
    evidence.mkdir()
    experiment = str(evidence / "index.er")
    argv = ["gprofng", "collect", "app", "-p", "hi", "-o", experiment,
            build["executable"], *scenario["argv"]]
    measurement = measure_process(argv, scenario["repository"], scenario["stdin"], {"timeout": 120})
    write_json(evidence / "collection.json", dict(argv=argv, measurement=measurement))
    # The collector writes its experiment announcement on stdout before the CLI JSON.
    lines = bytes.fromhex(measurement["stdout"]["capture_hex"]).splitlines()
    if measurement["outcome"] != "success" or not lines or not lines[-1].startswith(b"{"):
        raise RuntimeError(f"collector or product failed: {evidence}")
    measurement["stdout"]["capture_hex"] = lines[-1].hex()
    for metric in ("e", "i"):
        args = ["gprofng", "display", "text", "-metrics", "e.%totalcpu:i.%totalcpu:name",
                "-sort", metric + ".totalcpu", "-functions", experiment]
        with (evidence / (metric + ".txt")).open("x") as out:
            subprocess.run(args, stdout=out, check=True)
    return {"outcome": "recorded", "measurement": measurement}


if __name__ == "__main__":
    main()
