# CPU profiles of initialized read commands at 10,000 knowledge nodes

## Samply profiles from Linux perf recordings

A separate series recorded each conditioned command with perf at 999 Hz, user-space CPU only, using DWARF call chains. Samply imported each recording into a Firefox Profiler JSON file. Perf resolved the symbols for the table below. Inclusive shares count every sampled stack containing the function and therefore overlap. All five recorded CLI responses and their projection counts passed independent validation. Perf reported zero lost samples in each capture.

| Command | Usable stacks | Attribution |
| --- | ---: | --- |
| check | 246 | Corpus diagnostics 92.3% inclusive, with source diagnostics 59.8% and graph diagnostics 32.5%. Edge retrieval appeared on 35.4% of stacks. |
| status | 235 | Corpus diagnostics 97.9% inclusive, with source diagnostics 62.1% and graph diagnostics 35.7%. Edge retrieval appeared on 37.5% of stacks. |
| inspect | 435 | Candidate file capture 66.4% inclusive, Markdown parsing 46.7% inclusive. SHA-1 compression states took 26.9% exclusive and SHA-256 compression took 22.3% exclusive. |
| traverse | 19 | Six samples each included database opening, refresh and link observation. Four included refresh change detection. |
| unchanged FTS search | 12 | Five samples included database opening and three included refresh change detection. |

Raw perf records, Samply imports, symbolized reports, command receipts and oracle results are under `.artifacts/cli-baseline-20261129/read-profiles/perf-samply/<command>/`. The two short commands provide too few samples for stable percentages. This user-space event excludes kernel execution, which matters particularly for filesystem calls.

### Higher-frequency repeats of short commands

At 9,999 Hz on fresh, separately conditioned copies, traversal produced 173 usable stacks and unchanged FTS search produced 130. Both CLI responses and projections passed validation. Perf reported zero lost samples.

| Command | Inclusive share of sampled user-space CPU |
| --- | --- |
| traverse | Link observation 33.0%, refresh 29.5%, confined database opening 26.6%, graph walk 1.7% |
| unchanged FTS search | Refresh 45.4%, including change detection 34.6%. Confined database opening 30.8%, SQLite statement preparation 23.1%. |

These single-run profiles give more resolution on the work shared by short commands. The traversal capture also locates more CPU in resolving returned links than in the graph walk itself. Raw records and receipts are under `read-profiles/short-9999/<command>/`. Add `--high-frequency` to the perf/Samply reproduction command below and choose a fresh output directory to run these two cases.

## Independent GNU gprofng recordings

Each row describes one GNU gprofng high-frequency recording after two validated conditioning calls. Each command ran on a separate copy of the initialized synthetic corpus. The driver verified the pinned executable, product inputs and fixture file hashes, and refreshed copied inode observations before conditioning. CPU estimates below are rounded to milliseconds. Inclusive entries overlap and missing caller frames limit attribution. The ordinary medians are reported separately. [Survey timings](results.md)

| Command | Sampled CPU | Selected frames and estimated CPU |
| --- | ---: | --- |
| check | 420 ms | Root directory verification 113 ms inclusive (86 ms exclusive), source observation 59 ms inclusive, edge retrieval 50 ms inclusive, graph diagnostics 39 ms inclusive |
| status | 388 ms | Root directory verification 102 ms inclusive (80 ms exclusive), source observation 50 ms inclusive, edge retrieval 47 ms inclusive, graph diagnostics 34 ms inclusive |
| inspect | 474 ms | SHA-1 compression states 102 ms exclusive, SHA-256 compression 101 ms exclusive, Markdown parsing 44 ms inclusive, Git object write 5 ms inclusive |
| traverse | 35 ms | Root directory verification 10 ms inclusive, SQLite parser 7 ms inclusive, refresh change detection 5 ms inclusive, link observation 4 ms inclusive |
| search, unchanged FTS | 35 ms | Root directory verification 10 ms inclusive, confined database opening and SQLite parser each 7 ms inclusive, refresh change detection 5 ms inclusive |

**Check and status** both collect corpus-wide problems. The shared implementation reads nodes and edges and observes bound sources in batches. The root verification frame, prominent in both recordings, opens the root path and compares the identities of the opened and pinned directories. The measurements identify costs to investigate when seeking to reduce repeated work while retaining confinement and replacement detection. [Diagnostic collection](../../../src/service/utils.rs) · [Root directory checks](../../../src/filesystem/local.rs) · [Status](../../../src/service/status.rs) · [Check](../../../src/service/check.rs)

**Inspect** captured one requested element but visited every candidate to parse files and assemble a durable snapshot. The two compression functions alone accounted for approximately 43% of sampled CPU on the conditioned call. In a separate first inspection of a fresh copy, object writes accounted for 169 ms inclusive out of 731 ms sampled CPU, compared with 5 ms out of 474 ms after conditioning. Incomplete stack unwinding prevents assigning all hashing to a specific caller. [Snapshot capture](../../../src/service/inspection.rs) · [Git object writes](../../../src/git/repository.rs)

**Traverse and unchanged search** both sampled directory verification, SQLite work and refresh change detection. Traverse also sampled graph edge retrieval and link construction. With roughly 35 one-millisecond observations per recording, small differences between frames are unstable. These captures support investigating shared per-command work before attributing latency to depth-two traversal or the full-text lookup alone. [Traversal](../../../src/service/traversal.rs) · [Search](../../../src/service/search.rs) · [Change detection](../../../src/service/document_refresher.rs)

## Validation and reproduction

All ten conditioning calls and five profiled responses passed the survey oracles. Each verified projection contained 10,000 knowledge nodes, 10,000 source nodes and 50,000 edges. The checks covered the inspection fragment and snapshot, expected traversal neighborhood, exact FTS match, empty check findings, and published status without locks or problems. Raw experiment directories, sorted inclusive and exclusive tables, output and validation receipts are under `.artifacts/cli-baseline-20261129/read-profiles/conditioned/`. The separate first-call profiles are under `read-profiles/gprofng/`. The initial Samply direct recording failed the host's perf permission check. [Driver](read_profiles.py) · [Oracle implementation](../../../tests/performance/report.py)

Run from the repository root with a fresh output directory and the initialized 10k survey available.

```sh
d="$PWD/.artifacts/cli-baseline-20261129"
python3 -B docs/research/cli-baseline-2026-11-29/read_profiles.py \
  "$d/n10000" "$d/read-profiles-repeat" /usr/bin/gprofng
```

To reproduce the perf and Samply series using the retained local tools, substitute the Samply executable as the driver's third argument. The driver uses the sibling extracted perf installation.

```sh
python3 -B docs/research/cli-baseline-2026-11-29/read_profiles.py \
  "$d/n10000" "$d/perf-read-profiles-repeat" "$d/samply-tools/bin/samply"
```
