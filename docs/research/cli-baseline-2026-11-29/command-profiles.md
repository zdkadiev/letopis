# Where Letopis spends CPU by command

**The largest indexing cost changes with the size of the edit.** When one of 334 knowledge files changed, collecting source references accounted for 57% of user-space CPU samples in `index`. When a full index republished all files, applying each file's changes to the graph accounted for 39%. On first-use search at 100k, source-reference collection was again the largest identified cost at 54%. Both operations scan corpus-wide data. They are the first places to investigate for small edits and full publications respectively. [Publication loop and graph implementation](../../../src/service/document_refresher.rs)

These profiles use the same release binary as the November 29 baseline. The percentages describe sampled user-space CPU on synthetic workloads. Inclusive percentages count stacks containing the named function and can overlap. Leaf percentages count where samples actually landed. Kernel execution, time waiting for disk or locks, and the fake provider's CPU are outside these measurements. Wall-time medians come from separate unprofiled invocations. [Baseline and host](report.md) · [Ordinary timing distributions](results.md)

| Command and measured state | Where the samples landed | Code |
|---|---|---|
| `--version`, `--help`, fresh process | The ELF dynamic loader held the leaf in 60/83 version samples (72%) and 73/92 help samples (79%), aggregated across 24 launches each. | [CLI startup](../../../src/main.rs), [help dispatch](../../../src/cli/help.rs) |
| `init`, fresh empty Git repo | Opening and initializing the confined databases appeared on 72% of stacks. File creation and schema initialization are part of this workload. | [Database opening](../../../src/lib.rs), [storage initialization](../../../src/storage/connection.rs) |
| `config`, initialized empty repo | Loader leaves accounted for 36%. Opening the Git repository appeared on 19% of stacks. | [Config command](../../../src/commands.rs), [repository opening](../../../src/git/repository.rs) |
| `check`, clean 10k | Collecting corpus problems accounted for 92% inclusive, with source diagnostics at 60% and graph diagnostics at 33%. | [Shared diagnostics](../../../src/service/utils.rs), [check](../../../src/service/check.rs) |
| `status`, clean 10k | Corpus diagnostics accounted for 98% inclusive, with source diagnostics at 62% and graph diagnostics at 36%. | [Status](../../../src/service/status.rs), [source observation](../../../src/service/provenance.rs) |
| `inspect`, one element, conditioned 10k | File capture appeared on 66% of stacks. SHA-1 and SHA-256 compression together accounted for 49% at the leaf. Inspect captures a snapshot even when the response requests one element. | [Inspection](../../../src/service/inspection.rs), [Git object handling](../../../src/git/repository.rs) |
| `traverse`, two outgoing hops, clean 10k | Resolving links took 33% inclusive, refresh 29%, and opening databases 27%. The graph walk itself appeared on 1.7% of stacks. | [Traversal](../../../src/service/traversal.rs) |
| `search`, unchanged FTS query, 10k | Refresh accounted for 45%, including 35% in change detection. Opening the databases accounted for 31%. | [Search](../../../src/service/search.rs), [change detection](../../../src/service/document_refresher.rs) |
| `index` and `index --verify`, unchanged 10k | Opening databases accounted for 50% and 40% respectively. Change detection accounted for 29% and 19%. Both calls reported zero updated files. | [Database opening](../../../src/lib.rs), [refresh and verification](../../../src/service/document_refresher.rs) |
| `index` or `search` after editing one file, 10k | Collecting source references accounted for 57% and 54% respectively. Reconstructing the effective graph from storage contributed about 30% in each call. For every edge targeting a source, the reference collector scans knowledge IDs looking for a collision. | [Reference collection](../../../src/service/document_refresher.rs#L983), [graph loading](../../../src/service/document_refresher.rs#L884) |
| `index --full` or `search` after editing all files, 10k | Applying projections to the graph accounted for 39% and 38%. Each updated file invokes `EffectiveGraph::apply`, whose retain predicate visits existing edges. Publishing per-file projections took another 17% and 18% inclusive respectively. | [Graph application](../../../src/service/document_refresher.rs#L947), [projection writes](../../../src/service/document_refresher.rs#L823) |
| `search`, first use, 100k | Of 34,030 sampled stacks, 53.7% included collecting source references, 24.6% included applying projections and 8.3% included finding file IDs by scanning knowledge IDs for matching paths. The command returned the expected search hit and published 100k knowledge elements, 100k sources and 500k edges. | [Reference collection](../../../src/service/document_refresher.rs#L983), [file ID lookup](../../../src/service/document_refresher.rs#L975) |
| Internal `embed --drain`, two pending documents, fake loopback provider | Opening databases appeared on 61% of stacks, with schema presence checks at 24% overall. The provider call appeared on 1.4% of sampled CLI stacks. Real inference latency cannot be inferred from this fixture. | [Database opening](../../../src/lib.rs), [embedding](../../../src/service/embedding.rs) |

The index figures use Samply-imported stacks symbolized offline against the local executable and libraries. There were 119 samples for unchanged index, 108 for verify, 231 for a one-file index and 5,035 for full index. Search after one and all edits yielded 248 and 5,105 samples. All profiled invocations passed the command and SQLite projection oracles. Full index updated 334 files and incremental index updated one. The separate GNU full-index run identified byte comparison as a hot leaf. The user-space DWARF stacks supplied the caller attribution needed to identify graph application. [Read-command evidence](read-profiles.md) · [Startup and drain evidence](startup-profiles.md)

The follow-up on issue #111 measured repeated filesystem checks, tested a two-line candidate on both commands, and traced graph allocation lifetimes. [Check and status investigation](../issue-111-linux/report.md)

## Reproduce the index and publication profiles

Direct Samply recording requests kernel samples on this host. Signed Arch Linux ARM perf 7.2.11 recorded user-space CPU with timestamps and DWARF call chains. Samply 0.13.1 imported the recordings locally. The host kept its existing kernel permissions. The local tool bundle and raw evidence sit under `.artifacts/cli-baseline-20261129/`. Each index capture stores the actual recording command and stdout/stderr, a validation receipt, `perf.data` and an importable `profile.json.gz`. For locally resolved symbols, keep the pinned binary and module files. The summary driver verifies ELF build IDs. [Offline stack summary](summarize-profile.py)

Run after generating the baseline. Choose fresh output directories. The retained runs are named `index-samply`, `index-clean-samply` and `first-use-samply` respectively. The two short unchanged modes use a higher sampling frequency. The recording of first-use publication uses 199 Hz to bound profile size.

```sh
d="$PWD/.artifacts/cli-baseline-20261129"
samply="$d/samply-tools/bin/samply"
perf="$d/samply-tools/perf-root/usr/bin/perf"
research=docs/research/cli-baseline-2026-11-29
python3 -B "$research/index-profiles.py" "$d" "$samply" "$d/repeat-index" --perf "$perf"
python3 -B "$research/index-profiles.py" "$d" "$samply" "$d/repeat-clean" --perf "$perf" --clean-only
python3 -B "$research/index-profiles.py" "$d" "$samply" "$d/repeat-first" --perf "$perf" --first-use-100k
python3 -B "$research/summarize-profile.py" "$d/repeat-index/index-full/profile.json.gz" > "$d/repeat-index/index-full/stacks.json"
```
