"""Linux/glibc phase snapshots of a pinned release on copied synthetic check/status cases."""
from contextlib import closing
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys


def collect(survey, output, initialized_copy=None):
    sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tests/performance"))
    from scenarios import get_environment, hash_file, prepare_scenario, verify_build
    from report import validate_result, verify_projection_counts

    build = json.loads((survey / "build.json").read_text())
    fixture = json.loads((survey / "corpus.json").read_text())
    verify_build(build)
    fixture["repository"] = Path(fixture["repository"])
    if fixture["options"]["seed"] != 65 or fixture["counts"]["knowledge"] not in (10000, 100000):
        raise ValueError("expected 10k or 100k seed-65 survey")
    config = json.loads((fixture["repository"] / ".letopis/config.json").read_text())
    if config["embedding_model"]["enabled"] is not False:
        raise ValueError("expected disabled embeddings")
    fixture["binary"] = build["executable"]
    output.mkdir(mode=0o700, parents=True)
    helper = output / "probe.so"
    subprocess.run(["cc", "-shared", "-g", "-fPIC", "-x", "c", "-o", helper, "-"],
                   input=b"#include <malloc.h>\nstruct mallinfo2 probe_heap(void){return mallinfo2();}\n",
                   check=True)
    script = Path(__file__).resolve()
    for command in ("check", "status"):
        if initialized_copy:
            if initialized_copy == fixture["repository"].resolve():
                raise ValueError("supply a separate private initialized copy")
            case = dict(repository=initialized_copy, stdin=b"{}\n",
                        expected=dict(command=command, counts=fixture["counts"]))
            if json.loads((initialized_copy / ".letopis/config.json").read_text()) != config:
                raise ValueError("copy configuration differs from survey")
            revision = get_revision(initialized_copy)
            if revision is None:
                raise ValueError("expected published revision")
            verify_projection_counts(case)
            hashes = {key: hash_file(initialized_copy / key) for key in fixture["input_sha256"]}
        else:
            case = prepare_scenario(fixture, command, output / (command + "-repo"))
            hashes = case["state_hashes"]
        if hashes != fixture["input_sha256"]:
            raise ValueError("copied input hashes differ")
        directory = output / command
        directory.mkdir()
        (directory / "stdin").write_bytes(case["stdin"])
        environment = dict(get_environment(), DEBUGINFOD_URLS="", PROBE_DIR=str(directory),
                           PROBE_SO=str(helper), PROBE_COMMAND=command)
        argv = ["gdb", "-nx", "-q", "-batch", build["executable"],
                "-ex", f"python exec(compile(open({str(script)!r}).read(), {str(script)!r}, 'exec'))"]
        with (directory / "gdb.log").open("w") as log:
            subprocess.run(argv, env=environment, cwd=case["repository"], stdout=log,
                           stderr=subprocess.STDOUT, check=True, timeout=120)
        receipt = validate_result(case, {"outcome": "success", "stdout": {
            "truncated": False, "capture_hex": (directory / "stdout").read_bytes().hex()}})
        if initialized_copy:
            after = get_revision(initialized_copy)
            if revision != after:
                raise ValueError("observed revision changed")
            receipt.update(revision=after, verified_input_hashes=len(hashes),
                           cpus=sorted(os.sched_getaffinity(0)))
        (directory / "oracle.json").write_text(json.dumps(receipt, indent=2))
        if not receipt["valid"]:
            raise ValueError(receipt)


def get_revision(repository):
    uri = (repository / ".letopis/cache.db").as_uri() + "?mode=ro"
    with closing(sqlite3.connect(uri, uri=True)) as connection:
        return connection.execute("select revision from project").fetchone()[0]


def record(gdb):
    import shlex
    directory = Path(os.environ["PROBE_DIR"])
    for setting in ("pagination off", "confirm off", "language c", "disable-randomization off"):
        gdb.execute("set " + setting)
    gdb.execute("set environment LD_PRELOAD " + os.environ["PROBE_SO"])
    gdb.execute("tbreak main")
    run = [os.environ["PROBE_COMMAND"], "<", str(directory / "stdin"), ">", str(directory / "stdout")]
    gdb.execute("run " + " ".join(shlex.quote(arg) if arg not in ("<", ">") else arg for arg in run))
    pid = gdb.selected_inferior().pid
    snapshots = []
    def snapshot(phase):
        status = Path(f"/proc/{pid}/status").read_text().splitlines()
        info = gdb.parse_and_eval("probe_heap()")
        sample = {line.split(":")[0]: int(line.split()[1]) for line in status
                  if line.startswith(("VmRSS:", "VmHWM:"))}
        sample.update({key: int(info[key]) for key in ("uordblks", "hblkhd", "fordblks")})
        snapshots.append(dict(phase=phase, **sample))

    # Use actual out-of-line symbol entries. main supplies the PIE relocation.
    binary = gdb.current_progspace().filename
    table = subprocess.check_output(["nm", "-C", binary], text=True)
    symbols = {name: int(offset, 16) for line in table.splitlines()
               if len(parts := line.split(maxsplit=2)) == 3 and parts[1] in ("t", "T")
               for offset, _, name in [parts]}
    base = int(gdb.parse_and_eval("(unsigned long)&main")) - symbols["main"]
    storage = "<letopis::storage::cache::CacheStorage as letopis::service::StorageRead>::"
    stops = {}
    def add(name, label):
        address = base + symbols[name]
        stops[address] = (gdb.Breakpoint(f"*{address:#x}"), label)
    add("letopis::service::utils::CheckObservations::collect_check_problems", "diagnostics")
    for name in ("nodes_get", "edges_get_by_source_id", "files_get"):
        add(storage + name, name)
    add("letopis::domain::validation::find_graph_problems", "domain")
    add("<letopis::service::provenance::ProvenanceService<F> as "
        "letopis::service::SourceProvenance>::observe_sources_batch", "first_batch")
    active = False
    while gdb.selected_inferior().pid:
        gdb.execute("continue", to_string=True)
        if not gdb.selected_inferior().pid:
            break
        bp, label = stops[int(gdb.parse_and_eval("(unsigned long)$pc"))]
        if label == "diagnostics":
            active = True
        if not active:
            continue
        snapshot(label + "_entry")
        if label == "first_batch":
            for breakpoint, _ in stops.values():
                breakpoint.enabled = False
        elif label != "diagnostics":
            gdb.execute("finish", to_string=True)
            snapshot(label + "_return")
    if int(gdb.parse_and_eval("$_exitcode")) != 0:
        raise RuntimeError("inferior exited with error")
    (directory / "memory.json").write_text(json.dumps(snapshots, indent=2))
    expected = ("diagnostics nodes_get edges_get_by_source_id files_get domain "
                "nodes_get edges_get_by_source_id first_batch").split()
    if [r["phase"][:-6] for r in snapshots if r["phase"].endswith("_entry")] != expected:
        raise ValueError("unexpected diagnostic phase sequence")


try:
    import gdb
except ImportError:
    if __name__ == "__main__":
        collect(*(Path(arg).resolve() for arg in sys.argv[1:]))
else:
    record(gdb)
