"""Recompute the issue 100 tables from raw CLI observations and model token counts."""

from collections import defaultdict
import csv
import gzip
import json
import math
from pathlib import Path
import sqlite3
from statistics import mean, median
import sys

from scenarios import hash_file, write_json
from search_compare import QUESTIONS, schedule
from search_corpus import SIZES, embed

BUDGETS = (1024, 2048, 4096, 8000)


def coverage(ids, targets, costs, budget):
    selected = set()
    for element in ids:
        budget -= costs[element]
        if budget < 0:
            break
        selected.add(element)
    return sum(target in selected for target in targets) / len(targets)


def summarize(rows):
    valid = [row for row in rows if "error" not in row]
    times = sorted(row["ms"] for row in valid)
    count = len(valid)
    return dict(n=count, errors=len(rows) - count, empty=sum(not row["ids"] for row in valid),
                p50=median(times) if count else None,
                p95=times[math.ceil(.95 * count) - 1] if count >= 100 else None,
                cpu=median(row["cpu_ms"] for row in valid) if count else None,
                peak=max((row["rss"] for row in valid), default=None))


def get_costs(repository, ids):
    costs = {}
    with sqlite3.connect(repository / ".letopis/cache.db") as cache:
        for element in sorted(ids):
            start, end = cache.execute("select line_start,line_end from nodes where uri=?",
                                       (element,)).fetchone()
            path = repository / element.split("#")[0]
            lines = path.read_text().splitlines(keepends=True)
            fragment = "".join(lines[start - 1:end]).rstrip("\n")
            costs[element] = embed([fragment])["prompt_eval_count"]
    return costs


def get_samples(directory, questions):
    manifest = json.loads((directory / "manifest.json").read_text())
    if manifest["questions"] != hash_file(QUESTIONS):
        raise ValueError("question set changed")
    samples = {}
    expected = list(schedule(questions, 6))
    for size in SIZES:
        for mode in ("fts", "hybrid"):
            path = directory / f"{size}-{mode}.jsonl"
            with (path.open() if path.exists() else gzip.open(str(path) + ".gz", "rt")) as stream:
                rows = [json.loads(line) for line in stream]
            if [(r["iteration"], r["question"], r["limit"], r["variant"]) for r in rows] != expected:
                raise ValueError("incomplete or reordered samples")
            samples[size, mode] = rows
    return samples


def build_tables(samples, questions, costs):
    groups = defaultdict(list)
    for (size, mode), rows in samples.items():
        for row in rows:
            category = questions[row["question"]][0]
            for label in (category, "all"):
                groups[size, mode, row["limit"], label, row["variant"]].append(row)
    for (size, mode, limit, category, variant), rows in sorted(groups.items()):
        summary = summarize(rows)
        for budget in BUDGETS:
            by_question = defaultdict(list)
            for row in rows:
                if "error" not in row:
                    index = row["question"]
                    targets = questions[index][2].values()
                    by_question[index].append(coverage(row["ids"], targets, costs, budget))
            if len(by_question) != len({row["question"] for row in rows}):
                raise ValueError("question without successful observation")
            summary[budget] = 100 * mean(mean(scores) for scores in by_question.values())
        metrics = {str(k): round(v, 4) if isinstance(v, float) else v for k, v in summary.items()}
        yield dict(size=size, mode=mode, limit=limit, category=category, variant=variant, **metrics)


def main():
    directory = Path(sys.argv[1])
    questions = json.loads(QUESTIONS.read_text())
    samples = get_samples(directory, questions)
    token_file = directory / "tokens.json"
    if not token_file.exists():
        work = Path(sys.argv[2])
        ids = {uri for rows in samples.values() for row in rows for uri in row.get("ids", [])}
        costs = get_costs(work / str(max(SIZES)), ids)
        write_json(token_file, costs)
    tables = list(build_tables(samples, questions, json.loads(token_file.read_text())))
    writer = csv.DictWriter(sys.stdout, fieldnames=tables[0].keys(), lineterminator="\n")
    writer.writeheader()
    writer.writerows(tables)


if __name__ == "__main__":
    main()
