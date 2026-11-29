"""Collect symbolized CPU samples from the pinned initialized survey fixture."""
import json
from pathlib import Path
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tests/performance"))
from measure import measure_process
from profile import summarize_stacks, validate_profile
from report import validate_result
from scenarios import get_environment, prepare_scenario, verify_build


def main(survey, output, sampler, high_frequency=False):
    build = json.loads((survey / "build.json").read_text())
    verify_build(build)
    fixture = json.loads((survey / "corpus.json").read_text())
    fixture["repository"] = Path(fixture["repository"])
    output.mkdir()
    commands = ("traverse", "search") if high_frequency else ("check", "status", "inspect", "traverse", "search")
    for command in commands:
        case = prepare_scenario(fixture, command, output / (command + "-repo"))
        if case["state_hashes"] != fixture["input_sha256"]:
            raise ValueError("fixture content differs from corpus manifest")
        evidence = output / command
        warmup = []
        for _ in range(2):
            measured = measure_process([build["executable"], *case["argv"]], case["repository"],
                                       case["stdin"], {"timeout": 120})
            checked = validate_result(case, measured)
            warmup.append(checked)
            if not checked["valid"]:
                raise ValueError(f"{command}: conditioning failed")
        (output / f"{command}.conditioning.json").write_text(json.dumps(warmup))
        evidence.mkdir()
        if sampler.name == "gprofng":
            receipt = record_gprofng(case, build, evidence, sampler)
        else:
            receipt = record_perf(case, build, evidence, sampler, 9999 if high_frequency else 999)
        validation = validate_result(case, receipt["measurement"])
        (evidence / "oracle.json").write_text(json.dumps(validation, indent=2))
        if receipt["outcome"] != "recorded" or not validation["valid"]:
            raise ValueError(f"{command}: see {evidence}")


def record_perf(case, build, evidence, samply, frequency):
    root = samply.parents[1] / "perf-root/usr"
    environment = dict(get_environment(), LD_LIBRARY_PATH=str(root / "lib"))
    perf = root / "bin/perf"
    data = evidence / "perf.data"
    profile = evidence / "profile.json.gz"
    argv = [str(perf), "record", "-T", "--per-thread", "--user-callchains", "-e", "cpu-clock:u",
            "-F", str(frequency), "--call-graph", "dwarf", "-o", str(data), "--", build["executable"], *case["argv"]]
    measurement = measure_process(argv, case["repository"], case["stdin"], {"environment": environment})
    subprocess.run([samply, "import", "--save-only", "--unstable-presymbolicate",
                    "-o", profile, data], check=True)
    symbols = evidence / "profile.json.syms.json"
    if symbols.is_file():
        stacks = summarize_stacks(profile, symbols)
        (evidence / "stacks.json").write_text(json.dumps(stacks))
    with (evidence / "report.txt").open("w") as stream:
        subprocess.run([perf, "report", "--stdio", "--children", "--percent-limit", "0.5",
                        "--call-graph", "none", "-i", data], env=environment, stdout=stream, check=True)
    receipt = dict(outcome="recorded", profile=validate_profile(profile), measurement=measurement)
    (evidence / "receipt.json").write_text(json.dumps(receipt, indent=2))
    return receipt


def record_gprofng(case, build, evidence, sampler):
    experiment = evidence / "cpu.er"
    argv = [sampler, "collect", "app", "-p", "hi", "-o", experiment,
            build["executable"], *case["argv"]]
    run = subprocess.run(argv, cwd=case["repository"], input=case["stdin"], capture_output=True)
    (evidence / "stdout").write_bytes(run.stdout)
    (evidence / "stderr").write_bytes(run.stderr)
    stdout = run.stdout
    if stdout.startswith(b"Creating experiment directory "):
        stdout = stdout.partition(b"\n")[2]
    for sort in ("i.totalcpu", "e.totalcpu"):
        with (evidence / f"{sort}.txt").open("w") as stream:
            subprocess.run([sampler, "display", "text", "-metrics", "e.totalcpu:i.totalcpu",
                            "-sort", sort, "-limit", "120", "-functions", experiment],
                           stdout=stream, check=True)
    return {"outcome": "recorded", "measurement": {
        "outcome": "success" if run.returncode == 0 else "error",
        "stdout": {"capture_hex": stdout.hex(), "truncated": False}}}


if __name__ == "__main__":
    import argparse
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("survey", "output", "sampler"):
        parser.add_argument(name, type=lambda value: Path(value).resolve())
    parser.add_argument("--high-frequency", action="store_true")
    main(**vars(parser.parse_args()))
