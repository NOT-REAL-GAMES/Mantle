#!/usr/bin/env python3
"""Use the exact pinned upstream parser, not a replacement YAML implementation."""
import hashlib
import importlib.util
import json
from pathlib import Path
import sys

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parent
MANIFEST = json.loads((ROOT / 'manifest.json').read_text())


def load_parser(corpus):
    for name in ['tools/packaging/parseTestRecord.py', 'tools/packaging/monkeyYaml.py']:
        data = (corpus / name).read_bytes()
        expected = MANIFEST['files'][name]
        if len(data) != expected['bytes'] or hashlib.sha256(data).hexdigest() != expected['sha256']:
            raise ValueError('Pinned metadata parser checksum mismatch: ' + name)
    spec = importlib.util.spec_from_file_location('test262_pinned_metadata', corpus / 'tools/packaging/parseTestRecord.py')
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module.parseTestRecord


def parse_source(parse, source, name):
    diagnostics = []
    record = parse(source, name, diagnostics.append)
    # The parser's stripped test is intentionally discarded. Execution/package
    # uses the original file, including comments, BOMs, CRLF and raw prologues.
    record.pop('header', None)
    record.pop('test', None)
    return {'metadata': record, 'diagnostics': diagnostics}


def main():
    if len(sys.argv) not in [2, 3] or (len(sys.argv) == 3 and sys.argv[2] != '--stdin'):
        raise ValueError('Usage: metadata.py CORPUS [--stdin]')
    corpus = Path(sys.argv[1]).resolve()
    parse = load_parser(corpus)
    if len(sys.argv) == 3:
        data = sys.stdin.buffer.read(2 * 1024 * 1024 + 1)
        if len(data) > 2 * 1024 * 1024:
            raise ValueError('Metadata request exceeds 2 MiB')
        request = json.loads(data)
        print(json.dumps(parse_source(parse, request['source'], request.get('path', '<synthetic>'))))
        return
    for file in sorted((corpus / 'test').rglob('*.js')):
        if file.is_symlink():
            raise ValueError('Unexpected corpus symlink: ' + str(file))
        if '_FIXTURE' in file.name:
            continue
        raw = file.read_bytes()
        if len(raw) > 16 * 1024 * 1024:
            raise ValueError('Corpus source exceeds 16 MiB preparation cap: ' + str(file))
        name = file.relative_to(corpus).as_posix()
        try:
            result = parse_source(parse, raw.decode('utf-8'), name)
        except Exception as error:
            result = {'metadata': {}, 'diagnostics': ['Parser error: ' + str(error)]}
        print(json.dumps({'path': name, 'sourceBytes': len(raw), 'sourceSHA256': hashlib.sha256(raw).hexdigest(), **result}, ensure_ascii=True))


if __name__ == '__main__':
    try:
        main()
    except Exception as error:
        print(str(error), file=sys.stderr)
        sys.exit(1)
