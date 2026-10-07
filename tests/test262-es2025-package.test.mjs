import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { auditCorpus, classifyScope, defaultCorpus, enumerateCases, executionPlan, featureCatalog, manifest,
  parseMetadata, prepareCase, repositoryRoot, sha256, validRelativePath, verifyCorpus, verifySpecification } from '../tools/test262-es2025/corpus.mjs';
import { parseArguments, testRecord } from '../tools/test262-es2025/package.mjs';

test('ES2025 execution variants preserve strict, module and raw interpretation', () => {
  assert.deepEqual(executionPlan({}).variants, ['sloppy', 'strict']);
  assert.deepEqual(executionPlan({ flags: ['onlyStrict'] }).variants, ['strict']);
  assert.deepEqual(executionPlan({ flags: ['noStrict'] }).variants, ['sloppy']);
  assert.deepEqual(executionPlan({ flags: ['module'] }).variants, ['module']);
  assert.deepEqual(executionPlan({ flags: ['raw'] }).variants, ['raw']);
  const rawModule = executionPlan({ flags: ['module', 'raw'], negative: { phase: 'resolution', type: 'SyntaxError' } });
  assert.deepEqual(rawModule.variants, ['module']);
  assert.deepEqual(rawModule.harness, []);
  assert.equal(executionPlan({}).strictPrefix, '"use strict";\n');
});

test('ES2025 harness order, async and host requirements are explicit', () => {
  const plan = executionPlan({ flags: ['async', 'CanBlockIsFalse'], includes: ['compareArray.js', 'propertyHelper.js', 'compareArray.js'] });
  assert.deepEqual(plan.harness, ['assert.js', 'sta.js', 'doneprintHandle.js', 'compareArray.js', 'propertyHelper.js', 'compareArray.js']);
  assert.equal(plan.async, true); assert.equal(plan.canBlock, false);
  assert.deepEqual(executionPlan({ flags: ['raw', 'async'] }).harness, []);
  assert.equal(executionPlan({ flags: ['raw', 'async'] }).async, true);
});

test('ES2025 malformed metadata never silently removes cases', () => {
  for (const metadata of [{ flags: ['unknown'] }, { flags: ['raw', 'onlyStrict'] }, { flags: ['noStrict', 'onlyStrict'] },
    { flags: ['CanBlockIsFalse', 'CanBlockIsTrue'] }, { flags: ['async', 'async'] }, { includes: ['../outside.js'] },
    { flags: ['raw'], includes: ['assert.js'] }, { negative: { phase: 'parse', type: 'AnyError' } },
    { negative: { phase: 'resolution', type: 'SyntaxError' } }, { features: 'BigInt' }]) {
    assert.throws(() => executionPlan(metadata));
  }
  for (const name of ['/test/a.js', '../a.js', 'test//a.js', 'test/./a.js', 'test\\a.js', 'test/a\0.js']) assert.equal(validRelativePath(name), false);
});

test('ES2025 scope follows frozen edition policy rather than engine capability', () => {
  const catalog = featureCatalog('## Proposed language features\nregexp-duplicate-named-groups\nTemporal\n## Standard language features\nBigInt\nError.isError\nIntl.DurationFormat\n## Test-Harness Features\nIsHTMLDDA\n');
  assert.equal(classifyScope('test/built-ins/BigInt/x.js', { features: ['BigInt'] }, catalog).scope, 'es2025');
  assert.equal(classifyScope('test/annexB/a.js', { features: ['IsHTMLDDA'] }, catalog).scope, 'es2025');
  assert.equal(classifyScope('test/built-ins/RegExp/x.js', { features: ['regexp-duplicate-named-groups'] }, catalog).scope, 'es2025');
  assert.equal(classifyScope('test/built-ins/Temporal/x.js', { features: ['Temporal'] }, catalog).scope, 'proposal');
  assert.equal(classifyScope('test/built-ins/Error/isError/x.js', { features: ['Error.isError'] }, catalog).scope, 'post-edition');
  assert.equal(classifyScope('test/intl402/x.js', {}, catalog).scope, 'intl402');
  assert.equal(classifyScope('test/staging/intl402/x.js', {}, catalog).scope, 'intl402');
  assert.equal(classifyScope('test/staging/sm/x.js', {}, catalog).scope, 'staging');
  assert.equal(classifyScope('test/harness/x.js', {}, catalog).scope, 'harness');
  assert.throws(() => classifyScope('test/language/x.js', { features: ['NotAudited'] }, catalog), /Unknown feature/);
  assert.throws(() => classifyScope('test/new-directory/x.js', {}, catalog), /Unaudited/);
});

