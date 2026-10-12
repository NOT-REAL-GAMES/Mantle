import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {readFileSync, existsSync} from 'node:fs';
import {fileURLToPath} from 'node:url';
import test from 'node:test';

const fixture = JSON.parse(readFileSync(new URL('./fixtures/js-promises.json', import.meta.url), 'utf8'));
const binary = process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval', import.meta.url));
// A modern reference can be selected for these ES2025 additions without changing
// the established reference policy of unrelated portable differential suites.
const referenceBinary = process.env.MANTLE_PROMISE_REFERENCE_NODE ?? process.execPath;
assert.ok(existsSync(binary), 'Build the rustscript-js eval example before semantic checks');
for (const entry of fixture.cases) {
  test(`JS Promise/async: ${entry.name}`, (t) => {
    const reference = spawnSync(referenceBinary, ['-e', `
      const vm = require('node:vm');
      const input = JSON.parse(require('node:fs').readFileSync(0, 'utf8'));
      const context = vm.createContext({});
      const missing = (input.requires ?? []).filter(name =>
        new vm.Script('typeof ' + name).runInContext(context) !== 'function');
      if (missing.length) {
        process.stdout.write(JSON.stringify({missing, version:process.version}));
      } else {
        new vm.Script(input.source).runInContext(context, {timeout:2000});
        const deadline = setTimeout(() => {process.stderr.write('Reference completion never settled');process.exit(1);}, 2000);
        Promise.resolve(context.completion).then(value => {
          clearTimeout(deadline);
          process.stdout.write(JSON.stringify({type:typeof value,value}));
        }, error => {clearTimeout(deadline);console.error(error);process.exitCode=1;});
      }
    `], {input:JSON.stringify(entry), encoding:'utf8', timeout:10000, maxBuffer:65536});
    assert.equal(reference.error, undefined);
    assert.equal(reference.status, 0, reference.stdout + reference.stderr);
    const expected = {type:'boolean',value:true};
    const oracle = JSON.parse(reference.stdout);
    if (oracle.missing) {
      t.diagnostic(`Reference ${oracle.version} lacks ${oracle.missing.join(', ')}; Mantle still must satisfy the normative result. Run with MANTLE_PROMISE_REFERENCE_NODE set to Node24+ for differential coverage.`);
    } else {
      assert.deepEqual(oracle, expected, entry.name);
    }
    const source = entry.source + '\nvar result=false;completion.then(function(v){result=v;},function(e){result="rejected:"+String(e);});';
    const result = spawnSync(binary, ['--stdin'], {input:source, encoding:'utf8', timeout:10000, maxBuffer:65536});
    assert.equal(result.error, undefined);
    assert.equal(result.status, 0, result.stdout + result.stderr);
    assert.deepEqual(JSON.parse(result.stdout), expected, entry.name);
  });
}
