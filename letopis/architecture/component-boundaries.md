# Program structure and composition

## Component boundaries {#component-boundaries}
<!-- letopis: {"created_at":1793278527,"source_snapshot":"7f60894f09a7166a0ffe4e6e986e7ecfa667259d"} -->
Letopis uses a hexagonal structure. Domain types and pure rules live in
`src/domain`; application-owned interfaces and services live in `src/service`.
Technology-specific implementations live in `git`, `storage`, `filesystem`,
`markdown`, `embedding` and `process`. Services receive their collaborators
through application interfaces instead of orchestrating concrete adapters directly.

The CLI parses input and formats responses. `commands.rs` selects the use case;
`src/lib.rs` is the composition root that wires concrete collaborators into
services. The status and configuration paths use composition-root callbacks to
keep borrowed collaborators alive for the operation. Repository opening also
happens through a composition-root helper, which receives the shared Git cleanup
owner where required.

The status service interprets observations inside a read scope supplied by
storage. The storage layer owns SQL aggregation and validation of persisted values.

[Architecture](../../docs/zkit/letopis/architecture.md "letopis:type=external;path=docs/zkit/letopis/architecture.md")

[Composition root](../../src/lib.rs "letopis:type=external;path=src/lib.rs")

[Service contracts](../../src/service/mod.rs "letopis:type=external;path=src/service/mod.rs")

[Status service](../../src/service/status.rs "letopis:type=external;path=src/service/status.rs")

[Command composition](../../src/commands.rs "letopis:type=external;path=src/commands.rs")

[Agent conventions](../../AGENTS.md#L15-L39 "letopis:type=external;path=AGENTS.md#L15-L39")

[Repository conventions](../development/repository-conventions.md#naming "letopis:type=related_to;path=letopis/development/repository-conventions.md#naming")

[Status observation](cli-observation.md#status "letopis:type=related_to;path=letopis/architecture/cli-observation.md#status")

[Design rules and examples](../design/design-rules.md#simplicity "letopis:type=related_to;path=letopis/design/design-rules.md#simplicity")

## Command wiring {#command-wiring}
<!-- letopis: {"created_at":1793278392,"source_snapshot":"53b9fa956a880169a7d45ce28d567e2ed679b10f"} -->
The CLI validates arguments and decodes JSON input into a typed `Request`.
`run_request` matches that request, constructs the collaborators needed by its
command and returns a typed response for CLI formatting. Help can succeed when
environment lookup fails; commands needing the environment use its result.

`index` publishes Markdown. `check`, `search`, `traverse`, `inspect` and `diff`
refresh the graph and full-text index before their own operation. None starts
a child process or asks the provider for document vectors. Only `embed` does
document inference. It accepts empty input or `{}` and runs synchronously.
`embed --drain` is an alias. `status`, `config` and `init` do not refresh the corpus.

[Public command help](../../src/cli/help.rs "letopis:type=external;path=src/cli/help.rs")

[CLI request parsing](../../src/cli/input.rs "letopis:type=external;path=src/cli/input.rs")

[Command dispatch and wiring](../../src/commands.rs "letopis:type=external;path=src/commands.rs")

[Process execution](#process-execution "letopis:type=related_to;path=letopis/architecture/component-boundaries.md#process-execution")

## Foreground and background processes {#process-execution}
<!-- letopis: {"created_at":1793727646,"source_snapshot":"7f60894f09a7166a0ffe4e6e986e7ecfa667259d"} -->
Each CLI command runs in the current process. The caller chooses when to run
`letopis embed`. For example, `letopis index` publishes edits and returns while
documents still need vectors. A subsequent `letopis embed` processes the published
corpus under `embed.lock`. Use `status` to check coverage and failures.

Library clients can explicitly request an independent process through
`wire_background_runner`. Only this opt-in path probes readiness and the lock
before launching `embed --drain` in a separate session. The child acquires its
own lock. A launch failure can produce a warning for the library caller.

The CLI installs a SIGINT listener for `check`, `diff`, `search`, `traverse`,
`inspect` and all index modes. It marks cancellation before writing a single
response and releasing Git write resources. Search checks the shared flag
before each group and before returning success. A separate `embed` invocation
uses default signal handling. Interruption preserves reserved attempts.

[No automatic document embedding](../../tests/status_command.rs#L298-L336 "letopis:type=external;path=tests/status_command.rs#L298-L336")

[Command dispatch](../../src/commands.rs "letopis:type=external;path=src/commands.rs")

[Foreground completion](../../src/cli/response.rs "letopis:type=external;path=src/cli/response.rs")

[Background runner](../../src/service/background_runner.rs "letopis:type=external;path=src/service/background_runner.rs")

[Detached process](../../src/process/detached.rs "letopis:type=external;path=src/process/detached.rs")

[Search group admission](../../src/service/search.rs "letopis:type=external;path=src/service/search.rs")

[Blocked output regression](../../src/commands_test.rs "letopis:type=external;path=src/commands_test.rs")

[Search and optional library background runner](../../src/lib.rs "letopis:type=external;path=src/lib.rs")

[Commands eligible for cancellation](../../src/cli/input.rs "letopis:type=external;path=src/cli/input.rs")

[Command wiring](#command-wiring "letopis:type=related_to;path=letopis/architecture/component-boundaries.md#command-wiring")
