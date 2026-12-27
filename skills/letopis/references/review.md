# Review a change against knowledge

## Before editing

Use [search](search.md) with the task's terms, names in the project and affected
behaviors. Follow relevant neighbors with `traverse`. Batch `inspect` for the
selected IDs and their local sources. Read the actual passages from the returned
snapshot. A list of hits or hashes alone cannot establish what a note says.

Keep the IDs, applicable claims, assumptions and checks in the task's existing
plan or working notes. Use them to choose the approach and verification cases.
For a review of an existing change, reconstruct this scope from the request,
accepted decisions and the actual change. Revisit it if the scope changes.

## Collect the review scope

Run the full check and compare with the merge base of the actual target branch.
For a PR targeting `origin/main`, run these commands from the Git root.

```sh
printf '%s\n' '{}' | letopis check
task_base=$(git merge-base HEAD refs/remotes/origin/main) &&
  printf '{"from":"%s"}\n' "$task_base" | letopis diff
```

With only `from`, the diff includes working files. For a fixed revision, also
pass `to` and compute the merge base using that revision. Use the reviewed
checkout for knowledge reads. Separate unrelated local edits from the review.
If the base is unknown, resolve it or report the gap. A default `letopis diff`
compares saved source snapshots with working files and cannot replace this comparison.

Check exit status and JSON `ok`. Leave filters unset. Read both commands'
`result.problems`, including findings without a matching element, even on exit 0.
Inspect each source's `before`, `after` and `hunks` in `result.elements`. A deleted
file can appear as `after.state = file_missing` with no diff problems.
If `check` reaches its reporting limit, flag possible omissions.

Collect the union of these sets.

- Every `element_id` in the diff's `result.elements` and both sets of findings.
- Relevant elements retained from planning, even if they disappeared from the diff.
- Knowledge found by tracing the actual change. Compare the Git diff and new
  files with the source bindings. Search again for uncovered behavior, deleted
  links and related paths that the change can affect. Follow both directions
  where applicable, such as a producer and its consumers.

An empty result still requires this last step. Use `git diff --name-status "$task_base"`
and `git ls-files --others --exclude-standard` for local work, or compare the
two fixed revisions for a committed review. For example, a note about restoring
history may link only to a reader. A new writer can violate it by recording the
wrong previous value even when the reader and all linked lines are unchanged.

## Evaluate each claim

1. Read the element in context. Separate independently testable statements and
   identify when each applies. Compare relevant source hunks with both revisions.
   For a moved range, locate the corresponding passage on each side.
2. Check both directions. Does the evidence still support the statement? Does
   the implementation honor any obligation it imposes? Treat a description,
   an agreed requirement and a historical observation according to their meaning.
   Check for missing links, including paths outside the edited files.
3. Consider a concrete counterexample or boundary condition. Choose evidence
   that could distinguish the outcomes, such as a test, query, observed result,
   code path, decision or authoritative document. Cite the location and what
   it established. Reuse shared evidence across claims. A test is optional
   unless required by the task or project.
4. Distinguish an implementation violation, a note superseded by an approved
   change, an incorrect claim, an incomplete or stale binding, and insufficient
   evidence. Several can coexist. Record supported claims too. For an unrelated
   element, explain why it falls outside this change.

If intent is disputed, cite the controlling decision or ask the owner. Never
infer approval from changed code. Keep review-only work read-only. For authorized
corrections follow [repair](repair.md) and [source basis](source-basis.md).
Offer reusable gaps through [propose](propose.md) and [capture](capture.md)
under the existing approval rules.

## Close the review

Use one concise entry per ID, splitting claims when their outcomes differ:

`element_id | claim and affected path | conclusion | evidence and result | action or open question`

For example, one note can have two outcomes. A round-trip test confirms the
previous value survives, but a response in KiB contradicts the agreed unit
of bytes. Record both results and cite the test and the unit decision.

Keep a small review inline. For a large one, use the task's report, group
shared evidence and summarize counts, exceptions and the report location
for the user. Respect read-only scope. Include the base and reviewed revision.

After fixes, repeat the full check and branch diff, revisit affected evidence,
and reconcile the original and final sets of IDs with the report. Check that
every ID has a conclusion or an explicit reason it remains open. Account for
renames, removed records and unresolved findings. A verified element can still
appear in a branch diff. Report any gaps explicitly, even when both commands
are clean. Never claim complete coverage for unexamined items.
