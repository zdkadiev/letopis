# Find and verify knowledge

## Search one question at a time

Before creating a record, look for existing coverage. For better recall,
try different phrasings of one question in `queries`. **Each variant should
add a useful new term or detail and still point to the same answer.**

The number and wording of variants depend on the question. You might
describe a symptom, use a synonym or try an identifier from the code.

If the notes are unfamiliar, start with the user's wording and any known
project terms. Read the first matching notes to refine the search. Terms
in another language can help when the project uses them for that concept.
There's no need to translate a query just to add a variant.

### Example searches

One option is **question → domain terminology → technical identifiers**.
Here the user asks in Russian, the notes call the behavior “tenant
isolation” and the code uses `CacheKey` and `tenant_id`.

```sh
printf '%s\n' '{"queries":["Как в кеше разделяются данные разных клиентов?","tenant isolation in cached responses","CacheKey tenant_id"]}' | letopis search
```

All three strings point to the same question about tenant isolation.
The broader phrase `cache database service` loses the tenant constraint.
Cache expiry is a separate question, even for the same cache.

Each row below is a separate search.

| What to find | Example request |
|---|---|
| How long a cached response stays valid | `{"queries":["When do cache entries expire?","cache TTL"]}` |
| Why event delivery stops after several failures | `{"queries":["retry budget","maximum delivery attempts","PublishEvent stops retrying"]}` |
| Notes about a known type | `{"queries":["CacheKey"]}` |

Use `queries` even for one string. The array must be nonempty and each
string nonblank. Exact repeats add no weight. Strings without letters or
numbers contribute nothing.

## Review the combined results

Full-text search matches any token, treating words like `AND` and `OR`
literally. Semantic search uses the whole string. If embedding fails for
one string, its text matches and the other semantic results still count.

Letopis applies weighted reciprocal rank fusion (RRF) once across all
available rankings. A broad variant can boost unrelated matches above
a precise hit. Each call has one shared limit and no per-string quota.

For broad coverage, omit `limit` to keep up to 100 unique links. Honor a
smaller requested limit. Leave `filters` unset unless the task restricts
sources, revisions or recheck status. Filters apply before ranking.

If a detail is missing, search for it separately using a term found in the
evidence. For a thorough review, try a distinctive identifier on its own
to recover matches pushed down by the combined ranking. Keep earlier
matches and deduplicate by `element_id`. Check each claim for supporting
and conflicting evidence. Report any gaps that remain.

## Read and check the evidence

Search and traversal return metadata. Review plausible matches beyond the
first result, follow relevant neighbors and inspect the selected IDs and
their sources together. Use actual addresses from the repository.

```sh
printf '%s\n' '{"element_ids":["letopis/cache/cache-key.md"],"mode":"both","direction":"both","depth":2,"limit":20,"edge_limit":40}' | letopis traverse
printf '%s\n' '{"element_ids":["letopis/cache/cache-key.md","src/cache.rs#L2-L4"]}' | letopis inspect
```

`check` succeeds with `{"ok":true,"result":{"problems":[]}}` when it finds
no current validation errors. The CLI can exit zero with findings. Inspect the response.
For a change, keep relevant IDs and claims for [review](review.md), including
those with no links to the edited files. Report defects found during a read-only
search. For requested fixes, follow [repair](repair.md).

`traverse` supports modes `relations`, `containment` and `both`, directions
`outgoing`, `incoming` and `both`, and optional `edge_types`.
It excludes the starting IDs and includes `edges` only if `edge_limit` is sent.
`search` supports `filters.needs_recheck`, `filters.sources` and `filters.source_revisions`.
Treat a recheck flag as a prompt to examine current source bytes and provenance.

Search, traverse, inspect, check and diff automatically refresh the graph and text
index without editing Markdown. Search may send query strings to the configured
provider. Newly published text may have only lexical matches until someone runs
[`letopis embed`](indexing.md#compute-document-vectors).
Routine reads verify addressed source objects; a full source-snapshot audit needs
unscoped `check` or `index --full`. For audit guarantees and rebuild behavior, read
[source-snapshot audits](snapshot-audit.md).

One `inspect` call returns `result.snapshot` (a retained Git tree OID) and
`result.elements` keyed by normalized requested IDs. Each value has `path`,
optional inclusive `lines`, and `hash` (SHA-256 of addressed bytes or null).
Inspect returns no text, flags, edges, or provenance basis. Read **both** knowledge
and local source from that same tree, using the returned path and lines:

```sh
git show <inspect-snapshot>:letopis/cache/cache-key.md
git show <inspect-snapshot>:src/cache.rs
```

For `src/cache.rs#L2-L4`, select inclusive lines 2–4 from the captured source
bytes, preserving their original bytes for hash comparison. A declared source
with missing bytes or unavailable range can have `hash:null`; do not present
it as verified source text. A source whose last current `external` declaration
was removed, a deleted knowledge element, or any other unknown ID makes the
**whole** inspect request fail with `not_found`. HTTP/HTTPS source addresses stay
opaque and are not fetched. `cat` and ordinary live reads are useful for quick
inspection, but separate reads can cross concurrent edits and do not form one
snapshot. Search/traverse results likewise do not lock later filesystem reads.

## When search is insufficient

If the CLI rejects `queries`, check `letopis search --help` and use a
compatible build if available. If search is unavailable or inconclusive,
look for the same terms in Markdown headings and text, then follow relevant
links. An empty result does not establish absence. Cite the relevant
element and its supporting source, and disclose any verification gaps.
