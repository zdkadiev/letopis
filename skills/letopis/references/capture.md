# Capture a finding

Search for the concept first. Update a suitable element or create one in the appropriate collection. For placement or splitting decisions see [organization](organization.md).
Verify source bytes using [source basis](source-basis.md), write the Markdown, then check, inspect, and read back the saved element.

## Ground a rule in an example

When recording a project rule, show one real example from the repository. Name the method, test, or configuration and explain which detail illustrates the rule. Link the smallest verified source range using the marked `external` link format below. For a team convention, also cite the review or decision that established it when available.

Include a counterexample when it clarifies a boundary or a likely mistake. Explain what goes wrong. A regression test or an earlier diff can supply the evidence. Label a hypothetical counterexample as illustrative. If a source or a real example is unavailable, state what is missing.

## Write marked Markdown

IDs derive from Git-root-relative path and optional anchor; do not write a UUID.
Keep `created_at` when editing or renaming an existing element. For a file with
one element, use whole-file metadata on line one. Both examples below are
authored in `letopis/cache/cache-key.md`:

```markdown
<!-- letopis: {"created_at":1792800000,"source_snapshot":"<verified-tree-oid>"} -->
# Cache key

Cache keys use the source hash.
[code](../../src/cache.rs#L2-L4 "letopis:type=external;path=src/cache.rs#L2-L4")
```

For multiple elements in a concept file, give each section an explicit unique
anchor and place its metadata immediately after the heading. Link section
elements using their Git-root-relative file path and anchor:

```markdown
## Cache key {#cache-key}
<!-- letopis: {"created_at":1792800000,"source_snapshot":"<verified-tree-oid>"} -->
Cache keys use the source hash.
[code](../../src/cache.rs#L2-L4 "letopis:type=external;path=src/cache.rs#L2-L4")
[invalidation](cache-key.md#invalidation "letopis:type=related_to;path=letopis/cache/cache-key.md#invalidation")

## Cache invalidation {#invalidation}
<!-- letopis: {"created_at":1792800000} -->
Invalidate cached entries when their source changes.
```

Do not mix a whole-file element with marked sections or nest marked elements.
Knowledge anchors begin with a letter and contain letters, digits, `_` or `-`;
source `#Lstart-Lend` is an inclusive line address. The mandatory title is exactly
`letopis:type=TYPE;path=ADDRESS`, where TYPE
matches `[a-z][a-z0-9_]*`. `path` is terminal: its complete nonempty remainder is
the canonical target, including allowed semicolons, equals signs and spaces.
Keys/order are fixed; no extra field or `target` alias is accepted. Old marked
links without `path` are invalid, with no fallback. Markdown handles its own
escapes/entities; the title receives no extra percent decoding or trimming.
Canonical local paths remain Git-root relative even inside nested folders.
Author ordinary destinations relative to the containing document. Letopis compares
only their local file path, lexically normalizing `.`/`..` within the root after
one UTF-8 percent decode. The title keeps literal filenames: a space stays a
space, `%20` stays `%20`; use `%20`/`%25` in navigation for space/percent filenames.
Unsupported absolute/scheme/query paths, root escapes, malformed encoding, controls,
backslashes and encoded `/` produce a mismatch. Destination fragments are ignored;
no existence, fragment, symlink, viewer or network lookup is performed. Remote
HTTP/HTTPS source targets are exempt from this comparison and remain opaque.
`external` binds a source and `includes`
defines containment; other relation names follow lowercase underscore grammar.
Plain Markdown links do not create graph edges. Check after every edit, then
search/inspect the saved ID and read its returned tree bytes.