const corpusAvailable = existsSync(join(defaultCorpus, 'test'));
test('ES2025 metadata uses the hash-pinned upstream Python parser', { skip: !corpusAvailable }, () => {
  const source = '// Copyright (C) 2025 Example. All rights reserved.\n// This code is governed by the BSD license found in the LICENSE file.\n/*---\nflags: [onlyStrict, async]\nfeatures: [Promise]\nincludes:\n  - propertyHelper.js\nnegative:\n  phase: runtime\n  type: TypeError\n---*/\nthrow new TypeError();\n';
  const parsed = parseMetadata(source);
  assert.deepEqual(parsed.diagnostics, []);
  assert.deepEqual(parsed.metadata.flags, ['onlyStrict', 'async']);
  assert.deepEqual(parsed.metadata.includes, ['propertyHelper.js']);
  assert.deepEqual(parsed.metadata.negative, { phase: 'runtime', type: 'TypeError' });
  assert.equal('test' in parsed.metadata, false);
});

test('ES2025 package stores original source once and prepares separate ordered harness Scripts', () => {
  const directory = mkdtempSync(join(tmpdir(), 'mantle-test262-modern-'));
  try {
    mkdirSync(join(directory, 'test/language'), { recursive: true });
    mkdirSync(join(directory, 'harness'));
    const source = '\ufeff// untouched\r\n/*---\nflags: [raw]\n---*/\r\n"use strict";\r\n', path = 'test/language/raw.js';
    writeFileSync(join(directory, path), source);
    const metadata = { flags: ['raw'] };
    const entry = { path, metadata, plan: executionPlan(metadata), sourceBytes: Buffer.byteLength(source), sourceSHA256: sha256(source), scope: 'es2025' };
    const packed = testRecord(entry, source), request = prepareCase(entry, 'raw', directory);
    assert.equal(packed.source, source); assert.deepEqual(packed.variants, ['raw']);
    assert.equal(request.source, source); assert.deepEqual(request.harness, []);
    assert.throws(() => testRecord(entry, source + '\n'), /Source changed/);
    entry.metadata = { includes: ['compareArray.js', 'compareArray.js'] }; entry.plan = executionPlan(entry.metadata);
    for (const name of ['assert.js', 'sta.js', 'compareArray.js']) writeFileSync(join(directory, 'harness', name), name);
    const strict = prepareCase(entry, 'strict', directory);
    assert.equal(strict.source, source); // Runner inserts the prefix, not the package.
    assert.deepEqual(strict.harness.map(item => item.source), ['assert.js', 'sta.js', 'compareArray.js', 'compareArray.js']);
    assert.deepEqual(enumerateCases({ errors: [], cases: [entry] }).map(item => item.id), [`${path}#sloppy`, `${path}#strict`]);
  } finally { rmSync(directory, { recursive: true, force: true }); }
});

test('ES2025 package CLI rejects ambiguous or partial scope options', () => {
  assert.equal(parseArguments([]).scope, 'es2025');
  assert.equal(parseArguments(['--scope', 'all']).scope, 'all');
  for (const args of [['--scope'], ['--scope', 'engine-supported'], ['--scope', 'es2025', '--scope', 'all'], ['--unknown', 'x']]) assert.throws(() => parseArguments(args));
});

test('ES2025 frozen specification and full pin enumerate all scope inventories', {
  skip: !corpusAvailable || !existsSync(join(repositoryRoot, manifest.specification.artifact)), timeout: 120_000,
}, () => {
  const audit = auditCorpus();
  assert.deepEqual(audit.errors, []);
  assert.equal(audit.files, 50853);
  assert.equal(audit.testFiles + audit.resources, audit.files);
  assert.equal(audit.cases.length, audit.testFiles);
  assert.equal(audit.byScope.es2025.files, 42126);
  assert.equal(audit.byScope.es2025.variants, 80410);
  assert.equal(audit.byScope.es2025.moduleVariants, 675);
  assert.equal(audit.byScope.proposal.files, 5207);
  assert.equal(audit.byScope['post-edition'].files, 19);
  assert.equal(audit.byScope.intl402.files, 1584);
  assert.equal(audit.byScope.staging.files, 1559);
  assert.equal(audit.byScope.harness.files, 116);
  assert.equal(audit.cases.some(entry => entry.path.includes('_FIXTURE')), false);
  assert.ok(audit.resourcePaths.some(path => path.endsWith('.json')));
  const plans = enumerateCases(audit);
  assert.equal(plans.length, 80410);
  assert.equal(new Set(plans.map(entry => entry.id)).size, plans.length);
  const rawModule = audit.cases.find(entry => entry.path === 'test/language/comments/hashbang/module.js');
  assert.deepEqual(rawModule.plan.variants, ['module']); assert.deepEqual(rawModule.plan.harness, []);
});
