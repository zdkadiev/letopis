"""Issue 123. Check complete rankings, then measure unmodified CLI processes."""

import argparse
import csv
from functools import partial
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import itertools
import json
import math
from pathlib import Path
import platform
import shutil
import sqlite3
import statistics
import subprocess
import tempfile
import threading
import time
import urllib.request

from measure import measure_process
from scenarios import ROOT, encode_json, get_environment, hash_file, run_git, write_json
from search_corpus import API, BASE, MODEL, SIZES, TOPICS, VECTOR, configure, embed, invoke

CHECKS = ROOT / "docs/zkit/letopis/checks"
QUESTIONS = CHECKS / "issue-100/questions.json"
FOCUSED = CHECKS / "issue-123-rrf/focused.json"
BUILDS = ("baseline", "current", "p1", "p3", "p4", "p10", "diagnostic")
LIMITS = (5, 100)
WIDTHS = ("p1", "current", "p4")
DELAY = .100


def merge_round_robin(rankings: list[list[str]], limit: int) -> list[str]:
    ordered = {}
    for position in itertools.zip_longest(*rankings):
        for knowledge_id in position:
            if knowledge_id is not None:
                ordered[knowledge_id] = None
                if len(ordered) == limit:
                    return list(ordered)
    return list(ordered)


def recall_at_k(ranked_ids: list[str], gold_ids: set[str], limit: int) -> float:
    return len(gold_ids.intersection(ranked_ids[:limit])) / len(gold_ids)


def fuse(channels_by_text, limit):
    """Sum individual channel contributions and track the best two-channel query score."""
    totals, maxima = {}, {}
    for text in sorted(channels_by_text):
        local = {}
        for ids, weight in zip(channels_by_text[text], (.425, 1 - .425), strict=True):
            for rank, knowledge_id in enumerate(ids, 1):
                contribution = weight / (5 + rank)
                totals[knowledge_id] = totals.get(knowledge_id, 0.) + contribution
                local[knowledge_id] = local.get(knowledge_id, 0.) + contribution
        for knowledge_id, score in local.items():
            maxima[knowledge_id] = max(maxima.get(knowledge_id, 0.), score)

    def top(scores):
        return sorted(scores, key=lambda uid: (-scores[uid], uid))[:limit]

    return top(totals), top(maxima)


def verify_response(result, diagnostic, hybrid, revision, limit, expected=None):
    if result["outcome"] != "success" or result["exit_code"] or result["stdout"]["truncated"]:
        raise ValueError("unsuccessful process or truncated output", result["outcome"])
    if diagnostic != (None if hybrid else ("probe",)):
        raise ValueError("wrong embedding diagnostic")
    response = json.loads(bytes.fromhex(result["stdout"]["capture_hex"]))
    if not response["ok"] or response.get("warnings"):
        raise ValueError("invalid response")
    links = response["result"]
    ids = [link["element_id"] for link in links]
    if len(set(ids)) != len(links) or len(links) > limit:
        raise ValueError("duplicate or excess links")
    if any(link["revision"] != revision for link in links):
        raise ValueError("wrong revision")
    if expected is not None and ids != expected:
        raise ValueError("ordered IDs differ", ids, expected)
    return ids


def verify_profile(logs, channels, size, unique_queries, hybrid, observations):
    lines = logs.splitlines()
    http = lines.count("http")
    if http != unique_queries * hybrid or len(channels) != 2 * unique_queries:
        raise ValueError("wrong HTTP or channel count")
    if any(len(ids) != len(set(ids)) for ids in channels):
        raise ValueError("duplicate SQL row")
    if any(len(ids) != size * hybrid for ids in channels[1::2]):
        raise ValueError("incomplete semantic channel")
    unique = len(set(itertools.chain.from_iterable(channels)))
    if lines != ["http"] * http + [f"unique {unique}", lines[-1]]:
        raise ValueError("unexpected profiler output")
    marker, elapsed, observed, bindings = lines[-1].split()
    if marker != "tx" or int(observed) != observations or int(elapsed) <= 0:
        raise ValueError("invalid read interval or observation count")
    return dict(tx_ms=int(elapsed) / 1e6, unique=unique, http=http, observations=int(observed),
                bindings=int(bindings), fts=list(map(len, channels[::2])),
                semantic=list(map(len, channels[1::2])))


