# Source-snapshot audits

`search`, `traverse`, `inspect` and `diff` refresh the database from Markdown without
editing Markdown. Routine refresh retains source roots/refs and verifies addressed
objects; it does not audit unrelated descendants. Run `check` with omitted or empty
`paths` for a full source-snapshot audit. Any nonempty `paths` selects scoped findings
without that audit. `index --verify` audits complete closures incrementally; `index --full` reparses the selected corpus and fully audits effective source
snapshots before publication. A full audit failure preserves the previous cache.
A successful routine read or an existing retention ref is not proof that every
source object is intact. Inspect fully verifies its own newly captured reading tree.
