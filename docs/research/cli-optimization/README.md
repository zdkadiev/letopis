# CLI performance results on Linux

On an initialized 100k corpus, the combined release reduces elapsed time and peak memory for corpus diagnostics and improves exact-phrase search. First search and full reindex also benefit from removing repeated scans across the publication graph. The results below compare stock releases with ordinary fresh-process invocations.

| Knowledge elements | Command | Baseline wall | PR wall | Median paired reduction (range) | CPU, before → after | Peak RSS, before → after |
|---:|---|---:|---:|---:|---:|---:|
| 60 | search | 17.5 ms | 16.1 ms | 7.1% (-6.4 to +9.9%) | 10.9 ms → 9.7 ms | 27.6 → 27.6 MiB |
| 60 | status | 11.9 ms | 11.0 ms | 6.5% (+5.1 to +11.7%) | 5.9 ms → 5.0 ms | 27.6 → 27.6 MiB |
| 60 | check | 19.1 ms | 16.5 ms | 16.3% (+3.2 to +23.4%) | 11.8 ms → 10.0 ms | 27.6 → 27.6 MiB |
| 10,000 | search | 34.7 ms | 24.3 ms | 29.1% (+27.9 to +30.9%) | 27.9 ms → 17.8 ms | 30.1 → 30.1 MiB |
| 10,000 | status | 414.0 ms | 268.0 ms | 35.4% (+34.3 to +35.5%) | 400.2 ms → 257.5 ms | 39.9 → 30.1 MiB |
| 10,000 | check | 437.6 ms | 286.7 ms | 34.9% (+34.1 to +43.6%) | 423.0 ms → 275.4 ms | 41.1 → 30.1 MiB |
| 100,000 | search | 194.7 ms | 103.3 ms | 47.3% (+35.9 to +50.1%) | 185.1 ms → 93.2 ms | 32.6 → 32.6 MiB |
| 100,000 | status | 4.379 s | 2.851 s | 35.0% (+34.3 to +35.1%) | 4.265 s → 2.798 s | 295.9 → 66.2 MiB |
| 100,000 | check | 4.601 s | 3.027 s | 34.4% (+31.6 to +35.5%) | 4.465 s → 2.948 s | 297.2 → 67.1 MiB |

Wall, CPU and RSS columns are medians for each build. CPU is user plus system time. The five paired reductions can differ from the ratio of the two wall medians. The samples include the additional conditioning pair, validation result, response hash, separate user/system time and wait4 lifetime peak RSS per process. Small RSS readings include a launcher floor. The harness polls at 5 ms. [All samples](samples.csv) · [Binary and corpus hashes](builds.json)

## First publication and edits

| 100k scenario | Publication-study baseline | Combined release | Combined peak RSS |
|---|---:|---:|---:|
| First search | 222.79 s | 21.54 s | 272.7 MiB |
| Full index | 332.74 s | 30.65 s | 282.5 MiB |
| Search after editing one file | 43.51 s | 1.30 s | 205.7 MiB |

These are single scale observations on separate disposable copies, CPU 8. The publication-study baseline already includes the first two redundant root-check removals. Three alternating pairs on 10k support the direction of the gains. The baseline and combined 100k invocations occurred at different times under varying host load. [Matched trials, profiles and fixture controls](publication/report.md) · [Combined publication observations](publication-confirmed.json)


## What changed

- **Routine search.** A published source snapshot requires taking the index lock. The common case now scans the working tree once under that lock. SQLite supplies unordered distinct snapshot roots to a sorted Rust set. The vector store reuses its native schema reference when checking the canonical flat model. [Search trials](search/report.md)
- **Check and status.** Graph diagnostics validate rows in the pinned read transaction and retain compact adjacency lists. The provenance pass retrieves owners and external bindings separately, then constructs sorted source sets for the current batch of up to 256 owners. Both commands still capture live bytes separately for every local binding. The filesystem preserves no-follow opens and replacement checks, and the ID parser avoids rebuilding already canonical strings. [Diagnostic queries and memory](diagnostics/README.md) · [Filesystem and parser trials](diagnostic-iterations.md)
- **Index and first-use search.** The publisher uses ordered knowledge-ID lookups, restricts membership searches to the file and its anchors, and groups outgoing declarations by owner. It restores canonical edge order and uniqueness before reconciliation. The storage adapter reuses prepared statements on the active connection and replaces a contentless FTS row in one operation. The rusqlite statement-cache feature adds hashlink 0.12.2. [Publication trials](publication/report.md)

## Where further trials stopped

