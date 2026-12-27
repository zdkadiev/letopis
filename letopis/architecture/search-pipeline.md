# Knowledge retrieval

## Graph model and traversal {#graph-and-traversal}
<!-- letopis: {"created_at":1793278527,"source_snapshot":"f3a44471cf61f57a7d281f4b838e21c278d4e704"} -->
Knowledge elements are identified by repository path or path plus anchor. A graph
edge is identified by the triple `(source, target, type)`; `external` targets a
source address and other types target knowledge. Self-loops and target-kind/type
mismatches are rejected. An element with an outgoing `includes` edge is a
metavertex; this kind is derived rather than authored as Markdown metadata.

The domain `Graph` contains selected identities and optional edges; it does not
load storage. The application `GraphService` receives the shared cache owner and enters a read
scope; nested calls join the caller's pinned view. It expands neighbors breadth-first,
tracks visited node keys, omits start
nodes from discovered elements, and stops at the requested depth and element limit.
The optional edge limit is separate from the element limit.

`TraversalService` refreshes documents, observes embedding configuration and opens
a storage read view before invoking graph traversal. It enriches selected elements
with locations, revision and current observation flags. Search and traversal return
links and metadata, not the Markdown body.

[Graph domain](../../src/domain/graph.rs "letopis:type=external;path=src/domain/graph.rs")

[Graph traversal](../../src/service/graph.rs "letopis:type=external;path=src/service/graph.rs")

[Traversal service](../../src/service/traversal.rs "letopis:type=external;path=src/service/traversal.rs")

## Request bounds and retrieval {#request-bounds}
<!-- letopis: {"created_at":1793278527,"source_snapshot":"f3a44471cf61f57a7d281f4b838e21c278d4e704"} -->

A single `search` call accepts one or more independent strings, for example
`{"queries":["retry policy","PublishEvent"],"limit":10}`. The required array
must be nonempty. Every string must contain a character outside Unicode
`White_Space`. For example, U+0085 alone fails validation. U+FEFF and U+001C
pass validation but contain no searchable token on their own.
Unknown fields including `query` and `paths` fail validation before refresh.
The positive integer `limit` defaults to 100 and is capped at 100. It applies
once to the final unique links. There is no separate query count limit.

`SearchService` refreshes once, validates all requested source revisions and
captures configuration before pinning the knowledge revision for metadata,
bindings and link coordinates. Every task checks that revision in its own
read transaction. A mismatch fails the command before results can mix.
The vector snapshot can differ between tasks when background work adds
vectors for the same model. Exact duplicates after JSON decoding count once. Distinct strings
retain their case, whitespace and Unicode representation. Strings without
Unicode alphanumeric tokens skip MATCH and inference. If all strings lack
tokens, the usual preliminary checks still run and the result is empty.

For each remaining string the service starts one task in a group of at
most two. It consumes the complete text list followed by the available
semantic list in Rust `str::Ord` order, independent of task completion. `CacheStorage`
escapes and quotes literal tokens, including operator names, joins them with OR
and binds the expression to MATCH. SQLite orders knowledge by ascending FTS5
BM25 or vec1 cosine distance, then ascending URI. The provider receives the
original string. A provider failure drops only that string's semantic list.

Filters apply before ranking. When both `sources` and `source_revisions` are
active, the address and revision must match the same binding. After source
filtering, `needs_recheck: true` requires at least one flag and `false` requires
none. The service reuses each ID's decision and flags across all lists.
Without `needs_recheck`, only winners need freshness checks. With
no filters, full metadata and bindings also wait until the winners are known.
A required read or validation failure aborts the command at any position.

Each list ranks the first eligible occurrence of each ID from one. Weighted
reciprocal rank fusion (RRF) adds `0.425 / (5 + rank)` for text and
`(1.0 - 0.425) / (5 + rank)` for semantics directly across all strings.
Missing contributions are zero. An ID ranked third in every list can still
win with `limit: 2`. The service sorts by descending `f64` sum, breaking exact ties
by ascending ID. Each link carries `element_id`, `path`, `lines`, `revision` and
`flags`.

