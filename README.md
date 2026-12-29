<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/letopis-dark.png">
    <source media="(prefers-color-scheme: light)" srcset="assets/letopis-light.png">
    <img src="assets/letopis-light.png" alt="Letopis — Shared memory for coding agents. One agent saves the checkout rule in Markdown. The next finds it and tests that two requests create one order." width="100%">
  </picture>
</p>

<p align="center">
  <a href="https://letopis.arcane-rat-6843.chatgpt.site/#coding">Website</a> ·
  <a href="#installation">Install</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="skills/letopis/SKILL.md">Agent skill</a> ·
  <a href="#knowledge-format">Knowledge format</a> ·
  <a href="#cli">CLI</a> ·
  <a href="#semantic-search">Semantic search</a>
</p>

**Letopis** gives coding agents a shared memory in your Git repository. Agents save decisions and invariants in Markdown, then search those notes before asking you to explain the same rule again.

## Why Letopis?

A checkout request times out. The customer tries again. Should the second request create a new order?

- **Save the decision.** The agent fixing duplicate orders records *one checkout ID, one order* in `letopis/orders.md`. Commit the note alongside the fix so the next agent can find it.
- **Reuse it in another session.** Ask a different agent to test retries. It searches the local index, follows links in the Markdown knowledge graph and reads the relevant lines. Now it knows to check that both requests return the same order.
- **Review it when the code changes.** Link the note to the implementation and record the Git tree you verified. Each note can refer to a different snapshot. When the linked lines change, `letopis diff` shows what changed and which notes to revisit.

