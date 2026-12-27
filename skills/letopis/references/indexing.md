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
hashes. It does not start inference or repair physical cache corruption.
Full-text search works without an embedding provider.

## Compute document vectors

When document embedding is requested, check the configured provider. The command
can send indexed document text to that endpoint. Run `index` first to include new
edits, then run `embed` explicitly. A scoped `index` does not limit `embed` to
those paths. All eligible texts in the published index are considered.

```sh
letopis index
letopis embed
letopis status
```

`embed` accepts `{}` or empty input. It waits for its own work, reuses existing
vectors and skips stale documents. `embed --drain` is an equivalent spelling.
No other command starts it. An empty successful result can also mean no work,
an unavailable model or a busy lock. Verify `embedding_backlog`, `embedding_failed`
and `problems` before claiming the corpus is fully embedded.
