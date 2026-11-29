# Letopis 0.4.0 CLI latency on Linux, 29 November 2026

At 10,000 knowledge elements, an unchanged phrase search took 38 ms. The same command after editing one knowledge file took 294 ms, and after editing all 334 files it took 5.68 s. A full index took 5.45 s. At 100,000 elements, first-use search took 182.906 s to publish and query a fresh projection. Once initialized, search took 182 ms and status took 4.254 s. Initialized timings are medians of three fresh CLI processes per scenario. [All measurements, ranges and resource usage](results.md)

The follow-up profiles cover all public commands, startup flags and the internal embedding drain, including separate measurements of unchanged, incremental and full indexing. [CPU bottlenecks by command](command-profiles.md)

## Workload and interpretation

The benchmark used revision `ba9425beaea1889abb2c7a202d0b2570c1555b77`, Rust 1.95.0, and the harness's locked offline Cargo release build with debug level 1. The binary SHA-256 was `c13581db22cdeb62b291551b1cf62812628a45fc5c6756f6e885863c1d8c6557`. The host ran Arch Linux 7.2.11 on a 10-core Apple M1 Pro with 31.1 GiB RAM. At the start of the small campaign the one-minute load average was 2.42. Affinity, thermal state and OS page cache were uncontrolled. The short supplemental retry ran during the extended 100k publication. The harness manifest's hardcoded macOS coverage note is stale.

Each seed-65 fixture has one source and five edges per knowledge element, 2,000-byte fragments and up to 30 elements per knowledge file. Each command starts a fresh process with stdin closed after the request. First-use search includes initial publication. Ordinary series start with an initialized projection. Copying, refreshing inode observations, applying edits and checking results all happen outside the timer. The three smaller surveys use two conditioning calls for unchanged reads and independent copies for edit/full-index trials. At 100k every observation uses a separate refreshed copy with no conditioning calls. At 60 elements, editing two files changes the whole corpus.

Unchanged search requests the exact phrase `"case 000000"`, inspect requests one fragment and snapshot, and traverse requests two outgoing hops capped at 20 elements and 40 edges. Check audits the corpus, and status reports projection state. The harness verifies returned identities, traversal structure, inspect location/hash and Git snapshot bytes, clean status/check results, index revision and SQLite projection counts as applicable. Full indexing uses `index --full`. The refresh trials execute search immediately after editing one, two or all knowledge files.

Wall time includes launch, stream capture and process cleanup. CPU is Linux wait4 user plus system time. RSS is its lifetime peak for the child with OS-accounted reaped descendants. Several short-command series return identical peaks around 30 MiB, consistent with a launcher memory floor. The 5 ms polling interval can affect short wall times. Short runs support medians and ranges only. Provider work uses a two-document fake loopback canary with a vector-only result, lock check and final corpus check. Provider CPU and memory fall outside drain resource measurements.

## Reproduction

From the measured revision, use a new ignored output directory. The locally retained evidence is under `.artifacts/cli-baseline-20261129/`. Each survey stage stores its host manifest, captured harness, build provenance, fixture manifest, per-attempt JSONL and completion receipt. The profile includes a separate validation receipt. The supplemental driver reads the same build receipt.

```sh
d="$PWD/.artifacts/cli-baseline-reproduction"
mkdir "$d"
python3 -B -m unittest discover -s tests/performance -q
run=tests/performance/run.py
python3 -B "$run" --stage survey --nodes 60 --repetitions 3 --evidence "$d/small"
pin="$d/small/build/build.json"
for n in 1000 10000; do
  python3 -B "$run" --stage survey --nodes "$n" --repetitions 3 --baseline "$pin" --evidence "$d/n$n"
done
python3 -B "$run" --stage scale --nodes 100000 --scenarios status search --repetitions 3 \
  --initial-timeout 120 --baseline "$pin" --evidence "$d/n100000"
# After the first attempt reached its deadline, repeat on a new fixture.
python3 -B "$run" --stage scale --nodes 100000 --scenarios status search --repetitions 3 \
  --initial-timeout 600 --baseline "$pin" --evidence "$d/n100000-retry"
python3 -B docs/research/cli-baseline-2026-11-29/supplement.py "$pin" "$d/extra-retry"
mkdir "$d/profile"
(cd "$d/n10000/case-reindex-0" && printf '{}\n' | env LC_ALL=C GIT_CONFIG_GLOBAL=/dev/null \
  GIT_CONFIG_NOSYSTEM=1 gprofng collect app -o "$d/profile/index.er" "$d/small/build/product/letopis" index --full)
gprofng display text -functions "$d/profile/index.er"
gprofng display text -metrics e.totalcpu:i.totalcpu -sort i.totalcpu -calltree "$d/profile/index.er"
```

