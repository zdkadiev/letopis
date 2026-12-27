#!/usr/bin/env python3
"""Build an interactive element-level graph of the letopis knowledge base.

The graph has two node kinds: knowledge elements (a section with an anchor, or a
whole-file element) and file hubs. Edges connect files to elements and follow
marked knowledge links in .md and .markdown files under letopis/.

The result is a standalone vis-network HTML page: open it in a browser, start
from collapsed collections, double-click a collection to expand it, search,
filter edge types and click a node for details.
"""

from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys

from audit_knowledge import HEADING, MARKDOWN_EXTENSIONS, get_elements

LINK_RE = re.compile(
    r'\[[^\]]*\]\(\S+\s+"letopis:type=([a-z][a-z0-9_]*);path=([^"]+)"\)'
)
SKILL_DIR = os.path.dirname(os.path.dirname(os.path.realpath(__file__)))
ASSETS_DIR = os.path.join(SKILL_DIR, 'assets')


def find_repo_root(start: str) -> str:
    """Walk up from `start` until a directory with letopis/ is found."""
    cur = os.path.abspath(start)
    while True:
        if os.path.isdir(os.path.join(cur, 'letopis')):
            return cur
        parent = os.path.dirname(cur)
        if parent == cur:
            raise SystemExit(f'letopis/ not found above {os.path.abspath(start)}')
        cur = parent


def collect(root: str) -> tuple[list[dict], list[dict], dict]:
    """Read letopis markdown and return (nodes, edges, stats)."""
    nodes_by_id: dict[str, dict] = {}
    file_nodes = []
    links = []

    for path in sorted(Path(root, 'letopis').rglob('*')):
        if path.suffix not in MARKDOWN_EXTENSIONS or path.is_symlink() or not path.is_file():
            continue
        relative_path = path.relative_to(root)
        file_id = relative_path.as_posix()
        lines = path.read_text(encoding='utf-8').splitlines()
        elements, _ = get_elements(file_id, lines)
        if not elements:
            continue
        collection = relative_path.parts[1] if len(relative_path.parts) > 2 else 'root'
        file_nodes.append({
            'id': 'file:' + file_id, 'kind': 'file', 'label': path.stem,
            'file': file_id, 'collection': collection, 'deg': 0,
        })
        for element in elements:
            element_id = element['element_id']
            section = lines[element['start']:element['end']]
            nodes_by_id[element_id] = {
                'id': element_id, 'kind': 'el', 'label': get_title(section, path.stem),
                'file': file_id, 'collection': collection, 'deg': 0,
            }
            links.extend(get_links(element_id, section))

    edges = [
        {'from': 'file:' + node['file'], 'to': node['id'], 'type': 'contains'}
        for node in nodes_by_id.values()
    ]
    for source, relation, target in links:
        if target not in nodes_by_id:
            continue
        nodes_by_id[source]['deg'] += 1
        nodes_by_id[target]['deg'] += 1
        edges.append({'from': source, 'to': target, 'type': relation})

    stats = {
        'elements': len(nodes_by_id),
        'files': len(file_nodes),
        'links': len(edges) - len(nodes_by_id),
        'includes': sum(edge['type'] == 'includes' for edge in edges),
        'related_to': sum(edge['type'] == 'related_to' for edge in edges),
    }
    return file_nodes + list(nodes_by_id.values()), edges, stats


def get_title(section: list[str], fallback: str) -> str:
    for line in section:
        if heading := HEADING.match(line):
            return heading.group(2)
    return fallback


def get_links(element_id: str, section: list[str]) -> list[tuple[str, str, str]]:
    return [
        (element_id, relation, target)
        for line in section
        for relation, target in LINK_RE.findall(line)
        if relation != 'external'
    ]


def build(root: str, out_dir: str) -> tuple[str, dict]:
    nodes, edges, stats = collect(root)

    template_path = os.path.join(ASSETS_DIR, 'graph-template.html')
    lib_path = os.path.join(ASSETS_DIR, 'vis-network.min.js')
    for required in (template_path, lib_path):
        if not os.path.isfile(required):
            raise SystemExit(f'missing skill asset: {required}')

    os.makedirs(out_dir, exist_ok=True)

    data = json.dumps(
        {'nodes': nodes, 'edges': edges}, ensure_ascii=False
    ).replace('</', '<\\/')

    with open(template_path, encoding='utf-8') as fh:
        html = fh.read()
    if '__DATA__' not in html:
        raise SystemExit('graph-template.html has no __DATA__ placeholder')
    html = html.replace('__DATA__', data, 1)

    index_path = os.path.join(out_dir, 'index.html')
    with open(index_path, 'w', encoding='utf-8') as fh:
        fh.write(html)
    with open(os.path.join(out_dir, 'graph-data.json'), 'w', encoding='utf-8') as fh:
        json.dump({'nodes': nodes, 'edges': edges}, fh, ensure_ascii=False)
    shutil.copyfile(lib_path, os.path.join(out_dir, 'vis-network.min.js'))

    return index_path, stats


def open_in_browser(path: str) -> None:
    opener = 'open' if sys.platform == 'darwin' else 'xdg-open'
    try:
        subprocess.run([opener, path], check=False)
    except FileNotFoundError:
        print(f'open manually: {path}', file=sys.stderr)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--root', default='.', help='repository root (default: .)')
    parser.add_argument('--out', default=None,
                        help='output directory (default: <root>/tmp/letopis-graph)')
    parser.add_argument('--no-open', action='store_true',
                        help='do not open the page in a browser')
    args = parser.parse_args()

    root = find_repo_root(args.root)
    out_dir = args.out or os.path.join(root, 'tmp', 'letopis-graph')
    index_path, stats = build(root, out_dir)

    print(
        f'wrote {index_path} — '
        f'{stats["elements"]} elements, {stats["files"]} files, '
        f'{stats["links"]} links '
        f'({stats["includes"]} includes, {stats["related_to"]} related_to)'
    )
    if not args.no_open:
        open_in_browser(index_path)


if __name__ == '__main__':
    main()
