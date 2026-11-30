"""Paired, warmed search timings on *disposable* initialized survey copies."""

import argparse
import csv
from contextlib import nullcontext
import hashlib
import json
import os
from pathlib import Path
import re
import resource
import shutil
import sqlite3
import statistics
import subprocess
import sys
import tempfile
import time
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[4] / "tests/performance"))
from contention import configure_provider, embed_lease
from provider import start_provider
from scenarios import get_environment


FIRST = "knowledge/part-0000.md#node-000000"


def invoke(binary, command, request, repo):
    started = time.perf_counter_ns()
    before = resource.getrusage(resource.RUSAGE_CHILDREN)
    result = subprocess.run([binary, *command], cwd=repo, input=json.dumps(request).encode(),
                            capture_output=True, env=ENVIRONMENT, timeout=300, check=True)
    wall = (time.perf_counter_ns() - started) / 1e6
    after = resource.getrusage(resource.RUSAGE_CHILDREN)
    response = json.loads(result.stdout)
    if response.get("ok") is not True or response.get("warnings") or result.stderr:
        raise ValueError(response)
    return response["result"], (wall, 1000 * (after.ru_utime - before.ru_utime),
                                1000 * (after.ru_stime - before.ru_stime)), hashlib.sha256(result.stdout).hexdigest()


def signed_vector_bits(node):
    return int.from_bytes(hashlib.shake_256(f"search-fixture:{node}".encode()).digest(48), "big")


def build_wide_vector(text):
    match = re.search(r"\bcase (\d{6})\b", text)
    if not match:
        raise ValueError("unexpected generated search text")
    bits = signed_vector_bits(int(match.group(1)))
    return [1.0 if (bits >> i) & 1 else -1.0 for i in range(384)]


def expected_ids(size, mode):
    if mode == "fts":
        return [FIRST]
    if mode == "fake-hybrid-384":
        # All norms are identical, so cosine order is exact integer Hamming distance.
        query = signed_vector_bits(0)
        nodes = sorted(range(size), key=lambda n: ((signed_vector_bits(n) ^ query).bit_count(), n))[:10]
    else:
        nodes = range(10)
    return [f"knowledge/part-{n // 30:04d}.md#node-{n:06d}" for n in nodes]


def paired(args, repo, size, mode, writer, provider=None):
    request = {"query": '"case 000000"', "limit": 10}
    with sqlite3.connect(f"file:{repo}/.letopis/cache.db?mode=ro", uri=True) as cache:
        counts = cache.execute("select count(*), sum(kind='source') from nodes").fetchone()
        assert counts == (2 * size, size)
        revision = cache.execute("select revision from project").fetchone()[0]
    ranked_ids = expected_ids(size, mode)
    expected_sha = None
    ratios = []
    for pair in range(args.pairs + 1):
        times = {}
        for label in (("before", "after") if pair % 2 else ("after", "before")):
            before_requests = provider.get_counters()["requests"] if provider else 0
            response, timing, digest = invoke(getattr(args, label), ["search"], request, repo)
            ids = [row["element_id"] for row in response]
            assert ids == ranked_ids, (ids, ranked_ids)
            assert all(row["revision"] == revision and row["flags"] == [] for row in response)
            if provider:
                assert provider.get_counters()["requests"] - before_requests == 1
            if expected_sha is None:
                expected_sha = digest
            assert digest == expected_sha
            if pair:
                writer.writerow([mode, size, pair, label, *(round(value, 3) for value in timing), digest])
            times[label] = timing[0]
        if pair:
            ratios.append(times["after"] / times["before"])
    print(mode, size, "median paired after/before", round(statistics.median(ratios), 4), flush=True)


def run_fake(args, repo, size, writer):
    # A new loopback identity requires a new drain; own the lease during initial readiness.
    config = repo / ".letopis/config.json"
    original = config.read_bytes()
    vectors = patch("provider.build_vector", build_wide_vector) if args.wide else nullcontext()
    with vectors, tempfile.TemporaryDirectory() as temporary, start_provider(Path(temporary) / "provider") as provider:
        configure_provider(repo, provider.url, True)
        try:
            with embed_lease(repo):
                invoke(args.before, ["search"], {"query": "", "limit": 1}, repo)
            invoke(args.before, ["embed", "--drain"], {}, repo)
            with sqlite3.connect(f"file:{repo}/.letopis/vectors.db?mode=ro", uri=True) as vectors:
                assert vectors.execute("select count(*) from vector_keys").fetchone() == (size,)
                assert vectors.execute("select count(*) from embed_failures").fetchone() == (0,)
            with embed_lease(repo):
                paired(args, repo, size, "fake-hybrid-384" if args.wide else "fake-hybrid", writer, provider)
        finally:
            config.write_bytes(original)


def run_init(args, writer):
    with tempfile.TemporaryDirectory(dir=args.fixtures.parent) as temporary:
        root = Path(temporary)
        template = root / "empty"
        template.mkdir()
        subprocess.run(["git", "init", "--quiet"], cwd=template, env=ENVIRONMENT, check=True)
        for pair in range(args.pairs + 1):
            for label in (("before", "after") if pair % 2 else ("after", "before")):
                repo = root / f"{pair}-{label}"
                shutil.copytree(template, repo)
                _, timing, digest = invoke(getattr(args, label), ["init"], {}, repo)
                if pair:
                    writer.writerow(["init", 0, pair, label, *(round(value, 3) for value in timing), digest])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("before", "after", "fixtures", "output"):
        parser.add_argument(name, type=lambda value: Path(value).resolve())
    parser.add_argument("--pairs", type=int, default=11)
    parser.add_argument("--sizes", type=int, nargs="+", default=[60, 10000, 100000])
    parser.add_argument("--fake", action="store_true", help="Use only an owned deterministic loopback provider.")
    parser.add_argument("--wide", action="store_true", help="Use 384-dimensional signed vectors for the fake provider.")
    parser.add_argument("--init", action="store_true", help="Measure init on separate empty repositories.")
    parser.add_argument("--cpu", type=int, default=7)
    args = parser.parse_args()
    os.sched_setaffinity(0, {args.cpu})
    with args.output.open("x") as stream:
        writer = csv.writer(stream, lineterminator="\n")
        writer.writerow(("mode", "nodes", "pair", "binary", "wall_ms", "user_ms", "system_ms", "stdout_sha256"))
        if args.init:
            run_init(args, writer)
            return
        for size in args.sizes:
            repo = args.fixtures / str(size)
            config = json.loads((repo / ".letopis/config.json").read_text())
            assert config["embedding_model"]["enabled"] is False
            invoke(args.before, ["search"], {"query": "", "limit": 1}, repo)
            if args.fake or args.wide:
                run_fake(args, repo, size, writer)
            else:
                paired(args, repo, size, "fts", writer)
            stream.flush()


if __name__ == "__main__":
    ENVIRONMENT = get_environment()
    main()