def get_summary(samples):
    elapsed = sorted(sample["ms"] for sample in samples)
    n = len(elapsed)
    return dict(n=n, p50_ms=statistics.median(elapsed),
                p95_ms=elapsed[math.ceil(.95 * n) - 1] if n >= 100 else None,
                cpu_ms=statistics.median(sample["cpu_ms"] for sample in samples),
                peak_bytes=max(sample["rss"] for sample in samples))


def get_cases():
    questions = json.loads(QUESTIONS.read_text())
    focused = json.loads(FOCUSED.read_text())
    cases = {}
    for i, (_, question, answers) in enumerate(questions):
        prompts = focused[i]["queries"]
        if prompts[0] != question or len(set(prompts)) != 3:
            raise ValueError("unexpected question or refinements")
        ten = [questions[(i + j) % len(questions)] for j in range(10)]
        for texts in ([question], prompts, [row[1] for row in ten]):
            gold = set(answers.values())
            if len(texts) == 10:
                gold = set().union(*(row[2].values() for row in ten))
            cases[f"main-{i}-{len(texts)}"] = dict(queries=texts, gold=sorted(gold))
    for q in (1, 3, 10):
        cases[f"common-{q}"] = dict(queries=list(TOPICS[:q]))
    cases["control"] = dict(queries=["search"])
    cases["duplicates"] = dict(queries=["search"] * 10)
    return cases


def inspect_corpus(work, size):
    repo = work / str(size)
    if repo.is_symlink() or run_git(repo, "rev-parse", "HEAD").decode().strip() != BASE:
        raise ValueError("expected an isolated issue 100 corpus")
    db = repo / ".letopis"
    if db.is_symlink() or any((db / name).is_symlink() for name in ("config.json", "vectors.db", "cache.db")):
        raise ValueError("linked corpus files")
    with sqlite3.connect(db / "vectors.db") as vectors:
        vectors.enable_load_extension(True)
        vectors.load_extension(str(work / "vec1.so"))
        vectors.enable_load_extension(False)
        vectors.execute("attach database ? as cache", (str(db / "cache.db"),))
        counts = vectors.execute("""
            select count(*), count(distinct search_hash),
                (select count(*) from cache.nodes where kind <> 'source'),
                (select count(*) from vector_keys), (select count(*) from vector_index)
            from cache.nodes join vector_keys using(search_hash)
            join vector_index on vector_index.rowid = vector_keys.row_id
        """).fetchone()
        if counts != (size,) * 5:
            raise ValueError("incorrect join", counts)
        bindings = vectors.execute("""
            select count(*) from cache.edges join cache.nodes on target_id = id where kind='source'
        """).fetchone()[0]
        digest = hashlib.sha256()
        for search_hash, vector in vectors.execute("""
            select search_hash, vector from vector_keys
            join vector_index on row_id=vector_index.rowid order by row_id
        """):
            if len(vector) != VECTOR.size:
                raise ValueError("wrong dimensions")
            digest.update(search_hash.encode() + vector)
        identity, = vectors.execute("select config_identity from meta").fetchone()
    return dict(size=size, bindings=bindings, identity=identity, content=digest.hexdigest(),
                vectors=hash_file(db / "vectors.db"))


def get_manifest(work, cases):
    original = json.loads((QUESTIONS.parent / "manifest.json").read_text())
    with urllib.request.urlopen(API + "/tags", timeout=10) as response:
        models = json.load(response)["models"]
    digest = next(model["digest"] for model in models if model["name"] == MODEL)
    if digest != original["model_digest"] or hash_file(QUESTIONS) != original["questions"]:
        raise ValueError("different model or questions")
    with urllib.request.urlopen(API + "/version", timeout=10) as response:
        version = json.load(response)["version"]
    corpora = [inspect_corpus(work, size) for size in SIZES]
    return dict(host=platform.platform(), python=platform.python_version(), ollama=version,
                rustc=subprocess.check_output(["rustc", "--version"], text=True).strip(),
                model=MODEL, model_digest=digest, corpus_revision=BASE, corpora=corpora,
                questions=hash_file(QUESTIONS), focused=hash_file(FOCUSED),
                cases=hashlib.sha256(encode_json(cases)).hexdigest(),
                builds={name: hash_file(work / name) for name in BUILDS})


