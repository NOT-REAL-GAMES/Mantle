import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {existsSync} from 'node:fs';
import {fileURLToPath} from 'node:url';
import test from 'node:test';

const binary = process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval', import.meta.url));
const reference = process.env.MANTLE_BIGINT_REFERENCE_NODE ?? process.execPath;
assert.ok(existsSync(binary), 'Build the rustscript-js eval example before semantic checks');

// Fixed inputs exercise multi-limb work beyond the independent i128 kernel
// oracle. Neither runtime receives values calculated by the other runtime.
const inputs = [
  ['18446744073709551615', '18446744073709551617'],
  ['123456789012345678901234567890123456789', '98765432109876543210987654321'],
  ['340282366920938463463374607431768211456', '18446744073709551615'],
  ['13407807929942597099574024998205846127479365820592393377723561443721764030073546976801874298166903427690031858186486050853753882811946569946433649006084095', '6277101735386680763835789423207666416102355444464034512897'],
];
for (const [index, pair] of inputs.entries()) {
  for (const signA of ['', '-']) for (const signB of ['', '-']) {
    test(`BigInt limb arithmetic oracle ${index} ${signA || '+'}/${signB || '+'}`, () => {
      const source = `
        var a=BigInt('${signA}${pair[0]}'),b=BigInt('${signB}${pair[1]}');
        var values=[a+b,a-b,a*b,a/b,a%b,a&b,a|b,a^b,~a,
          a<<37n,a>>37n,a<<-37n,a>>-37n,
          BigInt.asIntN(97,a),BigInt.asUintN(97,a),a**3n,
          a<b,a<=b,a>b,a>=b,a===b];
        var result=values.map(function(value){return String(value);}).join('|');
      `;
      const expected = spawnSync(reference, ['-e', `
        const vm=require('node:vm'),fs=require('node:fs'),context=vm.createContext({});
        new vm.Script(fs.readFileSync(0,'utf8')).runInContext(context,{timeout:2000});
        process.stdout.write(JSON.stringify({type:'string',units:Array.from(context.result,c=>c.charCodeAt(0))}));
      `], {input:source, encoding:'utf8', timeout:10000, maxBuffer:65536});
      assert.equal(expected.error, undefined);
      assert.equal(expected.status, 0, expected.stdout + expected.stderr);
      const actual = spawnSync(binary, ['--stdin'], {input:source, encoding:'utf8', timeout:10000, maxBuffer:65536});
      assert.equal(actual.error, undefined);
      assert.equal(actual.status, 0, actual.stdout + actual.stderr);
      assert.deepEqual(JSON.parse(actual.stdout), JSON.parse(expected.stdout));
    });
  }
}
