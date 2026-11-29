"""Measure graph work with independent changes in file packing, owner edges and sources."""

import argparse
import json
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[4]
sys.path.insert(0, str(ROOT / "tests/performance"))
from scenarios import hash_file, initialize_projection, prepare_fixture


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("initialization_binary", type=Path)
    parser.add_argument("baseline_counter", type=Path)
    parser.add_argument("candidate_counter", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True)
    for label, packing, omitted in (("20-files", 30, None), ("60-files", 10, None),
                                    ("source-only", 30, b"[relation "), ("no-sources", 30, b"[source]")):
        fixture = prepare_fixture(output / label, 600, packing)
        repo = fixture["repository"]
        if omitted:
            for path in (repo / "knowledge").glob("*.md"):
                lines = path.read_bytes().splitlines(keepends=True)
                # Keep byte counts fixed; preserve line terminators and Markdown heading structure.
                path.write_bytes(b"".join(b" " * (len(line) - 1) + b"\n" if line.startswith(omitted)
                                          else line for line in lines))
            if omitted == b"[relation ":
                fixture["counts"].update(edges=600, includes=0)
            else:
                fixture["counts"].update(edges=2400, source=0)
        initialize_projection(repo, str(args.initialization_binary.resolve()), full_audit=False)
        files = sorted((repo / "knowledge").glob("*.md")) + sorted((repo / "sources").glob("*.txt"))
        fixture["input_sha256"] = {str(path.relative_to(repo)): hash_file(path) for path in files}
        manifest = output / label / "input.json"
        manifest.write_text(json.dumps(dict(fixture, repository=str(repo)), sort_keys=True))
        for version, binary in (("base", args.baseline_counter), ("ranges", args.candidate_counter)):
            for scenario in ("full", "first"):
                case = output / f"{label}-{version}-{scenario}"
                subprocess.run([sys.executable, "-B", str(Path(__file__).with_name("measure.py")),
                                str(manifest), str(binary), scenario, str(case), "--cpu", "3"], check=True)
                row = json.loads((case / "sample.json").read_bytes())
                counters = dict(line.split("=") for line in row["stderr"].splitlines())
                with (output / "counters.jsonl").open("a") as stream:
                    print(json.dumps(dict(layout=label, version=version, scenario=scenario,
                                          inputs=fixture["counts"], counters={name: int(n) for name, n in counters.items()},
                                          oracle=row["validation"])), file=stream)


if __name__ == "__main__":
    main()
