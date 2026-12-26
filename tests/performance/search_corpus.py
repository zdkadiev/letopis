"""Generate deterministic distractors and cache their local Ollama embeddings."""

import hashlib
import json
from pathlib import Path
import shutil
import sqlite3
import subprocess
import struct
import sys
import urllib.request

from contention import embed_lease
from scenarios import ROOT, encode_json, get_environment, run_git

MODEL = "embeddinggemma:300m-qat-q4_0"
API = "http://127.0.0.1:11434/api"
BASE = "845edd537f5e58f4a9e6ce2d8841b20476955ed4"
REAL = 58
SIZES = (10_000, 100_000)
VECTOR = struct.Struct("<768f")
TOPICS = ("storage backup", "search logs", "build worker", "cache update",
          "source mirror", "Git branch", "release check", "status report",
          "service deployment", "database migration")


def heading(index):
    return f"{TOPICS[index % len(TOPICS)]} case{index:06d}"


def embed(texts):
    body = json.dumps(dict(model=MODEL, input=texts, truncate=False)).encode()
    with urllib.request.urlopen(API + "/embed", body, timeout=120) as response:
        result = json.load(response)
    if result["model"] != MODEL or len(result["embeddings"]) != len(texts):
        raise ValueError("unexpected embedding response")
    return result


def cache_vectors(directory):
    directory.mkdir(parents=True, exist_ok=True)
    for start in range(0, max(SIZES) - REAL, 128):
        texts = [heading(i) for i in range(start, min(start + 128, max(SIZES) - REAL))]
        path = directory / f"{start}.bin"
        if path.exists() and path.stat().st_size == len(texts) * VECTOR.size:
            continue
        vectors = embed(texts)["embeddings"]
        path.write_bytes(b"".join(VECTOR.pack(*vector) for vector in vectors))


def configure(repository, enabled):
    config = {"embedding_model": {"enabled": enabled, "provider": "ollama", "model": MODEL,
                                  "parameters": {"base_url": API}, "max_retries": 0}}
    (repository / ".letopis/config.json").write_bytes(encode_json(config))


def invoke(binary, repository, *command):
    response = subprocess.run([binary, *command], cwd=repository, env=get_environment(),
                              input=b"{}\n", capture_output=True, timeout=300)
    if response.returncode:
        raise ValueError(response.stdout, response.stderr)
    return json.loads(response.stdout)["result"]


def prepare_notes(work):
    repository = work / "notes"
    run_git(ROOT, "clone", "--quiet", "--no-checkout", "--local", str(ROOT), str(repository))
    run_git(repository, "checkout", "--quiet", "--detach", BASE)
    service = repository / ".letopis"
    service.mkdir(mode=0o700)
    (service / "ignore").write_text("/*\n!/letopis/\n!/synthetic/\n")
    configure(repository, True)
    with embed_lease(repository):
        result = invoke(work / "baseline", repository, "index")
        if result["invalid_files_updated"]:
            raise ValueError(result)
    invoke(work / "baseline", repository, "embed", "--drain")
    with sqlite3.connect(service / "vectors.db") as vectors:
        if vectors.execute("select count(*) from vector_keys").fetchone() != (REAL,):
            raise ValueError(invoke(work / "baseline", repository, "status"))


def synthetic_rows(directory, count):
    for start in range(0, count, 128):
        batch = (directory / f"{start}.bin").read_bytes()
        for index in range(start, min(start + 128, count)):
            offset = (index - start) * VECTOR.size
            digest = hashlib.sha256(heading(index).encode()).hexdigest()
            yield index + REAL + 1, digest, batch[offset:offset + VECTOR.size]


def prepare_size(work, size):
    repository = work / str(size)
    shutil.copytree(work / "notes", repository)
    directory = repository / "synthetic"
    directory.mkdir()
    count = size - REAL
    for start in range(0, count, 200):
        sections = [f'## {heading(i)} {{#n{i}}}\n<!-- letopis: {{"created_at":1792800000}} -->\n'
                    for i in range(start, min(start + 200, count))]
        (directory / f"{start}.md").write_text("\n".join(sections))
    run_git(repository, "add", "synthetic")
    service = repository / ".letopis"
    with embed_lease(repository):
        result = invoke(work / "baseline", repository, "index")
        if result["invalid_files_updated"]:
            raise ValueError(result)
    with sqlite3.connect(service / "vectors.db") as vectors:
        vectors.enable_load_extension(True)
        vectors.load_extension(str(work / "vec1.so"))
        vectors.enable_load_extension(False)
        for row, digest, vector in synthetic_rows(work / "embeddings", count):
            vectors.execute("insert into vector_keys(row_id,search_hash) values(?,?)", (row, digest))
            vectors.execute("insert into vector_index(rowid,vector) values(?,?)", (row, vector))
        vectors.execute("attach database ? as cache", (str(service / "cache.db"),))
        counts = vectors.execute("""
            select count(*), count(distinct search_hash) from cache.nodes
            join vector_keys using(search_hash) join vector_index on vector_index.rowid=vector_keys.row_id
        """).fetchone()
        if counts != (size, size):
            raise ValueError(counts)
    print(size, invoke(work / "baseline", repository, "status"), flush=True)


if __name__ == "__main__":
    work = Path(sys.argv[1]).resolve()
    cache_vectors(work / "embeddings")
    prepare_notes(work)
    for size in SIZES:
        prepare_size(work, size)
