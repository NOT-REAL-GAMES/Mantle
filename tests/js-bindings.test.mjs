import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {readFileSync, existsSync} from 'node:fs';
import {fileURLToPath} from 'node:url';
import test from 'node:test';

const fixture = JSON.parse(readFileSync(new URL('./fixtures/js-bindings.json', import.meta.url), 'utf8'));
const binary = process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval', import.meta.url));
const referenceBinary = process.env.MANTLE_JS_REFERENCE_NODE ?? process.execPath;
assert.ok(existsSync(binary), 'Build the rustscript-js eval example before semantic checks');
for (const entry of fixture.cases) {
  test(`JS bindings: ${entry.name}`, (t) => {
    const reference = spawnSync(referenceBinary, ['-e', `
      const vm = require('node:vm');
      const context = vm.createContext({});
      const source = require('node:fs').readFileSync(0,'utf8');
      new vm.Script(source).runInContext(context,{timeout:2000});
      process.stdout.write(JSON.stringify({type:typeof context.result,value:context.result}));
    `], {input:entry.source, encoding:'utf8', timeout:10000, maxBuffer:65536});
    assert.equal(reference.error, undefined);
    assert.equal(reference.status, 0, reference.stdout + reference.stderr);
    const expected = {type:'boolean',value:true};
    if (entry.referenceDifference) t.diagnostic(entry.referenceDifference.reason);
    assert.deepEqual(JSON.parse(reference.stdout), {
      type:'boolean',value:entry.referenceDifference?.value ?? true,
    }, entry.name);
    const result = spawnSync(binary, ['--stdin'], {input:entry.source, encoding:'utf8', timeout:10000, maxBuffer:65536});
    assert.equal(result.error, undefined);
    assert.equal(result.status, 0, result.stdout + result.stderr);
    assert.deepEqual(JSON.parse(result.stdout), expected, entry.name);
  });
}