def warm_revision(work, repository):
    # A new clone can publish different file metadata on the first refresh.
    run_search(work, repository, 0, False, "current", ["!!!"], 5, [])
    return get_revision(work, repository)


def get_revision(work, repository):
    status = invoke(work / "current", repository, "status")
    if status["problems"] or status["embedding_backlog"] or status["embedding_failed"]:
        raise ValueError("unhealthy corpus", status)
    return status["revision"]


def run_search(work, repo, revision, hybrid, binary, texts, limit, expected=None,
               *, dump=None, recheck=None):
    request = dict(query=texts[0]) if binary == "baseline" else dict(queries=texts)
    request["limit"] = limit
    if recheck is not None:
        request["filters"] = dict(needs_recheck=recheck)
    options = {}
    if dump:
        if dump.exists():
            raise FileExistsError(dump)
        options["environment"] = dict(get_environment(), CHANNELS=str(dump))
    with sqlite3.connect(repo / ".letopis/vectors.db") as vectors:
        vectors.execute("insert or replace into query_error(id,at,error) values(1,1,'probe')")
        vectors.commit()
        result = measure_process([work / binary, "search"], repo, encode_json(request), options)
        diagnostic = vectors.execute("select error from query_error").fetchone()
        vectors.execute("delete from query_error where error='probe'")
    ids = verify_response(result, diagnostic, hybrid, revision, limit, expected)
    if result["stderr"]["truncated"] or (not dump and result["stderr"]["bytes"]):
        raise ValueError("unexpected diagnostics")
    if dump:
        return ids, bytes.fromhex(result["stderr"]["capture_hex"]).decode()
    resources = result["resources"]
    return dict(ms=result["duration_seconds"] * 1000, cpu_ms=resources["cpu_seconds"]["value"] * 1000,
                rss=resources["peak_rss"]["value"], ids=ids)


def get_reference(search, directory, size, hybrid, name, texts, recheck=None):
    dump = directory / (name + ".jsonl")
    limit = 5 if recheck is not None else 100
    actual, logs = search("diagnostic", texts, limit, dump=dump, recheck=recheck)
    channels = [json.loads(line) for line in dump.read_text().splitlines()]
    unique = sorted(set(texts))
    observations = len(actual) if recheck is None else len(set(itertools.chain.from_iterable(channels)))
    profile = verify_profile(logs, channels, size, len(unique), hybrid, observations)
    pairs = dict(zip(unique, itertools.batched(channels, 2), strict=True))
    summed, maximum = fuse(pairs, limit)
    if recheck:
        summed = []  # All bindings are current in the frozen corpus.
    if actual != summed:
        raise ValueError("diagnostic ranking mismatch", name)
    single = {text: fuse({text: pair}, limit)[0] for text, pair in pairs.items()}
    ranked = [single[text] for text in texts]
    reference = dict(current=summed, maximum=maximum, singles=ranked,
                     separate=merge_round_robin(ranked, limit), profile=profile, dump=hash_file(dump))
    if len(texts) == 1:
        for k in LIMITS:
            bounded = [ids[:k] for ids in channels]
            reference[f"legacy{k}"] = fuse({texts[0]: bounded}, k)[0]
    return reference


def run_separate(search, texts, limit, reference):
    parts = [search("current", [text], limit, expected[:limit])
             for text, expected in zip(texts, reference["singles"], strict=True)]
    ids = merge_round_robin([part["ids"] for part in parts], limit)
    if ids != reference["separate"][:limit]:
        raise ValueError("round-robin mismatch")
    return dict(ids=ids, ms=sum(part["ms"] for part in parts),
                cpu_ms=sum(part["cpu_ms"] for part in parts),
                rss=max(part["rss"] for part in parts), parts=parts)


