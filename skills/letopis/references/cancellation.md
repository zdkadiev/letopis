# Cancel your own foreground call

SIGINT is handled for your own `search`, `traverse`, `inspect`, `check`, `diff`
and all `index` modes. If cancellation wins, the process writes one response
and exits 1.

```json
{"ok":false,"error":{"code":"cancelled","message":"command cancelled","details":{}}}
```

If a normal result was already printed, a later SIGINT adds no second JSON. If the
cancellation response won, the process cannot also exit 0 as a successful call.
An uncommitted SQLite transaction rolls back as after a crash and the kernel
releases `index.lock`. A publication that had already committed is not rolled
back, so cancellation promises your caller terminates, not that no publication
survived. Treat the outcome as uncertain, read `status` or retry the same
idempotent command, and do not claim that SIGINT edited authored knowledge.

There is no cancel subcommand and no PID-based cancel API. Signal only a process
you started; never signal another writer. A detached `embed --drain` is an
independent process in its own session. It has no cancellation response, keeps
its durable attempt reservation, may finish after your cancelled caller, and never
edits authored Markdown. Leave it alone; the next foreground command observes its
work.
