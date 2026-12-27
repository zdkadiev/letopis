# Visualize the knowledge graph

From the repository root, run `scripts/build_graph.py` from the directory
containing this skill's `SKILL.md`. In a Letopis checkout, use the bundled copy.

```sh
python3 skills/letopis/scripts/build_graph.py
```

The builder scans marked `.md` and `.markdown` files under `letopis/`, writes the page and its local assets to `tmp/letopis-graph/`, and opens it in the browser. Use `--no-open` for headless generation, `--out DIR` for another output directory, or `--root DIR` to select a repository. Return the generated `index.html` link and counts printed by the builder.

The graph is a local Markdown view. Use `letopis check` for validation and
`letopis traverse` for indexed relationships, including knowledge outside
`letopis/` and the effects of discovery settings.

Double-click a collection to expand it. Search by heading, file, ID, or collection. Click an element for its incoming and outgoing links. The page also supports relation filters, light and dark themes, and an optional physics layout. External source links are omitted. Rebuild after editing the Markdown.
