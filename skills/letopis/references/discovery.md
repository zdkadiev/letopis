# Discovery settings

Add `"discovery":{"respect_gitignore":false}` beside `embedding_model` in
`.letopis/config.json` to admit Git-ignored untracked Markdown. The default is
true; omitting the section/member uses that default. False disables all standard
ignore sources, including `info/exclude` and global Git excludes. `config` returns
the effective section, and `init` includes it in newly generated config while
preserving existing valid file bytes.

Create `.letopis/ignore` when you need additional rules; `init` writes a
commented default when the file is absent and never replaces an existing file.
Its Gitignore patterns use the repository root as their base and filter tracked
paths too. For example:

```gitignore
/vendor/
notes/*
!notes/keep.md
```

The parent must remain eligible for a child negation to work. `notes/` plus
`!notes/keep.md` still excludes the child. Matching directories are pruned during
the worktree walk, so their contents are not read. No pattern can admit
`.git`/`.letopis` components or a path missing from the Git candidate union. A
missing ignore file means no additional rules; indexing does not create it.

Refreshing commands use the same policy, including all index modes. An exclusion
removes cached owner rows/projections at the next relevant refresh. Scoped index
leaves outside owners untouched; `check.paths` only filters findings. External
source bindings and retained historical snapshots are separate from discovery.
Config/status/init/drain do not refresh membership. A policy edit during prepared
publication or inspection causes a safe failure/retry; it cannot publish a mixed
policy. Discovery changes never enter embedding identity or reset retained state.
