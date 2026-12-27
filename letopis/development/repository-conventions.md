## Naming conventions {#naming}
<!-- letopis: {"created_at":1793790204,"source_snapshot":"33e19295e367051f8e5e00eb7d99a9c2792e4787"} -->

`AGENTS.md` is the repository's coding-convention source; its `Naming` section
collects the type, module, file, function and value naming rules. Infrastructure
operations and their application-owned trait methods use entity–action–filter names from the
component's own vocabulary: `file_get_by_path`, `tree_verify_by_oid`, `file_parse`
and `process_spawn`. Filesystem predicates use entity–is–condition names such as
`file_is_exist`. Storage SQL actions use exact table and column names, with one
database action per query function. Application use cases, transaction scopes and
multi-statement operations retain responsibility-based names; closure scopes are
`with_read_tx`, `with_write_tx` and `with_status_read_tx`. Constructors, conversions
and external trait names keep their established forms. New and touched mutex
fields use a `_mutex` suffix; a lock guard is named for the protected state.

The graph neighbor query `edges_get_by_row_id_and_type` names the row key
and the optional edge type. The Git entry lookup uses
`tree_entry_get_by_name`; generic filesystem alias validation uses
`file_verify_distinct_by_paths`. The response writer and Git cleanup owner name their mutex
fields `completion_mutex` and `state_mutex`, respectively. Refresh outcomes use
`PublicationState` to name whether a revision was published.

[Agent conventions](../../AGENTS.md#L51-L87 "letopis:type=external;path=AGENTS.md#L51-L87")

[Service configuration types](../../src/service/types.rs "letopis:type=external;path=src/service/types.rs")

[Git tree entry lookup](../../src/git/repository.rs "letopis:type=external;path=src/git/repository.rs")

[Filesystem alias validation](../../src/filesystem/local.rs "letopis:type=external;path=src/filesystem/local.rs")

[Git cleanup mutex](../../src/git/cleanup.rs "letopis:type=external;path=src/git/cleanup.rs")

[Response writer mutex](../../src/cli/response.rs "letopis:type=external;path=src/cli/response.rs")

[Graph neighbor query](../../src/storage/cache.rs "letopis:type=external;path=src/storage/cache.rs")

[Refresh outcome](../../src/service/document_refresher.rs "letopis:type=external;path=src/service/document_refresher.rs")

## Verification checks {#checks}
<!-- letopis: {"created_at":1793790204,"source_snapshot":"33e19295e367051f8e5e00eb7d99a9c2792e4787"} -->

The convention keeps fixed errors and responses at their call sites, with named
constants available for repeated message text.

`make check` runs formatting, all-target compilation, selected Clippy rules and
root tests. `make verify` adds strict Rustdoc and release-profile tests. The
selected Clippy rules include checks for excessive boolean parameters or fields
and unnecessary `Result`/`Option` wrappers. A separate syntax checker detects a
conservative subset of fixed-value helpers, including recognized error
constructors and `CommandResponse` literals. It exempts error builders passed as
the function value of `ok_or_else`, including call sites inside trait and generic
implementations. It does not analyze arbitrary macros, all response types or data
flow, so passing it does not prove the absence of every possible fixed-value
helper.

[Lint configuration](../../Cargo.toml "letopis:type=external;path=Cargo.toml")

[Verification commands](../../Makefile "letopis:type=external;path=Makefile")

[Fixed-value syntax checker](../../examples/fixed_value_lint.rs "letopis:type=external;path=examples/fixed_value_lint.rs")

[Development guide](../../docs/development.md "letopis:type=external;path=docs/development.md")

[Git tree validation](../../src/git/tree.rs "letopis:type=external;path=src/git/tree.rs")

[Graph read interface](../../src/service/mod.rs "letopis:type=external;path=src/service/mod.rs")

[Component boundaries](../architecture/component-boundaries.md#component-boundaries "letopis:type=related_to;path=letopis/architecture/component-boundaries.md#component-boundaries")

[Reviewing changes with Letopis](repository-conventions.md#developing-with-letopis "letopis:type=related_to;path=letopis/development/repository-conventions.md#developing-with-letopis")

## How agents use Letopis during development and review {#developing-with-letopis}
<!-- letopis: {"created_at":1798399851,"source_snapshot":"ade8650b877f6576db79b7c54b8532324a1900ea"} -->

When developing Letopis itself, search repository knowledge with the
bundled skill and the CLI built from the checkout under review.
An installed release may expect a different request format. For example,
`search` requires a `queries` array even for a single search phrase.
Before changing search ranking, try this from the initialized Git root.

```sh
printf '%s\n' '{"queries":["How does search combine multiple strings?","weighted reciprocal rank fusion","SearchService"]}' |
  cargo run --quiet --locked --offline --bin letopis -- search
```

Follow related notes with `traverse` and read the selected claims and sources
from the tree returned by `inspect`. Revisit them as the change develops.

Run `letopis check` and `letopis diff` without filters. Set `from` to the
merge base with the target branch. Inspect both `result.problems` arrays
and the changed source hunks even on exit 0. A note may already match
its saved source snapshot, leaving the default diff empty even though
the branch changed the source.

At task completion, use the skill's `propose` action for reusable findings
and `capture` for the user's selections. Verify the source bytes and repeat
both checks after editing the notes.

[Agent workflow](../../AGENTS.md#L175-L184 "letopis:type=external;path=AGENTS.md#L175-L184")

[Review scope](../../skills/letopis/references/review.md#L17-L36 "letopis:type=external;path=skills/letopis/references/review.md#L17-L36")

[Search input](../../src/cli/help.rs#L141-L152 "letopis:type=external;path=src/cli/help.rs#L141-L152")

[Ranking across queries](../architecture/search-pipeline.md#request-bounds "letopis:type=related_to;path=letopis/architecture/search-pipeline.md#request-bounds")

[Check findings](../architecture/cli-observation.md#check-findings "letopis:type=related_to;path=letopis/architecture/cli-observation.md#check-findings")
