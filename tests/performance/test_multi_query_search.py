"""Checks for the issue 123 measurement and ranking oracles."""

import unittest

from multi_query_search import (
    fuse, get_summary, merge_round_robin, recall_at_k, verify_profile, verify_response,
    get_cases, get_recall, run_separate, schedule,
)
from scenarios import encode_json


class MultiQuerySearchTests(unittest.TestCase):
    def test_round_robin_applies_one_limit(self):
        # Given: the lists have the same first result.
        # When / Then: the duplicate does not consume the second slot.
        self.assertEqual(merge_round_robin([["a", "b"], ["a", "c"]], 2), ["a", "b"])
        self.assertEqual(merge_round_robin([["a"], [], ["c", "a", "b"]], 5), ["a", "c", "b"])

    def test_recall_uses_unique_gold(self):
        # Given: two distinct answers are required.
        # When / Then: one matching answer covers half, even with repeated hits.
        self.assertEqual(recall_at_k(["b", "a"], {"a", "b"}, 1), 0.5)
        self.assertEqual(recall_at_k(["b", "b"], {"a", "b"}, 2), 0.5)

    def test_global_sum_rewards_overlapping_channels(self):
        # Given: the second result in both channels beats either leader on total weight.
        channels = {"question": [["b", "a"], ["c", "a"]]}
        # When: combine full rankings down to one result.
        summed, maximum = fuse(channels, 1)
        # Then: both scores include the two channels of this question.
        self.assertEqual(summed, ["a"])
        self.assertEqual(maximum, ["a"])

    def test_maximum_is_local_to_one_query(self):
        # Given: one answer is second twice, while two others win one question each.
        channels = {"first": [["c", "b"], ["c", "b"]], "second": [["d", "b"], ["d", "b"]]}
        # When: rank by sum and by the strongest individual question.
        summed, maximum = fuse(channels, 1)
        # Then: the sum rewards repeated relevance, the maximum breaks the tie by identifier.
        self.assertEqual(summed, ["b"])
        self.assertEqual(maximum, ["c"])

    def test_rejects_bad_process_or_channel(self):
        # Given: a complete hybrid response from one revision.
        result = get_success()
        # When / Then: only a complete successful process with cleared diagnostic passes.
        self.assertEqual(verify_response(result, None, True, 2, 2, ["a", "b"]), ["a", "b"])
        for bad in (dict(exit_code=1), dict(outcome="timeout"),
                    dict(stdout=dict(result["stdout"], truncated=True))):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                verify_response(result | bad, None, True, 2, 2)
        for diagnostic, hybrid in [(("probe",), True), (("failed",), True), (None, False)]:
            with self.subTest(diagnostic=diagnostic), self.assertRaises(ValueError):
                verify_response(result, diagnostic, hybrid, 2, 2)

    def test_rejects_invalid_rankings(self):
        # Given: duplicate, mixed revision, missing and reordered links.
        wrong = [get_success("a"), get_success("b", 3), get_success(None), get_success("c")]
        # When / Then: reject each discrepancy with the independently ranked list.
        for result in wrong:
            with self.subTest(result=result), self.assertRaises(ValueError):
                verify_response(result, None, True, 2, 2, ["a", "b"])
        with self.assertRaises(ValueError):
            verify_response(get_success(), None, True, 2, 2, ["b", "a"])

    def test_profile_requires_all_channels_and_actual_http(self):
        # Given: one text result and a full semantic list, with one observed winner.
        channels = [["a"], ["b", "a"]]
        logs = "http\nunique 2\ntx 2000000 1 0\n"
        # When / Then: count each request, channel and distinct candidate exactly once.
        profile = verify_profile(logs, channels, 2, 1, True, 1)
        self.assertEqual(profile["tx_ms"], 2)
        self.assertEqual(profile["http"], 1)
        for bad in (logs[5:], logs.replace("unique 2", "unique 1"), logs.replace("1 0", "2 0")):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                verify_profile(bad, channels, 2, 1, True, 1)
        with self.assertRaises(ValueError):
            verify_profile(logs, [["a"], ["b"]], 2, 1, True, 1)

    def test_rejects_duplicates_without_expected_list(self):
        # Given: both returned links refer to the same knowledge.
        result = get_success("a")
        # When / Then: reject duplicates even during warmup.
        with self.assertRaises(ValueError):
            verify_response(result, None, True, 2, 2)

    def test_separate_combines_fresh_processes(self):
        # Given: distinct times and peaks for two overlapping result sets.
        samples = iter([dict(ms=2, cpu_ms=1, rss=5, ids=["a", "b"]),
                        dict(ms=3, cpu_ms=2, rss=4, ids=["a", "c"])])
        reference = dict(singles=[["a", "b"], ["a", "c"]], separate=["a", "b"])
        # When: aggregate two individual searches.
        result = run_separate(lambda *args: next(samples), ["one", "two"], 2, reference)
        # Then: sum both times and keep the largest individual peak.
        self.assertEqual(result["ms"], 5)
        self.assertEqual(result["cpu_ms"], 3)
        self.assertEqual(result["rss"], 5)
        self.assertEqual(result["ids"], ["a", "b"])

    def test_recall_weights_each_question_equally(self):
        # Given: one of two requirements and the only requirement of another question are found.
        cases = {"main-0-3": {"gold": ["x", "y"]}, "main-1-3": {"gold": ["z"]}}
        refs = {name: dict(current=["x", "z"], separate=["x"], maximum=["z"]) for name in cases}
        # When: calculate recall on independent oracle rankings.
        scores = get_recall(cases, refs)
        # Then: different sizes of the gold sets do not bias the mean.
        self.assertEqual(scores["3"]["current"], [25, 75, 75, 75])
        self.assertEqual(scores["3"]["maximum"], [50, 50, 50, 50])

    def test_filtered_cases_only_run_in_their_own_series(self):
        # Given: a large corpus has both freshness filters in its case list.
        cases = get_cases() | dict(fresh=dict(queries=["search"]), stale=dict(queries=["search"]))
        # When: schedule ordinary and filtered calls together.
        planned = list(schedule(cases, 100_000))
        # Then: neither filter enters the ordinary series.
        self.assertEqual(len(planned), 1401)
        self.assertEqual(sum(name == "fresh" and variant == "filter"
                             for _, name, _, variant in planned), 3)

    def test_schedule_rotates_distinct_questions(self):
        # Given: the final ten-question set wraps around to the first question.
        cases = get_cases()
        # When: schedule all measurements on the smaller corpus.
        planned = list(schedule(cases, 10_000))
        # Then: both strategies start equally often for each case and limit.
        self.assertEqual(len(set(cases["main-17-10"]["queries"])), 10)
        self.assertEqual(cases["main-17-10"]["queries"][1], "QueryCandidates search_hash")
        for q in (1, 3, 10):
            for k in (5, 100):
                order = [variant for _, name, limit, variant in planned
                         if name.startswith("main-") and name.endswith(f"-{q}") and limit == k]
                self.assertEqual(order.count("current"), 108)
                self.assertEqual(order[::2].count("current"), 54)
                for index in range(18):
                    self.assertEqual(order[2 * index::36].count("current"), 3)

    def test_small_samples_have_no_tail_estimate(self):
        # Given: one hundred observations with increasing latency.
        samples = [dict(ms=i, cpu_ms=2, rss=i) for i in range(1, 101)]
        # When: aggregate all observations.
        summary = get_summary(samples)
        # Then: use nearest rank only for sufficiently large samples.
        self.assertEqual(summary, dict(n=100, p50_ms=50.5, p95_ms=95, cpu_ms=2, peak_bytes=100))
        self.assertIsNone(get_summary(samples[:-1])["p95_ms"])


def get_success(second="b", revision=2):
    links = [dict(element_id="a", revision=2)]
    if second:
        links.append(dict(element_id=second, revision=revision))
    response = encode_json(dict(ok=True, result=links))
    return dict(exit_code=0, outcome="success", stdout=dict(capture_hex=response.hex(), truncated=False))
