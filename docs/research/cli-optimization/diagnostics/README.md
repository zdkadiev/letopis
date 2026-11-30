# Check and status diagnostics on Linux ARM64

The four changes reduce repeated SQLite row decoding and the number of live graph and source allocations. Graph validation still reads every node, edge and file in that order inside the original pinned cache transaction. Source observations still visit each selected knowledge owner in stored URI order and read its live bindings. [Graph collection](../../../../src/service/graph_diagnostics.rs) · [Source collection](../../../../src/service/utils.rs)

## Ordinary CLI measurements

The direct comparison uses five alternating measured pairs of fresh processes per command and size, after one conditioning pair. Wall times and Linux child peak RSS are separate medians. The paired percentage is the median of `1 − candidate / baseline` for matching trials. Each receipt includes user CPU, system CPU, wall time, peak RSS and the digest of the validated complete response. [Direct trials](combined.csv)

| Knowledge owners | Command | Wall time base → final | Paired reduction (min–max) | Peak RSS base → final |
| ---: | --- | ---: | ---: | ---: |
| 60 | status | 5.45 → 5.03 ms | 7.7% (-2.0% to +13.9%) | 27.6 → 27.6 MiB |
| 60 | check | 11.20 → 11.26 ms | 2.3% (-1.2% to +3.6%) | 27.6 → 27.6 MiB |
| 10,000 | status | 363.10 → 285.07 ms | 21.2% (+17.8% to +21.8%) | 39.9 → 30.8 MiB |
| 10,000 | check | 386.27 → 307.30 ms | 20.4% (+19.6% to +23.5%) | 41.2 → 30.8 MiB |
| 100,000 | status | 4.025 → 3.188 s | 20.6% (+18.7% to +21.7%) | 295.9 → 69.2 MiB |
| 100,000 | check | 4.154 → 3.305 s | 20.4% (+18.6% to +21.1%) | 297.3 → 70.1 MiB |

## Successive experiments

These comparisons each used three measured pairs after one conditioning pair. The percentages compare each stage with its immediate predecessor. The RSS values are medians from the corresponding pair of builds on the 100k corpus.

| Change | 100k status wall reduction | 100k check wall reduction | 100k status RSS (MiB) | 100k check RSS (MiB) |
| --- | ---: | ---: | ---: | ---: |
| Read only knowledge owner/snapshot pairs and external bindings in the source phase | 19.4% | 19.1% | 295.9 → 225.1 | 297.3 → 226.5 |
| Release full node metadata before reading edges and validate declarations in one pass | 1.6% | 1.0% | 225.1 → 173.0 | 226.5 → 174.0 |
| Feed each decoded edge directly to the graph validator | −0.5% | 0.3% | 173.0 → 129.0 | 173.9 → 130.3 |
| Build distinct source sets for one batch of up to 256 owners at a time | −1.2% | −1.4% | 128.9 → 69.2 | 130.3 → 70.2 |

The first stage covers resolved and unresolved external declarations with bound filters. Storage parses each URI before grouping, so distinct stored owner spellings that normalize to one identity see the same bindings. An owner without bindings still participates. The graph stage uses one index of knowledge IDs to classify missing targets and record includes adjacency. Its explicit-stack component walk and sorted diagnostic outputs remain deterministic. The streaming stage preserves the ordered edge query and its typed decoder. [Projection trials](projections.csv) · [Graph trials](graph.csv) · [Streaming trials](stream.csv)

A separate instrumented run of the streaming stage showed 38.5 MiB RSS for status just after the last edge, 37.1 MiB after graph findings, then 129.1 MiB after grouping external bindings. Check reached 130.2 MiB after grouping. This motivated retaining compact vectors of addresses across the request and building sorted, deduplicated sets only for the current batch. The final batch change cut roughly 60 MiB at 100k with a measured wall-time cost of 1.2–1.4%. The profile reports elapsed time since the start of each group, graph or source. It includes probe overhead and contributes no stock latency samples. [Probe observations](phases.csv) · [Probe patch for the streaming stage](phase-probe.patch) · [Batch trials](batches.csv)

On the instrumented streaming build, graph reads and analysis took 0.91 s for status, including 0.23 s to decode node metadata. Provenance after building the binding map took 2.02 s. The remaining full node scan checks persisted fields outside the selected paths and the sorted edge decoder determines which malformed row fails first. Replacing these with narrow unchecked queries changes the visible failure. Caching live sources across owners changes ordered observations of concurrent edits. After batch compaction the 100k peak is at approximately the observed full-node-scan footprint. Lowering that remaining peak would require a separate measurement of streamed node metadata. Cross-command identity parsing and filesystem capture are separate experiments. [I-8 read view](../../../zkit/letopis/contracts/I-8-read-view.md) · [I-11 diagnostics](../../../zkit/letopis/contracts/I-11-diagnostics.md) · [I-4 sources](../../../zkit/letopis/contracts/I-4-sources.md)

