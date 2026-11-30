# Index publication and search after edits

On Linux aarch64, publishing 100,000 knowledge elements on first search took **222.79 s before and 21.33 s after**. Rebuilding an existing publication with `index --full` took **332.74 s before and 29.58 s after** in the first matched observations. Editing one knowledge file in the published 100k corpus and searching for its new text took **43.51 s before and 1.48 s after**. These results compare the publication workstream in isolation. [Stock samples](samples.jsonl) · [Build identities](builds.json)

## End-to-end results

Wall and CPU times are seconds. Peak RSS is MiB. The arrows show baseline then retained build. The 60 and 10k rows give per-build medians of alternating pairs. The 100k comparisons use individual measurements. At 10k the full and bulk commands saved time while adding 2.3 and 3.8 MiB respectively to median peak memory. [Every measured invocation](samples.jsonl)

| Knowledge elements | Command and initial state | Pairs | Wall | User + system CPU | Peak RSS |
|---:|---|---:|---:|---:|---:|
| 60 | unchanged index | 5 | 0.0117 → 0.0113 | 0.0104 → 0.0102 | 26.1 → 26.1 |
| 60 | search after one edit | 5 | 0.0231 → 0.0207 | 0.0206 → 0.0180 | 25.6 → 25.6 |
| 60 | full index | 5 | 0.0290 → 0.0238 | 0.0258 → 0.0211 | 26.1 → 26.1 |
| 10,000 | unchanged index | 5 | 0.0966 → 0.0964 | 0.0854 → 0.0858 | 25.6 → 25.1 |
| 10,000 | search after one edit | 3 | 0.3509 → 0.2212 | 0.3291 → 0.2036 | 35.0 → 29.1 |
| 10,000 | search after two edits | 5 | 0.3656 → 0.2285 | 0.3479 → 0.2105 | 35.0 → 29.1 |
| 10,000 | search after all edits | 3 | 5.5896 → 2.6005 | 5.4576 → 2.5053 | 41.9 → 45.7 |
| 10,000 | full index | 3 | 5.3634 → 2.3522 | 5.2936 → 2.2949 | 41.8 → 44.1 |
| 100,000 | first search | 1 | 222.7876 → 21.3311 | 220.4038 → 20.7669 | 306.4 → 272.5 |
| 100,000 | search after one edit | 1 | 43.5140 → 1.4770 | 42.9587 → 1.2725 | 247.2 → 176.7 |
| 100,000 | full index | 1 | 332.7435 → 29.5837 | 297.2256 → 28.7223 | 306.7 → 306.1 |

