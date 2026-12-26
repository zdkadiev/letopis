"""Issue 100. Rotate locked CLI builds on an immutable corpus per scale."""

import json
import platform
import urllib.request
from pathlib import Path
import sqlite3
import sys

from measure import measure_process
from scenarios import ROOT, encode_json, hash_file, write_json
from search_corpus import API, BASE, MODEL, SIZES, configure, invoke

EVIDENCE = ROOT / "docs/zkit/letopis/checks/issue-100"
QUESTIONS = EVIDENCE / "questions.json"
VARIANTS = ("baseline", "or", "weighted")
LIMITS = (5, 100)


def run_search(binary, repository, query, limit, hybrid):
    # A successful query must clear the diagnostic. A silent fallback cannot pass.
    with sqlite3.connect(repository / ".letopis/vectors.db") as vectors:
        vectors.execute("insert or replace into query_error(id,at,error) values(1,1,'probe')")
        vectors.commit()
        result = measure_process([binary, "search"], repository,
                                 encode_json(dict(query=query, limit=limit)), {})
        diagnostic = vectors.execute("select error from query_error").fetchone()
    resources = result["resources"]
    row = dict(ms=result["duration_seconds"] * 1000, exit=result["exit_code"],
               cpu_ms=resources.get("cpu_seconds", {}).get("value"),
               rss=resources.get("peak_rss", {}).get("value"),
               cleared=diagnostic is None)
    if row["cpu_ms"] is not None:
        row["cpu_ms"] *= 1000
    if result["outcome"] != "success" or result["stdout"]["truncated"]:
        return dict(row, error=result["outcome"])
    response = json.loads(bytes.fromhex(result["stdout"]["capture_hex"]))
    if not response["ok"] or response.get("warnings") or not row["rss"]:
        return dict(row, error="invalid response or resources")
    ids = [link["element_id"] for link in response["result"]]
    if len(set(ids)) != len(ids) or len(ids) > limit:
        return dict(row, error="invalid result set")
    if diagnostic != (None if hybrid else ("probe",)) or (hybrid and len(ids) != limit):
        return dict(row, error="channel check failed")
    return dict(row, ids=ids)


def schedule(questions, passes):
    for iteration in range(passes):
        for index in range(len(questions)):
            for limit in LIMITS:
                offset = (index + iteration) % len(VARIANTS)
                for variant in VARIANTS[offset:] + VARIANTS[:offset]:
                    yield iteration, index, limit, variant


def measure(work, output, size, mode, passes):
    repository = work / str(size)
    hybrid = mode == "hybrid"
    questions = json.loads(QUESTIONS.read_text())
    configure(repository, hybrid)
    # Verify a semantic-only result and warm both limits before recording samples.
    for variant in VARIANTS:
        for limit in LIMITS:
            probe = run_search(work / variant, repository, "unindexedprobexyz", limit, hybrid)
            if "error" in probe or bool(probe["ids"]) != hybrid:
                raise ValueError(probe)
    with (output / f"{size}-{mode}.jsonl").open("xb") as stream:
        for iteration, index, limit, variant in schedule(questions, passes):
            sample = run_search(work / variant, repository, questions[index][1], limit, hybrid)
            sample.update(iteration=iteration, question=index, limit=limit, variant=variant)
            stream.write(encode_json(sample))
            stream.flush()
    with sqlite3.connect(repository / ".letopis/vectors.db") as vectors:
        vectors.execute("delete from query_error where error='probe'")
    status = invoke(work / "baseline", repository, "status")
    if status["problems"] or status["embedding_backlog"] or status["embedding_failed"]:
        raise ValueError(status)


def main():
    work = Path(sys.argv[1]).resolve()
    output = Path(sys.argv[2]).resolve()
    output.mkdir()
    with urllib.request.urlopen(API + "/tags", timeout=10) as response:
        models = json.load(response)["models"]
    digest = next(model["digest"] for model in models if model["name"] == MODEL)
    write_json(output / "manifest.json", dict(
        host=platform.platform(), model_digest=digest,
        base=BASE, model=MODEL, questions=hash_file(QUESTIONS),
        builds={name: hash_file(work / name) for name in VARIANTS},
        vectors={size: hash_file(work / str(size) / ".letopis/vectors.db") for size in SIZES}))
    for size in SIZES:
        for mode in ("fts", "hybrid"):
            measure(work, output, size, mode, 6)


if __name__ == "__main__":
    main()
