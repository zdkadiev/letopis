# Initialize, configure, observe, and index

Interactive commands use an empty request without waiting for stdin. An open pipe
with no data after 250 ms also supplies an empty request. For commands that need
fields, pipe a JSON object; once data arrives, it is read until EOF.

Run `letopis init` once in a Git work tree to create `.letopis/`, both database
schemas and the editable configuration:

```sh
printf '%s\n' '{}' | letopis init
```

It succeeds with `{"ok":true,"result":{}}`. It does not index the corpus or contact
a provider. Repeating it preserves a valid edited configuration and existing data.
Outside a non-bare Git work tree it fails with `invalid_request` and creates
nothing.

`config` observes `.letopis/config.json` without changing it:

```sh
printf '%s\n' '{}' | letopis config
```

Before setup it succeeds with `{"ok":true,"result":null}` and creates no service
files. Otherwise `result` is the complete nested configuration. There is no config
setter: edit the file yourself, then observe it again. A valid enabled example is:

```json
{"embedding_model":{"enabled":true,"provider":"ollama","model":"code-model","parameters":{"base_url":"http://127.0.0.1:11434/api"},"max_retries":2}}
```

Only this nested form is accepted. An old flat file is rejected with a migration
message; move its four settings under `embedding_model` and add `enabled` yourself.
`provider` and `model` are both null (with `enabled:false` and empty `parameters`)
or both configured. `max_retries` is required, and `0` means one attempt. Retained
provider settings are validated locally even when `enabled:false`.

Malformed content makes `config` fail with exit 1 and
`error.code:"embedding_failed"`; it never echoes the file. Valid discovery with
invalid embedding settings still allows FTS. Malformed JSON, invalid discovery
settings and unsafe/unreadable policy files stop refresh; `status` reports its
existing `invalid_embedding_config` problem.
A valid `enabled:false` also searches with FTS but preserves vectors and retry
state, reports zero embedding backlog/failed counters and hides stored execution
failures; enabling the same settings reveals them without resetting vectors.
`config` does not reset vectors, perform inference, launch a drain, or create
service state.

`status` reads the last published revision and its current diagnostics without
refreshing:

```sh
printf '%s\n' '{}' | letopis status
```

`result` has `revision` (null before the first publication), `embedding_backlog`,
`embedding_failed`, held `locks` and `problems`. Problems are current observations,
not history: an invalid file, a dangling link, an includes cycle, a missing Git
`source_snapshot` or invalid configuration disappears when the condition is
repaired and the next command observes it. Exhausted embedding attempts clear only
with a changed configuration identity or a vector reset, not merely on the next
publication. `status` does not rebuild a missing or stale cache and does not make a
subsequent live-file read atomic.

`index --full` is explicit maintenance, not the normal edit path:

```sh
printf '%s\n' '{}' | letopis index --full
```

It rebuilds the graph and full-text index under `index.lock`. The result
reports `revision`, `published`, `files_updated`, `files_removed` and
`invalid_files_updated`. See [index publication](indexing.md) for the other
modes. The next refreshing command publishes ordinary edits to the graph and full-text index.
Use [explicit embedding](indexing.md#compute-document-vectors) to update document vectors.
