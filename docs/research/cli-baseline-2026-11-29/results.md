# CLI baseline measurements

Each invocation started a fresh CLI process. Wall time includes launch, captured I/O and process cleanup. Fixture setup and correctness checks ran outside the timer. The OS page cache was uncontrolled. CPU is user plus system time. CPU and lifetime peak RSS come from `wait4` for the CLI child and OS-accounted reaped descendants. Peak RSS is a lifetime maximum for that accounting scope. The harness did not measure simultaneous memory across the process family.

Each metric is reported as median [min–max]. `n` counts successful invocations that passed the correctness checks. The Failures column counts all other recorded invocations. Metric summaries use validated samples with a resource observation. A dash indicates no observation.

Raw observations are in `.artifacts/cli-baseline-20261129/{small,n1000,n10000,n100000,n100000-retry,extra,extra-retry-setup,extra-retry}/samples.jsonl` in the local workspace.

## Measured invocations

The corpus sizes are counts of knowledge nodes. Embeddings were disabled for the corpus runs. The 100,000-node campaign selected `status` and unchanged `search` after first use. The 60-node corpus has two knowledge files, so the two-file and all-file refresh recipes edit the same files.

| Knowledge nodes | Command or scenario | n | Failures | Wall, s | CPU, s | Peak RSS, MiB |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| 60 | `search` | 3 | 0 | 0.016228 [0.015452–0.017766] | 0.014503 [0.013271–0.015117] | 30.16 [30.16–30.16] |
| 60 | `inspect` | 3 | 0 | 0.021125 [0.021034–0.023907] | 0.017561 [0.017008–0.019277] | 30.16 [30.16–30.16] |
| 60 | `traverse` | 3 | 0 | 0.023966 [0.023010–0.028976] | 0.021011 [0.020973–0.021379] | 30.16 [30.16–30.16] |
| 60 | `check` | 3 | 0 | 0.019277 [0.016583–0.027074] | 0.015206 [0.014552–0.024612] | 30.16 [30.16–30.16] |
| 60 | `status` | 3 | 0 | 0.013953 [0.009043–0.017998] | 0.007390 [0.007218–0.011128] | 30.16 [30.16–30.16] |
| 60 | `search` after 1 changed file | 3 | 0 | 0.035695 [0.030876–0.040894] | 0.026632 [0.024363–0.033290] | 30.16 [30.16–30.16] |
| 60 | `search` after 2 changed files | 3 | 0 | 0.040414 [0.039603–0.041313] | 0.033115 [0.032707–0.033198] | 30.16 [30.16–30.16] |
| 60 | `search` after all files changed | 3 | 0 | 0.045789 [0.044776–0.055148] | 0.034025 [0.032632–0.047606] | 30.16 [30.16–30.16] |
| 60 | `index --full` | 3 | 0 | 0.052496 [0.039490–0.052510] | 0.044984 [0.031647–0.045474] | 30.16 [30.16–30.16] |
| 1,000 | `search` | 3 | 0 | 0.036323 [0.035430–0.036847] | 0.032502 [0.031848–0.033821] | 30.62 [30.62–30.62] |
| 1,000 | `inspect` | 3 | 0 | 0.069495 [0.066145–0.081341] | 0.066001 [0.062454–0.075410] | 30.62 [30.62–30.62] |
| 1,000 | `traverse` | 3 | 0 | 0.027025 [0.024504–0.030261] | 0.022778 [0.022547–0.027647] | 30.62 [30.62–30.62] |
| 1,000 | `check` | 3 | 0 | 0.058270 [0.056892–0.070847] | 0.053995 [0.053605–0.066175] | 30.62 [30.62–30.62] |
| 1,000 | `status` | 3 | 0 | 0.051505 [0.048073–0.067176] | 0.045220 [0.045010–0.063096] | 30.62 [30.62–30.62] |
| 1,000 | `search` after 1 changed file | 3 | 0 | 0.059212 [0.045867–0.061521] | 0.046518 [0.036243–0.049500] | 30.62 [30.62–30.62] |
| 1,000 | `search` after 2 changed files | 3 | 0 | 0.065882 [0.053785–0.083451] | 0.054764 [0.045116–0.069244] | 30.62 [30.62–30.62] |
| 1,000 | `search` after all files changed | 3 | 0 | 0.339574 [0.338523–0.341120] | 0.321698 [0.321293–0.325762] | 30.62 [30.62–30.62] |
| 1,000 | `index --full` | 3 | 0 | 0.321490 [0.319049–0.341256] | 0.307429 [0.305522–0.326036] | 30.62 [30.62–30.62] |
| 10,000 | `search` | 3 | 0 | 0.038433 [0.032536–0.041634] | 0.030647 [0.030471–0.038851] | 30.09 [30.09–30.09] |
| 10,000 | `inspect` | 3 | 0 | 0.521266 [0.507385–0.577035] | 0.494971 [0.484283–0.497259] | 30.09 [30.09–30.09] |
| 10,000 | `traverse` | 3 | 0 | 0.039012 [0.038959–0.049124] | 0.035380 [0.035293–0.045912] | 30.09 [30.09–30.09] |
| 10,000 | `check` | 3 | 0 | 0.427494 [0.425279–0.445273] | 0.418666 [0.415129–0.436307] | 41.02 [40.61–41.05] |
| 10,000 | `status` | 3 | 0 | 0.417743 [0.410661–0.425811] | 0.406283 [0.397413–0.411025] | 40.38 [40.05–40.39] |
| 10,000 | `search` after 1 changed file | 3 | 0 | 0.293913 [0.291709–0.303503] | 0.284437 [0.275634–0.289630] | 34.94 [34.92–34.95] |
| 10,000 | `search` after 2 changed files | 3 | 0 | 0.300150 [0.299394–0.307894] | 0.290038 [0.288591–0.293905] | 34.94 [34.91–34.95] |
| 10,000 | `search` after all files changed | 3 | 0 | 5.677126 [5.440381–5.745669] | 5.530394 [5.332314–5.532570] | 41.66 [41.28–41.77] |
| 10,000 | `index --full` | 3 | 0 | 5.445391 [5.393016–5.525132] | 5.324572 [5.315051–5.385366] | 41.62 [41.62–41.64] |
| 100,000 (retry) | `search` | 3 | 0 | 0.182424 [0.177476–0.222151] | 0.179207 [0.173958–0.219091] | 36.23 [36.23–36.42] |
| 100,000 (retry) | `status` | 3 | 0 | 4.254007 [4.245992–4.257404] | 4.205532 [4.186859–4.212652] | 295.92 [295.92–296.14] |

