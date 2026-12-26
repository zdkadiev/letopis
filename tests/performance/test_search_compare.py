"""Independent checks for the issue 100 comparison."""

from collections import Counter
import json
from pathlib import Path
import sqlite3
import tempfile
import unittest
from unittest.mock import patch

from search_compare import QUESTIONS, run_search, schedule
from search_report import coverage, summarize


class ComparisonTests(unittest.TestCase):
    def test_schedule_balances_queries_and_rotates_the_first_binary(self):
        # Given: the fixed bilingual question set and both limits.
        questions = json.loads(QUESTIONS.read_text())
        # When: scheduling six passes of the comparison.
        calls = list(schedule(questions, 6))
        # Then: each binary leads twice per question and has 108 samples per limit.
        counts = Counter((limit, variant) for _, _, limit, variant in calls)
        self.assertEqual(len(counts), 6)
        self.assertEqual(set(counts.values()), {108})
        leads = Counter((index, limit, variant) for _, index, limit, variant in calls[::3])
        self.assertEqual(len(leads), 108)
        self.assertEqual(set(leads.values()), {2})

    def test_hybrid_rejects_an_ordinary_success_with_silent_fallback(self):
        # Given: a complete response whose provider never cleared the probe.
        with tempfile.TemporaryDirectory() as directory:
            repository = Path(directory)
            (repository / ".letopis").mkdir()
            with sqlite3.connect(repository / ".letopis/vectors.db") as vectors:
                vectors.execute("create table query_error(id integer primary key, at, error)")
            stdout = b'{"ok":true,"result":[{"element_id":"a.md"}]}'
            result = dict(exit_code=0, outcome="success", duration_seconds=.01,
                          stdout=dict(truncated=False, capture_hex=stdout.hex()),
                          resources=dict(cpu_seconds=dict(value=.002), peak_rss=dict(value=123)))
            # When: recording the same response in both modes.
            with patch("search_compare.measure_process", return_value=result):
                hybrid = run_search("cli", repository, "word", 1, True)
                text = run_search("cli", repository, "word", 1, False)
            # Then: only the disabled run is valid and reports the measured resources.
            self.assertEqual(hybrid["error"], "channel check failed")
            self.assertEqual(text["ids"], ["a.md"])
            self.assertEqual((text["ms"], text["cpu_ms"], text["rss"]), (10, 2, 123))

    def test_coverage_counts_requirements_and_stops_before_an_oversized_fragment(self):
        # Given: the first note supports two requirements and the last supports one.
        costs = {"a": 4, "b": 6, "c": 1}
        targets = ["a", "a", "c"]
        # When / Then: a prefix cannot skip the middle note to gain cheaper evidence.
        self.assertEqual(coverage(["a", "b", "c"], targets, costs, 3), 0)
        self.assertEqual(coverage(["a", "b", "c"], targets, costs, 5), 2 / 3)
        self.assertEqual(coverage(["a", "b", "c"], targets, costs, 11), 1)

    def test_failed_calls_do_not_qualify_for_tail_statistics(self):
        # Given: one failed call and 99 valid calls, including one empty response.
        rows = [dict(error="timeout")] + [
            dict(ms=i, cpu_ms=2, rss=100, ids=[] if i == 1 else ["a"]) for i in range(1, 100)]
        # When: adding one successful observation crosses the reporting threshold.
        small = summarize(rows)
        full = summarize(rows + [dict(ms=100, cpu_ms=2, rss=110, ids=["a"])])
        # Then: nearest rank uses only successes, including empty results.
        self.assertIsNone(small["p95"])
        self.assertEqual(full, dict(n=100, errors=1, empty=1, p50=50.5, p95=95, cpu=2, peak=110))
