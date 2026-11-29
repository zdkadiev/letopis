# Matched source-observation controls on Linux

Appending 1 MiB past the last addressed line increased wall time in every measured pair. The median paired increase was **16.51 ms for check** and **10.04 ms for status** across 256 bindings. The same repository, live inode, published projection and historical Git objects served both arms. System CPU rose more than user CPU in both commands. The measured effect includes reads, allocation, copying and any processing of the additional bytes.

## Measurements

Each arm cell gives medians in milliseconds, in the order **wall / user CPU / system CPU**. The last column gives the median and range of the four within-pair wall differences. Pair zero conditioned each arm and was excluded. All 48 measured invocations reported wait4 peak RSS of 30,768 KiB, consistent with a launcher floor. [Raw per-process wall, CPU and RSS](controls-raw.csv)

| Comparison | Command | First arm | Second arm | Paired wall increase, ms |
|---|---|---:|---:|---:|
| 4,608 live bytes → 1,053,184 bytes | check | 22.11 / 11.87 / 9.09 | 38.38 / 13.52 / 22.28 | 16.51 (9.81–20.72) |
| Same | status | 12.02 / 4.88 / 6.35 | 21.90 / 6.08 / 14.46 | 10.04 (8.85–16.73) |
| One backing file → 256 | check | 21.59 / 12.61 / 8.11 | 40.07 / 24.70 / 14.79 | 18.48 (16.87–19.67) |
| Same | status | 11.94 / 4.18 / 7.02 | 30.23 / 22.23 / 7.09 | 18.30 (18.07–18.54) |
| Two path components → six | check | 40.26 / 24.82 / 14.00 | 54.44 / 32.71 / 20.33 | 13.91 (13.56–15.00) |
| Same | status | 29.87 / 19.49 / 9.51 | 44.88 / 29.00 / 14.74 | 14.92 (14.57–15.55) |

## What varied

Every fixture contained the same 513 live files under `sources/`, all with the same 4,608 bytes at publication. All three referenced the same Git source tree `016cad2429d58a12d8fdb4567160e19725bead1d` and one distinct source blob. Every graph had 256 knowledge vertices, 256 distinct source addresses and 256 external edges. Binding *i* addressed only line *i* of its selected file. Every selected path before the line suffix measured 31 bytes. Knowledge fragments measured exactly 2,000 bytes. Embedding was disabled.

- **Live file size.** The driver rewrote the same shared inode outside each timed call, using the original 256 lines or those lines plus one 1,048,576-byte unaddressed line. Both arms touched file metadata and warmed the live file before measurement. Git's index, source tree, object contents, addressed bytes, knowledge files and published graph were held fixed. File size and the additional unaddressed line vary together. This measures one long appended line on warmed local storage.
- **Number of backing paths.** The shared arm selected 256 different line ranges of one inode. The unique arm selected the same line ranges distributed over 256 shallow files. This changes address strings, filesystem identity reuse, directory-entry lookup, historical tree lookup and any path-keyed caches. The graph topology, fragment sizes, range ordinals and object IDs match. The separately initialized graphs have different paths and knowledge hashes.
- **Path depth.** Each of 256 unique files was selected either directly under `sources/` or below four additional shared directories. Basename padding held path length fixed. Both layouts existed in every tree. The addressed path changes both live directory traversal and Git tree traversal, including the tree entries scanned. The path-count and depth experiments measure the combined effects on command latency.

## Reproduction and validation

Run from the project root on Linux with a fresh output directory and an available CPU. The driver verifies the baseline harness build receipt, including product inputs and executable SHA-256, before creating fixtures. [Control driver](controls.py)

```sh
python3 -B docs/research/issue-111-linux/controls.py \
  "$PWD/.artifacts/issue-111-linux/controls-repeat" \
  "$PWD/.artifacts/cli-baseline-20261129/n1000/build.json" --cpu 8
```

The recorded binary was the Linux release at `ba9425beaea1889abb2c7a202d0b2570c1555b77`, SHA-256 `c13581db22cdeb62b291551b1cf62812628a45fc5c6756f6e885863c1d8c6557`. The driver and fresh product processes were pinned to CPU 8 on an Apple M1 Pro, Linux 7.2.11 aarch64. Frequency, background activity and OS caches were uncontrolled. The one-minute load average after initialization was 3.85. Separate tests ran on this host. Each series alternated the order of the two arms, balancing which went first across the four timed pairs. Check and status were separate series.

The interval runs from just before POSIX spawn through blocking wait4. Standard input was empty via `/dev/null`, and stdout and stderr went to local files. Timing excludes fixture setup, suffix writes and validation. The driver required exit zero, empty stderr and exact equality of the full parsed response to a clean check or a revision-1 status with zero backlog, zero failures, no locks and no problems. It checked node/edge counts, the snapshot, edge types, and identical before/after ordered node and edge row digests for each fixture. The generated `manifest.json` retains the per-layout digests and `samples.jsonl` retains every complete response. Four short pairs support description of this fixture and host only.