## First-use search

These searches started with an uninitialized projection and include its first publication.

| Knowledge nodes | n | Failures | Wall, s | CPU, s | Peak RSS, MiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| 60 | 1 | 0 | 0.053788 [0.053788–0.053788] | 0.037847 [0.037847–0.037847] | 27.16 [27.16–27.16] |
| 1,000 | 1 | 0 | 0.276057 [0.276057–0.276057] | 0.250724 [0.250724–0.250724] | 24.59 [24.59–24.59] |
| 10,000 | 1 | 0 | 3.065221 [3.065221–3.065221] | 2.954518 [2.954518–2.954518] | 40.12 [40.12–40.12] |
| 100,000 (120 s cap) | 0 | 1 | — | — | — |
| 100,000 (600 s cap) | 1 | 0 | 182.905906 [182.905906–182.905906] | 181.124276 [181.124276–181.124276] | 303.98 [303.98–303.98] |

## Conditioning invocations

The harness ran these calls before the corresponding measured series.

| Knowledge nodes | Command | n | Failures | Wall, s | CPU, s | Peak RSS, MiB |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| 60 | `search` | 2 | 0 | 0.016975 [0.016442–0.017508] | 0.015027 [0.014500–0.015554] | 28.66 [27.16–30.16] |
| 60 | `inspect` | 2 | 0 | 0.051143 [0.026241–0.076045] | 0.038102 [0.018748–0.057456] | 30.16 [30.16–30.16] |
| 60 | `traverse` | 2 | 0 | 0.024792 [0.021811–0.027774] | 0.020328 [0.019872–0.020784] | 30.16 [30.16–30.16] |
| 60 | `check` | 2 | 0 | 0.018036 [0.016943–0.019128] | 0.015174 [0.015069–0.015279] | 30.16 [30.16–30.16] |
| 60 | `status` | 2 | 0 | 0.008474 [0.007541–0.009407] | 0.007423 [0.007064–0.007783] | 30.16 [30.16–30.16] |
| 1,000 | `search` | 2 | 0 | 0.042804 [0.042533–0.043076] | 0.039954 [0.039937–0.039971] | 27.86 [25.09–30.62] |
| 1,000 | `inspect` | 2 | 0 | 0.151941 [0.075766–0.228116] | 0.102695 [0.069029–0.136362] | 30.62 [30.62–30.62] |
| 1,000 | `traverse` | 2 | 0 | 0.024606 [0.024473–0.024740] | 0.022450 [0.022313–0.022588] | 30.62 [30.62–30.62] |
| 1,000 | `check` | 2 | 0 | 0.059122 [0.058973–0.059272] | 0.054774 [0.054751–0.054797] | 30.62 [30.62–30.62] |
| 1,000 | `status` | 2 | 0 | 0.057686 [0.045851–0.069522] | 0.052687 [0.042980–0.062395] | 30.62 [30.62–30.62] |
| 10,000 | `search` | 2 | 0 | 0.043019 [0.035931–0.050107] | 0.040605 [0.033947–0.047262] | 27.59 [25.09–30.09] |
| 10,000 | `inspect` | 2 | 0 | 1.200850 [0.496859–1.904842] | 0.795394 [0.477525–1.113263] | 30.09 [30.09–30.09] |
| 10,000 | `traverse` | 2 | 0 | 0.039093 [0.038090–0.040096] | 0.036151 [0.035768–0.036535] | 30.09 [30.09–30.09] |
| 10,000 | `check` | 2 | 0 | 0.430413 [0.425553–0.435272] | 0.417265 [0.414040–0.420490] | 40.63 [40.62–40.64] |
| 10,000 | `status` | 2 | 0 | 0.408677 [0.404176–0.413177] | 0.399844 [0.396621–0.403068] | 39.98 [39.89–40.06] |

