import assert from 'node:assert/strict';
import test from 'node:test';
import { execute, parseArguments, selectCases } from '../tools/test262-es2025/run.mjs';

test('modern suite driver bounds selection and deadlines', () => {
  assert.equal(parseArguments([]).timeout, 6000);
  for (const args of [['--timeout-ms', '60001'], ['--limit', '0'], ['--offset', '-1'], ['--scope', 'all'],
    ['--filter'], ['--feature'], ['--feature', ''], ['--feature', 'x', '--feature', 'y'], ['--filter', 'x', '--filter', 'y']]) {
    assert.throws(() => parseArguments(args));
  }
  const args = parseArguments(['--filter', 'annexB/', '--limit', '20', '--offset', '2']);
  assert.equal(args.limit, 20);
  assert.equal(args.offset, 2);
  assert.equal(parseArguments(['--feature', 'object-spread']).feature, 'object-spread');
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
