import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { execute, parseArguments, readSelectionPaths, selectCases } from '../tools/test262-es2025/run.mjs';

test('modern suite driver bounds selection and deadlines', () => {
  assert.deepEqual([parseArguments([]).profile, parseArguments([]).timeout], ['conformance', 60000]);
  assert.equal(parseArguments(['--profile', 'production']).timeout, 6000);
  assert.equal(parseArguments(['--profile', 'production', '--timeout-ms', '9000']).timeout, 9000);
  assert.equal(parseArguments(['--timeout-ms', '9000']).timeout, 9000);
  for (const args of [['--timeout-ms', '60001'], ['--limit', '0'], ['--offset', '-1'], ['--scope', 'all'],
    ['--profile'], ['--profile', 'page'], ['--profile', 'production', '--profile', 'conformance'],
    ['--filter'], ['--feature'], ['--feature', ''], ['--feature', 'x', '--feature', 'y'], ['--filter', 'x', '--filter', 'y'],
    ['--paths-file'], ['--paths-file', ''], ['--paths-file', 'one.json', '--paths-file', 'two.json']]) {
    assert.throws(() => parseArguments(args));
  }
  const args = parseArguments(['--filter', 'annexB/', '--limit', '20', '--offset', '2']);
  assert.equal(args.limit, 20);
  assert.equal(args.offset, 2);
  assert.equal(parseArguments(['--feature', 'object-spread']).feature, 'object-spread');
  assert.equal(parseArguments(['--paths-file', 'selection.json']).pathsFile, 'selection.json');
  assert.equal(Object.hasOwn(parseArguments([]), 'pathsFile'), false);
});

function selectionFile(t, contents) {
  const directory = mkdtempSync(join(tmpdir(), 'mantle-test262-selection-'));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const file = join(directory, 'paths.json');
  writeFileSync(file, contents);
  return { directory, file };
}

test('exact path selection retains corpus order, metadata and all interpretation variants', t => {
  const make = (path, variants, metadata = {}) => variants.map(variant => ({
    id: `${path}#${variant}`, variant, entry: { path, metadata },
  }));
  const cases = [
    ...make('test/built-ins/RegExp/prototype/a.js', ['sloppy', 'strict'], { features: ['regexp-dotall'] }),
    ...make('test/built-ins/RegExp/prototype/absent.js', ['sloppy', 'strict']),
    ...make('test/built-ins/RegExp/prototype/b.js', ['strict'], {
      flags: ['onlyStrict'], negative: { phase: 'parse', type: 'SyntaxError' }, features: ['regexp-dotall'],
    }),
    ...make('test/language/c.js', ['module'], { flags: ['module', 'async'] }),
    ...make('test/language/d.js', ['raw'], { flags: ['raw'] }),
  ];
  const paths = [cases[6].entry.path, cases[4].entry.path, cases[0].entry.path, cases[5].entry.path];
  const { file } = selectionFile(t, JSON.stringify(paths));
  const loaded = readSelectionPaths(file);
  assert.deepEqual(loaded, paths);
  const before = JSON.stringify(cases);
  const expected = [cases[0], cases[1], cases[4], cases[5], cases[6]];
  const selected = selectCases(cases, { paths: loaded });
  assert.deepEqual(selected, expected);
  selected.forEach((item, index) => assert.equal(item, expected[index]));
  assert.deepEqual(selectCases(cases, { paths: loaded, feature: 'regexp-dotall' }), expected.slice(0, 3));
  assert.deepEqual(selectCases(cases, {
    paths: loaded, feature: 'regexp-dotall', filter: '#strict', offset: 1, limit: 1,
  }), [cases[4]]);
  assert.deepEqual(selectCases(cases, { paths: loaded, offset: 1, limit: 2 }), expected.slice(1, 3));
  assert.deepEqual(selectCases(cases, { paths: loaded, filter: '/absent.js' }), []);
  assert.equal(JSON.stringify(cases), before);
  assert.deepEqual(loaded, paths);
});

test('selection files reject malformed arrays, duplicates and noncanonical test paths', t => {
  const { file } = selectionFile(t, '[]');
  for (const contents of [
    '', '{', '{}', 'null', '"test/a.js"', '[]', '[null]', '[1]', '[{}]',
    '["test/a.js","test/a.js"]', '["/test/a.js"]', '["test/../a.js"]',
    '["test/./a.js"]', '["test//a.js"]', '["test/a.js/"]', '["harness/assert.js"]',
    '["test/a.json"]', '["test/a.js#strict"]', '["test/a\\\\b.js"]',
    '["test/a\\u0000.js"]', '["test/a\\n.js"]',
    JSON.stringify(Array.from({ length: 4097 }, (_, index) => `test/${index}.js`)),
    Buffer.from([0x5b, 0x22, 0xff, 0x22, 0x5d]),
  ]) {
    writeFileSync(file, contents);
    assert.throws(() => readSelectionPaths(file), undefined, `Accepted invalid paths file: ${String(contents).slice(0, 100)}`);
  }
});