[Search service](../../src/service/search.rs "letopis:type=external;path=src/service/search.rs")
[CLI defaults and validation](../../src/cli/input.rs "letopis:type=external;path=src/cli/input.rs")
[X-1 search schema](../../docs/zkit/letopis/contracts/schemas/X-1-cli.yaml "letopis:type=external;path=docs/zkit/letopis/contracts/schemas/X-1-cli.yaml")
[Shared request limit and validation](../../src/service/types.rs "letopis:type=external;path=src/service/types.rs")
[FTS SQL](../../src/storage/cache.rs "letopis:type=external;path=src/storage/cache.rs")
[Vector SQL](../../src/storage/vector.rs "letopis:type=external;path=src/storage/vector.rs")
[Superseded November SQL limit](../../docs/superpowers/specs/2026-11-07-bounded-search-design.md "letopis:type=external;path=docs/superpowers/specs/2026-11-07-bounded-search-design.md")
[Independent query reads](../../docs/zkit/letopis/contracts/I-8-read-view.md "letopis:type=external;path=docs/zkit/letopis/contracts/I-8-read-view.md")
[Parallel query design](../../docs/superpowers/specs/2026-12-27-issue-123-parallel-queries.md "letopis:type=external;path=docs/superpowers/specs/2026-12-27-issue-123-parallel-queries.md")
[Multi-query design](../../docs/superpowers/specs/2026-12-27-issue-123-multi-query-search-design.md "letopis:type=external;path=docs/superpowers/specs/2026-12-27-issue-123-multi-query-search-design.md")
[Embedding groups and query diagnostics](embedding-execution.md#service "letopis:type=related_to;path=letopis/architecture/embedding-execution.md#service")

[Global ranking invariant](../invariants/search.md#global-top-k "letopis:type=related_to;path=letopis/invariants/search.md#global-top-k")

## Measured search behavior {#measurements}
<!-- letopis: {"created_at":1793278527,"source_snapshot":"331ae0dd190b2aa304e1476fe8726bd016f3d4d8"} -->

The 2026-11-07 trials used separate synthetic 10k and 100k corpora with real
768-dimensional Gemma vectors and the warm-model query `case 000000`. At each
limit, all six 100k outputs matched byte-for-byte for that query. The agreement
is specific to the measured query and corpus. Host storage and `make verify`
passed for the measured change. The trials covered query execution on one host.

[Paired command timings](../development/performance-bottlenecks.md#measurements "letopis:type=related_to;path=letopis/development/performance-bottlenecks.md#measurements")
[Search CPU profiles](../development/performance-bottlenecks.md#search "letopis:type=related_to;path=letopis/development/performance-bottlenecks.md#search")

[10k measurements](../../docs/zkit/letopis/checks/issue-65/2026-11-07-10k-hybrid/report.md "letopis:type=external;path=docs/zkit/letopis/checks/issue-65/2026-11-07-10k-hybrid/report.md")
[Paired measurements](../../docs/zkit/letopis/checks/issue-65/bounded-search/comparison-summary.json "letopis:type=external;path=docs/zkit/letopis/checks/issue-65/bounded-search/comparison-summary.json")
[Genuine sampled CPU](../../docs/zkit/letopis/checks/issue-65/bounded-search/profile/stacks.json "letopis:type=external;path=docs/zkit/letopis/checks/issue-65/bounded-search/profile/stacks.json")
[Host verification](../../docs/zkit/letopis/checks/issue-65/bounded-search/host-storage/manifest.json "letopis:type=external;path=docs/zkit/letopis/checks/issue-65/bounded-search/host-storage/manifest.json")
[Full report](../../docs/zkit/letopis/checks/issue-65/bounded-search/report.md "letopis:type=external;path=docs/zkit/letopis/checks/issue-65/bounded-search/report.md")
[Earlier research](../../docs/zkit/letopis/checks/issue-65/search-next/report.md "letopis:type=external;path=docs/zkit/letopis/checks/issue-65/search-next/report.md")
[Embedding execution](embedding-execution.md#service "letopis:type=related_to;path=letopis/architecture/embedding-execution.md#service")
