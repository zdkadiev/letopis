"""Comparison contracts with literal statistics and real evidence/fixture files."""

import json
import subprocess
import sys
import threading
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from compare import (freeze_build, run_comparison, summarize_comparison,
                     run_probe_series, run_profile_probe, verify_equivalent_cases, verify_frozen_build)
from scenarios import (hash_file, prepare_fixture, prepare_scenario, read_product_inputs,
                       run_git, write_json)
from report import validate_result
from measure import measure_process


class ComparisonTests(unittest.TestCase):
    def test_initialization_does_not_retry_censored_side_but_finishes_feasible_side(self):
        # Given: before times out once while all after-side probes remain feasible.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            args = SimpleNamespace(stage="initialization", timeout=120, nodes=1000)
            cases = {side: {"name": "check", "side": side} for side in ("before", "after")}
            calls, rows = [], []
            def probe(args, case, build, output, index):
                calls.append(case["side"])
                return _record(120 if case["side"] == "before" else 1,
                               "timeout" if case["side"] == "before" else "success")
            # When: the three-attempt initialization schedule executes.
            with (root / "samples.jsonl").open("wb") as stream, \
                    patch("compare.prepare_pair", return_value=cases), \
                    patch("compare.verify_frozen_build"), \
                    patch("compare.run_probe", side_effect=probe):
                run_probe_series(args, {"before": {}, "after": {}}, {}, root, stream, rows, "check")
            # Then: one censored attempt stays durable and the feasible side gets three.
            self.assertEqual(calls, ["before", "after", "after", "after"])
            saved = [json.loads(line) for line in (root / "samples.jsonl").read_text().splitlines()]
            self.assertEqual([row["outcome"] for row in saved], ["timeout", "success", "success", "success"])
            self.assertEqual([row["pair"] for row in saved], [0, 0, 1, 2])

    def test_initialization_keeps_correctness_failures_visible_without_censoring_them(self):
        # Given: successful transports have invalid outputs rather than timeouts.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            args = SimpleNamespace(stage="initialization", timeout=120, nodes=1000)
            cases = {side: {"name": "check"} for side in ("before", "after")}
            rows = []
            record = dict(_record(1), validation={"valid": False, "reason": "wrong output"})
            # When: the initialization schedule observes these independent failures.
            with (root / "samples.jsonl").open("wb") as stream, \
                    patch("compare.prepare_pair", return_value=cases), \
                    patch("compare.verify_frozen_build"), \
                    patch("compare.run_probe", side_effect=lambda *args: dict(record)):
                run_probe_series(args, {"before": {}, "after": {}}, {}, root, stream, rows, "check")
            # Then: all six actual correctness failures remain available for diagnosis.
            self.assertEqual(len(rows), 6)
            self.assertTrue(all(not row["validation"]["valid"] for row in rows))

    def test_interrupted_contention_is_flushed_before_next_schedule(self):
        # Given: an interrupted owned baseline inside the composite contention probe.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            _, pin = _freeze(root)
            args = _args(root, pin)
            args.stage = "contention"
            cancellation = threading.Event()
            cancellation.set()
            def interrupt_call(argv, cwd, data, options):
                return measure_process(argv, cwd, data, dict(options, cancel_event=cancellation))
            # When: the cancellation reaches the campaign's composite boundary.
            with patch("contention.measure_process", side_effect=interrupt_call):
                with self.assertRaises(KeyboardInterrupt):
                    run_comparison(args)
            # Then: a censored measured attempt is durable and no later side starts.
            rows = [json.loads(line) for line in (args.evidence / "samples.jsonl").read_text().splitlines()]
            self.assertEqual(rows[-1]["phase"], "measured")
            self.assertEqual(rows[-1]["outcome"], "interrupted")
            self.assertFalse(rows[-1]["validation"]["valid"])
            self.assertFalse((args.evidence / "probe-check-0-after").exists())

    def test_failed_required_counter_marks_profile_campaign_incomplete(self):
        # Given: valid profile/control calls but a real counter process times out.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            _, pin = _freeze(root)
            args = _args(root, pin)
            args.stage = "profiles"
            # When: running the campaign with only expensive instrumentation replaced.
            with patch("profile.record_profile", side_effect=_record_fixture_profile), \
                    patch("profile.record_git_calls", side_effect=_record_failed_counter):
                result = run_comparison(args)
            # Then: failed required observations cannot produce a complete campaign.
            self.assertEqual(result["outcome"], "incomplete")
            series = next(row for row in result["series"] if row["phase"] == "measured")
            self.assertEqual(series["before"]["failures"], 1)
            self.assertEqual(series["after"]["failures"], 1)

    def test_interrupted_required_counter_is_flushed_before_next_profile(self):
        # Given: valid profile/control calls followed by a cancelled owned counter.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            _, pin = _freeze(root)
            args = _args(root, pin)
            args.stage = "profiles"
            def interrupted_counter(case, build, output):
                return _record_failed_counter(case, build, output, interrupted=True)
            # When: the required counter observation is interrupted.
            with patch("profile.record_profile", side_effect=_record_fixture_profile), \
                    patch("profile.record_git_calls", side_effect=interrupted_counter):
                with self.assertRaises(KeyboardInterrupt):
                    run_comparison(args)
            # Then: its censored attempt is durable and no after-side profile starts.
            rows = [json.loads(line) for line in (args.evidence / "samples.jsonl").read_text().splitlines()]
            self.assertEqual(rows[-1]["outcome"], "interrupted")
            self.assertEqual(rows[-1]["counter_outcome"], "interrupted")
            self.assertFalse(rows[-1]["validation"]["valid"])
            self.assertFalse((args.evidence / "probe-check-0-after").exists())

    def test_invalid_counter_output_rejects_an_otherwise_valid_profile_probe(self):
        # Given: a counter process exits successfully with incorrect CLI output.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            _, pin = _freeze(root)
            fixture = prepare_fixture(root / "fixture", 60)
            case = prepare_scenario(fixture, "check", root / "case")
            def invalid_counter(case, build, output):
                return _record_failed_counter(case, build, output, invalid=True)
            # When: independent validation rejects the required counter's output.
            with patch("profile.record_profile", side_effect=_record_fixture_profile), \
                    patch("profile.record_git_calls", side_effect=invalid_counter):
                record = run_profile_probe(_args(root, pin), case, pin, root / "probe", 0)
            # Then: successful transport does not establish a valid profile probe.
            self.assertEqual(record["counter_outcome"], "success")
            self.assertFalse(record["counter_validation"]["valid"])
            self.assertFalse(record["validation"]["valid"])

    def test_valid_required_counter_keeps_profile_probe_valid(self):
        # Given: valid ordinary/profile and counter calls on the same fixture.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            _, pin = _freeze(root)
            fixture = prepare_fixture(root / "fixture", 60)
            case = prepare_scenario(fixture, "check", root / "case")
            # When: all mandatory observations validate independently.
            with patch("profile.record_profile", side_effect=_record_fixture_profile), \
                    patch("profile.record_git_calls", side_effect=_record_valid_counter):
                record = run_profile_probe(_args(root, pin), case, pin, root / "probe", 0)
            # Then: counter failure handling leaves a successful probe usable.
            self.assertEqual(record["counter_outcome"], "success")
            self.assertTrue(record["counter_validation"]["valid"])
            self.assertTrue(record["validation"]["valid"])

    def test_successful_medians_exclude_censored_and_invalid_attempts(self):
        # Given: known successful times and independently invalid attempts.
        before = [_record(value) for value in (2, 4, 6)] + [_record(120, "timeout")]
        after = [_record(value) for value in (1, 2, 3)] + [_record(600, "nonzero")]
        after.append(dict(_record(400), validation={"valid": False}))
        # When: comparing successful distributions.
        summary = summarize_comparison(before, after)
        # Then: independently known medians and speedup, never censored durations.
        self.assertEqual(summary["before_median_seconds"], 4.0)
        self.assertEqual(summary["after_median_seconds"], 2.0)
        self.assertEqual(summary["speedup"], 2.0)
        self.assertEqual(summary["reduction_percent"], 50.0)
        self.assertEqual(summary["before"]["failures"], 1)
        self.assertEqual(summary["after"]["failures"], 2)

    def test_all_failures_have_no_speedup(self):
        # Given: only a censored attempt on one side.
        before, after = [_record(120, "timeout")], [_record(1)]
        # When: summarizing incomplete coverage.
        summary = summarize_comparison(before, after)
        # Then: no invented median or ratio is reported.
        self.assertIsNone(summary["before_median_seconds"])
        self.assertIsNone(summary["speedup"])

    def test_freeze_survives_checkout_change_but_rejects_archived_source_tamper(self):
        # Given: a frozen clean product built through the release builder.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            source, pin = _freeze(root)
            # When: the working checkout changes after the freeze.
            (source / "src/main.rs").write_text("changed checkout")
            verify_frozen_build(pin)
            archived = Path(pin["source_archive"]) / "src/main.rs"
            archived.chmod(0o600)
            archived.write_text("altered archive")
            # Then: old checkout drift is allowed, old archived input drift is not.
            with self.assertRaises(ValueError):
                verify_frozen_build(pin)

    def test_modified_binary_and_original_receipt_are_rejected(self):
        # Given: an authentic freeze receipt and executable.
        with tempfile.TemporaryDirectory() as directory:
            _, pin = _freeze(Path(directory).resolve())
            binary = Path(pin["executable"])
            original = binary.read_bytes()
            # When / Then: binary and original release receipt drift fail separately.
            binary.chmod(0o755)
            binary.write_bytes(b"changed")
            with self.assertRaises(ValueError):
                verify_frozen_build(pin)
            binary.write_bytes(original)
            receipt = Path(pin["release_receipt"])
            receipt.chmod(0o600)
            receipt.write_text("{}")
            with self.assertRaises(ValueError):
                verify_frozen_build(pin)

    def test_handwritten_executable_hash_is_not_a_frozen_build(self):
        # Given: a hand-written pin without archived sources/release provenance.
        with tempfile.TemporaryDirectory() as directory:
            binary = Path(directory) / "binary"
            binary.write_bytes(b"arbitrary")
            # When / Then: an arbitrary executable cannot enter the campaign.
            with self.assertRaises(ValueError):
                verify_frozen_build({"executable": str(binary), "sha256": hash_file(binary)})

    def test_fixture_content_and_oracle_drift_are_rejected(self):
        # Given: equal generated fixtures, copied independently.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            fixture = prepare_fixture(root / "fixture", 60)
            first = prepare_scenario(fixture, "inspect", root / "first")
            second = prepare_scenario(fixture, "inspect", root / "second")
            verify_equivalent_cases(first, second)
            # When / Then: actual bytes and independently frozen expectations matter.
            path = second["repository"] / "knowledge/part-0000.md"
            original = path.read_bytes()
            path.write_bytes(original + b"drift")
            with self.assertRaises(ValueError):
                verify_equivalent_cases(first, second)
            path.write_bytes(original)
            second["expected"]["inspection"]["lines"] = [1, 1]
            with self.assertRaises(ValueError):
                verify_equivalent_cases(first, second)

    def test_search_equivalence_only_normalizes_the_single_query_field(self):
        # Given: equivalent frozen requests using the two search protocols.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            fixture = prepare_fixture(root / "fixture", 60)
            before = prepare_scenario(fixture, "search", root / "before")
            after = prepare_scenario(fixture, "search", root / "after")
            before["stdin"] = b'{"query":"000000","limit":10}'

            # When / Then: the same search can be compared in either direction.
            verify_equivalent_cases(before, after)
            verify_equivalent_cases(after, before)

            # When / Then: different strings, limits, extra fields or queries still invalidate the pair.
            for request in [
                {"queries": ["different"], "limit": 10},
                {"queries": ["000000"], "limit": 1},
                {"queries": ["000000", "second"], "limit": 10},
                {"queries": ["000000"], "limit": 10, "filters": {}},
                {"queries": ["000000"], "query": "000000", "limit": 10},
            ]:
                with self.subTest(request=request), self.assertRaisesRegex(ValueError, "stdin"):
                    verify_equivalent_cases(before, dict(after, stdin=json.dumps(request).encode()))

    def test_frozen_search_protocol_is_selected_independently_for_each_side(self):
        # Given: the candidate predates the search rename but both builds emit check problems.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            _, before = _freeze(root / "before")
            _, after = _freeze(root / "after", search_field="query")
            args = _args(root, before)
            args.after = Path(after["receipt"])
            args.after_search_field = "query"
            args.scenarios = ["search", "refresh_one"]
            args.pairs = 1

            # When: first publication, projection repair and measured queries use strict binaries.
            result = run_comparison(args)

            # Then: both builds accept the original and modified tokens in their own formats.
            self.assertEqual(result["outcome"], "complete")
            rows = [json.loads(line) for line in (args.evidence / "samples.jsonl").read_text().splitlines()]
            self.assertEqual([row["name"] for row in rows if row["phase"] == "measured"],
                             ["search", "search", "refresh_one", "refresh_one"])
            self.assertTrue(all(row["validation"]["valid"] for row in rows))

    def test_check_only_cli_campaign_initializes_two_query_only_builds(self):
        # Given: two old releases require a scalar search string even for check-only setup.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            _, pin = _freeze(root, check_field="errors", search_field="query")
            evidence = root / "comparison"
            runner = Path(__file__).with_name("compare.py")
            arguments = [sys.executable, "-B", str(runner), "--stage", "timings", "--pairs", "1",
                         "--before", pin["receipt"], "--after", pin["receipt"], "--scenarios", "check",
                         "--before-check-field", "errors", "--after-check-field", "errors",
                         "--before-search-field", "query", "--after-search-field", "query",
                         "--evidence", str(evidence)]

            # When: the documented overrides are supplied to the comparison command.
            completed = subprocess.run(arguments, capture_output=True, text=True, check=False)

            # Then: publication succeeds on both sides and the check series completes.
            self.assertEqual(completed.returncode, 0, completed.stderr + completed.stdout)
            self.assertEqual(json.loads((evidence / "summary.json").read_text())["outcome"], "complete")
            settings = json.loads((evidence / "manifest.json").read_text())["settings"]
            self.assertEqual([settings["before_search_field"], settings["after_search_field"]], ["query", "query"])

    def test_independent_inspect_oracle_rejects_self_consistent_wrong_fragment(self):
        # Given: a real generated anchor and its oracle, frozen before invocation.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            fixture = prepare_fixture(root / "fixture", 60)
            case = prepare_scenario(fixture, "inspect", root / "case")
            wrong = dict(case["expected"]["inspection"], lines=[1, 1])
            response = {"ok": True, "result": {"snapshot": fixture["source_tree"],
                        "elements": {case["expected"]["id"]: wrong}}}
            # When: validating a successful transport with the wrong fragment.
            result = validate_result(case, _measurement(response))
            # Then: transport success cannot substitute for addressed-byte correctness.
            self.assertFalse(result["valid"])

    def test_orchestration_alternates_order_and_flushes_each_attempt(self):
        # Given: equivalent frozen binaries on either side of the check field rename.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            _, before = _freeze(root / "before", check_field="errors", search_field="query")
            _, after = _freeze(root / "after")
            args = _args(root, before)
            args.before_check_field = "errors"
            args.before_search_field = "query"
            args.after = Path(after["receipt"])
            # When: two warmups and two measured pairs execute as fresh processes.
            result = run_comparison(args)
            rows = [json.loads(line) for line in (args.evidence / "samples.jsonl").read_text().splitlines()]
            # Then: matched pairs alternate order; warmups never inflate coverage.
            self.assertEqual([row["side"] for row in rows if row["phase"] == "measured"],
                             ["before", "after", "after", "before"])
            self.assertEqual(result["series"][0]["before"]["n"], 2)
            self.assertEqual(result["series"][0]["after"]["n"], 2)
            self.assertEqual({row["projection_revision"] for row in rows if row["phase"] == "measured"}, {1})
            expected_fields = {"before": "errors", "after": "problems"}
            for row in rows:
                if row["name"] == "check":
                    self.assertTrue(row["validation"]["valid"], row)
                    output = json.loads(bytes.fromhex(row["stdout"]["capture_hex"]))
                    self.assertEqual(output, {"ok": True, "result": {expected_fields[row["side"]]: []}})
            with self.assertRaises(ValueError):
                run_comparison(args)

    def test_output_drift_is_retained_and_excluded(self):
        # Given: a CLI returning check findings, with valid build provenance.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            _, pin = _freeze(root, bad=True)
            args = _args(root, pin)
            # When: first-publication output fails its independent oracle.
            result = run_comparison(args)
            rows = [json.loads(line) for line in (args.evidence / "samples.jsonl").read_text().splitlines()]
            # Then: failed initialization remains evidence and prevents timing claims.
            self.assertEqual(result["outcome"], "incomplete")
            self.assertTrue(rows)
            self.assertFalse(rows[0]["validation"]["valid"])

    def test_freeze_refuses_existing_evidence(self):
        # Given: an existing output with valuable evidence.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            (root / "sentinel").write_text("keep")
            # When / Then: output reuse is rejected before any build or replacement.
            with self.assertRaises(ValueError):
                freeze_build(root, root)
            self.assertEqual((root / "sentinel").read_text(), "keep")

    def test_initialization_stage_keeps_one_publication_and_three_fresh_audits(self):
        # Given: a valid frozen fixture CLI and the separate initialization stage.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            _, pin = _freeze(root)
            args = _args(root, pin)
            args.stage = "initialization"
            # When: publication and audit probes execute outside ordinary series.
            result = run_comparison(args)
            audit, publication = result["series"]
            # Then: each side has one publication and three independently reset audits.
            self.assertEqual(audit["before"]["n"], 3)
            self.assertEqual(audit["after"]["n"], 3)
            self.assertEqual(publication["before"]["n"], 1)
            self.assertEqual(publication["after"]["n"], 1)
            self.assertEqual(len(list(args.evidence.glob("case-check-*-before"))), 3)

    def test_timed_out_publication_is_flushed_and_never_a_success(self):
        # Given: a publication budget below process startup time.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            _, pin = _freeze(root)
            args = _args(root, pin)
            args.initial_timeout = 0.000001
            # When: owned calls exhaust their explicit budgets.
            result = run_comparison(args)
            rows = [json.loads(line) for line in (args.evidence / "samples.jsonl").read_text().splitlines()]
            # Then: both timeout attempts remain, without a median or later timings.
            self.assertEqual([row["outcome"] for row in rows], ["timeout", "timeout"])
            self.assertEqual(result["outcome"], "incomplete")
            self.assertEqual(result["series"][0]["before"]["n"], 0)
            self.assertIsNone(result["series"][0]["speedup"])

    def test_cli_rejects_pairs_for_non_timing_stages(self):
        # Given: an explicit pairs override for each separately bounded probe stage.
        runner = Path(__file__).with_name("compare.py")
        for stage in ("initialization", "contention", "profiles"):
            arguments = [sys.executable, str(runner), "--stage", stage, "--pairs", "10",
                         "--before", "missing", "--after", "missing", "--evidence", "/tmp/not-created"]
            # When: parsing the unsupported override without opening receipts.
            result = subprocess.run(arguments, capture_output=True, text=True, check=False)
            # Then: it fails as an input error instead of silently ignoring the request.
            self.assertEqual(result.returncode, 2)
            self.assertIn("timings-only", result.stderr)

    def test_different_toolchains_cannot_enter_the_same_campaign(self):
        # Given: independently frozen binaries built with different compilers.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            _, before = _freeze(root / "before")
            _, after = _freeze(root / "after", rustc="rustc other fixture")
            args = _args(root, before)
            args.after = Path(after["receipt"])
            # When / Then: incomparable compilers fail before any fixture or call.
            with self.assertRaisesRegex(ValueError, "toolchain"):
                run_comparison(args)
            self.assertFalse(args.evidence.exists())

    def test_stage_watchdog_preserves_the_inflight_censored_attempt(self):
        # Given: a publication that exceeds the whole-stage budget.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            _, pin = _freeze(root, delay=2)
            args = _args(root, pin)
            args.stage_seconds = 0.5
            # When: the watchdog interrupts an owned process rather than setup.
            result = run_comparison(args)
            rows = [json.loads(line) for line in (args.evidence / "samples.jsonl").read_text().splitlines()]
            # Then: the interrupted attempt is retained and no second side starts.
            self.assertEqual(result["outcome"], "incomplete")
            self.assertEqual(len(rows), 1)
            self.assertEqual(rows[0]["outcome"], "interrupted")
            self.assertEqual(rows[0]["censor_reason"], "stage watchdog")


