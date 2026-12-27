# Explicit index publication

`letopis index` publishes changed documents. `--verify` audits the Git objects
reachable from every effective source snapshot. `--full` also forces a reparse
and publication, including unchanged files.

Use optional JSON `paths` to limit which files are indexed or removed.
Omitted or empty paths select the entire corpus. Source audits stay global.
Use `check` for diagnostics. Its `paths` filter findings while the refresh
still covers the whole corpus.

Invalid files retain their last valid indexed contents and current diagnostics.
A fresh cache cannot recover a previous version of invalid Markdown.
Indexing preserves the recorded `source_snapshot` and never confirms changed
sources for the agent. It can reuse existing vectors with unchanged search
hashes. It neither waits for vectors nor repairs physical cache corruption.
Full-text search works without an embedding provider.
