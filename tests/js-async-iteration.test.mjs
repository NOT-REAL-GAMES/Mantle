import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {readFileSync, existsSync} from 'node:fs';
import {fileURLToPath} from 'node:url';
import test from 'node:test';

const fixture = JSON.parse(readFileSync(new URL('./fixtures/js-async-iteration.json', import.meta.url), 'utf8'));
const binary = process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval', import.meta.url));
// A modern reference can be selected for these ES2025 additions without changing
// the established reference policy of unrelated portable differential suites.
const referenceBinary = process.env.MANTLE_ASYNC_ITERATION_REFERENCE_NODE ?? process.execPath;
assert.ok(existsSync(binary), 'Build the rustscript-js eval example before semantic checks');
for (const entry of fixture.cases) {
  test(`JS async iteration: ${entry.name}`, (t) => {
    const reference = spawnSync(referenceBinary, ['-e', `
      const vm = require('node:vm');
      const input = JSON.parse(require('node:fs').readFileSync(0, 'utf8'));
      const context = vm.createContext({});
      new vm.Script(input.source).runInContext(context, {timeout:2000});
      const deadline = setTimeout(() => {process.stderr.write('Reference completion never settled');process.exit(1);}, 2000);
      Promise.resolve(context.completion).then(value => {
        clearTimeout(deadline);
        process.stdout.write(JSON.stringify({version:process.versions.node,type:typeof value,value}));
      }, error => {clearTimeout(deadline);console.error(error);process.exitCode=1;});
    `], {input:JSON.stringify(entry), encoding:'utf8', timeout:10000, maxBuffer:65536});
    assert.equal(reference.error, undefined);
    assert.equal(reference.status, 0, reference.stdout + reference.stderr);
    const expected = {type:'boolean',value:true};
    const oracle = JSON.parse(reference.stdout);
    const difference = entry.referenceDifferences?.[oracle.version] ?? entry.referenceDifferences?.[oracle.version.split('.')[0]];
    if (difference) t.diagnostic(difference.reason);
    assert.deepEqual({type:oracle.type,value:oracle.value},
      {type:'boolean',value:difference?.value ?? true}, entry.name);
    const source = entry.source + '\nvar result=false;completion.then(function(v){result=v;},function(e){result="rejected:"+String(e);});';
    const result = spawnSync(binary, ['--stdin'], {input:source, encoding:'utf8', timeout:10000, maxBuffer:65536});
    assert.equal(result.error, undefined);
    assert.equal(result.status, 0, result.stdout + result.stderr);
    assert.deepEqual(JSON.parse(result.stdout), expected, entry.name);
  });
}