def _record_fixture_profile(case, build, output):
    output.mkdir()
    measurement = measure_process([build["executable"], *case["argv"]], case["repository"], case["stdin"], {"timeout": 5})
    receipt = {"outcome": "recorded", "measurement": measurement, "path": str(output / "fixture-profile"),
               "scope": "test fixture process, no actual sampling"}
    write_json(output / "receipt.json", receipt)
    return receipt


def _record_failed_counter(case, build, output, interrupted=False, invalid=False):
    output.mkdir()
    cancellation = threading.Event()
    if interrupted:
        cancellation.set()
    script = 'print(\'{"ok":true,"result":{"problems":[{"code":"bad"}]}}\')' if invalid else "import time;time.sleep(60)"
    measurement = measure_process([sys.executable, "-c", script], case["repository"], b"",
                                  {"timeout": 5 if invalid else 0.01, "cancel_event": cancellation})
    return _write_counter_receipt(case, output, measurement)


def _record_valid_counter(case, build, output):
    output.mkdir()
    measurement = measure_process([build["executable"], *case["argv"]], case["repository"],
                                  case["stdin"], {"timeout": 5})
    return _write_counter_receipt(case, output, measurement)


def _write_counter_receipt(case, output, measurement):
    receipt = {"measurement": measurement, "validation": validate_result(case, measurement),
               "count": 0, "operations": {}, "real_git": "test process",
               "timing_scope": "instrumented; nested intervals may overlap"}
    write_json(output / "receipt.json", receipt)
    return receipt


