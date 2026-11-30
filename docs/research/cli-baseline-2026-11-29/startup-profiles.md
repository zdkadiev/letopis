# CLI startup and two-document embedding drain

The ELF dynamic linker accounted for most sampled user-space CPU on `--version` and `--help`. Database opening and setup accounted for most sampled stacks on fresh `init` and on `embed --drain` with two pending documents. Each command has 24 independent captures from the same Linux release binary as the latency survey. [Ordinary wall-time and resource measurements](results.md)

| Command | Samples pooled | Samples per run, min–max | Observed attribution |
| --- | ---: | ---: | --- |
| `--version` | 83 | 0–8 | The dynamic linker was the leaf on 60 samples (72.3%). libc supplied 12 leaves and the product executable supplied 10. |
| `--help` | 92 | 1–7 | The dynamic linker supplied 73 leaves (79.3%). Only three stacks included `help_get_by_args`. |
| `config` | 200 | 6–13 | The dynamic linker supplied 72 leaves (36.0%). Git repository opening appeared in 38 stacks (19.0%), and gix configuration loading appeared in 32 (16.0%). |
| Fresh `init` | 1,678 | 56–97 | 1,213 stacks (72.3%) included `open_confined_databases`. SQLite batch execution appeared in 821 (48.9%) and the SQLite parser in 768 (45.8%). |
| `embed --drain` | 2,148 | 76–105 | 1,302 stacks (60.6%) included `open_confined_databases`. Schema presence checks appeared in 509 (23.7%) and `drain_ready` in 282 (13.1%). The provider's `vectors_compute_by_texts` appeared in 31 (1.4%). |

The linker shares count instruction pointers inside `ld-linux-aarch64.so.1`, including addresses without function names. The other stack shares count samples containing a given function anywhere in the recovered call chain. They overlap. Counts pool individual samples across runs, so runs with more samples carry more weight. One successful version process ended before recording a sample. The coarse counts support library-level attribution for the short commands and give little resolution for individual application functions.

On both database workloads, `open_confined_databases` sets up a cache writer, vector writer and cache reader and attaches the databases. Each configured connection verifies SQLite and vector capabilities and executes an FTS5 create/drop probe. For fresh initialization, the profile also captured vector bootstrap in 331 stacks (19.7%). These observations identify shared setup work and allow a focused follow-up on the costs of individual checks. [Database opening](../../../src/lib.rs) · [Connection setup](../../../src/storage/connection.rs) · [Schema checks](../../../src/storage/schema.rs)

The drain used a loopback HTTP fixture. Its CPU shares cover the profiled client and exclude kernel execution, blocked time and provider-process CPU. The provider observation therefore describes active client CPU for this specific two-document case. Network and model latency require separate measurements.

## Workload verification

Each round created an empty Git repository, verified that it had no service directory, and profiled `init`. The driver checked the success payload and the presence of both databases, the config file and the ignore file. It then captured version, help and config in that initialized repository. Version matched the manifest, config matched the stored JSON, and help contained the usage and command list. Each output also matched a reference invocation byte for byte.

The driver staged two distinct Markdown documents, verified that lexical search for `vectorprobe` returned no results, and enabled the local fake provider. A drain under a held embedding lock made zero requests. Before the profiled drain, status showed two pending jobs. Every profiled drain succeeded, made exactly two requests, and left zero pending or failed jobs. A subsequent search made one query request and returned only `b.md`. The final corpus check returned no problems, and the embedding lease was released.

## Method and reproduction

The build receipt pins product revision `ba9425beaea1889abb2c7a202d0b2570c1555b77` and binary SHA-256 `c13581db22cdeb62b291551b1cf62812628a45fc5c6756f6e885863c1d8c6557`. The driver verifies the receipt, binary and source inputs before and after the series. Linux perf recorded the user-mode CPU clock at a fixed 50,000 ns event period with DWARF call stacks. This higher rate captured work during short-lived processes and adds instrumentation overhead. Samply imported all 120 perf files into Firefox Profiler format. The summary checks decoded sample totals against the imports and retains samples with unresolved stacks in the denominator.

Run the driver from the repository root with the retained local tools and a fresh output directory.

```sh
d="$PWD/.artifacts/cli-baseline-20261129"
python3 -B docs/research/cli-baseline-2026-11-29/startup_profiles.py \
  "$d/small/build/build.json" "$d/startup-profiles-repeat" "$d/samply-tools" --runs 24
```

Local evidence is under `.artifacts/cli-baseline-20261129/startup-profiles/native/`. Each numbered round has per-command directories containing `cpu.data`, the imported `cpu.json.gz`, decoded `stacks.txt`, captured output, logs and validation. The root `summary.json` contains pooled leaf, library and inclusive symbol counts. For example, load round zero's drain profile with the following command. [Collection and summary driver](startup_profiles.py)

```sh
"$d/samply-tools/bin/samply" load "$d/startup-profiles/native/0/drain/cpu.json.gz"
```
