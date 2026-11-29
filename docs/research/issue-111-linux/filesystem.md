# Linux filesystem traces for issue 111

On the initialized 10k fixture, both commands made 10,000 fresh live captures. Each baseline capture made 44 file or descriptor syscalls. Six named-root identity checks accounted for 24 of them. Removing the two checks immediately following a successful ancestry verification reduced each capture to 36 syscalls. The other four root checks, every source read, and every ancestor and leaf check still ran. These counts come from full-process traces of the stock baseline and candidate. [Candidate patch](candidate.patch) · [All syscall counts](syscalls.csv)

| Complete invocation | File/descriptor syscalls, baseline → candidate | Inside live captures | Outside live captures |
|---|---:|---:|---:|
| check | 475,371 → 393,331 | 440,000 → 360,000 | 35,371 → 33,331 |
| status | 454,457 → 374,337 | 440,000 → 360,000 | 14,457 → 14,337 |

The remaining difference outside the source captures was also confined to opens, descriptor stats and closes. The candidate changes shared observation functions also reached by other filesystem operations. The table counts filtered syscall entries. It does not estimate their durations or disk I/O.

## What one capture did

Both copies had 10,000 external edges, 10,000 source nodes, 10,000 knowledge nodes and 50,000 total edges. Each local path had one ancestor below the root, `sources/`. The trace contained 100 distinct 6,000-byte shard paths, each opened exactly 100 times. All 10,000 captures in each of the four stock traces matched a single syscall-count pattern for that build.

| Operation within one capture | Baseline | Candidate |
|---|---:|---:|
| Named root open / fstat on pinned and reopened root / close reopened root | 6 / 12 / 6 | 4 / 8 / 4 |
| Duplicate pinned root with fcntl / close duplicate | 1 / 1 | 1 / 1 |
| Ancestor open / fstat / named no-follow stats / close | 1 / 1 / 4 / 1 | 1 / 1 / 4 / 1 |
| Leaf open / fstat / named no-follow stats / close | 1 / 2 / 3 / 1 | 1 / 2 / 3 / 1 |
| Leaf statx / lseek / successful read / EOF read | 1 / 1 / 1 / 1 | 1 / 1 / 1 / 1 |
| **Total** | **44** | **36** |

Every positive source read returned 6,000 bytes, giving **60,000,000 live bytes read per command**. The addressed lines themselves totalled 600,000 bytes. The live range selector visits complete lines from the beginning through the requested end. Summing their lengths independently over the stored ranges gives 30,300,000 bytes of logical line prefixes visited and 600,000 passed to live SHA-256. These last two counts follow from the fixture bytes and algorithm. The kernel trace measures the read count and returned bytes directly. [Range selection](../../../src/domain/source.rs) · [Current hash and ordered observation](../../../src/service/provenance.rs)

The 256-request batch bound gives 40 batches for these 10,000 owners. To distinguish historical work from live reads, we matched successful `openat` paths below `.git/objects/` to the OIDs from `git ls-tree -r HEAD -- sources`. Both stock builds opened shard blob objects **238 times for check** and **138 times for status** over their complete invocations. Each command opened the 100 distinct live shards a total of 10,000 times. Shared historical reads are already bounded by the existing batch machinery. Git object opens also include any refresh work in check. [Batch construction](../../../src/service/utils.rs) · [Historical grouping](../../../src/service/provenance.rs)

## Which races the checks cover

1. Before traversal, reopen the named root with directory/no-follow flags and compare its device, inode and type to the pinned root. Traverse from a duplicate of the pinned descriptor. For each ancestor, inspect its named entry without following links, open it as a directory and compare the opened identity. Existing directory pins impose additional identity comparisons where applicable.
2. After traversal, compare every ancestor entry with the recorded identity and reopen/compare the root. This catches replacement during traversal.
3. Before opening the leaf, compare two named leaf observations. A regular leaf must retain identity, mode, size and nanosecond modification/change timestamps. Recheck the ancestor names and named root before returning the observation, including on the stable-absence branch. The baseline immediately reopened the root again with no intervening application operation.
4. Open the leaf without following links and with nonblocking mode, compare the opened descriptor with its named observation, sample the clock and read the bytes. Recheck the descriptor and the named leaf after the read. Recheck the ancestors and named root at completion. The baseline performed its second consecutive root check here.

The candidate retains a named-root check at each boundary. A race can always begin immediately after the last observation. A second check directly following the first only moves that boundary by one more reopen/compare/close. The comparison does not justify caching a root result across traversal, leaf observation, reads, or bindings. It also does not justify caching live bytes. Missing entries, explicit pins and adversarial replacements can have different syscall counts from this all-present fixture. [Traversal, leaf observation and root comparison](../../../src/filesystem/local.rs) · [Filesystem race tests](../../../src/filesystem/local_test.rs) · [Provenance contract](../../../src/service/mod.rs) · [I-4](../../zkit/letopis/contracts/I-4-sources.md)

## Reproduction

The baseline is revision `ba9425beaea1889abb2c7a202d0b2570c1555b77`. The stock executable SHA-256 values are `944ee8333564736b7411457afda30c2fac6010284769c0603e3a41c5096fe742` (baseline) and `c04c45b9f701d40a17f86b09f5890248390fe21b1a619cd5f26069ef2c6f2da2` (candidate). A preliminary debug1 baseline on the same copies independently gave 44 calls per capture. All six commands exited successfully with empty stderr, returned no findings, and status reported revision 3, no locks, backlog or failures. Stock responses matched the debug1 responses byte for byte.

Use separate writable copies of the initialized 10k check and status scenario repositories. In each copy, compare every path in the fixture's `corpus.json.input_sha256` against its copied bytes, then call the harness's `initialize_projection(repo, binary, full_audit=False)` once to refresh changed inode observations. Keep `get_environment()` from the harness or use its clean Git/provider settings. From each copy, run each stock build with an absolute path and keep its complete trace and JSON response. For example, with shell variables pointing at an empty output directory, the appropriate repository, executable, command and this report directory:

```sh
(cd "$repo" && printf '{}\n' | strace -f -qq -y -s 0 -e trace=%file,%desc \
    -o "$out/$build-$cmd.trace" "$binary" "$cmd" > "$out/$build-$cmd.json")
python3 "$report/count-captures.py" "$out/$build-$cmd.trace" "$repo" > "$out/$build-$cmd.counts.json"
```

The counter identifies the confined traversal from its descriptor-relative `sources` directory open. It verifies the preceding six operations, walks through the closing leaf/ancestor/root descriptors, and checks coverage against the total shard opens. It reports each observed pattern, the per-shard histogram, syscall counts, and byte totals. It is specific to the depth-one fixture and Linux aarch64 trace syntax. The traces used strace 7.2, extracted locally from the Arch Linux ARM package after signature verification with the installed pacman keyring (signer fingerprint `68B3537F39A313B3E574D06777193F152BDBE6A6`). Timing runs are separate. Local raw traces, SHA-256 receipts, captured responses and counter output reside under `.artifacts/issue-111-linux/syscalls/`. [Counter](count-captures.py) · [Linux fixture and build reproduction](../cli-baseline-2026-11-29/report.md)
