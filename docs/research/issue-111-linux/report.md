# Issue 111 investigation: repeated filesystem work in check and status

Removing two consecutive repetitions of an existing root identity check cut the number of filesystem calls per successful live source capture from **44 to 36** on the Linux fixture. At 100k knowledge elements, the experimental build finished faster in all five alternating pairs for each command. The median within-pair reduction was **6.2% for status and 9.3% for check**. Both builds returned byte-identical diagnostics. The patch is available for review and applies to the measured revision. [Candidate diff](candidate.patch) · [GitHub issue #111](https://github.com/zdkadiev/letopis/issues/111)

## Where the time went

Each binding requires a fresh read of the current file after observing the corresponding historical source. For a file at `sources/shard-NNNN.txt`, the baseline verified the named root six times. Two checks immediately followed a call to `FileParent::directory_verify_links`, which already ends by reopening and verifying that same root. One repetition occurred after the two named leaf observations. The other occurred after the live read and final file identity checks. Removing the adjacent calls retains four named-root verifications at distinct observation boundaries. It also retains the no-follow opens and comparisons of ancestor and leaf identities. As with any check of a mutable path, replacement can begin after the final observation. [Syscall traces, race boundaries and source links](filesystem.md)

At 10k each build opened all 10,000 live bindings, read the same 60,000,000 bytes and observed EOF on every file. The change removed 20,000 named-root opens, 40,000 root descriptor stats and 20,000 closes per command within these captures. It saved system CPU even when the corpus and filesystem cache were warm. This experiment changes only those two call sites. Their shared filesystem helpers are also used in command setup and refresh, so the end-to-end effect includes those uses. Historical Git blob reuse from #108 is already present in both builds. [Measured syscall counts](syscalls.csv) · [Prior optimization](https://github.com/zdkadiev/letopis/issues/108)

Three workload controls showed why the remaining live reads matter. Adding 1 MiB beyond the last addressed line on the same inode and projection increased median paired wall time by 16.5 ms for check and 10.0 ms for status on 256 bindings. Distributing the same ranges across different files or adding four path components also cost time, but those two controls change both filesystem and historical lookup work. The live-size control isolates a change to the current file. [Controls and raw samples](controls.md)

## End-to-end comparison

Numbers in the wall columns are separate medians over five measured fresh processes per build. Paired reduction is the median of `1 − candidate / baseline` across corresponding trials and can differ from the ratio of column medians. Every cell used one additional conditioning pair. The harness excluded setup and independent validation from latency. [All invocations including conditioning, user/system CPU, RSS and response hashes](stock-runs.csv)

| Knowledge elements | Command | Baseline wall | Candidate wall | Paired reduction (min–max) | Median system CPU, baseline → candidate | Median peak RSS, baseline → candidate |
|---:|---|---:|---:|---:|---:|---:|
| 60 | status | 12.32 ms | 12.00 ms | −4.3% (−25.8% to +7.2%) | 2.07 → 1.83 ms | 28.59 → 28.59 MiB |
| 60 | check | 17.76 ms | 17.14 ms | 1.8% (+0.2% to +16.8%) | 3.71 → 4.14 ms | 28.59 → 28.59 MiB |
| 10,000 | status | 414.1 ms | 382.7 ms | 8.0% (+6.7% to +8.1%) | 159.7 → 128.0 ms | 39.89 → 39.88 MiB |
| 10,000 | check | 435.7 ms | 400.5 ms | 8.7% (+6.7% to +9.4%) | 170.7 → 133.9 ms | 41.12 → 41.12 MiB |
| 100,000 | status | 4.873 s | 4.634 s | 6.2% (+4.9% to +17.0%) | 1.762 → 1.423 s | 295.89 → 295.91 MiB |
| 100,000 | check | 5.185 s | 4.359 s | 9.3% (+2.0% to +15.9%) | 1.852 → 1.507 s | 297.27 → 297.27 MiB |

The small status control was slower in three of five pairs. The median paired difference was under 1 ms and the range included both directions. Small calls are sensitive to process launch and the harness's 5 ms wait polling. The large runs also show host variability. These results describe one machine and corpus with disabled embeddings; the ranges are observations, not confidence intervals or performance guarantees.

## Memory and next decision

The two-line candidate targets syscall cost. It showed no material decrease in peak RSS. Independently, the debugger observed two complete node fetches and two complete edge fetches per diagnostic pass. At 10k, each full edge fetch increased glibc-accounted occupancy by about 15.4 MiB. At 100k, each full edge fetch added about 139.4 MiB of glibc-accounted occupancy. Across the two passes each command decoded one million edge rows. Graph validation releases most of its allocations before source diagnostics reads the rows again. By the first provenance batch, RSS had reached 240.7 MiB for check and 239.6 MiB for status. These are observed program points, not an assignment of the complete RSS peak to one allocation. A targeted next experiment is to retrieve just the source bindings for that second pass. It should preserve the pinned read view, order and error behavior and demonstrate a reduction in peak memory before being adopted. [Phase measurements and query proposal](memory.md)

## Reproduce

Measured commit `ba9425beaea1889abb2c7a202d0b2570c1555b77`, Rust 1.95.0, Arch Linux aarch64, Apple M1 Pro. Both binaries were stock `cargo build --release --locked --offline --bin letopis` builds in the same exported source directory. The pinned survey debug1 binary was used only to prepare independent fixture copies. Each size used one initialized copy for both builds. Every timed call received `{}\n` and EOF. The output and projection counts were checked outside the timer, and response hashes were compared across builds and trials. CPU 9 affinity applied to the ordinary timing driver and its children. Page cache, thermal state and other host activity were uncontrolled. Tracing, debugger observations and the workload controls were separate processes and their durations are excluded from the stock samples. Raw local receipts are in `.artifacts/issue-111-linux/`. [Original surveys and workload generation](../cli-baseline-2026-11-29/report.md)

Run from the repository root, with the original baseline survey available and a fresh experiment directory:

```sh
repo=$PWD
rev=ba9425beaea1889abb2c7a202d0b2570c1555b77
d="$repo/.artifacts/issue-111-repeat"
research="$repo/docs/research/issue-111-linux"
mkdir -p "$d/source" "$d/bin" "$d/build"
git archive "$rev" | tar -x -C "$d/source"
(cd "$d/source" && CARGO_TARGET_DIR="$d/build" cargo build --release --locked --offline --bin letopis)
cp "$d/build/release/letopis" "$d/bin/baseline"
(cd "$d/source" && patch -p1 < "$research/candidate.patch")
(cd "$d/source" && CARGO_TARGET_DIR="$d/build" cargo build --release --locked --offline --bin letopis)
cp "$d/build/release/letopis" "$d/bin/candidate"
python3 -B "$research/compare.py" "$repo/.artifacts/cli-baseline-20261129" "$d" --prepare
taskset -c 9 python3 -B "$research/compare.py" "$repo/.artifacts/cli-baseline-20261129" "$d"
```

User and system CPU come from child resource usage sampled immediately around the single invocation. Peak RSS is the Linux wait4 lifetime maximum for the child and OS-accounted reaped descendants. The small runs show a launcher floor. Reproduction on another host requires choosing an available CPU. Binary hashes and exact trace tooling are in the [filesystem report](filesystem.md).

## Correctness checks

All 72 stock invocations passed the output and projection-count oracles. On a separate 60-node copy, changing the first addressed source line produced identical JSON diagnostics for both builds. Each command reported exactly one `source_changed` finding for the expected owner and line range.

Two additional deterministic tests exercise the retained root checks. One replaces the named root between two leaf stat observations through the original pinned directory. The other replaces it after reading from the original file descriptor. Both operations must return typed `Changed` errors. Each test failed under its own mutation that removed the remaining boundary verification, and passed once that verification was restored. The existing four related root replacement tests passed alongside them. The restored experimental checkout passed the complete Linux `make verify` gate, including Clippy, strict Rustdoc, and debug and release tests. The final gate log is retained in `.artifacts/issue-111-linux/ab/verify-final.log`. The experimental binary uses the two-line production patch only. [Race tests to apply in the experimental checkout](race-tests.patch)

To rerun the correctness gate, apply `race-tests.patch` alongside the candidate and run `make verify` from a checkout of the measured revision. The Linux results support reviewing the candidate for integration. Remaining costs include per-binding live reads and repeated graph materialization. A cache of live bindings would change the existing ordered observation contract. [Source contract](../../zkit/letopis/contracts/I-4-sources.md) · [Batch mechanics](../../zkit/letopis/mechanics.md)
