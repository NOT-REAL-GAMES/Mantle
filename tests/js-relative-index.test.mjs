import assert from 'node:assert/strict';
import {existsSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import vm from 'node:vm';
import test from 'node:test';

const binary = process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval', import.meta.url));
const inputs = ['-0.5', '-0.999', '-Number.MIN_VALUE', '-0', '0', '0.5', '1.5', '-1.5', '-3.5', 'NaN', 'Infinity', '-Infinity', '1e100', '-1e100'];
const cases = [];
for (const value of inputs) {
  cases.push([`String positions ${value}`, `var n=${value};var s='abc';var result=s.substr(n,1)+'|'+s.substr(0,n)+'|'+s.slice(n)+'|'+s.slice(0,n)+'|'+s.substring(n,1);`]);
  cases.push([`Array positions ${value}`, `var n=${value},a=[1,2,3],b=a.slice(n),c=a.slice(0,n),d=[1,2,3],removed=d.splice(n,1,9);var result=b.join(',')+'|'+c.join(',')+'|'+d.join(',')+'|'+removed.join(',')+'|'+a.includes(1,n)+'|'+a.includes(3,n);`]);
}
cases.push(['fractional slice keeps holes but includes inherited values', `var a=[1,,3],b=a.slice(-0.5);var p=Object.create(Array.prototype);p[1]=2;Object.setPrototypeOf(a,p);var c=a.slice(-0.5);var result=b.length+':'+b.hasOwnProperty(1)+':'+c.join(',')+':'+c.hasOwnProperty(1);`]);
cases.push(['fractional String offsets keep UTF16 units', String.raw`var s='\uD83D\uDE00x',a=s.slice(-0.5,1.9),b=s.substr(-0.5,1.9),c=s.slice(-1.5);var result=a.length+':'+a.charCodeAt(0)+':'+b.charCodeAt(0)+':'+c;`]);
cases.push(['already-supported primitive string indices use numeric conversion first', `var a=[1,2,3];var result='abc'.substr('-0.5',1)+':'+a.slice('-0.5').join(',')+':'+a.includes(1,'-0.5');`]);

function normalized(value) {
  return {type: 'string', units: Array.from({length: value.length}, (_, i) => value.charCodeAt(i))};
}
for (const [name, source] of cases) {
  test(`JS relative index: ${name}`, {skip: !existsSync(binary) ? 'Build rustscript-js eval example first' : false}, () => {
    const context = vm.createContext(Object.create(null));
    new vm.Script(source).runInContext(context, {timeout: 1000});
    const actual = spawnSync(binary, ['--stdin'], {input: source, encoding: 'utf8', timeout: 10000, maxBuffer: 65536});
    assert.equal(actual.error, undefined);
    assert.equal(actual.status, 0, actual.stdout + actual.stderr);
    assert.deepEqual(JSON.parse(actual.stdout), normalized(context.result));
  });
}
