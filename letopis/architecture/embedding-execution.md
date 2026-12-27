# Embedding execution

## Service and query behavior {#service}
<!-- letopis: {"created_at":1793278527,"source_snapshot":"f3a44471cf61f57a7d281f4b838e21c278d4e704"} -->

`EmbeddingService` computes and validates one vector without a database.
Workers share it through `Arc`. The caller's `EmbeddingIndexService`
owns the model checks and diagnostic publication. Search uses the
`SearchEmbeddings` contract. Traversal only requests `EmbeddingReadiness`.
Missing, invalid, disabled or changed model settings leave full-text
search available.

Query entry permits a pinned cache read but requires an inactive vector owner.
An inherited cache write or any vector scope is rejected before provider calls;
that owner becomes rollback-only even when the parent catches the rejection.
The independent vector writer remains available for query diagnostics.

Search prepares a thread-safe model call for each group of up to two
distinct token-bearing strings. A task owns one read connection. It pins a
fresh transaction, obtains the query vector, reads all text matches and
then reads semantic matches when the vector is available. One task can
finish both reads while its peer is still waiting for the model. The caller
joins the tasks in submission order, verifies the group and reuses the
connections only after their transactions close. A library caller already
running inside a `futures` executor uses the direct path for the same tasks.

Before starting each group, `SearchService` checks for cancellation.
Already admitted blocking calls can finish while the cancellation response
is waiting for output. No write transaction spans a provider call.

The index service checks vector identity before and after each group. Search accepts
only finite vectors of the expected dimensions for the captured identity. On
identity drift, earlier accepted groups retain their contributions, the affected
group is discarded and subsequent strings use text alone.

After all reads close, the index service updates `query_error` at most once
through an identity-checked vector write. The last provider failure in string
order keeps its actual timestamp, even if a later string succeeds or a read
fails. Success for all requested inferences clears the previous error. With no
attempts or an incomplete run without a failure, the old diagnostic remains.
A changed identity prevents publication into the new configuration. If both
search and publication fail, the search error takes precedence.

Document-vector work is handled by drain. Successful foreground operations can
request a detached drain; query inference is part of the search request and is
distinct from this background work.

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
<!-- letopis: {"created_at":1793728137,"source_snapshot":"f3a44471cf61f57a7d281f4b838e21c278d4e704"} -->

Drain fills missing document embeddings independently of query embedding in
`search`. The synchronous implementation processes one work item at a time.
Drain requires inactive cache and vector owners at entry. Storage rejects and
poisons an inherited scope before configuration or work reservation; fresh reads
on each iteration must observe the vector just published by the previous item.

`embed --drain` can be launched by the foreground runner or invoked directly.
`EmbeddingDrainService` takes its own `embed.lock` lease before processing work.

Drain observes configuration and reconciles vector identity. Missing, invalid
or disabled configuration makes drain unavailable. An identity change observed
during processing ends the run. A busy lock lets the existing drain continue.

[Readiness and transaction requirements](../../src/service/embedding_index.rs "letopis:type=external;path=src/service/embedding_index.rs")

[Drain coordination](../../src/service/embedding_drain.rs "letopis:type=external;path=src/service/embedding_drain.rs")

[Background launch and process ownership](component-boundaries.md#process-execution "letopis:type=related_to;path=letopis/architecture/component-boundaries.md#process-execution")

[Embedding execution](#service "letopis:type=related_to;path=letopis/architecture/embedding-execution.md#service")

## Work selection and failures {#work-and-failures}
<!-- letopis: {"created_at":1793728137,"source_snapshot":"f3a44471cf61f57a7d281f4b838e21c278d4e704"} -->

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
and exhausted failures; successful foreground output does not imply the detached
child has already completed.

[Work selection, pruning, attempts and vector transactions](../../src/storage/vector.rs "letopis:type=external;path=src/storage/vector.rs")

[Drain work loop and retry policy](../../src/service/embedding_drain.rs "letopis:type=external;path=src/service/embedding_drain.rs")