def _record(seconds, outcome="success"):
    return {"duration_seconds": seconds, "outcome": outcome, "validation": {"valid": True},
            "name": "check", "nodes": 60, "phase": "measured",
            "profile_mode": "none", "embedding_mode": "fts_disabled"}


def _measurement(response):
    return {"outcome": "success", "stdout": {"truncated": False,
            "capture_hex": json.dumps(response).encode().hex()}}


def _args(root, pin):
    return SimpleNamespace(stage="timings", before=Path(pin["receipt"]), after=Path(pin["receipt"]),
                           nodes=60, scenarios=["check"], pairs=2, timeout=5,
                           initial_timeout=5, stage_seconds=60, evidence=root / "comparison")


def _freeze(root, bad=False, rustc="rustc test fixture", delay=0, check_field="problems", search_field="queries"):
    source = root / "source"
    (source / "src").mkdir(parents=True)
    (source / "src/main.rs").write_text("fn main() {}\n")
    run_git(source, "init", "--quiet", "--template=", "--initial-branch=main")
    run_git(source, "add", ".")
    run_git(source, "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
            "commit", "-qm", "test source")
    def build(repository, target, evidence):
        evidence.mkdir(parents=True)
        binary = evidence / "product/letopis"
        binary.parent.mkdir()
        script = f"#!{sys.executable}\nimport time; time.sleep({delay})\n" + _CLI
        script = script.replace("CHECK_FIELD", repr(check_field)).replace("SEARCH_FIELD", repr(search_field))
        binary.write_text(script.replace("FINDINGS", '[{"code":"drift"}]' if bad else "[]"))
        binary.chmod(0o755)
        pin = {"executable": str(binary), "sha256": hash_file(binary),
               "inputs": read_product_inputs(repository),
               "product_commit": run_git(repository, "rev-parse", "HEAD").decode().strip(),
               "rustc": rustc, "command": ["cargo", "build", "--release", "--locked", "--offline"],
               "release_debug": "1", "target": str(target)}
        write_json(evidence / "build.json", pin)
        return pin
    with patch("compare.build_release", side_effect=build):
        return source, freeze_build(source, root / "frozen")


