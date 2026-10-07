import test from 'node:test';
import assert from 'node:assert/strict';
import { parseTestRecord, variants, prepareCase, stripHeader } from '../tools/test262/corpus.mjs';
import { classifyResult, earlyErrorPattern } from '../tools/test262/results.mjs';
import { runNodeCase } from '../tools/test262/node-case.mjs';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArguments, runDriver, runNodeBatch, toolingInventory } from '../tools/test262/run.mjs';
const syntax = { status:'error', phase:'test_compile', category:'syntax', compileStage:'parser', errorType:'SyntaxError' };
const runtime = { status:'error', phase:'test_runtime', category:'runtime', errorType:'TypeError', message:'test' };

test('legacy metadata preserves body, line terminators and presence-only strictness', () => {
  const body = '\nvar value = 1;\u2028// @negative in test is not metadata\n';
  const record = parseTestRecord('// copyright\r\n/**\n * description\n * @onlyStrict\n * @negative TypeError\n */\n' + body);
  // The original parser consumes whitespace after its metadata block.
  assert.equal(record.test, body.trimStart());
  assert.equal(record.negative, 'TypeError');
  assert.deepEqual(variants(record), [true]);
  assert.deepEqual(variants({ noStrict:'' }, 'both'), [false]);
  assert.deepEqual(variants({}, 'both'), [true,false]);
  assert.deepEqual(variants({}), [false]);
  assert.throws(() => parseTestRecord('/**\n * @negative\n * @negative\n */\nx'), /Duplicate/);
  assert.throws(() => parseTestRecord('/**\n * @onlyStrict\n * @noStrict\n */\nx'), /Conflicting/);
});

test('untouched test body follows exact upstream combined harness prefix', () => {
  const record = { test:'"use strict";\nvar x = 1;\n' };
  const request = prepareCase('ch01/test.js', record, true, 'function helper(){}\n');
  assert.equal(request.source, '"use strict";\nvar strict_mode = true;\nfunction helper(){}\n' + record.test + '\n');
  assert.equal(request.harnessSource, '"use strict";\nvar strict_mode = true;\nfunction helper(){}\n');
  assert.equal(request.testStartLine, 4);
  assert.equal(stripHeader('// header\n\nvar x;\n'), 'var x;\n');
});

test('negative passes require supported syntax phase or actual expected intrinsic error', () => {
  assert.equal(classifyResult({ negative:'SyntaxError' }, syntax).category, 'pass');
  assert.equal(classifyResult({ negative:'TypeError' }, runtime).category, 'pass');
  assert.equal(classifyResult({ negative:'TypeError' }, { ...runtime, errorType:'Error', reportedName:'TypeError' }).category, 'fail');
  assert.equal(classifyResult({ negative:earlyErrorPattern }, runtime).category, 'fail');
  assert.equal(classifyResult({ negative:earlyErrorPattern }, syntax).category, 'pass');
  assert.equal(classifyResult({ negative:'NotEarlyError' }, { ...runtime, errorType:'Error', message:'NotEarlyError' }).category, 'pass');
  assert.equal(classifyResult({ negative:'NotEarlyError' }, syntax).category, 'fail');
  assert.equal(classifyResult({ negative:'' }, { ...runtime, errorType:null, thrown:{kind:'string',units:[120]} }).category, 'pass');
  assert.equal(classifyResult({ negative:'' }, { ...runtime, errorType:null, thrown:{kind:'object'}, message:'Test failed' }).category, 'fail');
});

test('unsupported, lowering rejection, resource limits and harness failure never satisfy negatives', () => {
  for (const category of ['unsupported','resource','internal','verification','protocol']) {
    assert.equal(classifyResult({ negative:'' }, { ...runtime, category }).category, category);
  }
  assert.equal(classifyResult({ negative:'' }, { ...syntax, compileStage:'lowering' }).category, 'unsupported');
  assert.equal(classifyResult({ negative:'' }, { ...runtime, phase:'harness_runtime' }).category, 'harness');
  assert.equal(classifyResult({ negative:'unknown.*' }, runtime).category, 'harness');
  assert.equal(classifyResult({}, { status:'ok', phase:'test_runtime' }).category, 'protocol');
  assert.equal(classifyResult({ negative:'' }, { status:'ok', phase:'complete' }).category, 'fail');
});

function request(body, harness = 'var strict_mode = false;\n') {
  return { url:'test262://unit', strict:false, source:harness + body, harnessSource:harness };
}
test('reference executes exact combined script with fresh realms and truthful preflight', () => {
  assert.equal(runNodeCase(request('if (typeof Object !== "function") throw 1;')).status, 'ok');
  assert.equal(runNodeCase(request('"use strict"; undeclared = 1;')).status, 'ok'); // Not a directive after harness.
  assert.equal(runNodeCase(request('var x = ;', 'missingHarness();\n')).phase, 'test_compile');
  assert.equal(runNodeCase(request('var x=1;', 'missingHarness();\n')).phase, 'harness_runtime');
  assert.equal(runNodeCase(request('throw new TypeError("actual");')).errorType, 'TypeError');
  assert.equal(runNodeCase(request('var e = new Error("actual"); e.name="TypeError"; throw e;')).errorType, 'Error');
  assert.equal(runNodeCase(request('function helper(){throw new Error("assertion");}\nhelper();')).phase, 'test_runtime');
  assert.equal(runNodeCase(request('globalThis.pollution=1;')).status, 'ok');
  assert.equal(runNodeCase(request('if(typeof pollution!=="undefined")throw 1;')).status, 'ok');
});

