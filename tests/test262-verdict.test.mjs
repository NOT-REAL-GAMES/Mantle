import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {existsSync} from 'node:fs';
import test from 'node:test';
import {fileURLToPath} from 'node:url';
import {classifyResult, earlyErrorPattern} from '../tools/test262/results.mjs';

const binary = process.env.MANTLE_TEST262_CLASSIFY ?? fileURLToPath(new URL('../target/debug/examples/test262_classify', import.meta.url));
const binaryOptions = {skip: !existsSync(binary) ? 'Build rustscript-js test262_classify example first' : false};
const intrinsicErrors = ['Error', 'EvalError', 'RangeError', 'ReferenceError', 'SyntaxError', 'TypeError', 'URIError'];
const primitiveThrows = ['undefined', 'null', 'boolean', 'number', 'string', 'symbol', 'bigint'];
const runtime = (extra = {}) => ({status: 'error', phase: 'test_runtime', category: 'runtime', ...extra});
const syntax = (extra = {}) => ({status: 'error', phase: 'test_compile', category: 'syntax', compileStage: 'parser', errorType: 'SyntaxError', ...extra});
const completed = {status: 'ok', phase: 'complete'};

function invoke(input) {
  return spawnSync(binary, [], {input, encoding: 'utf8', timeout: 10000, maxBuffer: 2 * 1024 * 1024});
}
function classify(cases) {
  const child = invoke(JSON.stringify(cases));
  assert.equal(child.error, undefined);
  assert.equal(child.status, 0, child.stderr);
  const actual = JSON.parse(child.stdout);
  assert.equal(actual.length, cases.length);
  return actual;
}
function differential(cases) {
  const actual = classify(cases);
  for (let i = 0; i < cases.length; i++) {
    // Match serialized evidence: JS omits an undefined reason; Rust's Value has
    // no undefined variant. No guest outcome or negative metadata is rewritten.
    const expected = JSON.parse(JSON.stringify(classifyResult(cases[i].record, cases[i].result)));
    assert.deepEqual(actual[i], expected, JSON.stringify(cases[i]));
  }
}

test('Test262 native verdict matches invalid envelopes and phase validation', binaryOptions, () => {
  const records = [{}, {negative: ''}, {negative: 'TypeError'}];
  const results = [null, false, 0, '', [], {}, {status: 'ok'}, {phase: 'complete'}];
  for (const status of ['ok', 'error', 'unknown', null, false]) {
    for (const phase of ['input', 'complete', 'harness_compile', 'harness_runtime', 'test_compile', 'test_runtime', 'other', null]) {
      for (const category of ['syntax', 'runtime', 'resource', 'unknown', null]) {
        results.push({status, phase, category, errorType: 'TypeError'});
      }
    }
  }
  differential(records.flatMap(record => results.map(result => ({record, result}))));
});

test('Test262 native verdict keeps harness blockers and fatal categories ahead of negatives', binaryOptions, () => {
  const cases = [];
  for (const phase of ['harness_compile', 'harness_runtime', 'input', 'test_compile', 'test_runtime']) {
    for (const category of ['syntax', 'runtime', 'unsupported', 'resource', 'verification', 'internal', 'protocol']) {
      for (const record of [{}, {negative: 'SyntaxError'}, {negative: ''}]) {
        for (const message of [undefined, null, false, 'diagnostic', {details: 'retained'}]) {
          const result = {status: 'error', phase, category, errorType: 'SyntaxError'};
          if (message !== undefined) result.message = message;
          cases.push({record, result});
        }
      }
    }
  }
  differential(cases);
});

test('Test262 native verdict matches all negative metadata against genuine and spoofed errors', binaryOptions, () => {
  const expectations = ['', '.', ...intrinsicErrors, earlyErrorPattern, 'NotEarlyError', 'UnknownError', 'TypeError|RangeError'];
  const results = [completed, syntax(), syntax({compileStage: 'semantic'})];
  for (const errorType of [...intrinsicErrors, null, 'Test262Error']) {
    results.push(runtime({errorType, reportedName: 'TypeError', message: 'NotEarlyError', valueType: 'object'}));
    results.push(runtime({errorType, reportedName: 'Error', message: 'ordinary', valueType: 'object'}));
  }
  for (const compileStage of [undefined, null, 'source', 'worker', 'ast_guard', 'lowering']) {
    results.push(syntax({compileStage}));
  }
  results.push(syntax({errorType: null, reportedName: 'SyntaxError'}));
  results.push(syntax({phase: 'test_runtime'}));
  results.push(runtime({phase: 'test_compile', errorType: 'TypeError'}));
  differential(expectations.flatMap(negative => results.map(result => ({record: {negative}, result}))));
});