test('selection files enforce byte and regular-file bounds', t => {
  const paths = ['test/language/a.js'];
  const json = JSON.stringify(paths);
  const { directory, file } = selectionFile(t, json.padEnd(1024 * 1024, ' '));
  assert.deepEqual(readSelectionPaths(file), paths);
  writeFileSync(file, json.padEnd(1024 * 1024 + 1, ' '));
  assert.throws(() => readSelectionPaths(file), /1 MiB/);
  assert.throws(() => readSelectionPaths(directory), /regular nonsymlink/);
  writeFileSync(file, json);
  const link = join(directory, 'linked.json');
  symlinkSync(file, link);
  assert.throws(() => readSelectionPaths(link), /regular nonsymlink/);
  const maximum = Array.from({ length: 4096 }, (_, index) => `test/language/${index}.js`);
  writeFileSync(file, JSON.stringify(maximum));
  assert.deepEqual(readSelectionPaths(file), maximum);
});

test('every exact path is admitted against primary scope before intersecting or slicing', () => {
  const cases = ['sloppy', 'strict'].map(variant => ({
    id: `test/built-ins/RegExp/prototype/source/name.js#${variant}`, variant,
    entry: { path: 'test/built-ins/RegExp/prototype/source/name.js', metadata: {} },
  }));
  for (const path of ['test/missing.js', 'test/intl402/absent.js', 'test/staging/absent.js',
    'test/built-ins/RegExp/prototype/source/*.js', 'test/built-ins/regexp/prototype/source/name.js']) {
    assert.throws(() => selectCases(cases, { paths: [cases[0].entry.path, path] }), /Unknown or out-of-scope/);
    assert.throws(() => selectCases(cases, {
      paths: [path], filter: 'no-match', feature: 'no-match', offset: 100, limit: 1,
    }), /Unknown or out-of-scope/);
  }
  assert.throws(() => selectCases(cases, { paths: [] }), /1–4096/);
  assert.throws(() => selectCases(cases, { paths: [cases[0].entry.path, cases[0].entry.path] }), /Duplicate/);
  assert.deepEqual(selectCases(cases, {}), cases);
});

test('feature selection uses exact metadata tags and retains every execution variant', () => {
  const make = (path, features, variants, other = {}) => variants.map(variant => ({
    id: `${path}#${variant}`, variant, entry: { path, metadata: { features, ...other } },
  }));
  const cases = [
    ...make('test/language/a.js', ['object-spread'], ['sloppy', 'strict']),
    ...make('test/language/b.js', ['object-spread', 'generators'], ['sloppy', 'strict']),
    ...make('test/language/c.js', ['object-spread'], ['module'], { flags: ['module', 'async'] }),
    ...make('test/language/d.js', ['object-spread'], ['strict'], { negative: { phase: 'parse', type: 'SyntaxError' } }),
    ...make('test/language/object-spread-e.js', ['object-spreading'], ['sloppy', 'strict']),
    ...make('test/language/object-spread-f.js', undefined, ['raw']),
  ];
  const before = JSON.stringify(cases);
  const selected = selectCases(cases, { feature: 'object-spread' });
  assert.deepEqual(selected, cases.slice(0, 6));
  selected.forEach((item, index) => assert.equal(item, cases[index]));
  assert.deepEqual(selectCases(cases, { feature: 'object' }), []);
  assert.deepEqual(selectCases(cases, { feature: 'unknown-feature' }), []);
  assert.deepEqual(selectCases(cases, {}), cases);
  assert.equal(JSON.stringify(cases), before);
});

test('feature and path selectors intersect before offset and limit', () => {
  const cases = ['a', 'b', 'c'].flatMap(path => ['sloppy', 'strict'].map(variant => ({
    id: `test/${path}.js#${variant}`, variant,
    entry: { metadata: { features: path === 'a' ? ['unrelated'] : ['object-spread'] } },
  })));
  assert.deepEqual(selectCases(cases, { feature: 'object-spread', offset: 1, limit: 2 }), cases.slice(3, 5));
  assert.deepEqual(selectCases(cases, { feature: 'object-spread', filter: '#strict', offset: 1, limit: 1 }), [cases[5]]);
  assert.deepEqual(selectCases(cases, { filter: '/a.js' }), cases.slice(0, 2));
  assert.deepEqual(selectCases(cases, { feature: 'object-spread', filter: '/a.js' }), []);
  assert.deepEqual(selectCases(cases, { feature: 'object-spread', offset: 4 }), []);
});

function child(source, deadline = 2000) {
  return execute(process.execPath, { variant: 'strict' }, deadline, ['-e', source]);
}
test('malformed or wrong-variant driver output cannot be a pass', () => {
  assert.equal(child('console.log("not JSON")').category, 'protocol');
  assert.equal(child('console.log(JSON.stringify({protocolVersion:2,variant:"sloppy",verdict:{category:"pass"}}))').category, 'protocol');
  assert.equal(child('console.log(JSON.stringify({status:"ok",category:"pass"}))').category, 'protocol');
  assert.equal(child('console.log(JSON.stringify({protocolVersion:2,phase:"input",category:"protocol",message:"invalid source"}))').category, 'protocol');
});
test('driver crash and wall deadline keep separate nonpass evidence', () => {
  assert.equal(child('process.exit(3)').category, 'crash');
  assert.equal(child('for (;;) {}', 100).category, 'timeout');
});
test('modern driver preserves explicit unsupported and expected-negative verdicts', () => {
  for (const category of ['pass', 'fail', 'unsupported', 'resource', 'harness']) {
    const report = { protocolVersion: 2, variant: 'strict', verdict: { category, reason: 'evidence' } };
    const result = child(`console.log(${JSON.stringify(JSON.stringify(report))})`);
    assert.equal(result.category, category);
    assert.deepEqual(result.evidence, report);
  }
});
