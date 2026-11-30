# Memory during graph and source diagnostics

Both `check` and `status` read and decode the complete node and edge collections twice during one diagnostic pass. On the 10,000-knowledge-node fixture each command materialized **40,000 node rows and 100,000 edge rows** across those four calls. The first pair feeds graph validation. The second pair feeds source provenance, which uses only the knowledge nodes and external edges. The edge fetch alone raised glibc-accounted occupancy by **15.43–15.46 MiB** on each call. These observations identify work that both commands repeat within their own pinned read transaction. [Diagnostic collection](../../../src/service/utils.rs) · [Graph diagnostics](../../../src/service/graph_diagnostics.rs) · [Storage queries and decoders](../../../src/storage/cache.rs)

## Measurements

A separate GDB inferior ran each command on a verified private copy of the initialized seed-65 fixture. At each symbol entry and selected function returns, the probe read Linux `/proc/PID/status` and called glibc `mallinfo2()`. The allocator column adds occupied arena bytes (`uordblks`) and mmap-backed chunk bytes (`hblkhd`). It includes allocations from SQLite and other native libraries, allocator rounding, and any chunks glibc accounts as occupied after a free. RSS measures resident pages across the process. Each cell is one snapshot in MiB. These data support phase comparisons. They do not identify individual allocation sites, cumulative allocation volume, or maximum heap usage between stops.

| Program point | Check allocator | Status allocator | Check RSS | Status RSS |
| --- | ---: | ---: | ---: | ---: |
| Enter diagnostic collection | 1.59 | 0.31 | 10.27 | 8.72 |
| Graph returns all nodes | 11.09 | 10.43 | 17.45 | 16.67 |
| Graph returns all edges | 26.55 | 25.88 | 31.14 | 30.20 |
| Graph returns file rows | 26.62 | 25.95 | 31.20 | 30.25 |
| Enter domain validation with knowledge IDs and edge set | 17.71 | 17.05 | 27.31 | 26.36 |
| Return from domain validation | 17.72 | 17.06 | 28.09 | 27.16 |
| Source diagnostics begin second node fetch | 2.99 | 2.34 | 28.09 | 27.16 |
| Source diagnostics return all nodes | 11.09 | 10.43 | 28.09 | 27.16 |
| Source diagnostics return all edges | 26.52 | 25.86 | 35.28 | 34.33 |
| Enter first provenance batch with binding map built | 21.00 | 20.35 | 41.44 | 40.48 |

By the second node fetch, graph allocations had largely been released. Its rows were decoded again, and RSS stayed high while the allocator reused resident pages. On entry to the first provenance batch, both commands had already paid the cost of building the full binding map. The 256-owner batch limit bounds provenance requests and observations. The node vector and binding map both live across batches. The graph validation entry and return bracket temporary domain allocations and cannot establish their peak. [Collection and binding lifetime](../../../src/service/utils.rs) · [Batch size](../../../src/service/mod.rs) · [Domain validation](../../../src/domain/validation.rs)

The release had debug line tables, binary digest `c13581db22cdeb62b291551b1cf62812628a45fc5c6756f6e885863c1d8c6557`. Each private copy underwent a refresh to account for changed inodes. Every manifest input hash matched and both profiled CLI results passed the survey oracle. Each verified projection held 10,000 knowledge nodes, 10,000 source nodes and 50,000 edges. Check reported zero problems. Status reported revision 2, zero backlog, zero failures, zero locks and zero problems. The source is synthetic and the debugger perturbs execution. These are phase measurements for this corpus and build, unsuitable for timing comparisons.

## Scale check at 100,000 knowledge nodes

Each command read **400,000 node rows and 1,000,000 edge rows** across the same four calls. Each full edge fetch increased allocator occupancy by approximately 139.37 MiB. Source diagnostics retained the full node vector while forming bindings. RSS remained high after graph data was dropped. The values below use the same measurement points and units as the 10k table.