In complete 100k user-CPU profiles on the combined binary, source observation accounted for 51% of samples in both diagnostic commands. Graph validation accounted for 38% in status and 36% in check. The storage edge reader was on about 24% of stacks in each. These inclusive shares overlap. Linux perf captured user-space stacks at 999 Hz and Samply imported the recordings. Profile runs passed the same response and projection oracles. The working-tree reads must remain fresh for every binding. Two experiments that streamed node metadata saved another 10 MiB and slowed both commands on every 100k pair. [Final profile excerpts](cpu-profiles.csv) · [Diagnostic tradeoffs](diagnostic-iterations.md)

On the search-only branch, the remaining locked discovery scan accounted for 48–52% of user CPU at 100k. Opening confined databases dominated small calls. Sharing foreground and background handles introduced a directory-replacement race in the prototype, so the independent opens remain. The diverse 384-dimensional fake-provider control improved by 10.3% at 10k and matched the independently predicted top ten in all 13 pairs. Further statement caching gave mixed results for publication. The retained changes address the repeated full-graph scans and the measured SQLite writes. [Search profiles and alternatives](search/report.md) · [Publication profiles and alternatives](publication/report.md)

## Correctness

The final initialized comparison validated 108 invocations across three sizes. A separate live-source edit produced one expected changed-source finding. Removing the same file produced 60 missing-source findings. Baseline and candidate returned identical bytes in all four command/state combinations. Regression tests cover unnormalized persisted edge targets, duplicate declarations, lock contention and discovery errors. During ordinary uncontended refresh with retained roots, the private index lock can record its owner before a subsequent discovery failure. An unavailable lock still allows the same discovery error to surface first. The three added read methods also apply to any external implementations of the Rust `StorageRead` trait.

A full verification run also exposed a pre-existing concurrent-create failure. Two publication tests failed in six of 500 two-test invocations on unmodified main. A deterministic test placed a winning file creation just after the first observation of absence. File creation now relies on its exclusive link and validates the competing destination. Ordinary file reads retain their strict absence confirmation. The deterministic test and 500 subsequent two-test invocations passed.

The performance harness passed all 94 tests with the stock CLI, pinned symbolized build receipt and native observer supplied. The writer-overlap test previously missed the lock on its two-file fixture, including on the baseline. Its 5 ms observer and overlap assertion are unchanged. A 300-owner corpus made full index observable in 20 consecutive runs.

The Linux host acceptance runner passed on product revision `6f90ad5`, including `make verify`, strict Rustdoc, native SQLite/vec1 capabilities, the standalone executable and its dynamic linkage, and the real-time 60-second provider deadline. The final harness fixture change affects Python tests only. macOS timings and native checks were outside this run.

## Reproduce the initialized comparisons

Use the survey procedure to generate seed-65 synthetic fixtures at 60, 10k and 100k in a checkout of the baseline. Each knowledge element has a corresponding source address and five edges. Knowledge fragments are 2,000 bytes, packed 30 to a Markdown file. Point `SURVEY` at the resulting directory containing `small`, `n10000` and `n100000-retry`. Build both revisions with the pinned toolchain. The comparison program copies fixtures, validates their input hashes and refreshes changed inode observations before timing. Select an available CPU on the machine running the comparison. [Baseline workloads and command profiles](../cli-baseline-2026-11-29/report.md)

```sh
root=$PWD
experiment=$(mktemp -d)
git worktree add --detach "$experiment/base" ba9425beaea1889abb2c7a202d0b2570c1555b77
(cd "$experiment/base" && cargo build --release --locked --offline --bin letopis)
cargo build --release --locked --offline --bin letopis
before="$experiment/base/target/release/letopis"
after="$root/target/release/letopis"
driver="$root/docs/research/cli-optimization/compare.py"
python3 -B "$driver" "$SURVEY" "$experiment/fixtures" "$before" "$after" "$experiment/run.jsonl" --prepare
taskset -c 9 python3 -B "$driver" "$SURVEY" "$experiment/fixtures" "$before" "$after" "$experiment/run.jsonl" --pairs 5 --commands search status check
```

Each measurement launches a fresh CLI in the same initialized copy for the given size. Conditioning is pair zero. Subsequent pairs alternate binary order, use the same request, require identical output bytes and independently verify the returned result and stored projection counts. `search` uses an exact FTS phrase with one expected match. Check and status require no findings. The main comparison runs with embeddings disabled. The separate hybrid series uses the local fake provider. First publication, full rebuild, host contention, kernel scheduling, CPU frequency and filesystem caching affect timing. Results are Linux measurements from one Apple M1 Pro on Arch aarch64, with Rust 1.95.0. CPU affinity keeps the comparison on one performance core. Other work could share the CPU cluster and storage.
