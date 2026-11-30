"""Record three warm search commands on a disposable, initialized survey copy."""

import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path
from unittest.mock import patch
import subprocess
import tempfile

import paired
from contention import configure_provider, embed_lease
from provider import start_provider


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("binary", "repo", "output", "perf"):
        parser.add_argument(name, type=lambda value: Path(value).resolve())
    parser.add_argument("--fake", action="store_true")
    parser.add_argument("--wide", action="store_true")
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=False)
    os.sched_setaffinity(0, {7})
    paired.ENVIRONMENT = paired.get_environment()
    environment = dict(paired.ENVIRONMENT, LD_LIBRARY_PATH=str(args.perf.parents[1] / "lib"))
    with ExitStack() as stack:
        if args.fake or args.wide:
            if args.wide:
                stack.enter_context(patch("provider.build_vector", paired.build_wide_vector))
            temp = stack.enter_context(tempfile.TemporaryDirectory())
            provider = stack.enter_context(start_provider(Path(temp) / "provider"))
            config = args.repo / ".letopis/config.json"
            original = config.read_bytes()
            stack.callback(config.write_bytes, original)
            configure_provider(args.repo, provider.url, True)
            with embed_lease(args.repo):
                paired.invoke(args.binary, ["search"], {"query": "", "limit": 1}, args.repo)
            paired.invoke(args.binary, ["embed", "--drain"], {}, args.repo)
            stack.enter_context(embed_lease(args.repo))
        for repeat in range(3):
            request = {"query": '"case 000000"', "limit": 10}
            expected = paired.invoke(args.binary, ["search"], request, args.repo)[0]
            assert expected[0]["element_id"] == paired.FIRST and len(expected) == (10 if args.fake or args.wide else 1)
            data = args.output / f"{repeat}.data"
            result = subprocess.run([
                args.perf, "record", "-T", "--per-thread", "--user-callchains", "-e", "cpu-clock:u",
                "-F", "9999", "--call-graph", "dwarf", "-o", data, "--", args.binary, "search",
            ], cwd=args.repo, input=json.dumps(request).encode(), env=environment, capture_output=True, check=True)
            assert json.loads(result.stdout)["result"] == expected
            with (args.output / f"{repeat}.txt").open("w") as report:
                subprocess.run([args.perf, "report", "--stdio", "--children", "--percent-limit", "0.5",
                                "--call-graph", "none", "-i", data], stdout=report, env=environment, check=True)


if __name__ == "__main__":
    main()
