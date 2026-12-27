# Knowledge retrieval

## Graph model and traversal {#graph-and-traversal}
<!-- letopis: {"created_at":1793278527,"source_snapshot":"7f60894f09a7166a0ffe4e6e986e7ecfa667259d"} -->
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
<!-- letopis: {"created_at":1793278527,"source_snapshot":"7f60894f09a7166a0ffe4e6e986e7ecfa667259d"} -->

Pass a nonempty `queries` array. The positive `limit` defaults to 100 and caps at 100.
Each string needs a character outside Unicode `White_Space`. U+0085 alone fails.
U+FEFF and U+001C pass without tokens. Unknown fields including `query` and `paths` fail before refresh.
Only exact duplicates after decoding count once. Query count has no separate cap.

`SearchService` refreshes once, validates source revisions and captures configuration.
The caller pins metadata, bindings and link coordinates. Tasks use `SearchIndexReader`
to verify that revision and read both rankings in a separate transaction. A mismatch fails search.
Tasks can see different vectors added by a concurrent `embed` for the same model.

Strings without Unicode alphanumeric tokens skip MATCH and inference after preliminary checks.
Each remaining string gets one task in a group of up to two. The provider receives the original
string. Its failure drops only that semantic list. `CacheStorage` quotes tokens including operators,
joins with OR and binds to MATCH. SQLite sorts by ascending BM25 or cosine distance, then URI.

Address and revision filters must match the same binding. `needs_recheck` selects flagged or
unflagged links. Each ID reuses its decision and flags. Without that filter only winners need
freshness checks. Without filters metadata and bindings also wait until winners are known.
Required read or validation failures abort search.

In Rust `str::Ord` order, rank each eligible ID once per complete list, text before semantics.
Apply one Weighted RRF and one final limit. Return `element_id`, `path`, `lines`, `revision` and `flags`.

[Search service](../../src/service/search.rs "letopis:type=external;path=src/service/search.rs")
[Worker read contract](../../src/service/mod.rs#L1552-L1573 "letopis:type=external;path=src/service/mod.rs#L1552-L1573")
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