test('Test262 native verdict uses nullish primitive evidence without accepting assertion objects', binaryOptions, () => {
  const cases = [];
  for (const negative of ['', '.']) {
    for (const kind of [...primitiveThrows, 'object', 'function', '', null]) {
      for (const valueType of [undefined, null, false, 0, '', 'object', 'string']) {
        const result = runtime({reportedName: 'TypeError', thrown: {kind}});
        if (valueType !== undefined) result.valueType = valueType;
        cases.push({record: {negative}, result});
      }
    }
    for (const thrown of [null, false, 0, [], {}, 'string']) {
      cases.push({record: {negative}, result: runtime({thrown})});
    }
  }
  differential(cases);
});

test('Test262 native verdict uses ECMAScript metadata whitespace', binaryOptions, () => {
  const whitespace = ['\t', '\n', '\v', '\f', '\r', ' ', '\u00a0', '\u1680', ...Array.from({length: 11}, (_, i) => String.fromCharCode(0x2000 + i)), '\u2028', '\u2029', '\u202f', '\u205f', '\u3000', '\ufeff'];
  const notWhitespace = ['\u0000', '\u0085', '\u180e', '\u200b'];
  differential([...whitespace, ...notWhitespace].flatMap(space => ['', '.', 'TypeError', earlyErrorPattern, 'NotEarlyError'].map(expectation => ({
    record: {negative: `${space}${expectation}${space}`},
    result: expectation === earlyErrorPattern ? syntax() : runtime({errorType: expectation === 'NotEarlyError' ? 'Error' : 'TypeError', message: 'NotEarlyError'}),
  }))));
});

test('Test262 native verdict preserves malformed metadata short circuit ordering', binaryOptions, () => {
  const cases = [];
  for (const record of [null, {negative: null}, {negative: true}, {negative: 1}, {negative: []}, {negative: {}}]) {
    for (const result of [null, {status: 'error', phase: 'harness_runtime', category: 'runtime'}, {status: 'error', phase: 'input', category: 'resource', message: 'limit'}]) {
      cases.push({record, result});
    }
    if (record !== null) {
      cases.push({record, result: completed});
      cases.push({record, result: syntax({compileStage: 'lowering'})});
    }
  }
  for (const record of [false, 0, '', 'negative', [], ['TypeError']]) {
    for (const result of [completed, syntax(), runtime({errorType: 'TypeError'})]) cases.push({record, result});
  }
  differential(cases);
});

test('Test262 native verdict explicitly rejects metadata for which JS authority throws', binaryOptions, () => {
  const cases = [{record: null, result: completed}, {record: null, result: runtime()}];
  for (const negative of [null, false, 0, [], {}, {trim: 'not callable'}]) {
    cases.push({record: {negative}, result: runtime()});
    cases.push({record: {negative}, result: syntax()});
  }
  const actual = classify(cases);
  for (let i = 0; i < cases.length; i++) {
    assert.throws(() => classifyResult(cases[i].record, cases[i].result), TypeError);
    assert.deepEqual(actual[i], {category: 'protocol', reason: cases[i].record === null ? 'Invalid test record metadata' : 'negative must be a string'});
  }
});

test('Test262 verdict adapter rejects oversized and malformed requests', binaryOptions, () => {
  for (const [input, reason] of [
    [' '.repeat(1024 * 1024 + 1), 'classification input byte limit exceeded'],
    [JSON.stringify(Array.from({length: 4097}, () => null)), 'classification record limit exceeded'],
    ['{}', 'classification input must be an array'],
    ['[', 'invalid classification JSON'],
  ]) {
    const child = invoke(input);
    assert.equal(child.error, undefined);
    assert.equal(child.status, 2);
    assert.match(child.stderr, new RegExp(reason));
    assert.equal(child.stdout, '');
  }
});
