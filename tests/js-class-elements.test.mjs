import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {readFileSync, existsSync} from 'node:fs';
import {fileURLToPath} from 'node:url';
import test from 'node:test';

const fixture = JSON.parse(readFileSync(new URL('./fixtures/js-class-elements.json', import.meta.url), 'utf8'));
const binary = process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval', import.meta.url));
const referenceBinary = process.env.MANTLE_JS_REFERENCE_NODE ?? process.execPath;
assert.ok(existsSync(binary), 'Build the rustscript-js eval example before semantic checks');
for (const entry of fixture.cases) {
  test(`JS class elements: ${entry.name}`, (t) => {
    const reference = spawnSync(referenceBinary, ['-e', `
      const vm = require('node:vm');
      const context = vm.createContext({});
      const source = require('node:fs').readFileSync(0,'utf8');
      new vm.Script(source).runInContext(context,{timeout:2000});
      process.stdout.write(JSON.stringify({version:process.versions.node,type:typeof context.result,value:context.result}));
    `], {input:entry.source, encoding:'utf8', timeout:10000, maxBuffer:65536});
    assert.equal(reference.error, undefined);
    assert.equal(reference.status, 0, reference.stdout + reference.stderr);
    const actual = JSON.parse(reference.stdout);
    const difference = entry.referenceDifferences?.[actual.version.split('.')[0]];
    if (difference) t.diagnostic(difference.reason);
    assert.deepEqual({type:actual.type,value:actual.value}, {type:'boolean',value:difference?.value ?? true}, entry.name);
    const result = spawnSync(binary, ['--stdin'], {input:entry.source, encoding:'utf8', timeout:10000, maxBuffer:65536});
    assert.equal(result.error, undefined);
    assert.equal(result.status, 0, result.stdout + result.stderr);
    assert.deepEqual(JSON.parse(result.stdout), {type:'boolean',value:true}, entry.name);
  });
}
