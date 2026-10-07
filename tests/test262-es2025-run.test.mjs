import assert from 'node:assert/strict';
import test from 'node:test';
import { execute, parseArguments } from '../tools/test262-es2025/run.mjs';

test('modern suite driver bounds selection and deadlines', () => {
  assert.equal(parseArguments([]).timeout, 6000);
  for (const args of [['--timeout-ms', '60001'], ['--limit', '0'], ['--offset', '-1'], ['--scope', 'all'], ['--filter']]) {
    assert.throws(() => parseArguments(args));
  }
  const args = parseArguments(['--filter', 'annexB/', '--limit', '20', '--offset', '2']);
  assert.equal(args.limit, 20);
  assert.equal(args.offset, 2);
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