test('transport rejects malformed output, crashes and deadlines without negative interpretation', () => {
  assert.equal(runDriver(process.execPath, ['-e','console.log("not json")'], {}, 2000).transport, 'protocol');
  assert.equal(runDriver(process.execPath, ['-e','process.exit(3)'], {}, 2000).transport, 'crash');
  assert.equal(runDriver(process.execPath, ['-e','while(true){}'], {}, 100).transport, 'timeout');
  assert.equal(runDriver(process.execPath, ['-e','console.log(JSON.stringify({status:"ok",phase:"complete"}))'], {}, 2000).result.status, 'ok');
  assert.throws(() => parseArguments(['--engine','unknown']), /Engine/);
  assert.throws(() => parseArguments(['--timeout-ms','0']), /Invalid/);
});

test('reference exception labels do not invoke guest getters', () => {
  const result = runNodeCase(request('var e = new TypeError("actual"); Object.defineProperty(e,"code",{get:function(){throw 9;}}); Object.defineProperty(e,"name",{get:function(){throw 8;}}); throw e;'));
  assert.equal(result.errorType, 'TypeError');
  assert.equal(result.message, 'actual');
});

test('Node batching isolates realms and retries every case after a batch failure', () => {
  const driver = fileURLToPath(new URL('../tools/test262/node-case.mjs', import.meta.url));
  const requests = [request('globalThis.batchPollution=1;'),request('if(typeof batchPollution!=="undefined")throw 1;')];
  assert.deepEqual(runNodeBatch(driver, requests, 2000).map(entry => entry.result.status), ['ok','ok']);
  const directory = mkdtempSync(join(tmpdir(), 'mantle-test262-'));
  try {
    const fake = join(directory, 'driver.mjs');
    writeFileSync(fake, 'import {readFileSync} from "node:fs"; const x=JSON.parse(readFileSync(0,"utf8")); if(x.batch)process.exit(7); console.log(JSON.stringify({status:"ok",phase:"complete"}));');
    assert.deepEqual(runNodeBatch(fake, requests, 2000).map(entry => entry.result.status), ['ok','ok']);
  } finally { rmSync(directory, { recursive:true, force:true }); }
});

test('reference comparison preserves raw failing cases and reports missing variants', async () => {
  const { compareReports } = await import('../tools/test262/compare.mjs');
  const summary = { corpus:{commit:'pin',sha256:'hash'},scope:'primary',unmarkedMode:'non_strict',harnessPolicy:'exact',negativePolicy:'typed',counts:{pass:1,fail:1},fullRun:true };
  const left = { summary,results:new Map([['a','pass'],['b','fail'],['c','resource']]) };
  const right = { summary:{...summary,engine:'node'},results:new Map([['a','fail'],['b','fail'],['d','pass']]) };
  const result = compareReports(left,right);
  assert.deepEqual(result.pairs, {'pass/fail':1,'fail/fail':1});
  assert.deepEqual(result.left.counts, summary.counts);
  assert.equal(result.leftOnly,1);
  assert.equal(result.rightOnly,1);
  assert.throws(() => compareReports(left,{...right,summary:{...summary,unmarkedMode:'both'}}), /policy mismatch/);
});

test('harness syntax errors cannot satisfy negative tests, but runtime blockers do not hide test syntax', () => {
  const harnessBroken = runNodeCase(request('var x = ;', 'var harness = ;\n'));
  assert.equal(harnessBroken.phase, 'harness_compile');
  assert.equal(classifyResult({ negative:'' }, harnessBroken).category, 'harness');
  const testBroken = runNodeCase(request('var x = ;', 'missingHarness();\n'));
  assert.equal(testBroken.phase, 'test_compile');
  assert.equal(classifyResult({ negative:'SyntaxError' }, testBroken).category, 'pass');
});

test('report hash inventory covers every module and detects helper-only changes', () => {
  const inventory = toolingInventory();
  for (const name of ['corpus.mjs','node-case.mjs','results.mjs','run.mjs','prepare.mjs','compare.mjs']) assert.match(inventory.files[name], /^[a-f0-9]{64}$/);
  const directory = mkdtempSync(join(tmpdir(), 'mantle-test262-hashes-'));
  try {
    writeFileSync(join(directory,'run.mjs'), 'unchanged main');
    writeFileSync(join(directory,'results.mjs'), 'old classifier');
    const before = toolingInventory(directory);
    writeFileSync(join(directory,'results.mjs'), 'new classifier');
    const after = toolingInventory(directory);
    assert.equal(before.files['run.mjs'], after.files['run.mjs']);
    assert.notEqual(before.files['results.mjs'], after.files['results.mjs']);
    assert.notEqual(before.sha256, after.sha256);
  } finally { rmSync(directory, { recursive:true, force:true }); }
});
