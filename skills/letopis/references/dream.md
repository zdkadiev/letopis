# Consolidate knowledge

Group records in scope by the subject they explain. See [organization](organization.md) for placement and sizing guidance. The skill's `scripts/audit_knowledge.py` flags long elements, large files, mixed whole-file and section markup, and folders with more than 40 direct concept files. Treat these as prompts for review.

Before editing, record the affected elements, claims, source bindings, and incoming and outgoing relations. Map each old ID to its intended destination. Preserve distinct claims and their evidence when merging, including qualifications and creation metadata. Update incoming links throughout the corpus.

When a claim appears obsolete, duplicated, or useful only for a finished task, check its sources, incoming links, and any replacement. Age and lack of links alone are insufficient. Prefer updating a still-useful rule or retaining the rationale for a past decision when it explains current behavior.

Lead with the choice you recommend. Make each candidate understandable to someone outside the task: describe who would consult the note and for what decision, what it tells them today, and what the source shows. Explain any domain term needed to follow the example. Then give the smallest useful change and its practical effect. Identify the highest priority when it matters.

If removal would help, offer the candidates in the conversation. For each, link the exact passage, explain why it can go, cite the evidence or surviving note, and identify any unique context or links that would be lost. Recommend the smallest useful deletion. Wait for the user's selection before discarding knowledge, and include approved deletions in the verification below.

Compare the resulting claims, bindings, and relations against that inventory using the ID mapping. Account for each deliberate merge or removal. Run an unscoped `letopis check`, inspect moved elements, and try representative searches before reporting the result.
