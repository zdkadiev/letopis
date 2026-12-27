## Organize concept files

Store knowledge in a `letopis/` folder at the repository root. No corpus
registration is required. Reuse the repository's existing organization.
The `letopis/` knowledge folder is distinct from the private `.letopis/`
service directory, which is excluded from indexing.

Group closely related knowledge in a file named after its common concept. A
file may hold one whole-file element or several section elements about that
concept. Keep each element's explanation, rationale, limits, examples, pitfalls
and sources together rather than creating an element for each fact. Search
first and update a suitable existing concept rather than creating a duplicate
or a narrowly fragmented file.

Organize knowledge by the subject it explains, rather than by its origin or
form. Keep a concept's domain explanation, implementation details, external
integrations and pitfalls together as separate marked sections when they serve
the same purpose. Before creating a file, search across these perspectives for
an existing concept that should contain the knowledge.

During consolidation, group files by their shared subject before considering
their size. Keep independently useful concepts separate even when they share
packages or sources. File-size targets guide organization; they do not
determine conceptual boundaries.

Aim for roughly 30–40 readable lines per knowledge element. Shorter elements
are fine when the concept needs less space; do not add filler. Avoid hiding a
large amount of text in very long lines. If a concept grows beyond this range,
split it along meaningful subtopics into separate knowledge elements. Prefer
marked sections in the same concept file when the subtopics belong together;
use separate concept-named files when that makes the organization clearer.
Link related elements with `related_to`, or use `includes` when an overview
contains them. Keep each element's claims, qualifications and sources together.

Aim for concept files of roughly 200–800 lines when enough related knowledge
exists. Consider merging subconcept files shorter than 200 lines into their
shared concept file, keeping their knowledge as separate marked elements.
When a concept file grows beyond 1,000 lines, consider splitting it into two
files named for meaningful subconcepts. These file-size guidelines do not
override conceptual cohesion: a file may be shorter, and unrelated material
should not be added to reach a target. Update element IDs and incoming links
after moving them; these file sizes are separate from element-size guidance.

Name the file after its common concept so its purpose is clear from the path.
Follow the repository's naming convention; otherwise use descriptive lowercase
hyphenated names with `.md`, such as `cache-key.md` or `http-retry-budget.md`.
Keep names stable as the explanation grows. Avoid generic buckets such as
`notes.md` or `decisions.md` for unrelated concepts.

A folder represents a collection of related concepts. The agent chooses the
grouping and creates a collection folder when the current concepts need one;
ordinary grouping needs no separate user instruction. Reuse suitable existing
collections and keep the hierarchy shallow, without scaffolding future topics.
Avoid accumulating hundreds of files in one folder: as a collection grows,
organize related concepts into clearly named, meaningful subfolders. Choose
groups by their conceptual relationships, not by arbitrary file counts.
For example:

```text
letopis/
  cache/
    cache-key.md
    cache-invalidation.md
  http-retry-budget.md
```

Folders organize files; they do not create graph elements or containment.
When a collection needs to be searched or traversed as knowledge, represent
the collection itself in a marked Markdown file and link to its members with
`letopis:type=includes`. Create that overview only when it serves a current
need. A concept may belong to several such collections through explicit links
without duplicating its file. Keep `includes` acyclic.
