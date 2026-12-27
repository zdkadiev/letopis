<!-- letopis: {"created_at":1793278392,"source_snapshot":"7f60894f09a7166a0ffe4e6e986e7ecfa667259d"} -->
# Source addresses

`SourceUri` distinguishes normalized repository-relative paths, optionally with
inclusive line ranges, from opaque absolute HTTP/HTTPS addresses. Parsing does not
fetch remote URLs. Local range selection uses exact bytes, including line endings,
and fails when the complete range is unavailable.

`SourceReader::get_source_by_uri` takes only the address. `SourceService` calls
`with_read_tx` on its injected cache. It joins a compatible scope on the same
owner or opens a fresh pinned read. Only the outer owner finalizes it. Opening
a second connection would lose the caller's pinned view.

The pinned view establishes membership. Local file bytes are read live. Unknown
addresses and knowledge nodes yield `None` before filesystem access. A missing
file or range yields `SourceNotFound`. Non-regular files are distinguished in
diagnostics. Remote sources remain unfetched and have no local source hash.

`ProvenanceService` compares the exact addressed local bytes against the declared
basis. It can also compare those bytes between the basis and a requested Git tree;
a missing basis or source is distinguished from equal content. Remote sources
remain unfetched, so a remote address alone does not prove current content.

For accepted diagnostic batches, provenance groups historical reads by basis tree
and file path. Distinct line addresses can share one verified blob read and one
line-boundary scan. Live source observations continue to capture the current bytes.

`source_snapshot` in knowledge metadata records the author's declared Git tree
basis. It is distinct from the tree returned by a particular `inspect` call, which
captures the bytes for that read. Keep the recorded basis while its evidence
supports the written claim. When the claim or binding requires a different
source version, verify the replacement tree before recording it.

[Source address type](../../src/domain/source.rs "letopis:type=external;path=src/domain/source.rs")
[Source reader contract](../../src/service/mod.rs#L694-L718 "letopis:type=external;path=src/service/mod.rs#L694-L718")
[Transaction ownership](../../src/service/mod.rs#L270-L282 "letopis:type=external;path=src/service/mod.rs#L270-L282")
[Source observation](../../src/service/source.rs "letopis:type=external;path=src/service/source.rs")
[Provenance comparisons](../../src/service/provenance.rs "letopis:type=external;path=src/service/provenance.rs")
[Inspection capture](../../src/service/inspection.rs "letopis:type=external;path=src/service/inspection.rs")
[Measured historical range reuse](../development/performance-bottlenecks.md#historical-range-reuse-2026-11-10 "letopis:type=related_to;path=letopis/development/performance-bottlenecks.md#historical-range-reuse-2026-11-10")
