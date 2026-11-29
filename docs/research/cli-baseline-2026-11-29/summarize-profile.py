"""Summarize imported Linux CPU stacks using the local ELF images."""

import argparse
from collections import Counter, defaultdict
import gzip
import json
from pathlib import Path
import re
import subprocess


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("profile", type=Path, help="Samply profile (.json or .json.gz)")
    parser.add_argument("--pid", type=int, help="Include only this process")
    args = parser.parse_args()
    open_profile = gzip.open if args.profile.suffix == ".gz" else open
    with open_profile(args.profile, "rt") as stream:
        profile = json.load(stream)
    output = summarize_profile(profile, args.pid)
    if not output["stack_samples"]:
        parser.error("no stack samples in the selected process scope")
    print(json.dumps(output, indent=2))


def summarize_profile(profile, pid):
    threads = [thread for thread in profile["threads"]
               if pid is None or str(thread["pid"]) == str(pid)]
    addresses_by_lib = defaultdict(set)
    for thread in threads:
        for lib, address, _ in get_frames(thread):
            if lib is not None and address >= 0:
                addresses_by_lib[lib].add(address)
    symbols_by_lib = {
        lib: get_symbols(profile["libs"][lib], addresses)
        for lib, addresses in addresses_by_lib.items()
    }
    inclusive, leaf = Counter(), Counter()
    inclusive_cpu, leaf_cpu = Counter(), Counter()
    total = 0
    for thread in threads:
        frames = resolve_frames(thread, profile["libs"], symbols_by_lib)
        samples = thread["samples"]
        deltas = samples.get("threadCPUDelta") or [0] * len(samples["stack"])
        for stack, delta in zip(samples["stack"], deltas, strict=True):
            if stack is None:
                continue
            delta = delta or 0
            total += delta
            names = get_stack_names(thread["stackTable"], frames, stack)
            leaf[names[0]] += 1
            leaf_cpu[names[0]] += delta
            for name in set(names):
                inclusive[name] += 1
                inclusive_cpu[name] += delta
    return {
        "stack_samples": leaf.total(),
        "resolved_leaf_samples": sum(count for name, count in leaf.items() if name[2]),
        "observed_cpu_delta": total,
        "cpu_delta_unit": profile["meta"].get("sampleUnits", {}).get("threadCPUDelta"),
        "threads": [{"pid": thread["pid"], "tid": thread["tid"], "name": thread["name"],
                     "samples": thread["samples"]["length"]} for thread in threads],
        "functions": [
            {"module": name[0], "function": name[1], "resolved": name[2],
             "inclusive_samples": count, "leaf_samples": leaf[name],
             "inclusive_cpu_delta": inclusive_cpu[name], "leaf_cpu_delta": leaf_cpu[name]}
            for name, count in sorted(inclusive.items(), key=rank_function)
        ],
    }


def rank_function(item):
    name, count = item
    return -count, name[0] or "", name[1], name[2]


def get_frames(thread):
    functions = thread["funcTable"]
    libraries = thread["resourceTable"]["lib"]
    frames = thread["frameTable"]
    for function, address in zip(frames["func"], frames["address"], strict=True):
        resource = functions["resource"][function]
        lib = libraries[resource] if resource >= 0 else None
        if lib is not None and lib < 0:
            lib = None
        yield lib, address, thread["stringArray"][functions["name"][function]]


def get_symbols(library, addresses):
    path = Path(library["path"])
    if not path.is_absolute() or not path.is_file() or not library.get("codeId"):
        return {}
    notes = subprocess.run(["readelf", "-n", str(path)], capture_output=True, text=True)
    build_id = re.search(r"Build ID: ([0-9a-fA-F]+)", notes.stdout)
    if notes.returncode or not build_id or build_id[1].lower() != library["codeId"].lower():
        return {}
    resolved = subprocess.run(
        ["llvm-symbolizer", "--no-debuginfod", "--demangle", "--inlines",
         "--relative-address", "--output-style=JSON", f"--obj={path}"],
        input="".join(f"{address:#x}\n" for address in sorted(addresses)),
        capture_output=True, text=True, check=True,
    )
    symbols = {}
    for line in resolved.stdout.splitlines():
        response = json.loads(line)
        names = [item["FunctionName"] for item in response.get("Symbol", [])
                 if item.get("FunctionName") and item["FunctionName"] != "??"]
        if names:
            symbols[int(response["Address"], 16)] = names
    return symbols


def resolve_frames(thread, libraries, symbols_by_lib):
    frames = []
    for lib, address, fallback in get_frames(thread):
        module = libraries[lib]["name"] if lib is not None else None
        names = symbols_by_lib.get(lib, {}).get(address)
        if names:
            frames.append([(module, name, True) for name in names])
        else:
            frames.append([(module, fallback, False)])
    return frames


def get_stack_names(stack_table, frames, stack):
    names = []
    while stack is not None:
        names.extend(frames[stack_table["frame"][stack]])
        stack = stack_table["prefix"][stack]
    return names


if __name__ == "__main__":
    main()
