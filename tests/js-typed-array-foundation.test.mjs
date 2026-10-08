import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {readFileSync, existsSync} from 'node:fs';
import {fileURLToPath} from 'node:url';
import test from 'node:test';

const cases = JSON.parse(readFileSync(new URL('./fixtures/js-typed-array-foundation.json', import.meta.url), 'utf8'));
const binary = process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval', import.meta.url));
const referenceBinary = process.env.MANTLE_JS_REFERENCE_NODE ?? process.execPath;
const expected = {type:'boolean', value:true};

function referenceResult(source) {
  const child = spawnSync(referenceBinary, ['-e', `
    const source = require('node:fs').readFileSync(0,'utf8');
    let evidence;
    try {
      const context = require('node:vm').createContext({});
      new (require('node:vm').Script)(source).runInContext(context,{timeout:2000});
      evidence={type:typeof context.result,value:context.result};
    } catch(error) { evidence={error:{name:error?.name??null,message:error?.message??String(error)}}; }
    process.stdout.write(JSON.stringify({version:process.version,evidence}));
  `], {input:source, encoding:'utf8', timeout:10000, maxBuffer:65536});
  assert.equal(child.error, undefined);
  assert.equal(child.status, 0, child.stdout + child.stderr);
  return JSON.parse(child.stdout);
}

for (const entry of cases.cases) {
  test(`JS typed-array foundation: ${entry.name}`, {skip:!existsSync(binary) ? 'Build rustscript-js eval example first' : false}, t => {
    // Preserve strict directives; append a real-brand/index control to reject
    // incidental TypeErrors from missing constructors in these local cases.
    const source = entry.source + '\n' + cases[entry.modern ? 'preludeModern' : 'preludeFixed'];
    const reference = referenceResult(source);
    const major = Number(reference.version.split('.')[0].slice(1));
    assert.ok(major===18 || major>=24, `Reference policy requires Node18 or Node24+, received ${reference.version}`);
    const child = spawnSync(binary, ['--stdin'], {input:source, encoding:'utf8', timeout:10000, maxBuffer:65536});
    assert.equal(child.error, undefined);
    assert.equal(child.status, 0, child.stdout + child.stderr);
    assert.deepEqual(JSON.parse(child.stdout), expected, entry.name);
    if (entry.modern && major===18) {
      t.diagnostic(`Node18 predates these APIs; pinned ES2025 expected true. Reference observation ${JSON.stringify(reference)}. No capability skip or polyfill.`);
    } else if (entry.referencePolicy==='edition16-known-node-disagreement') {
      t.diagnostic(`Pinned ES2025 expected true (${entry.referenceReason}). Preserved reference discrepancy: ${JSON.stringify(reference)}.`);
      if (reference.evidence.type!=='boolean' || reference.evidence.value!==true) {
        assert.deepEqual(reference.evidence, entry.knownReferenceObservation, 'Unexpected reference change; review against the pinned specification');
      }
    } else {
      assert.deepEqual(reference.evidence, expected, JSON.stringify(reference));
    }
  });
}
