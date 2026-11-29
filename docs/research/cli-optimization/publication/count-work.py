"""Instrument an unpacked disposable product tree for operation counts, outside timed builds."""

import argparse
from pathlib import Path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path, help="directory populated with git archive")
    args = parser.parse_args()
    if (args.source / ".git").exists():
        parser.error("use a disposable git archive, not a checkout")
    path = args.source / "src/service/document_refresher.rs"
    source = path.read_text()
    marker = "const RACY_WINDOW_NS"
    names = ["FILES", "EDGES_VISITED_ON_CLEAR", "KNOWLEDGE_KEYS_COMPARED", "SOURCE_KEY_LOOKUPS",
             "FILE_KEYS_VISITED", "SOURCE_EDGES", "DISTINCT_SOURCE_ADDRESSES", "CHANGED_OWNERS"]
    counters = "\n".join("static " + name + ": AtomicU64 = AtomicU64::new(0);" for name in names)
    source = source.replace(marker, "use std::sync::atomic::{AtomicU64, Ordering::Relaxed};\n"
                            + counters + "\n" + marker)
    source = source.replace("fn apply(&mut self, prepared: &PreparedProjection) {",
                            "fn apply(&mut self, prepared: &PreparedProjection) {\nFILES.fetch_add(1, Relaxed);")
    source = source.replace("        Ok(references)", "DISTINCT_SOURCE_ADDRESSES.store(references.len() as u64, Relaxed);\n        Ok(references)")
    source = source.replace("                publication.publish_edges(&graph)?;",
                            "                publication.publish_edges(&graph)?;\n"
                            "CHANGED_OWNERS.store(graph.changed_owners.len() as u64, Relaxed);\n"
                            + "\n".join(f'eprintln!("{name}={{}}", {name}.load(Relaxed));' for name in names))
    if "self.edges.retain(" in source:
        source = source.replace("self.edges.retain(|edge| {", "self.edges.retain(|edge| {\nEDGES_VISITED_ON_CLEAR.fetch_add(1, Relaxed);")
        source = source.replace("if self.knowledge.keys().any", "SOURCE_EDGES.fetch_add(1, Relaxed);\n            if self.knowledge.keys().any")
        source = source.replace(".any(|id| id.as_str() == uri.as_str())", ".any(|id| { KNOWLEDGE_KEYS_COMPARED.fetch_add(1, Relaxed); id.as_str() == uri.as_str() })")
        source = source.replace(".filter(|id| id.as_str().split('#').next() == Some(path.as_str()))",
                                ".filter(|id| { FILE_KEYS_VISITED.fetch_add(1, Relaxed); id.as_str().split('#').next() == Some(path.as_str()) })")
    else:
        source = source.replace("if let Some(edges) = self.edges_by_owner.remove(owner) {",
                                "if let Some(edges) = self.edges_by_owner.remove(owner) { EDGES_VISITED_ON_CLEAR.fetch_add(edges.len() as u64, Relaxed);")
        source = source.replace("if self.knowledge.contains_key(uri.as_str())", "SOURCE_EDGES.fetch_add(1, Relaxed); SOURCE_KEY_LOOKUPS.fetch_add(1, Relaxed);\n            if self.knowledge.contains_key(uri.as_str())")
        source = source.replace("if !graph.knowledge.contains_key(uri.as_str())", "SOURCE_KEY_LOOKUPS.fetch_add(1, Relaxed);\n                if !graph.knowledge.contains_key(uri.as_str())")
        source = source.replace("let prefix = format!", "FILE_KEYS_VISITED.fetch_add(whole.is_some() as u64, Relaxed);\n        let prefix = format!")
        source = source.replace(".take_while(|(id, _)| id.as_str().starts_with(&prefix))", ".take_while(|(id, _)| { FILE_KEYS_VISITED.fetch_add(1, Relaxed); id.as_str().starts_with(&prefix) })")
    path.write_text(source)


if __name__ == "__main__":
    main()
