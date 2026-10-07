import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, utimesSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { defaultCorpus, enumerateCases, loadHarness, manifest, parseTestRecord, prepareCase, sha256, verifyCorpus } from '../tools/test262/corpus.mjs';
import { defaultOutput, encodePackage, generatePackage, packageFormat, parseArguments, writeIfChanged } from '../tools/test262/package.mjs';

function decode(bytes) {
  const separator = bytes.indexOf(10);
  assert.ok(separator >= 0);
  const header = JSON.parse(bytes.subarray(0, separator).toString('utf8'));
  const body = bytes.subarray(separator + 1);
  assert.equal(sha256(body), header.bodySHA256);
  const lines = body.toString('utf8').split('\n');
  assert.equal(lines.pop(), '');
  const cases = lines.filter(Boolean).map(line => JSON.parse(line));
  assert.equal(cases.length, header.variants);
  return { header, body, cases };
}

test('browser package preserves source, empty negative metadata, strictness and exact body hash', () => {
  const raw = '// copyright\r\n/**\n * @negative\n */\nvar text="東京";\r\n// \u2028 separator\n';
  const record = parseTestRecord(raw);
  const entries = [
    { name:'ch01/unicode.js', strict:false, record },
    { name:'ch01/strict.js', strict:true, record:{ test:'"use strict"; throw new TypeError("x");', negative:'TypeError' } },
    { name:'ch01/positive.js', strict:false, record:{ test:'var result=1;' } },
  ];
  const harness = 'var upstreamHarness=true;\n';
  const pack = encodePackage(entries, harness);
  assert.deepEqual(pack.bytes, encodePackage(entries, harness).bytes);
  const { header, cases, body } = decode(pack.bytes);
  assert.equal(header.format, packageFormat);
  assert.equal(header.commit, manifest.commit);
  assert.equal(header.suiteSHA256, manifest.suiteSHA256);
  assert.equal(header.harness, harness);
  assert.equal(header.unmarkedMode, 'non_strict');
  assert.equal(header.scope, 'primary');
  assert.equal(cases[0].test, record.test);
  assert.equal(cases[0].negative, '');
  assert.equal(Object.hasOwn(cases[2], 'negative'), false);
  assert.equal(cases[1].strict, true);
  assert.notEqual(sha256(body.subarray(0, -1)), header.bodySHA256, 'final LF belongs to the body hash');
  for (const [index, entry] of entries.entries()) {
    const packed = cases[index];
    assert.deepEqual(prepareCase(packed.path, packed, packed.strict, header.harness),
      prepareCase(entry.name, entry.record, entry.strict, harness));
  }
});

test('package encoder rejects ambiguous paths, variants and negative records', () => {
  const entry = { name:'ch01/a.js', strict:false, record:{ test:'' } };
  assert.throws(() => encodePackage([entry, entry], ''), /Duplicate/);
  for (const name of ['../a.js','/a.js','ch01//a.js','ch01\\a.js','ch01/a\n.js']) {
    assert.throws(() => encodePackage([{ ...entry, name }], ''), /Invalid test path/);
  }
  assert.throws(() => encodePackage([{ ...entry, strict:0 }], ''), /Invalid test record/);
  assert.throws(() => encodePackage([{ ...entry, record:{ test:'', negative:null } }], ''), /negative metadata/);
  assert.throws(() => encodePackage([entry], '', { commit:'wrong', suiteSHA256:'wrong' }), /provenance/);
});

test('atomic package writes preserve identical outputs and clean their temporary files', () => {
  const directory = mkdtempSync(join(tmpdir(), 'mantle-test262-package-'));
  try {
    const path = join(directory, 'nested', 'test262.jsonl');
    const before = Buffer.from('old complete file\n');
    assert.equal(writeIfChanged(path, before), true);
    utimesSync(path, 1, 1);
    const timestamp = statSync(path).mtimeMs;
    assert.equal(writeIfChanged(path, before), false);
    assert.equal(statSync(path).mtimeMs, timestamp);
    const after = Buffer.from('new complete file\n');
    assert.equal(writeIfChanged(path, after), true);
    assert.deepEqual(readFileSync(path), after);
    assert.deepEqual(readdirSync(join(directory, 'nested')), ['test262.jsonl']);
  } finally { rmSync(directory, { recursive:true, force:true }); }
});

test('generation rejects an unpinned corpus before writing package or license', () => {
  const directory = mkdtempSync(join(tmpdir(), 'mantle-test262-invalid-'));
  try {
    const corpus = join(directory, 'corpus');
    mkdirSync(join(corpus, 'test/suite/ch01'), { recursive:true });
    writeFileSync(join(corpus, 'test/suite/ch01/a.js'), 'var changed=true;');
    const output = join(directory, 'output');
    assert.throws(() => generatePackage({ corpus, output }), /differs from the pinned manifest/);
    assert.equal(existsSync(output), false);
  } finally { rmSync(directory, { recursive:true, force:true }); }
});

test('package CLI accepts only a single explicit output directory', () => {
  assert.equal(parseArguments([]).output, defaultOutput);
  assert.equal(parseArguments(['--output', '/tmp/mantle-test262']).output, '/tmp/mantle-test262');
  for (const args of [['--output'], ['--corpus','other'], ['--scope','intl402'], ['--output','a','--output','b']]) {
    assert.throws(() => parseArguments(args), /Unknown\/incomplete/);
  }
});

test('full pinned browser package contains all 11552 unchanged primary variants and upstream license',
  { skip:!existsSync(join(defaultCorpus, 'test/suite')) }, () => {
    const directory = mkdtempSync(join(tmpdir(), 'mantle-test262-full-package-'));
    try {
      const first = generatePackage({ output:directory });
      assert.equal(first.variants, 11552);
      const bytes = readFileSync(first.path);
      const { header, cases } = decode(bytes);
      assert.equal(header.harness, loadHarness());
      const service = readFileSync(new URL('../crates/mantle-native/src/test262.rs', import.meta.url), 'utf8');
      assert.equal(header.bodySHA256, service.match(/const BODY_SHA: &str = "([a-f0-9]+)"/)[1]);
      assert.equal(sha256(header.harness), service.match(/const HARNESS_SHA: &str = "([a-f0-9]+)"/)[1]);
      assert.equal(header.variants, manifest.scope.primary.defaultVariants);
      const expected = enumerateCases(verifyCorpus(), defaultCorpus, 'non_strict', 'primary');
      assert.equal(cases.filter(entry => entry.strict).length, 646);
      for (const [index, entry] of expected.entries()) {
        const packed = cases[index];
        assert.equal(packed.path, entry.name);
        assert.equal(packed.strict, entry.strict);
        assert.equal(packed.test, entry.record.test);
        assert.equal(Object.hasOwn(packed, 'negative'), Object.hasOwn(entry.record, 'negative'));
        if (Object.hasOwn(packed, 'negative')) assert.equal(packed.negative, entry.record.negative);
      }
      assert.deepEqual(readFileSync(first.licensePath), readFileSync(join(defaultCorpus, 'LICENSE')));
      assert.equal(sha256(readFileSync(first.licensePath)), manifest.files.LICENSE.sha256);
      const second = generatePackage({ output:directory });
      assert.equal(second.changed, false);
      assert.equal(second.licenseChanged, false);
      assert.deepEqual(readFileSync(second.path), bytes);
      assert.deepEqual(readdirSync(directory).sort(), ['LICENSE.test262','test262.jsonl']);
    } finally { rmSync(directory, { recursive:true, force:true }); }
  });
