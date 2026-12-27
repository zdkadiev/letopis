"""Check the bundled agent skill against the CLI response and knowledge formats."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from skills.letopis.scripts import audit_knowledge, check_links


class LetopisSkillTests(unittest.TestCase):
    def test_check_reports_changed_sources_even_on_success(self):
        # Given: check exits successfully with a source change affecting two addresses.
        problem = {
            "code": "validation_failed",
            "message": "knowledge source changed",
            "details": {
                "reason": "source_changed",
                "element_id": "note.md",
                "targets": ["src/cache.rs#L2-L4", "src/cache_test.rs"],
            },
        }
        response = {"ok": True, "result": {"problems": [problem]}}
        command = subprocess.CompletedProcess(["letopis", "check"], 0, json.dumps(response))

        # When: the skill reads the successful check response.
        with patch.object(subprocess, "run", return_value=command):
            problems = check_links.run_check("letopis", 10)

        # Then: the agent sees the problem and both bindings that need review.
        self.assertEqual(problems, [problem])
        finding = check_links.get_finding(problems[0])
        self.assertEqual(finding["kind"], "source_changed")
        self.assertEqual(finding["targets"], ["src/cache.rs#L2-L4", "src/cache_test.rs"])

    def test_missing_problems_cannot_pass_as_a_clean_check(self):
        # Given: the response omits the required problems array.
        command = subprocess.CompletedProcess(["letopis", "check"], 0, b'{"ok":true,"result":{}}')

        # When / Then: the skill reports a protocol error instead of an empty review.
        with patch.object(subprocess, "run", return_value=command):
            with self.assertRaisesRegex(ValueError, r"result\.problems"):
                check_links.run_check("letopis", 10)

    def test_audit_and_graph_include_both_markdown_extensions(self):
        # Given: two marked notes share a link. An ordinary heading has no metadata.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            notes = root / "letopis"
            notes.mkdir()
            metadata = '<!-- letopis: {"created_at":1700000000} -->\n'
            (notes / "cache.md").write_text(
                metadata + '# Cache\n[TTL](expiry.markdown '
                '"letopis:type=related_to;path=letopis/expiry.markdown")\n'
            )
            (notes / "expiry.markdown").write_text(metadata + "# Expiry\n")
            (notes / "guide.md").write_text("# Ordinary guide {#example}\n")

            # When: the skill audits the folder and renders the graph without a browser.
            report = audit_knowledge.audit(notes, 40, 800)
            graph = build_graph(root)

            # Then: both tools find two notes and the graph keeps the cross-file link.
            self.assertEqual(report["elements"], 2)
            self.assertEqual(
                {node["id"] for node in graph["nodes"] if node["kind"] == "el"},
                {"letopis/cache.md", "letopis/expiry.markdown"},
            )
            self.assertIn(
                {"from": "letopis/cache.md", "to": "letopis/expiry.markdown", "type": "related_to"},
                graph["edges"],
            )


    def test_graph_ignores_example_records_and_links_in_code_blocks(self):
        # Given: a manual demonstrates an anchored note and a real note quotes a link.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            notes = root / "letopis"
            notes.mkdir()
            metadata = '<!-- letopis: {"created_at":1700000000} -->\n'
            (notes / "manual.md").write_text(
                "# Examples\n~~~~md\n## Fake {#fake}\n" + metadata + "~~~\n~~~~\n"
            )
            (notes / "source.md").write_text(
                metadata + '# Source\n```md\n[Example](target.md '
                '"letopis:type=related_to;path=letopis/target.md")\n```\n'
            )
            (notes / "target.md").write_text(metadata + "# Target\n")

            # When: the audit and viewer scan the same files.
            report = audit_knowledge.audit(notes, 40, 800)
            graph = build_graph(root)

            # Then: neither example contributes an element or a relation.
            self.assertEqual(report["elements"], 2)
            self.assertEqual(len(graph["nodes"]), 4)
            self.assertEqual([edge["type"] for edge in graph["edges"]], ["contains", "contains"])


def build_graph(root):
    builder = Path(audit_knowledge.__file__).with_name("build_graph.py")
    subprocess.run(
        [sys.executable, "-B", builder, "--root", root, "--out", root, "--no-open"],
        check=True, capture_output=True, timeout=10,
    )
    return json.loads((root / "graph-data.json").read_text())


if __name__ == "__main__":
    unittest.main()
