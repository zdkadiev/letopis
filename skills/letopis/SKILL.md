---
name: letopis
description: Search repository knowledge, use it when planning changes, review implementation and documentation against each other, propose or capture findings, repair notes, consolidate them, or visualize the Letopis graph.
---

# Letopis

Invoke the `letopis` skill with `<action> [topic or path]`.
For natural-language requests, infer the action. Start with the matching guide, relative to this file.

| Action | When to use it |
|---|---|
| [search](references/search.md) | Answer a question from notes and their sources. Search during implementation when a domain rule, integration, or prior decision affects the task. |
| [review](references/review.md) | Plan a change, review a diff, or verify completed work against relevant knowledge. |
| [propose](references/propose.md) | At task completion, suggest what is worth saving. Also assess an idea the user brings to the discussion. |
| [capture](references/capture.md) | Save a verified finding in an existing or new element. |
| [repair](references/repair.md) | Fix validation findings and recheck claims against changed sources. |
| [dream](references/dream.md) | Consolidate related notes, verify what was preserved, and suggest obsolete or redundant material for removal. |
| [visualize](references/visualize.md) | Build and open the interactive knowledge graph. |

These actions are agent workflows. Run actual CLI commands from the Git root with JSON on stdin. Check the exit status and response before using results. Use `letopis <command> --help` for request fields.

For [knowledge lookups](references/search.md), try different ways to find
the same answer in one `queries` array. Search independent questions
separately so each gets its own result limit.

For implementation and review tasks, follow [review](references/review.md) across the task.
Before editing, identify applicable claims and how to check them. During review and before
reporting completion, compare the actual change with those claims. Always pair a task
or branch `letopis check` with the full source diff described in the guide.
Reuse evidence while the inputs are unchanged. Keep questions and review-only requests read-only.

When a task uncovers reusable knowledge, [propose](references/propose.md)
what to keep and [capture](references/capture.md) the user's selections.

Use [`letopis embed`](references/indexing.md#compute-document-vectors) only for
requested document vectorization. Searches refresh the text index and may send
queries to the model. They never start document embedding work.

For setup, discovery rules, indexing, or cancellation, see [operations](references/operations.md).
