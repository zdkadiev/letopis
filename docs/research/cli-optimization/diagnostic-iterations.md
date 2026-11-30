# Filesystem and identity parsing trials

The initial 10k trace showed six named-root verifications per successful depth-one live source read. Two directly repeated the verification at the end of the preceding ancestor check. Removing them cut the count from 44 to 36 filesystem and descriptor calls. The final implementation also saves the device and inode of the held root descriptor at construction. Each later verification still opens the named root with `DIRECTORY | NOFOLLOW`, stats that open descriptor and compares its identity. A separate 60-owner trace counted **32 calls per capture**, 60 captures and 216,000 bytes read for both commands. The larger baseline trace and the independent race mutations are in the [initial investigation](../issue-111-linux/report.md). [Final syscall counts](live-capture-syscalls.csv)

| Incremental change | 10k status / check | 100k status / check | Decision |
|---|---:|---:|---|
| Remove consecutive root checks | 8.0% / 8.7% | 6.2% / 9.3% | Keep |
| Reuse held root identity | 1.5% / 0.9% | 1.5% / 2.6% | Keep |
| Borrow the held descriptor for traversal | 0.1% / 1.2% | 0.2% / −0.8% | Discard |
| Avoid rebuilding already normalized paths | 1.6% / 3.0% | 1.2% / 2.9% | Keep |
| Validate a canonical knowledge ID before copying its complete spelling | 5.9% / 6.2% | 6.4% / 4.6% | Keep |

Values are median within-pair wall-time reductions against the preceding candidate at that stage. The initial study had five measured pairs, the filesystem follow-ups three and the parser trials four. The discarded descriptor change followed the root identity trial. Parser trials ran on an intermediate branch with streaming graph validation. Each pair used the same initialized copy and alternated execution order across pairs. Each series also had an excluded conditioning pair. The first exploratory 10k filesystem series overlapped unrestricted compilation and was highly variable. Its samples and the rerun with affinity-controlled compilation are both available in [the trial data](samples.csv).

The root identity prototype stored the service's unsigned identity on Linux. Production stores the native device number to preserve signed device IDs on other Unix platforms. The descriptor prototype moved the root out of the ancestor chain and changed over 100 lines. Three large pairs included improvements and regressions. The existing representation remains in use.

A 999 Hz `cpu-clock:u` profile of each complete 100k command before streaming graph validation put knowledge-ID parsing on 13.0% of sampled user CPU for status and 12.1% for check. SQL materialization repeatedly parsed canonical IDs. The parser now borrows canonical paths through validation, including Markdown suffix and anchor checks, then allocates the whole ID once. Dot segments, repeated separators and parent components still use the path normalizer. The isolated domain tests failed when verification of the Markdown suffix was removed and when an unnormalized raw spelling was returned. The profile shares exclude kernel CPU and overlap with their callers.

After integrating the compact bindings and ID parser, two further trials discarded each fully decoded node after extracting its knowledge ID. One inserted IDs directly into the ordered set. The other collected IDs first and built the set in bulk. Both saved about 10 MiB at 100k. Direct insertion slowed status by 2.8% and check by 1.5% in the paired medians. Bulk construction slowed them by 1.5% and 1.9%. All twelve 100k command pairs favored the current code for latency. These prototypes were discarded. The shipped batch change saves about 60 MiB for a smaller latency cost. [Batch and graph measurements](diagnostics/README.md)

To trace the final filesystem behavior, run from an initialized disposable fixture. Set `out`, `binary`, and `report` to absolute paths:

```sh
printf '{}\n' | strace -f -qq -y -s 0 -e trace=%file,%desc -o "$out/status.trace" "$binary" status
python3 "$report/issue-111-linux/count-captures.py" --held-root-identity "$out/status.trace" "$PWD"
```

The trace counter checks the syscall sequence around each read and rejects incomplete captures or unaccounted shard opens. Filesystem, allocator and CPU instrumentation ran separately from ordinary timings. The corpus has one directory below the root and multiple addressed ranges per shard. The [independent workload controls](../issue-111-linux/controls.md) cover changed file sizes and path depth.