Full-text search works locally without a model. [Semantic search](#semantic-search) is optional.

## Installation

Install with [Homebrew](https://brew.sh):

```sh
brew install zdkadiev/tap/letopis
```

Native packages are available for macOS and Linux on ARM64 and x86_64. No Rust toolchain or model provider is needed to use full-text search.

<details>
<summary><strong>Build from source</strong></summary>

Build from source on macOS or Linux. You'll need rustup, a C compiler, platform build tools, and Make.

```sh
git clone https://github.com/zdkadiev/letopis.git
cd letopis
cargo fetch --locked
make release
```

The pinned Rust toolchain is selected automatically. Put `target/dist/letopis` on your `PATH`.

To try the checkout without replacing an installed release, use its development build.

```sh
cargo build --locked --offline --bin letopis
./target/debug/letopis search --help
./target/debug/letopis embed --help
```

If an installed binary still shows `query` instead of `queries`, use the checkout
binary for the examples below. A development build can report the same version
as the installed release.

</details>

## Quick start

Try the checkout example in an existing Git repository. Run these commands from its root.

**1. Initialize local storage.**

```sh
letopis init
```

Letopis keeps its index and configuration in `.letopis/`. Running `init` again preserves valid configuration and existing data. Embeddings start disabled.

**2. Save the rule in Markdown.** Use a fresh repository or choose an unused filename if `letopis/orders.md` already exists. You can put marked Markdown files anywhere in the repository, including beside the code they describe.

```sh
mkdir -p letopis
cat > letopis/orders.md <<EOF
<!-- letopis: {"created_at":$(date +%s)} -->
# Checkout retries

One checkout ID identifies one order.
If checkout times out, a retry with the same ID returns the original order.
EOF
```

Keep the original `created_at` Unix timestamp when editing a note.

**3. Find the rule from the next session.**

```sh
letopis check
printf '%s\n' '{"queries":["checkout retries","duplicate orders"],"limit":5}' | letopis search
```

Look for an empty `result.problems` array in the check response. Search combines both phrasings into one ranked list of links. In a fresh repository the result looks like this:

```json
{
  "ok": true,
  "result": [{
    "element_id": "letopis/orders.md",
    "path": "letopis/orders.md",
    "lines": [1, 5],
    "revision": 1,
    "flags": []
  }]
}
```

The agent opens lines 1–5 of `letopis/orders.md` to read the rule. The revision and line numbers depend on your repository. After edits, `search`, `check`, `diff`, `traverse` and `inspect` refresh the graph and full-text index automatically. Only [`letopis embed`](#compute-document-vectors-embed) computes document vectors.

### Use it with your agent

Copy the entire [`skills/letopis`](skills/letopis/) directory into your agent’s skills directory, including its guides, scripts and assets. The [skill](skills/letopis/SKILL.md) covers search, review, capture, repair, consolidation and graph visualization. Try this prompt after saving the example:

> Use Letopis to find our checkout retry rule. Show me the note and propose a test for a client that times out after the server creates the order.

## Knowledge format

Keep one concept per Markdown file. A metadata comment declares it as knowledge; its path becomes its ID. Connect concepts with ordinary inline links carrying an explicit relation:

```markdown
[Timeouts](timeouts.md "letopis:type=related_to;path=letopis/timeouts.md")
```

From `letopis/orders.md`, this links to the marked file `letopis/timeouts.md`. Use `includes` to group concepts and `external` to connect a claim to source code:

```markdown
[Implementation](../src/client.rs#L10-L25 "letopis:type=external;path=src/client.rs#L10-L25")
```

The Markdown destination is relative to the document. The title's mandatory `path` is relative to the Git root. Adapt the example to your project's actual files.

**Knowledge can have different source bases.** One concept may have been verified against an earlier version of the code, while another was verified against a later version. Each element's optional `source_snapshot` records its own evidence basis; the collection does not have to share one source snapshot. Letopis compares bound sources with that basis to flag knowledge that needs review as code changes.

<details>
<summary><strong>File discovery, sections, and source verification</strong></summary>

Keep one concept per file. The `letopis/` folder is a convention; no folder registration is needed. Marked `.md` and `.markdown` files can live anywhere in the repository. By default, tracked files and untracked files allowed by Git ignore rules are discoverable. Use [discovery settings](#discovery-settings) to exclude tracked files or admit ignored local knowledge. Ordinary Markdown without Letopis metadata creates no knowledge elements.

A whole-file element starts with its metadata comment on the first line. Its ID is its path relative to the Git root, such as `letopis/orders.md`.

You can also mark a section in an existing document:

```markdown
## Checkout retries {#checkout-retries}
<!-- letopis: {"created_at":1793491200} -->
One checkout ID identifies one order.
```

Its ID is the file path plus the explicit anchor, such as `notes.md#checkout-retries`. Do not nest marked elements or mix a whole-file element with marked sections.

Source line ranges are inclusive. HTTP/HTTPS source addresses are also supported as references; their contents are not downloaded. Plain links create no graph edges. Relation names use lowercase letters, digits, and underscores, beginning with a letter. `includes` links must not form cycles.

To record the source version behind a claim, add optional `source_snapshot` metadata containing a complete Git tree OID to that element's metadata comment. For source matching committed `HEAD`, obtain a candidate with `git rev-parse 'HEAD^{tree}'` and verify the addressed bytes with `git show <tree>:<path>` before recording it. Preserve that element's basis until you have checked the claim against new source bytes. A changed source is a reason to review a claim, not proof that it is wrong.

Run `check` after editing. Fix invalid markup, missing knowledge targets, and containment cycles. Invalid files can retain their last valid indexed knowledge, so successful command execution alone does not mean every current file is valid.

</details>

## CLI

The agent selects an operation by command name and supplies its request fields as JSON on stdin. JSON responses on stdout can be consumed by the agent or piped into other tools.

Commands work from the repository root **or any subdirectory**. Paths and element IDs in requests always remain relative to the Git root.

| Command | What the agent uses it for |
| --- | --- |
| `init` | Set up Letopis in a project. |
| `diff` | Find knowledge affected by edits to its bound sources and read the changed lines. |
| `check` | Find invalid knowledge, broken links, and source-basis problems. |
| `search` | Find relevant knowledge and items that need review. |
| `traverse` | Follow related concepts, collections, and source links. |
| `inspect` | Get hashes and a captured version for consistent reading. |
| `status` | See the current revision, problems, and embedding progress. |
| `config` | View embedding and file discovery settings. |
| `index` | Publish changed knowledge. `--verify` audits snapshots and `--full` forces a rebuild. |
| `embed` | Send eligible document texts to the configured provider and store missing vectors. |

### Input → output

Supply **one JSON object on stdin**:

```sh
printf '%s\n' '{"queries":["checkout retries","duplicate orders"],"limit":10}' | letopis search
```

Request fields belong in JSON; command names and mode flags belong in argv. Unknown fields are rejected. A terminal or empty input supplies `{}`; a pipe that sends no data within 250 ms also supplies `{}`. Once data arrives, Letopis reads until EOF.

Commands write **one JSON line to stdout**. Successful responses contain `ok:true` and a command-specific `result`, and may include a `warnings` array. Failed responses contain `ok:false` and an `error` with `code`, `message`, and `details`:

```json
{"ok":false,"error":{"code":"cancelled","message":"command cancelled","details":{}}}
```

Exit status is `0` for success and `1` for failure. Error codes are `invalid_request`, `not_found`, `validation_failed`, `embedding_failed`, `internal_error`, and `cancelled`. Warnings and validation findings use the same `code`, `message`, `details` structure.

`letopis --help`, `letopis <command> --help`, and `letopis --version` return plain text.

<details>
<summary><strong>Full command reference — request fields and response shapes</strong></summary>

### Initialize: `init`

Input: `{}`. Creates the local state and `.letopis/config.json`. Repeating it preserves existing valid configuration and data. It does not index knowledge or contact a model provider.

Output:

```json
{"ok":true,"result":{}}
```

### Validate: `check`

Send `{}` to check the whole corpus or `{"paths":["letopis/orders.md"]}` to select findings by the Markdown file that owns each element. Both requests refresh the whole corpus cache. An omitted or empty `paths` also audits complete source snapshots. A nonempty selection skips that full audit.

Output for valid knowledge:

```json
{"ok":true,"result":{"problems":[]}}
```

Both `check` and `status` report up to 100 sorted, deduplicated findings in `result.problems`. An empty array means no findings. Clients reading the previous `check` field `result.errors` must switch to `result.problems`. A completed report exits `0` with `ok:true` even when it contains findings. A command failure exits `1` with `ok:false` and a top-level `error`.

Each finding contains `code`, `message`, and `details`. A `source_changed` finding uses `code: "validation_failed"` and lists all unique changed addresses for one knowledge element in `details.targets`. Letopis compares the addressed whole file or inclusive line range in the declared `source_snapshot` with the corresponding bytes in the working tree. `status` uses the last published bindings. Missing sources and snapshot problems have their own `details.reason` values: `source_not_found`, `missing_source_snapshot`, and `source_snapshot_unavailable`. A symbolic link, directory or other non-regular source in either version gives one `not_regular_file` finding per binding. Its `details.target` retains the full source address. The `stale` flag on read results indicates that the working copy of the knowledge element could not be matched to its indexed projection.

### Review affected knowledge with `diff`

Run `letopis diff` to compare every local source binding in the refreshed corpus with its owner's recorded `source_snapshot`. This also finds committed source changes when the working tree is clean. To review edits to one file since the current commit, run:

```sh
printf '%s\n' '{"source_paths":["src/index.rs"],"from":"HEAD"}' | letopis diff
```

To review a particular knowledge element across releases, send `{"element_ids":["docs/index.md#refresh"],"from":"refs/tags/v1","to":"refs/tags/v2"}`. The two filters intersect. Empty lists select all candidates for that filter. Supply source paths relative to the repository root, including paths of removed files. An unknown requested knowledge ID fails the entire request.

Explicit versions accept a full commit object ID, `HEAD` or a full local reference. With both versions, `from` must be a strict ancestor of `to`. With only `from`, it must equal or precede the checkout's `HEAD`. The result records resolved commit IDs and uses `source_snapshot` or `working_tree` for implicit boundaries.

Read `result.elements[].sources[]` for confirmed changes. A whole-file binding includes creation and deletion. A line binding includes edits that touch its old or new inclusive range. An insertion above the range that only shifts its lines is skipped. Each source gives the before and after states, SHA-256 hashes for available addressed bytes, and clipped hunks with absolute line numbers and original line endings. Changed binary regions have `hunks_omitted:"binary"`. A binding whose change cannot be determined appears in `result.problems` with reason `source_unavailable` and both side states. Both arrays may be empty.

### Find knowledge: `search`

Input:

```json
{"queries":["checkout retries","duplicate orders"],"limit":10}
```

Use `queries` for different ways to ask the same question. Run unrelated searches separately so each gets its own result limit. For one string, use `{"queries":["checkout"]}`. An empty array, a blank string or the old `query` field makes the request invalid. Exact duplicates count once after JSON decoding. Case and whitespace differences are preserved. There is no separate limit on the number of strings.

**Rust API migration.** Replace `SearchRequest.query` with `SearchRequest.queries` (a `Vec<String>`). Implementors of `Embedder` must provide `embed_query_group` and `publish_query_result` so that inference and diagnostic publication can run separately. Remove the `limit` argument from calls and implementations of `StorageReader::text_index_get_by_any_token` and `StorageReader::vector_index_get_by_vector`. Both methods return complete rankings.

The public read traits are `StorageReader` and `GraphReader`. Existing Rust callers can still import the same traits under their former names `StorageRead` and `GraphRead`. The internal `SearchIndexReader` gives a query task only the transaction, revision and two search operations.

Full-text search matches **any** Unicode letter or number token. For example, `retry budget` can find a note containing only `retry`. Punctuation separates words. Words such as `AND`, `OR` and `NEAR` are literal. A string without tokens skips both matching and inference. If the model fails for one string, its text matches and the semantic results for other strings still count. Check `status` for the latest model failure.

Search refreshes the index once. Up to two tasks each read their own full-text and semantic matches. A later task can use vectors published by a concurrent `letopis embed`. When the model and vector index are ready, search may send the query strings to the configured provider. It never requests document embeddings. If a task sees a different knowledge revision, the command returns an error so that links from different revisions cannot be mixed.

The optional positive integer `limit` defaults to 100 and is capped at 100. It applies once to the final list of unique links. No string has a reserved quota. Filters apply before ranking each complete list by BM25 or cosine distance. Weighted reciprocal rank fusion sums `0.425 / (5 + text_rank)` and `(1 - 0.425) / (5 + semantic_rank)` across all strings and available channels, starting each rank at 1. Higher scores come first, with exact ties ordered by element ID.

Optional `filters` accepts `needs_recheck` (a boolean), `sources` (source addresses), and `source_revisions` (complete Git tree OIDs). For example, find knowledge that needs review:

```json
{"queries":["checkout"],"limit":10,"filters":{"needs_recheck":true}}
```

Output is an array of matching links. This is an illustrative response; line ranges and revisions depend on your files:

```json
{"ok":true,"result":[{"element_id":"letopis/orders.md","path":"letopis/orders.md","lines":[1,5],"revision":1,"flags":[]}]}
```

Each link contains its ID, path, inclusive `[start,end]` lines, index revision, and freshness flags. Possible flags are `stale`, `source_changed`, and `source_not_found`; an empty array means no flag was reported. `needs_recheck:false` selects results without flags; omitting it includes both. Read the Markdown at the returned paths and line ranges to verify the evidence. An empty result does not prove that a fact is absent from the project.

### Follow connections: `traverse`

Input:

```json
{"element_ids":["letopis/orders.md"],"mode":"both","direction":"both","depth":2,"limit":20,"edge_limit":40}
```

Required fields:

| Field | Meaning |
| --- | --- |
| `element_ids` | Nonempty array of starting element addresses. |
| `mode` | `relations`, `containment`, or `both`. |
| `direction` | `outgoing`, `incoming`, or `both`. |
| `depth` | Maximum number of hops; `0` returns no elements. |
| `limit` | Maximum returned elements; at least `1`. |

Optional `edge_types` restricts traversal to named link types. Optional `edge_limit` is at least `1` and requests edges as well as elements. Starting IDs are excluded from results.

Output when no connected elements are found:

```json
{"ok":true,"result":{"elements":[],"edges":[]}}
```

`elements` uses the same link objects as search. Each edge has `source`, `target`, and `type`. The `edges` field is omitted unless `edge_limit` was supplied.

### Read a consistent version: `inspect`

Input:

```json
{"element_ids":["letopis/orders.md"]}
```

`element_ids` is required and nonempty. It can combine knowledge IDs with declared source addresses: file paths, inclusive `#Lstart-Lend` ranges, and HTTP/HTTPS addresses. An unknown ID fails the whole request.

Output contains `result.snapshot`, a retained Git tree OID, and `result.elements`, an object keyed by normalized requested IDs. Each value contains `path`, optional inclusive `lines`, and `hash` (SHA-256 of the addressed bytes, or `null` when unavailable). No text is returned.

Illustrative output, with placeholders for the tree OID and content hash:

```json
{"ok":true,"result":{"snapshot":"<git-tree-oid>","elements":{"letopis/orders.md":{"path":"letopis/orders.md","lines":[1,5],"hash":"<sha256>"}}}}
```

Use the returned snapshot to read the matching bytes:

```sh
git show <snapshot>:letopis/orders.md
```

Replace `<snapshot>` with `result.snapshot`. For a line address, read its path from that same tree and select the returned range. This captures a consistent reading version during concurrent edits; it does not mean all returned knowledge was based on that version of the code. Each element retains its own declared `source_snapshot`. To examine its historical evidence, read the bound source from that tree with `git show <source_snapshot>:<path>`. Do not replace evidence bases with the inspect snapshot without checking the claims against its source bytes.

### Observe progress: `status`

Input: `{}`. Reports current state without refreshing knowledge. Example before the first publication:

```json
{"ok":true,"result":{"revision":null,"embedding_backlog":0,"embedding_failed":0,"locks":[],"problems":[]}}
```

`revision` is the last published index revision. The counters describe pending and failed embeddings. Held locks contain `name` (`index` or `embed`) and `pid`; problems contain `code`, `message`, and `details`. After fixing Markdown, run a refreshing command to update its validation findings.

### Explicit indexing

`letopis index` publishes the current Markdown changes and returns a revision, publication flag, and updated/removed/invalid file counts. `--verify` checks all effective source snapshot closures. `--full` forces a costly reparse and publication, even without changes, and includes that verification. The flags may be combined. Provide `{"paths":["letopis/cache"]}` on stdin to publish only owner files under a directory; rows and removals outside it stay untouched. An empty or omitted `paths` list covers all candidates. `check` reports findings; its paths filter findings rather than the refresh.

### Rebuild: `index --full`

Input: `{}`. Reparses the corpus, audits effective source snapshots, and rebuilds the knowledge and full-text index. Example output:

```json
{"ok":true,"result":{"revision":2,"published":true,"files_updated":3,"files_removed":0,"invalid_files_updated":0}}
```

Use it for a deliberate rebuild; routine edits only need the next refreshing command. It preserves declared source bases. It neither requests embeddings nor confirms claims against changed sources. Run `check` afterward to review findings.

### Compute document vectors: `embed`

Only `letopis embed` sends indexed document text to the configured embedding provider.
The command accepts an empty JSON object and runs synchronously. The older spelling
`letopis embed --drain` has the same behavior. Other CLI commands never start it.

```sh
letopis index
letopis embed
letopis status
```

`index` publishes Markdown changes for graph and full-text search. `embed` works from
the published index without refreshing it. It checks the current text before sending
it and skips outdated entries. It considers **all** eligible documents, including
those outside the most recent `index` request's `paths`. Existing vectors can be reused.

A successful command returns `{"ok":true,"result":{}}`. The same response is possible
when embeddings are disabled, the configuration is unavailable, no work remains,
or another worker holds `embed.lock`. Inspect `embedding_backlog`, `embedding_failed`
and `problems` in `status` to verify coverage. A provider failure can consume an attempt
without failing the command. A changed model can reset the vector cache when
`embed`, `search` or `traverse` next checks its identity.

### View configuration: `config`

Input: `{}`. Returns the current configuration without changing it, or `{"ok":true,"result":null}` before setup. After initialization, the default response is:

```json
{"ok":true,"result":{"embedding_model":{"enabled":false,"provider":null,"model":null,"parameters":{},"max_retries":0},"discovery":{"respect_gitignore":true}}}
```

</details>

<details>
<summary><strong>Cancel a running command</strong></summary>

Send Ctrl-C (SIGINT) to your own running `search`, `traverse`, `inspect`, `check`, `diff`, or `index` command. Cancellation returns the `cancelled` error shown above and exit status `1`. Work already published may remain; inspect status or retry. An independent `letopis embed` process can continue. Interrupting `embed` itself uses the default signal action without a JSON response. A reserved attempt remains counted.

</details>

## Discovery settings

Edit `.letopis/config.json` to add the optional section
`"discovery": {"respect_gitignore": false}` alongside `embedding_model`.
The default is `true`, including when the section or config file is absent.
Setting it to `false` admits untracked paths hidden by `.gitignore`,
`.git/info/exclude` and global Git excludes. Tracked paths remain candidates in
both modes.

Use `.letopis/ignore` to exclude tracked or untracked candidates from Letopis:

```gitignore
/vendor/
generated/**/*.md
notes/*
!notes/keep.md
```

Patterns use Gitignore syntax and the repository root as their base. A bare
filename matches at any depth; a leading `/` anchors it at root. Last matching
rules win, but an excluded parent prevents child negation: `notes/` followed by
`!notes/keep.md` still excludes the child. The example uses `notes/*` so its direct
child can be re-included. `.git` and `.letopis` components always stay excluded.
An absent ignore file means no additional exclusions; `init` does not create it.
Git itself does not read this file.

The next `check`, `diff`, `search`, `traverse`, `inspect` or `index` refresh applies the
settings and removes excluded owners from the index. Scoped indexing changes only
selected owners. Surviving external source bindings remain readable even when the
source path is excluded from knowledge discovery. `config`, `status`, `init` and
`embed` do not refresh membership. Discovery changes preserve embedding
identity and state for retained hashes.

Malformed or unreadable discovery inputs stop refresh and preserve the previous
publication. Missing config uses defaults; valid discovery with invalid embedding
settings still permits full-text search. `config` displays effective discovery
defaults without rewriting an existing file.

## Semantic search

Full-text search works with embeddings disabled. To enable semantic search, edit `.letopis/config.json` directly. For an installed Ollama embedding model:

```json
{
  "embedding_model": {
    "enabled": true,
    "provider": "ollama",
    "model": "your-installed-embedding-model",
    "parameters": {"base_url": "http://127.0.0.1:11434/api"},
    "max_retries": 2
  }
}
```

Replace the model name with one available in your Ollama instance. OpenAI-compatible embedding endpoints are also supported. Letopis does not install models or start providers. Search may send query strings to the configured provider. Only `embed` sends indexed document text. Publish the latest Markdown first, then compute vectors and check the backlog.

```sh
letopis index
letopis embed
letopis status
```

`max_retries` counts retries after the initial attempt, so `0` permits one attempt. Setting `enabled:false` pauses embeddings while preserving existing vectors and retry state.

## License

[MIT](LICENSE).
