import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {readFileSync, existsSync} from 'node:fs';
import {fileURLToPath} from 'node:url';
import test from 'node:test';

const fixture = JSON.parse(readFileSync(new URL('./fixtures/js-bigint-strings.json', import.meta.url), 'utf8'));
const binary = process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval', import.meta.url));
const referenceBinary = process.env.MANTLE_BIGINT_REFERENCE_NODE ?? process.execPath;
assert.ok(existsSync(binary), 'Build the rustscript-js eval example before semantic checks');
assert.equal(fixture.cases.length, 25, 'Preserve the BigInt string-conversion fixture and conversion-order regressions');

// Every case uses established APIs available in both declared references.
// Both engines receive the same guest source and explicit method guards.
for (const entry of fixture.cases) {
  test(`JS BigInt strings: ${entry.name}`, () => {
    const guards = entry.guards.map(value => `typeof (${value})==='function'`).join(' && ');
    const source = entry.source + `\nresult=result===true && (${guards});`;
    const reference = spawnSync(referenceBinary, ['-e', `
      const vm = require('node:vm');
      const context = vm.createContext({});
      const source = require('node:fs').readFileSync(0, 'utf8');
      let evidence;
      try {
        new vm.Script(source).runInContext(context, {timeout:2000});
        evidence = {type:typeof context.result,value:context.result};
      } catch(error) { evidence = {error:{name:error.name,message:error.message}}; }
      process.stdout.write(JSON.stringify({version:process.versions.node,evidence}));
    `], {input:source, encoding:'utf8', timeout:10000, maxBuffer:65536});
    assert.equal(reference.error, undefined);
    assert.equal(reference.status, 0, reference.stdout + reference.stderr);
    const oracle = JSON.parse(reference.stdout);
    const major = Number(oracle.version.split('.')[0]);
    assert.ok(major === 18 || major >= 24, `Use the recorded Node18 or Node24+ reference policy; received ${oracle.version}`);
    assert.deepEqual(oracle.evidence, {type:'boolean',value:true},
      `Reference ${oracle.version}: ${entry.name}. Select Node24+ with MANTLE_BIGINT_REFERENCE_NODE.`);
    const result = spawnSync(binary, ['--stdin'], {input:source, encoding:'utf8', timeout:10000, maxBuffer:65536});
    assert.equal(result.error, undefined);
    assert.equal(result.status, 0, result.stdout + result.stderr);
    assert.deepEqual(JSON.parse(result.stdout), oracle.evidence, entry.name);
  });
}