| Program point | Check allocator | Status allocator | Check RSS | Status RSS |
| --- | ---: | ---: | ---: | ---: |
| Graph returns all nodes | 73.10 | 72.27 | 71.17 | 70.09 |
| Graph returns all edges | 212.46 | 211.64 | 207.77 | 206.70 |
| Enter domain validation | 150.34 | 149.52 | 169.45 | 168.39 |
| Source diagnostics begin second node fetch | 3.15 | 2.34 | 177.41 | 176.38 |
| Source diagnostics return all edges | 212.45 | 211.64 | 234.72 | 233.67 |
| Enter first provenance batch | 172.22 | 171.43 | 240.66 | 239.61 |

The two instrumented processes ran sequentially on the same idle private study copy after its ordinary trials, with setup, GDB and inferiors restricted to CPUs 4–6. For each command, all 4,334 input hashes matched the manifest, the checked revision stayed at 2 and independent SQL counts confirmed 100,000 knowledge nodes, 100,000 source nodes and 500,000 edges. Both CLI receipts passed. Check reported zero problems, and status reported no locks or problems. The case is one observation per program point per command. An initial fresh-copy setup exceeded the standard 120-second inode-refresh allowance before instrumentation began. The recorded 100k runs used the already initialized copy and required no further conditioning.

## Smallest candidate to test

Start with the second edge query in `CheckObservations::get_source_bindings`. It builds a full `Vec<Edge>` by joining resolved declarations and unioning unresolved declarations, ordering and decoding every result. The caller then discards the 40,000 knowledge-target edges on this fixture and clones the source owner and URI from the 10,000 external edges into the binding map. A storage query projecting only external owner URI and source URI could group the returned bindings in one pass. It can avoid constructing the discarded edges and cloning retained pairs. Compare both CLI responses, edge-decode counts, phase occupancy and uninstrumented wall time on identical copies before claiming an improvement. Filtering external declarations alone leaves the full graph-phase traversal and the second node read in place. [Binding reduction](../../../src/service/utils.rs) · [Resolved and unresolved declaration decoding](../../../src/storage/cache.rs)

Keep the same read scope and grouping by owner, including owners with empty bindings. Preserve URI validation, deduplication and typed error behavior. The existing query decodes all declarations, and graph validation already reads them earlier in the same pinned view. Check consistency against malformed persisted data and the resolved/unresolved representation before narrowing the second query. Path-filtered checks still require global graph membership and includes-cycle analysis before selection by owner. Preserve deterministic representatives, dangling targets, the final sorted/deduplicated findings limit and live-source observation rules. A second candidate is to project only the knowledge IDs needed by graph diagnostics or the owner/snapshot pairs needed by source observations. Compare peak occupancy before choosing to share large vectors across phases because their present lifetimes overlap only within each phase. [Graph rules](../../../src/domain/validation.rs) · [Diagnostics contract](../../zkit/letopis/contracts/I-11-diagnostics.md) · [Read-view contract](../../zkit/letopis/contracts/I-8-read-view.md)

## Reproduce

Run from the project root on Linux/glibc with GDB, Python, a C compiler and the baseline survey. Supply a fresh output directory. The helper shared object exposes the system allocator's typed result to GDB and loads only in the observed inferior. The driver verifies the executable and source digests, conditions one private copy per command and checks the observed phase sequence, exit status, JSON response and SQL projection counts. Each command directory contains the CLI output, GDB transcript, raw allocator bytes, RSS and resident high-water mark in KiB, and oracle receipt. The original captures are in `.artifacts/issue-111-linux/memory/{check,status}/`. [Reproduction driver](memory.py) · [Scenario preparation](../../../tests/performance/scenarios.py) · [CLI and SQL oracles](../../../tests/performance/report.py)

```sh
python docs/research/issue-111-linux/memory.py \
  .artifacts/cli-baseline-20261129/n10000 \
  .artifacts/issue-111-linux/memory-reproduction
```

For the 100k capture, supply the previously initialized private study copy as the third argument. The driver checks hashes, projection counts and revision. The two raw receipts and GDB transcripts are under `.artifacts/issue-111-linux/memory/100k-initialized/{check,status}/`.

```sh
taskset -c 4-6 python docs/research/issue-111-linux/memory.py \
  .artifacts/cli-baseline-20261129/n100000-retry \
  .artifacts/issue-111-linux/memory/100k-reproduction \
  .artifacts/issue-111-linux/ab/fixture-100000
```
