# Initialized CLI search on Linux arm64

The final search branch reduced the paired wall time of an unchanged 10,000-node full-text search by 26.3%. At 100,000 nodes it reduced the paired time by 38.5%. With 10,000 distinct 384-dimensional document embeddings and a loopback query provider, the reduction was 10.3%. These comparisons use the stock release at `9ec2062` and the search work ending at `daa4e65`. They exclude changes from the parallel diagnostics, publication and filesystem experiments.

| Search | Knowledge nodes | Pairs | Stock median ms | Final median ms | Median paired final/stock | Pairs faster |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| FTS | 60 | 17 | 11.99 | 11.42 | 0.967 | 11 |
| FTS | 10,000 | 17 | 32.58 | 23.63 | 0.737 | 17 |
| FTS | 100,000 | 17 | 185.05 | 114.24 | 0.615 | 17 |
| Fake hybrid, 3D tied distances | 60 | 15 | 15.42 | 14.05 | 0.971 | 11 |
| Fake hybrid, 3D tied distances | 10,000 | 15 | 50.69 | 46.90 | 0.862 | 13 |
| Fake hybrid, 384D diverse vectors | 60 | 13 | 16.21 | 15.63 | 0.964 | 11 |
| Fake hybrid, 384D diverse vectors | 10,000 | 13 | 63.25 | 56.93 | 0.897 | 13 |

The two wall-time columns are independent medians. The paired statistic takes the median of each candidate time divided by its adjacent stock time. Each sample includes wall, child user and child system time plus the SHA-256 of stdout. At 100,000 nodes median system CPU fell from 116.71 to 63.23 ms. [FTS samples](samples/final.csv) · [3D samples](samples/final-fake.csv) · [384D samples](samples/final-wide.csv)

## Workload and oracles

Every observation starts a fresh executable on CPU 7, Linux arm64, schedutil governor, Rust 1.95.0, locked offline default release profile. The pair order reverses each iteration after an excluded pair. Timings include process launch, response and exit on warm, separately conditioned copies of the survey corpus. They exclude fixture generation, initial projection, fake document embedding and JSON validation. Other workers ran builds on the host and benchmarked on other cores. Page-cache residency, clock frequency and dynamic contention varied. Small differences need care.

Seed 65 gives 30 knowledge elements per file, 2,000-byte target fragments, one retained tree and 2, 334 or 3,334 Markdown files. Each search requests ten links for the phrase `"case 000000"`. FTS returns the first node only. Before timing, the driver checks the source and knowledge counts and reads the stored revision. Each result must match the expected identities in order with the original revision and empty flags. Both binaries must emit identical response bytes.

For each hybrid comparison the product CLI drains every document through an owned HTTP server bound to loopback. The driver verifies one vector per knowledge element, zero embedding failures and exactly one HTTP request per measured search. Holding the embed lock during readiness initialization and measured queries gives the driver ownership of the separate setup drain. In the 3D workload all generated texts receive the same vector, exercising equal-distance URI ordering. The 384D fixture generates a reproducible sign vector per document, and returns node zero's vector for the phrase query. Since all vector norms are equal, integer Hamming distance gives an independent exact cosine ordering. The unique lexical match is also the nearest vector, so the fused ranking retains the independently calculated order of the other nine. These results measure the CLI, local HTTP, SQLite and native search. Production model inference and retrieval quality need separate workloads.

## Iterations

1. **Refresh with retained source roots.** The preliminary scan enumerated, classified and observed every file, then the locked scan repeated all that work. A published source root already requires retention under the index lock. A successful nonblocking acquisition takes the command straight to the fresh locked scan. Rootless unchanged corpora keep their lock-free path. The first experiment gave paired FTS ratios of 0.747 at 10k and 0.570 at 100k. [Initial FTS](samples/refresh.csv) · [100k](samples/refresh-100k.csv) · [Hybrid](samples/refresh-fake.csv)
2. **Reuse the canonical native vector schema.** The same temporary database can supply the expected schema definitions and the exact flat-cosine model header. Stored definitions and model bytes are still independently read and compared, including around any rebuild. An early version eagerly constructed a cache reference on empty databases, slowing fresh init by 3.3%. The retained version constructs it only when validating an existing cache. Over 31 pairs the retained change gave ratios of 0.937 at 60 nodes, 0.975 at 10k and 0.997 for empty init. [Eager search](samples/eager.csv) · [Eager init](samples/eager-init.csv) · [Retained search](samples/reference.csv) · [Retained init](samples/reference-init.csv)
3. **Remove the SQL ordering of distinct source snapshots.** The checked values already enter a sorted Rust set. The covering partial index still selects distinct non-null roots and malformed OIDs still fail. Removing the explicit order reduced the paired ratio to 0.986 at 10k and 0.980 at 100k, with 19 and 20 wins respectively out of 27. [Samples](samples/order.csv)
4. **Preserve competing discovery and lock errors.** With a retained source root, an unsupported candidate named `bad#.md` and an unreadable lock, the initial shortcut returned `internal_error`. With the lock held, it waited. Stock instead returned `invalid_request` immediately in both cases. The final code falls back to the original unlocked discovery on a failed or contended speculative attempt and makes a fresh authoritative lock acquisition if discovery succeeds. The same actual CLI controls now report identical exit code 1 and `invalid_request`. Tests also change a valid preliminary listing to an invalid locked listing. On an uncontended lock the PID is written earlier and can change on an invocation later rejected during discovery. The guard releases on error. The final comparison above includes this correction.

