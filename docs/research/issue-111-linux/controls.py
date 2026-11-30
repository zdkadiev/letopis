"""Linux issue 111. Generate matched synthetic check/status cases in a new directory."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import random
import shutil
import sqlite3
import sys
import time

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tests/performance"))
from historical import build_fragment
from scenarios import get_environment, initialize_projection, prepare_fixture, run_git, verify_build

COUNT = 256
SOURCE = b"".join(f"Source line {i:04d}.\n".encode() for i in range(1, COUNT + 1))
SUFFIX = b"x" * (1024 * 1024 - 1) + b"\n"
LAYOUTS = ("shared", "unique", "deep")


def source_path(layout, index):
    if layout == "shared":
        return "sources/aaaaaaaaaaaa-shared.txt"
    if layout == "unique":
        return f"sources/aaaaaaaaaaaa-{index:06d}.txt"
    return f"sources/aa/aa/aa/aaa/{index:06d}.txt"


def create_repository(output, layout, binary):
    fixture = prepare_fixture(output / layout, COUNT)
    repo = fixture["repository"]
    shutil.rmtree(repo / "sources")
    for shape in LAYOUTS:
        for path in sorted({repo / source_path(shape, i) for i in range(COUNT)}):
            path.parent.mkdir(exist_ok=True, parents=True)
            path.write_bytes(SOURCE)
    run_git(repo, "add", "-A", "--", "sources")
    tree = run_git(repo, "write-tree").decode().strip()
    rng = random.Random(65)
    index = 0
    for path in sorted((repo / "knowledge").glob("*.md")):
        count = path.read_bytes().count(b"## Synthetic knowledge")
        with path.open("wb") as stream:
            for _ in range(count):
                address = f"{source_path(layout, index)}#L{index + 1}-L{index + 1}"
                stream.write(build_fragment(index, address, tree, rng))
                index += 1
    assert index == COUNT
    initialize_projection(repo, binary)
    return repo, tree


def projection(repo, tree):
    with sqlite3.connect(f"file:{repo}/.letopis/cache.db?mode=ro", uri=True) as db:
        nodes = db.execute("select * from nodes order by id").fetchall()
        edges = db.execute("select * from edges order by source_id,target_id,type").fetchall()
        counts = dict(db.execute("select kind,count(*) from nodes group by kind"))
        assert counts == {"source": COUNT, "vertex": COUNT}
        assert len(edges) == COUNT and all(row[2] == "external" for row in edges)
        assert db.execute("select distinct source_snapshot from nodes where kind='vertex'").fetchall() == [(tree,)]
        revision, = db.execute("select revision from project").fetchone()
        return revision, hashlib.sha256(json.dumps([nodes, edges]).encode()).hexdigest()


def measure(binary, repo, command, expected, output):
    env = get_environment()
    with open(os.devnull, "rb") as inp, (output / "stdout").open("w+b") as out, (output / "stderr").open("w+b") as err:
        actions = [(os.POSIX_SPAWN_DUP2, f.fileno(), i) for i, f in enumerate((inp, out, err))]
        os.chdir(repo)
        start = time.perf_counter_ns()
        pid = os.posix_spawn(binary, [binary, command], env, file_actions=actions)
        _, status, usage = os.wait4(pid, 0)
        wall = (time.perf_counter_ns() - start) / 1e6
        os.chdir(ROOT)
        out.seek(0)
        err.seek(0)
        stdout, stderr = out.read(), err.read()
        if status or stderr or json.loads(stdout) != {"ok": True, "result": expected}:
            raise RuntimeError((status, stdout, stderr))
    return dict(wall_ms=wall, user_ms=usage.ru_utime * 1000, sys_ms=usage.ru_stime * 1000,
                rss_kib=usage.ru_maxrss, stdout=stdout.decode())


def main(output, build, cpu):
    pin = json.loads(build.read_text())
    verify_build(pin)
    binary = pin["executable"]
    output.mkdir(parents=True, exist_ok=False)
    os.sched_setaffinity(0, {cpu})
    repos = {}
    identities = {}
    for layout in LAYOUTS:
        repo, tree = create_repository(output, layout, binary)
        repos[layout] = repo
        revision, digest = projection(repo, tree)
        identities[layout] = dict(tree=tree, revision=revision, nodes_edges_sha256=digest)
    assert len({(item["tree"], item["revision"]) for item in identities.values()}) == 1
    metadata = dict(identities=identities, binary_sha256=pin["sha256"], commit=pin["product_commit"],
                    platform=platform.platform(), cpu=cpu, load=os.getloadavg(), source_bytes=len(SOURCE))
    (output / "manifest.json").write_text(json.dumps(metadata, indent=2))
    experiments = {"bytes": ("shared", "large"), "paths": ("shared", "unique"), "depth": ("unique", "deep")}
    with (output / "samples.jsonl").open("x") as samples:
        for experiment, arms in experiments.items():
            for command in ("check", "status"):
                for pair in range(5):
                    for arm in arms if pair % 2 == 0 else reversed(arms):
                        layout = "shared" if arm == "large" else arm
                        repo = repos[layout]
                        if experiment == "bytes":
                            (repo / source_path("shared", 0)).write_bytes(SOURCE + (SUFFIX if arm == "large" else b""))
                        expected = {"problems": []} if command == "check" else dict(
                            revision=identities[layout]["revision"], embedding_backlog=0, embedding_failed=0,
                            locks=[], problems=[])
                        row = measure(binary, repo, command, expected, output)
                        row.update(experiment=experiment, pair=pair, arm=arm, command=command)
                        samples.write(json.dumps(row) + "\n")
                        samples.flush()
                if experiment == "bytes":
                    (repos["shared"] / source_path("shared", 0)).write_bytes(SOURCE)
    for layout, repo in repos.items():
        assert projection(repo, tree) == (identities[layout]["revision"], identities[layout]["nodes_edges_sha256"])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("build", type=Path)
    parser.add_argument("--cpu", type=int, required=True)
    arguments = parser.parse_args()
    main(arguments.output.absolute(), arguments.build, arguments.cpu)