## Bottlenecks in priority order

1. **Publication and broad edits.** At 10k, editing all knowledge files made search about 148 times slower than unchanged search. A separate GNU gprofng capture of a full index published revision 4 and updated all 334 files. It sampled 5.274 CPU seconds over 5.348 seconds elapsed. The largest exclusive costs were byte comparison (`bcmp`, 23.91%), B-tree extraction iteration (9.68%) and SHA-256 compression (8.92%). SQLite's virtual machine accounted for 15.94% inclusive. The publication loop calls `EffectiveGraph::apply` for each updated file, and each call scans the edge set. Later, `collect_source_references` scans knowledge IDs for each source edge. Counting those iterations would test whether they explain the comparison and iteration costs. Unknown frames appeared in 49.53% of inclusive CPU, including 1.161 of the 1.261 seconds in byte comparison. The profile therefore cannot attribute most comparisons to a particular caller. Inclusive shares overlap. This single capture is separate from ordinary timing and does not estimate profiler overhead. [Graph publication implementation](../../../src/service/document_refresher.rs)
2. **Inspect and corpus-wide diagnostics.** With an initialized 10k projection, reading one element took 521 ms. Check took 427 ms and status 418 ms. Inspect's first conditioning call also creates snapshot state. The prior macOS study attributed substantial time to Git writes in inspect and source observation in status/check. These are hypotheses for the current Linux paths, which were timed without individual profiles.
3. **Small edits during search.** A one-file edit made 10k search about eight times slower than the unchanged query. Editing a second file added only 6 ms to the median. This points to work shared across the refresh operation. The timings alone cannot distinguish graph reconciliation, file verification and storage costs.

The November 17 study on revision `0046a6d` found the same ordering at 10k. Bulk refresh and full index had medians of 4.83 s and 4.63 s, versus 105 ms for unchanged search. Its 100k full-index samples implicated repeated edge scans in graph application and source-reference collection. The Linux timings use a different revision, host and release settings, so differences between studies cannot establish an improvement or regression. [November 17 research](../Letopis%20comprehensive%20performance%20profiling.md)

The host had GNU gprofng but lacked the `perf` executable. Its gprofng installation also lacked the default display configuration. Use the following explicit metrics to recover the CPU attribution from the saved experiment.

```sh
gprofng display text -metrics e.%totalcpu:i.%totalcpu:name -sort e.totalcpu -functions "$d/profile/index.er"
gprofng display text -metrics i.%totalcpu:name -sort i.totalcpu -functions "$d/profile/index.er"
```

## Validation and incomplete attempts

The original 100k first-use search timed out after 120.011 s (118.859 CPU seconds, 277.91 MiB peak RSS, exit −15). Its stage stopped before initialized reads. On a fresh fixture with a 600 s allowance, the same first-use query returned the expected element in 182.906 s (181.124 CPU seconds, 303.98 MiB peak RSS). This is one completed publication observation.

The first supplemental run stopped when a fake-provider request failed and the vector-only oracle rejected the result. An intermediate retry stopped during an untimed lock/status check. Both partial runs are retained. In the final supplementary driver, the fake HTTP server explicitly closes its connections and the status check runs after the test lock is released. Each of three drains served exactly two embedding requests, cleared a backlog of two with zero failures, and passed the vector-only retrieval and final corpus checks. Provider and setup failures are excluded from the three successful drain timings.

The initial Python harness run completed 94 tests with eight integration skips. With the pinned CLI, native observer and build receipt supplied, 93 of 94 passed. The contention test `test_real_reindex_reader_schedule_preserves_results` validated its baseline, reader and writer results but failed to observe the writer's index lock. It failed at the same assertion on an isolated retry. Its observer polls every 5 ms, so this evidence cannot distinguish a missed short lock interval from another lock-observation issue. The report draws no conclusion about concurrent reader/writer performance. Raw logs are `tests.log`, `tests-pinned.log` and `test-contention-retry.log`.

To repeat the pinned integration checks after the survey:

```sh
PYTHONPATH=tests/performance python3 -B -c 'from contention import build_observer; from scenarios import ROOT; from pathlib import Path; import sys; build_observer(ROOT, ROOT/"target", Path(sys.argv[1]))' "$d/observer"
export PERF_BASELINE_FILE="$pin" PERF_LETOPIS_BINARY="$d/small/build/product/letopis"
PERF_OBSERVER_BINARY=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["executable"])' "$d/observer/build.json")
export PERF_OBSERVER_BINARY
python3 -B -m unittest discover -s tests/performance -q
```