## Candidates left out

- Skipping preliminary file-row materialization alone won 11 of 17 pairs at 100k, with ratio 0.978, and lost 13 of 17 at 60 nodes. The additional service control flow was removed. [Samples](samples/files.csv) · [Experimental patch](rejected-file-state.patch)
- Recursive index seeks for distinct roots were fast when many nodes shared a few snapshots. On 100,000 distinct roots in 100,000 rows they took 92.876 ms versus 53.302 ms for the original query. The retained one-line ordering change took 49.246 ms on the same microbenchmark. This control used the host Python SQLite 3.53.1. [Driver](distinct.py) · [Medians in query order](samples/distinct.txt)
- Sharing the background executor's open cache and vector database owners with foreground search gave ratios of 0.747, 0.849 and 0.984 for FTS at 60, 10k and 100k. Six differential subprocess controls for pre-existing schema corruption, symbolic links, aliases and malformed discovery matched stock. The experiment still allowed the old SQLite handles to be paired with a newly opened service directory after a directory replacement between the two construction phases. Preserving that boundary requires tying the lock directory and both database identities to the same verified acquisition. The final executable keeps the independent opens. [FTS samples](samples/shared.csv) · [Hybrid samples](samples/shared-fake.csv) · [Rejected patch at bad6705](rejected-shared.patch)

## Remaining costs

Three user-space CPU recordings at 9,999 Hz produced 61–65 samples per small FTS process, 372–399 at 100k and 261–286 for 10k tied-vector hybrid. All response checks passed. The small FTS captures attributed 56–63% inclusive to confined database opening. At 100k the locked change-detection scan accounted for 48–52%, candidate symlink checks for 14–19%, and distinct basis-root reads for 13–16%. In the 3D hybrid case native vector candidate retrieval included 16–34%. The three 384D recordings contained 405, 375, 416 samples, with 36.5%, 33.3%, 10.1% respectively in vector candidate retrieval. Percentages overlap and omit time in kernel filesystem operations. The remaining work includes checks that must observe the current worktree and the complete native vector channel needed for URI ties and retained vectors without matching live nodes. [Profile frame shares](profiles.csv)

## Reproduction

Build each revision in its own checkout with `cargo build --release --locked --offline --bin letopis` and keep a copy of each executable. The stock executable used here had SHA-256 `c04c45b9f701d40a17f86b09f5890248390fe21b1a619cd5f26069ef2c6f2da2` and the final executable had `21e6a3e9225906d3dc9ee0bf299a1d75a3552b348d6558ff706ba9758ba3e38d`. Differences in build paths or compiler options can change these hashes.

From the repository root, make fresh disposable copies of the initialized survey repositories in `$fixtures/{60,10000,100000}`. This run copied `.artifacts/issue-111-linux/ab/fixture-{60,10000,100000}` with `cp -a --reflink=always` and refreshed each copy with the stock CLI before taking samples. To generate equivalent inputs, use `prepare_fixture` and `initialize_projection` in the survey harness and move each generated `repository` directory to the corresponding size path. See the [survey harness](../../../../tests/performance/scenarios.py). Each output CSV must be new.

```sh
d=docs/research/cli-optimization/search
python -B "$d/paired.py" "$stock" "$candidate" "$fixtures" fts.csv --pairs 17
python -B "$d/paired.py" "$stock" "$candidate" "$fixtures" tied.csv --fake --sizes 60 10000 --pairs 15
python -B "$d/paired.py" "$stock" "$candidate" "$fixtures" diverse.csv --wide --sizes 60 10000 --pairs 13
python -B "$d/paired.py" "$stock" "$candidate" "$fixtures" init.csv --init --pairs 31
python -B "$d/profile_search.py" "$candidate" "$fixtures/100000" profiles-fts "$perf"
python -B "$d/profile_search.py" "$candidate" "$fixtures/10000" profiles-hybrid "$perf" --fake
python -B "$d/profile_search.py" "$candidate" "$fixtures/10000" profiles-diverse "$perf" --wide
```

For reference, `$perf` here was the Linux perf binary under `.artifacts/cli-baseline-20261129/samply-tools/perf-root/usr/bin/`. Profiling runs use fresh measurements separate from all reported timings.