def schedule(cases, size):
    for iteration in range(6):
        for name, case in cases.items():
            texts = case["queries"]
            if not name.startswith(("main-", "common-")):
                continue
            index = int(name.split("-")[1])
            variants = ["baseline" if len(texts) == 1 else "separate", "current"]
            if (iteration + index) % 2:
                variants.reverse()
            for limit in LIMITS:
                for variant in variants:
                    yield iteration, name, limit, variant
        for limit in LIMITS:
            pair = ("control", "duplicates")
            for name in pair[::-1] if iteration % 2 else pair:
                yield iteration, name, limit, "current"
        if size == 100_000 and iteration < 3:
            filters = ["control", "fresh", "stale"]
            for name in filters[iteration:] + filters[:iteration]:
                yield iteration, name, 5, "filter"


def measure_matrix(search, cases, references, size, directory):
    path = directory / "samples.jsonl"
    completed = path.read_text().splitlines() if path.exists() else []
    with path.open("ab") as stream:
        for i, (iteration, name, limit, variant) in enumerate(schedule(cases, size)):
            labels = dict(iteration=iteration, case=name, limit=limit, variant=variant)
            if i < len(completed):
                if not labels.items() <= json.loads(completed[i]).items():
                    raise ValueError("incompatible schedule")
                continue
            texts = cases[name]["queries"]
            ref = references[name]
            if variant == "separate":
                sample = run_separate(search, texts, limit, ref)
            elif variant == "baseline":
                sample = search(variant, texts, limit, ref[f"legacy{limit}"])
            else:
                sample = search("current", texts, limit, ref["current"][:limit],
                                recheck=cases[name].get("recheck"))
            stream.write(encode_json(labels | sample))
            stream.flush()
            if i % 36 == 0:
                print(directory.name, i, iteration, name, flush=True)


def measure_widths(search, cases, references, path):
    with path.with_suffix(".partial").open("wb") as stream:
        for q in (3, 10):
            name = f"main-0-{q}"
            texts = cases[name]["queries"]
            expected = references[name]["current"][:5]
            builds = (*WIDTHS, f"p{q}")
            for iteration in range(-1, 4):
                for binary in builds[iteration:] + builds[:iteration]:
                    sample = search(binary, texts, 5, expected)
                    if iteration >= 0:
                        stream.write(encode_json(dict(sample, case=name, variant=binary,
                                                      iteration=iteration, limit=5)))
    Path(stream.name).rename(path)


def measure_fixed(work, repo, cases, references, directory):
    """Serve the same real vectors with constant latency on a private corpus clone."""
    responses = {}
    for q in (3, 10):
        for text in cases[f"main-0-{q}"]["queries"]:
            responses[text] = encode_json(dict(model=MODEL, embeddings=embed([text])["embeddings"]))

    class FixedProvider(BaseHTTPRequestHandler):
        def do_POST(self):
            request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            text, = request["input"]
            body = responses[text]
            time.sleep(DELAY)
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *args):
            pass

    with ThreadingHTTPServer(("127.0.0.1", 0), FixedProvider, bind_and_activate=False) as server:
        server.request_queue_size = 10
        server.server_bind()
        server.server_activate()
        clone = Path(tempfile.mkdtemp(dir=directory, prefix="controlled-"))
        shutil.copytree(repo, clone, dirs_exist_ok=True)
        config = clone / ".letopis/config.json"
        settings = json.loads(config.read_text())
        model = settings["embedding_model"]
        model["parameters"]["base_url"] = f"http://127.0.0.1:{server.server_port}/api"
        config.write_bytes(encode_json(settings))
        del model["enabled"]
        canonical = json.dumps(model, sort_keys=True, separators=(",", ":")).encode()
        with sqlite3.connect(clone / ".letopis/vectors.db") as vectors:
            vectors.execute("update meta set config_identity=?", (hashlib.sha256(canonical).hexdigest(),))
        thread = threading.Thread(target=server.serve_forever)
        thread.start()
        try:
            revision = warm_revision(work, clone)
            search = partial(run_search, work, clone, revision, True)
            measure_widths(search, cases, references, directory / "fixed.jsonl")
        finally:
            server.shutdown()
            thread.join()


