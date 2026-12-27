# Repair records and recheck claims

Use the requested path or resolve a topic to matching elements. Without a scope, cover the full knowledge folder. Run a full check from the repository root:

```sh
printf '%s\n' '{}' | letopis check
```

Read the returned findings. Fix markup and links when the intended target is clear. Check the evidence before editing a factual claim or replacing its source. For an ambiguous target or unavailable source, report the element and the missing evidence.

## Check a task or branch

Follow the [change review](review.md) even when the full check is clean. Reuse its
findings and evidence. Repair only confirmed knowledge defects within the authorized
scope. If the implementation violates an applicable rule, preserve the rule and
report the violation. After repairs, repeat the checks in that guide.

## Repair affected records

Look for changed sources even when validation reports zero errors. For a topic, use the search filter below. For a whole-corpus or path repair, enumerate marked records in scope and compare their declared source ranges against their recorded basis and current bytes. A limited text search cannot establish complete coverage. See [source basis](source-basis.md).

For a targeted recheck, use the [same search strategy](search.md) and
restrict the results to flagged knowledge.

```sh
printf '%s\n' '{"queries":["tenant isolation in cached responses","CacheKey tenant_id"],"filters":{"needs_recheck":true}}' | letopis search
```

Before changing `source_snapshot`, verify every binding in the
element against the candidate tree, including unchanged references. Preserve
the old basis if evidence is missing. Repeat `check` and inspect the repaired
element and sources afterward.

For a file or anchor rename, update the element's path/heading and every incoming
knowledge link. Run `check` to expose dangling references and cycles, and use
`traverse` with `direction:"incoming"` on the old ID before the rename to locate
known referers. After repairing them, run `check` and inspect the new ID. Preserve
`created_at`; keep `source_snapshot` only while its checked source binding still
supports the statement.

Repeat the full check and branch diff. Report fixes, unresolved findings
and the scope actually rechecked. For grouped diagnostics, run the skill's
`scripts/check_links.py` with `--bin` pointing to the same executable used
for review. It reports findings from `result.problems`, including all
changed addresses in `details.targets`.