## Correctness and controls

All admitted comparisons verified each synthetic input digest before timing and independently checked the published node and resolved-edge counts after every call. Each invocation returned the same response bytes as the other build for its command and fixture. The fixtures contained 60, 10,000 and 100,000 knowledge owners with disabled embeddings. At 100k the projection held another 100,000 source nodes and 500,000 edges. Status reported zero problems, locks, backlog and exhausted embedding failures; check reported zero problems. [Measurement and assertions](compare.py) · [Independent CLI and SQLite oracles](../../../../tests/performance/report.py)

The focused regressions exercise missing snapshots and targets, owners without sources, resolved and unresolved external declarations, normalized duplicate owner addresses, filtered owners, and a 257-owner call crossing the 256-owner batch limit. The error-order regression corrupts a nonselected node’s hash, an edge type and the files table. The node error wins until the node is repaired, then the edge error wins. Existing tests still cover a concurrent writer in a pinned read and selection of cross-file cycle representatives. [Check tests](../../../../src/service/check_test.rs) · [Graph service tests](../../../../src/service/graph_diagnostics_test.rs) · [Storage tests](../../../../src/storage/cache_test.rs) · [Domain tests](../../../../src/domain/validation_test.rs)

These measurements used Rust 1.95.0, Arch Linux aarch64 on an M1 Pro, and CPU 6 affinity. Timing surrounded ordinary stock processes with piped `{}\n` and EOF. Linux wait4 supplied child CPU times and lifetime peak RSS, which includes a launcher floor for short runs. Conditioning, input verification, and result verification were outside the timer. Filesystem pages were warm; other host activity, scheduling and clocks varied. The ranges from this corpus describe this host and sample only.

## Reproduce

Use the initialized issue-111 copies and their original seed-65 survey manifests, plus stock binaries built independently from the revisions below. The script makes private copies. It runs normal inode refresh on the smaller copies. On the 100k copy it updates only the cached inode of each verified file after checking it against its original size, mtime and SHA-256 in both the projection and manifest. A disposable 100k full-refresh preparation took over four minutes under contention and was excluded. Each tested build uses the same private copies. A second invocation of the measurement script requires a fresh output filename. [Preparation](prepare.py) · [Measurement](compare.py)

```sh
r="$PWD/docs/research/cli-optimization/diagnostics"
survey="$PWD/.artifacts/cli-baseline-20261129"
initial="$PWD/.artifacts/issue-111-linux/ab"
experiment=$(mktemp -d)
# Construct the diagnostics-only series on the same base, excluding independent experiments.
base_commit=$(git log -1 --format=%H --grep='^Avoid immediately repeating the root check after verifying directory links$')
git worktree add --detach "$experiment/base" "$base_commit"
git worktree add --detach "$experiment/final" "$base_commit"
for subject in \
  "Read compact source bindings for check and status" \
  "Validate decoded edges in one pass using knowledge indices" \
  "Stream validated edges into the diagnostic graph" \
  "Build sorted source sets only for the current provenance batch" \
  "Terminate the edge collection callback statement"
do
  revision=$(git log -1 --format=%H --fixed-strings --grep="$subject")
  git -C "$experiment/final" cherry-pick "$revision"
done
(cd "$experiment/base" && cargo build --release --locked --offline --bin letopis)
(cd "$experiment/final" && cargo build --release --locked --offline --bin letopis)
base="$experiment/base/target/release/letopis"
final="$experiment/final/target/release/letopis"
python -B "$r/prepare.py" "$initial" "$survey" "$experiment/fixtures" "$base"
taskset -c 6 python -B "$r/compare.py" "$experiment/fixtures" "$survey" "$base" "$final" "$experiment/direct.csv" --pairs 5
```

Intermediate commit subjects in order were `Read compact source bindings for check and status`, `Validate decoded edges in one pass using knowledge indices`, and `Stream validated edges into the diagnostic graph`. Build adjacent revisions the same way for each three-pair comparison. Apply the probe patch with `patch -p1` to the streaming revision and run the instrumented binary separately in the 100k copy to reproduce the phase observations. Original binary digests identify the exact measured builds. [Binary hashes](builds.csv)