The 100k baseline recorded one run per state. Three alternating baseline/candidate pairs at 100k, requested by issue 112, remain outstanding. The original 332.74 s full run overlapped other work and consumed 297.23 s of CPU, so its wall speedup is particularly host-dependent. The corpus uses 3,334 Markdown files, five declarations per knowledge element and one source per knowledge element. Full rebuilds updated all 3,334 files with zero removals and zero invalid files. All samples passed the independent count and command-response checks. The stock-results file also identifies the CPU 4 exploratory and memory measurements in separate series. [Issue 112](https://github.com/zdkadiev/letopis/issues/112) · [November 29 baseline profiles](../../cli-baseline-2026-11-29/command-profiles.md)

## Successive changes

| Stock build | Change | Measured effect |
|---|---|---|
| `0982266` | Borrow the canonical string of `KnowledgeId` for exact ordered-map lookups in both source conflict guards. | In the first 10k pair, one-edit search fell from 356 to 224 ms. Full index still took 5.42 s. |
| `bd4b11d` | Group outgoing edges by declaring owner. A replacement visits the old edges of its cleared owners. Final edge writes visit changed owners. | On the 10k full index the committed version took 3.21 s, and bulk-edited search took 3.37 s. |
| `a33f1b2` | Look up a whole-file ID separately and range over the contiguous `path#` keys. Other legal filenames can sort between the whole ID and its anchors. | The 100k full index took 37.75 s, first use 29.65 s and one-edit search 1.50 s. Full peak rose to 354.9 MiB. |
| `d163326` | Reuse prepared statements for node upserts, endpoint lookup, duplicate edge checks and insertion. SQLite still binds every value and owns mutation and error handling inside the same transaction. | The two 10k full trials were 2.342 and 2.348 s. At 100k full fell to 29.70 s. Enabling rusqlite 0.40.2's per-connection cache adds the single locked package `hashlink 0.12.2`. Its existing `hashbrown` dependency was already locked. Rusqlite bounds each cache at 16 statements. |
| `710b188` | Keep only creation time and source snapshot for indexed knowledge IDs. Decode all stored edges, then retain the old knowledge links of an existing owner in SQL alone. Its new projection supplies all outgoing links when that owner is replaced. Retain external edges for source reference accounting. | The metadata-only trial cut 100k full RSS from 354.9 to 331.1 MiB. The retained change reached 306.1 MiB full and 177.2 MiB for one-edit search. Full remained 29.70 s. |
| `57ae7b2` | Use the contentless-delete FTS5 table's native `replace` to remove old terms and insert the new text in one statement. | Three 10k bulk-search pairs improved from 2.576–2.590 to 2.528–2.537 s. Full index varied within overlapping ranges. At 100k the first full trial went from 29.70 to 28.95 s and first use from 21.17 to 20.39 s. |
| `2758295` | Sort and deduplicate each owner's final declarations before reconciliation and edge publication. Stored spellings can collapse to the same canonical edge after parsing. | Preserved error precedence and single insertion on aliased cache rows. The final 100k full, first and one-edit runs took 29.58, 21.33 and 1.48 s. |

The final experiment extended statement reuse to the FTS lookup and replacement and the two outgoing-edge deletions. Three 10k full trials improved from 2.318–2.406 to 2.252–2.297 s. Bulk-edited search ranged from 2.519–2.535 s before and 2.471–2.543 s with the extra sites. We kept the narrower cache. The extra sites gave a small full-index gain and inconsistent bulk latency. [Experimental patch](extra-statements.patch) · [Intermediate metadata patch](compact-metadata.patch) · [Build hashes](builds.json)

## What the counters measured

A separate instrumented release counted actual visits on a 600-knowledge corpus. The following are full-index counts. `File keys` counts values presented to the file-membership predicate, including the first nonmatching key that ends each new anchor range. The new lookup count measures calls into the tree. Comparisons performed inside the standard library are outside that counter. Both builds produced the same independent node and edge counts on all 16 controlled invocations. [Counts and validations](counters.jsonl)

| File packing and declarations | Old → new edges visited while clearing | Old conflict key comparisons → new lookups | Old → new file keys |
|---|---:|---:|---:|
| 20 files, 3,000 edges, 600 sources | 60,000 → 3,000 | 360,000 → 600 | 12,000 → 619 |
| 60 files, 3,000 edges, 600 sources | 180,000 → 3,000 | 360,000 → 600 | 36,000 → 659 |
| 20 files, 600 external edges only | 12,000 → 600 | 360,000 → 600 | 12,000 → 619 |
| 20 files, 2,400 knowledge edges only | 48,000 → 2,400 | 0 → 0 | 12,000 → 619 |

Tripling the number of files at fixed nodes and edges tripled the old full-index edge scan. First publication at the same two packings visited 28,500 and 88,500 already-added edges while clearing, respectively. The changed implementation visited zero in both cases. These counters compare the original code and the first three graph changes. Later memory reductions additionally release stored knowledge links after decoding. [Instrumentation](count-work.py) · [Packing and reference controls](count-controls.py)

## Residual cost and correctness

Linux perf recorded user-space CPU at 399 Hz with DWARF call chains, imported through Samply. These exploratory runs used CPU 4, independent of the CPU 8 stock timer. At 10k full index, SQLite statement preparation appeared on 27.1% of the 1,301 stacks after the owner-grouping change. After targeted statement caching it appeared on 3.8% of 871 stacks. In the final 834-stack full-index profile, SQLite execution appeared on 35.9%, FTS5 index flushing on 14.5%, Markdown parsing on 22.1%, hashing on 20.1% and edge publication on 17.9%. Inclusive shares overlap. The 68-stack single-edit profile after statement caching attributed 45.6% to initial graph loading. Retaining less metadata reduced memory there. The publisher continues to decode every current storage row and recheck the file observations required before commit. These measurements establish the point at which this series stopped. [Profile receipts and symbols](profiles.json)

The mutation check for the new exact-ID test returned the path without its anchor and failed the canonical-address assertion. Starting the anchor range at the filename instead of `path#` left six nodes where the prefix-neighbor regression expected three. The restored test preserved both punctuated neighboring filenames, their text and their remaining source, and removed stale owners. Existing integration tests exercise both collision directions, orphan role transitions, shared-source minimum creation time, ranges, missing sources, retained invalid files, dangling links, unchanged owners, FTS repair, late rollback, nested transactions and process contention. The final publication unit selection passed 73 tests with one subprocess entry marked ignored for direct invocation. The five release integration suites passed all 63 tests before the alias regression cases were added. The updated reindex suite passed all eight tests. The combined worktree owns `make verify` and native storage acceptance. Review identified an initial ordering regression when stored paths normalize differently from their SQLite sort order. Three focused regressions cover the fatal error chosen first, repeated source aliases and a resolved knowledge link repeated by an aliased owner. Removing deduplication reproduced the successful-publication regression. [Alias regression tests](../../../../tests/document_reindex.rs) · [Publication tests](../../../../tests/document_refresh.rs) · [Transaction tests](../../../../src/service/document_refresher_test.rs)

## Reproduction

The host was an Apple M1 Pro running Linux `7.2.11-14-1-ARCH`, using Rust 1.95.0 and stock `cargo build --release --locked --offline`. All 116 product-input files of the archived baseline binary's source match `9ec2062`. The benchmark copies the initialized seed-65 fixture, verifies every input SHA-256, and rebinds its disposable cached fingerprints to the copies' actual inodes while checking size, mtime and hash. Every timed fixture starts from the requested publication and edit state. The first-use case retains only the disabled embedding configuration. The timer starts after setup, before launching the CLI, and stops at process exit. `wait4` collects user/system CPU and lifetime peak RSS. Search must match the expected ID with empty flags, and SQLite counts must agree with the independently generated corpus. Samples include the exact command, input, output, oracle, CPU, configuration, manifest hash and executable hash. OS cache and shared-host load were uncontrolled. A setup attempt initially found no GNU time executable; it launched no product and the runner switched to `wait4`. [Measurement driver](measure.py) · [Measurements](samples.jsonl)

Use the existing November 29 baseline fixture directories or generate the corresponding fixture with the repository performance survey. The benchmark uses each survey's top-level `corpus.json`, which includes the initialized fixture path and hashes. For every saved revision, build and copy the executable before building the next revision. Prepare the newly locked dependency once using `cargo fetch --locked` if needed. An example from the repository root follows.

```sh
study=docs/research/cli-optimization/publication
baseline=/absolute/path/to/cli-baseline-20261129
out=$(mktemp -d)
cargo build --release --locked --offline
cp target/release/letopis "$out/letopis"
python3 -B "$study/measure.py" "$baseline/n10000/corpus.json" "$out/letopis" full "$out/full-10k"
python3 -B "$study/measure.py" "$baseline/n100000-retry/corpus.json" "$out/letopis" one "$out/one-100k"
python3 -B "$study/measure.py" "$baseline/n100000-retry/corpus.json" "$out/letopis" first "$out/first-100k"
```

Use modes `clean`, `one`, `several`, `bulk`, `full` and `first` for the recorded command states. Use `--cpu` to select a core that exists on the measurement host. To reproduce counters, unpack the two named revisions into disposable archives, run `count-work.py ARCHIVE` in each and build each with the same release flags. Pass the ordinary initialization binary, the two counter binaries and a fresh output directory to `count-controls.py`. The counter runs use CPU 3 and do not enter stock timings. To profile, pass `--perf /absolute/path/to/perf --cpu 4` to the measurement driver. Import its `perf.data` with `samply import --save-only -o profile.json.gz perf.data` and run the baseline symbolizer against the retained executable. [Offline profile symbolizer](../../cli-baseline-2026-11-29/summarize-profile.py)