## Supplementary invocations

Each startup round ran `--version`, `init` and `config` in order in a new empty Git repository. Foreground `embed --drain` used two-document fixtures with loopback mock Ollama providers. In the final retry, each round added two tracked documents to its startup fixture after `config`. Each timed drain made two provider requests and cleared both pending jobs. The subsequent query and corpus check ran outside the drain timer.

| Run | Command | n | Failures | Wall, s | CPU, s | Peak RSS, MiB |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `extra` | `--version` | 2 | 0 | 0.002222 [0.001149–0.003295] | 0.000736 [0.000690–0.000781] | 29.58 [28.58–30.58] |
| `extra` | `init` | 2 | 0 | 0.030504 [0.029973–0.031034] | 0.010030 [0.009891–0.010170] | 29.58 [28.58–30.58] |
| `extra` | `config` | 2 | 0 | 0.002489 [0.001984–0.002994] | 0.001325 [0.001116–0.001535] | 29.58 [28.58–30.58] |
| `extra` | `embed --drain` | 1 | 0 | 0.017111 [0.017111–0.017111] | 0.008031 [0.008031–0.008031] | 30.58 [30.58–30.58] |
| `extra-retry-setup` | `--version` | 1 | 0 | 0.001284 [0.001284–0.001284] | 0.000639 [0.000639–0.000639] | 28.59 [28.59–28.59] |
| `extra-retry-setup` | `init` | 1 | 0 | 0.016744 [0.016744–0.016744] | 0.006838 [0.006838–0.006838] | 28.59 [28.59–28.59] |
| `extra-retry-setup` | `config` | 1 | 0 | 0.001655 [0.001655–0.001655] | 0.001184 [0.001184–0.001184] | 28.59 [28.59–28.59] |
| `extra-retry` | `--version` | 3 | 0 | 0.001552 [0.001100–0.002113] | 0.000744 [0.000631–0.000798] | 30.09 [28.59–30.09] |
| `extra-retry` | `init` | 3 | 0 | 0.015907 [0.015094–0.016304] | 0.008482 [0.006710–0.009430] | 30.09 [28.59–30.09] |
| `extra-retry` | `config` | 3 | 0 | 0.001610 [0.001240–0.003018] | 0.001126 [0.000899–0.001517] | 30.09 [28.59–30.09] |
| `extra-retry` | `embed --drain` | 3 | 0 | 0.013209 [0.011821–0.014493] | 0.007631 [0.007624–0.010292] | 30.09 [30.09–30.09] |

## Failure details

- The `n100000` campaign stopped at first use before collecting measured calls.
- The `n100000` first-use `search` ended with `timeout` and exit code `-15`. It recorded 120.011439 s elapsed, 118.858973 s CPU and 277.91 MiB peak RSS through termination. The oracle reported `process or capture failure`.
- The `extra` driver stopped with `ValueError: vector-only canary was not demonstrated`. Its table covers the attempts written before that stop. The failed canary produced no validated drain receipt and the third round was skipped.
- The `extra-retry-setup` attempt stopped at an untimed status check with a synthetic lock held. It saved three valid startup observations before the stop and collected no drain timing.