_CLI = '''import json, pathlib, sqlite3, sys
service = pathlib.Path('.letopis')
connection = sqlite3.connect(service / 'cache.db')
connection.executescript("CREATE TABLE IF NOT EXISTS nodes(kind TEXT); CREATE TABLE IF NOT EXISTS edges(id INTEGER); CREATE TABLE IF NOT EXISTS project(id INTEGER PRIMARY KEY, revision INTEGER); INSERT OR IGNORE INTO project VALUES(1,1);")
if connection.execute('SELECT count(*) FROM nodes').fetchone()[0] == 0:
    connection.executemany('INSERT INTO nodes VALUES(?)', [('vertex',)] * 60 + [('source',)] * 60)
    connection.executemany('INSERT INTO edges VALUES(?)', [(i,) for i in range(300)])
    connection.commit()
connection.close()
request = json.load(sys.stdin)
if sys.argv[1] == 'check':
    assert request == {}
    result = {CHECK_FIELD: FINDINGS}
else:
    assert sys.argv[1] == 'search' and set(request) == {SEARCH_FIELD, 'limit'}
    texts = [request['query']] if SEARCH_FIELD == 'query' else request['queries']
    assert isinstance(texts, list) and len(texts) == 1
    assert texts[0] in ('!!!', '000000', 'caseX000000')
    assert request['limit'] == (1 if texts == ['!!!'] else 10)
    result = [] if texts == ['!!!'] else [{'element_id': 'knowledge/part-0000.md#node-000000', 'flags': []}]
print(json.dumps({'ok': not bool(FINDINGS), 'result': result}))
'''


if __name__ == "__main__":
    unittest.main()
