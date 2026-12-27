# Embedding execution

## Service and query behavior {#service}
<!-- letopis: {"created_at":1793278527,"source_snapshot":"53b9fa956a880169a7d45ce28d567e2ed679b10f"} -->

Workers share `EmbeddingService` through `Arc`. It computes and validates one vector without storage.
`EmbeddingIndexService` checks the model and publishes diagnostics. Search depends on
`SearchEmbeddings`. Traversal only needs `EmbeddingReadiness`. Missing, invalid, disabled
or changed model settings leave full-text search available.

Query inference permits a pinned cache read and requires an inactive vector owner.
An inherited cache write or active vector scope becomes rollback-only before any provider
call, even if the caller catches the error. No write transaction spans a provider call.

Before admitting up to two distinct token-bearing strings, search checks cancellation
and prepares a thread-safe model call. Admitted tasks can finish while cancellation
output waits. Each task pins a fresh read on its own connection, obtains the query
vector, reads text matches and, if possible, reads semantic matches. One task can
finish while another waits for inference. Search joins in submission order and reuses
connections only after transactions close. Inside a `futures` executor, tasks run directly.

The index service checks model identity before and after each group. Only finite vectors
with the expected identity and dimensions qualify. A model change preserves accepted
groups. The affected group and later strings keep only their text matches.

After closing all reads, the index service updates `query_error` at most once in a
separate vector write guarded by model identity. The last provider failure in string
order keeps its actual timestamp even after a later success or read error. A complete run with at least one attempt
and no failures clears the error. No attempts or an incomplete run without failures leave
it unchanged. If search and publication both fail, the search error takes precedence.
Document vectors require a separate `letopis embed` invocation.

[Embedding service](../../src/service/embedding.rs "letopis:type=external;path=src/service/embedding.rs")
[Model checks and diagnostics](../../src/service/embedding_index.rs "letopis:type=external;path=src/service/embedding_index.rs")
[Query pool](../../src/service/utils.rs "letopis:type=external;path=src/service/utils.rs")
[Search vector channel](../../src/service/search.rs "letopis:type=external;path=src/service/search.rs")
[Cancellation response](../../src/commands.rs "letopis:type=external;path=src/commands.rs")
[Embedding drain](#drain-execution "letopis:type=related_to;path=letopis/architecture/embedding-execution.md#drain-execution")
[Background execution](component-boundaries.md#process-execution "letopis:type=related_to;path=letopis/architecture/component-boundaries.md#process-execution")
[Search failure invariants](../invariants/embeddings.md#diagnostics "letopis:type=related_to;path=letopis/invariants/embeddings.md#diagnostics")

## Provider dispatch and HTTP {#providers}
<!-- letopis: {"created_at":1793278527,"source_snapshot":"91961631e000754f6a0e1e589a54042248f540ee"} -->

One `HttpProviders` owns two independent HTTP pools and the captured compatible
credential. It dispatches to private protocol functions in `provider.rs` rather
than separate provider structs: `ollama_vectors_compute` uses the `embed` endpoint
and disables truncation, while `openai_vectors_compute` uses `embeddings` and
bearer authorization. Native requests receive no compatible credential. Both
validate returned vectors against the expected item count and dimensions through
shared HTTP decoding.

[Provider dispatch, protocols and HTTP transport](../../src/embedding/provider.rs "letopis:type=external;path=src/embedding/provider.rs")

## Drain execution {#drain-execution}
<!-- letopis: {"created_at":1793728137,"source_snapshot":"53b9fa956a880169a7d45ce28d567e2ed679b10f"} -->

Drain fills missing document embeddings independently of query embedding in
`search`. The synchronous implementation processes one work item at a time.
Drain requires inactive cache and vector owners at entry. Storage rejects and
poisons an inherited scope before configuration or work reservation; fresh reads
on each iteration must observe the vector just published by the previous item.

Run `letopis index` to publish edits, then `letopis embed` to request document
vectors. `embed --drain` has the same behavior. The command does not refresh
Markdown. All eligible texts in the published index are considered even after
a scoped publication. Only `search` computes transient query vectors.
`EmbeddingDrainService` takes its own `embed.lock` lease before processing work.

Drain observes configuration and reconciles vector identity. Missing, invalid
or disabled configuration makes drain unavailable. An identity change observed
during processing ends the run. A busy lock lets the existing drain continue.

[Explicit embedding command](../../src/commands.rs#L316-L320 "letopis:type=external;path=src/commands.rs#L316-L320")

[Embedding contract](../../docs/zkit/letopis/contracts/X-1-cli.md "letopis:type=external;path=docs/zkit/letopis/contracts/X-1-cli.md")

[Readiness and transaction requirements](../../src/service/embedding_index.rs "letopis:type=external;path=src/service/embedding_index.rs")

[Drain coordination](../../src/service/embedding_drain.rs "letopis:type=external;path=src/service/embedding_drain.rs")

[CLI and library process ownership](component-boundaries.md#process-execution "letopis:type=related_to;path=letopis/architecture/component-boundaries.md#process-execution")

[Embedding execution](#service "letopis:type=related_to;path=letopis/architecture/embedding-execution.md#service")

## Work selection and failures {#work-and-failures}
<!-- letopis: {"created_at":1793728137,"source_snapshot":"53b9fa956a880169a7d45ce28d567e2ed679b10f"} -->

Pending work is derived from current non-source knowledge nodes: select a
`search_hash` without a stored vector and without an exhausted attempt budget.
Before reserving an attempt, drain reads and parses the current Markdown file and
requires the element ID and `search_hash` to match. Missing or stale elements are
skipped for this run without spending an attempt; successful publication later
makes a shared hash available to all nodes with that hash.

For each selected item, drain commits an attempt reservation in `vectors.db` before
calling the provider. The budget is the initial attempt plus `max_retries`; the
reservation survives interruption. No vector write transaction is held during the
provider request. A valid finite vector with the expected dimensions is stored in
a new transaction and the failure record is removed. Identity is checked again
at write time; a changed configuration stops the old run instead of committing it.

On input, provider or invalid-vector failure, drain records a safe failure for the
hash. If attempts remain it waits one second before work selection resumes; an
exhausted hash is no longer eligible. Storage failures can terminate the command.
When no eligible work remains, drain prunes unreferenced vector keys, vectors and
failure records under the current configuration identity. Status reports backlog
and exhausted failures. An empty successful `embed` result alone does not
guarantee full coverage, for example when another process holds the lock.

[Work selection, pruning, attempts and vector transactions](../../src/storage/vector.rs "letopis:type=external;path=src/storage/vector.rs")

[Drain work loop and retry policy](../../src/service/embedding_drain.rs "letopis:type=external;path=src/service/embedding_drain.rs")