def measure(work, output, cases, size, mode):
    hybrid = mode == "hybrid"
    repo = work / str(size)
    directory = output / f"{size}-{mode}"
    directory.mkdir(exist_ok=True)
    configure(repo, hybrid)
    revision = warm_revision(work, repo)
    search = partial(run_search, work, repo, revision, hybrid)
    if size == 100_000:
        cases = cases | dict(fresh=dict(queries=["search"], recheck=False),
                             stale=dict(queries=["search"], recheck=True))
    for binary in ("baseline", "current"):
        for limit in LIMITS:
            warm = search(binary, ["unindexedprobexyz"], limit)
            if len(warm["ids"]) != limit * hybrid:
                raise ValueError("unexpected warmup")
    path = directory / "references.json"
    if not path.exists():
        refs = {}
        dumps = Path(tempfile.mkdtemp(dir=directory, prefix="channels-"))
        for name, case in cases.items():
            print(directory.name, "reference", name, flush=True)
            refs[name] = get_reference(search, dumps, size, hybrid, name,
                                       case["queries"], case.get("recheck"))
        write_json(path, dict(revision=revision, cases=refs, dumps=dumps.name))
    saved = json.loads(path.read_text())
    if revision != saved["revision"]:
        raise ValueError("revision changed")
    refs = saved["cases"]
    if hybrid:
        if not (directory / "real.jsonl").exists():
            measure_widths(search, cases, refs, directory / "real.jsonl")
        if not (directory / "fixed.jsonl").exists():
            measure_fixed(work, repo, cases, refs, directory)
    measure_matrix(search, cases, refs, size, directory)
    if get_revision(work, repo) != revision:
        raise ValueError("changed publication")


def get_recall(cases, references):
    """Average over questions, using prefixes of the K=100 rankings."""
    scores = {}
    for q in ("1", "3", "10"):
        names = [name for name in cases if name.startswith("main-") and name.endswith("-" + q)]
        if not names:
            continue
        scores[q] = {}
        variants = ("legacy100", "current") if q == "1" else ("separate", "maximum", "current")
        for variant in variants:
            scores[q][variant] = [
                round(100 * statistics.mean(recall_at_k(references[name][variant],
                                                       set(cases[name]["gold"]), k)
                                            for name in names), 2)
                for k in (1, 5, 10, 100)
            ]
    return scores


def write_summary(output):
    rows = []
    cases = json.loads((output / "cases.json").read_text())
    recall = {}
    for size in SIZES:
        for mode in ("fts", "hybrid"):
            directory = output / f"{size}-{mode}"
            refs = json.loads((directory / "references.json").read_text())["cases"]
            recall[directory.name] = get_recall(cases, refs)
            series_names = ("samples", "real", "fixed") if mode == "hybrid" else ("samples",)
            for series in series_names:
                groups = {}
                for line in (directory / f"{series}.jsonl").read_text().splitlines():
                    sample = json.loads(line)
                    case = sample["case"]
                    scenario = case.split("-")[0] if series == "samples" else series
                    q = int(case.split("-")[-1]) if "-" in case else (10 if case == "duplicates" else 1)
                    group = (scenario, q, sample["limit"], sample["variant"])
                    groups.setdefault(group, []).append(sample)
                for (scenario, q, limit, variant), samples in sorted(groups.items()):
                    row = dict(size=size, mode=mode, scenario=scenario, q=q, k=limit, variant=variant)
                    for metric, number in get_summary(samples).items():
                        row[metric] = round(number, 3) if isinstance(number, float) else number
                    rows.append(row)
    write_json(output / "recall.json", recall)
    with (output / "summary.csv").open("x") as stream:
        writer = csv.DictWriter(stream, fieldnames=rows[0], lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--work", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--resume", action="store_true")
    args = parser.parse_args()
    work, output = args.work.resolve(), args.output.resolve()
    cases = get_cases()
    manifest = get_manifest(work, cases)
    path = output / "manifest.json"
    if args.resume:
        previous = json.loads(path.read_text())
        for new, old in zip(manifest["corpora"], previous["corpora"], strict=True):
            new["vectors"] = old["vectors"]  # File metadata changes with probe writes.
        if manifest != previous:
            raise ValueError("different workload, build, model or corpus")
    else:
        output.mkdir()
        write_json(path, manifest)
        write_json(output / "cases.json", cases)
    for size in SIZES:
        for mode in ("fts", "hybrid"):
            measure(work, output, cases, size, mode)
    write_summary(output)


if __name__ == "__main__":
    main()
