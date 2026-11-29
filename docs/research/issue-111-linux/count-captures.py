"""Count depth-one live shard captures in strace -f -qq -y -s 0 Linux traces."""

import argparse
from collections import Counter, deque
import json
from pathlib import Path
import re


def summarize(trace, repository, held_root_identity=False):
    total = Counter()
    captures = Counter()
    shapes = Counter()
    paths = Counter()
    reads = Counter()
    prefix = ["openat", "fstat"]
    if not held_root_identity:
        prefix.append("fstat")
    prefix.extend(["close", "fcntl", "newfstatat"])
    previous = deque(maxlen=len(prefix))
    window = []
    raw_opens = 0
    pattern = re.compile(r"^\d+ (\w+)\((.*)")
    for raw in trace:
        if re.match(r"^\d+ <\.\.\. \w+ resumed>", raw):
            continue  # The entry line already counts this syscall.
        match = pattern.match(raw)
        if not match:
            raise ValueError(f"unexpected trace record: {raw[:120]}")
        name, line = match.groups()
        total[name] += 1
        if name == "openat" and re.search(r'/sources>, "shard-\d+\.txt"', line):
            raw_opens += 1
        # The initial parent open uniquely identifies a confined sources/ traversal.
        if (name == "openat" and ', "sources", ' in line and "O_NOFOLLOW" in line
                and "O_DIRECTORY" in line):
            if window or [call for call, _ in previous] != prefix:
                raise ValueError("unrecognized traversal start")
            window = list(previous)
        if window:
            window.append((name, line))
            if len(window) >= 2 and window[-2][0] == "close" and "/sources>)" in window[-2][1]:
                if name != "close" or f"<{repository}>)" not in line:
                    raise ValueError("unexpected end of source traversal")
                calls = Counter()
                leaves = []
                for call, args in window:
                    if "/sources/shard-" in args or re.search(r', "shard-\d+\.txt"', args):
                        role = "leaf"
                    elif "/sources>" in args or ', "sources", ' in args:
                        role = "ancestor"
                    elif f"<{repository}>" in args:
                        role = "root"
                    else:
                        raise ValueError(f"unrecognized descriptor: {args}")
                    calls[f"{role} {call}"] += 1
                    if call == "openat" and role == "leaf":
                        leaves.append(re.search(r'"(shard-\d+\.txt)"', args)[1])
                    if call == "read":
                        reads[int(args.rsplit(" = ", 1)[1])] += 1
                if len(leaves) != 1:
                    raise ValueError("capture must open exactly one leaf")
                paths[leaves[0]] += 1
                captures.update(calls)
                shapes[tuple(sorted(calls.items()))] += 1
                window.clear()
        previous.append((name, line))
    if window or sum(paths.values()) != raw_opens or not paths:
        raise ValueError("incomplete capture or unaccounted shard opens")
    return {"whole_trace": total, "capture_calls": captures, "shard_opens": paths,
            "read_sizes": reads, "read_bytes": sum(size * n for size, n in reads.items()),
            "capture_count": raw_opens,
            "shapes": [{"observations": n, "calls": dict(shape)} for shape, n in shapes.items()]}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trace", type=Path)
    parser.add_argument("repository", type=Path)
    parser.add_argument("--held-root-identity", action="store_true",
                        help="trace reuses the device and inode of the pinned root descriptor")
    args = parser.parse_args()
    with args.trace.open() as trace:
        print(json.dumps(summarize(trace, args.repository.resolve(), args.held_root_identity), sort_keys=True, indent=2))
