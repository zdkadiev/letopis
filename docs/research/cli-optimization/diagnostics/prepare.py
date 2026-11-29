"""Make private copies of initialized issue-111 fixtures for diagnostics comparisons."""
import argparse
import hashlib
import json
import shutil
import sqlite3
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[4] / "tests/performance"))
from scenarios import initialize_projection


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("initialized", type=Path, help="parent of the idle issue-111 fixture copies")
    parser.add_argument("survey", type=Path, help="survey directory containing corpus manifests")
    parser.add_argument("output", type=Path, help="new directory for private fixture copies")
    parser.add_argument("binary", type=Path, help="stock binary at the comparison base")
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=False)
    for size, name in ((60, "small"), (10000, "n10000"), (100000, "n100000-retry")):
        fixture = f"fixture-{size}"
        repo = args.output / fixture
        shutil.copytree(args.initialized / fixture, repo, symlinks=True)
        manifest = json.loads((args.survey / name / "corpus.json").read_text())
        if size == 100000:
            # A physical copy changes inodes. Verify every cached file before replacing
            # its synthetic fixture inode. This keeps the original projection revision.
            copy_file_identities(repo, manifest)
        else:
            initialize_projection(repo, str(args.binary.resolve()), full_audit=False)


def copy_file_identities(repo, manifest):
    with sqlite3.connect(repo / ".letopis/cache.db") as connection:
        rows = connection.execute("select path, size, mtime_ns, hash from files").fetchall()
        for path, size, mtime_ns, digest in rows:
            file = repo / path
            stat = file.stat()
            assert (stat.st_size, stat.st_mtime_ns) == (size, mtime_ns)
            assert hashlib.sha256(file.read_bytes()).hexdigest() == manifest["input_sha256"][path] == digest
            connection.execute("update files set inode=? where path=?", (stat.st_ino, path))


if __name__ == "__main__":
    main()
