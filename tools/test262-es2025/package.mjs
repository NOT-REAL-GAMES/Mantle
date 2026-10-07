//! Deterministic offline sources. Every test source occurs once; variant plans
//! reference it. This is preparation data, not a completed/parity report.
import { createHash, randomUUID } from 'node:crypto';
import { createReadStream, createWriteStream, copyFileSync, existsSync, mkdirSync, openSync, closeSync, fsyncSync, readFileSync, readSync, renameSync, rmSync, statSync, writeSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { pipeline } from 'node:stream/promises';
import { fileURLToPath } from 'node:url';
import { createGzip } from 'node:zlib';
import { auditCorpus, defaultCorpus, manifest, repositoryRoot, sha256 } from './corpus.mjs';
import { verifyCachedPackage } from './package-cache.mjs';

export const packageFormat = 'mantle-test262-es2025-sources-v1';
export const defaultOutput = join(repositoryRoot, 'artifacts/test262-es2025/package');
export const validScopes = ['es2025', 'intl402', 'proposal', 'post-edition', 'staging', 'harness', 'all'];
const maximumPackageBytes = 256 * 1024 * 1024;

export function testRecord(entry, source) {
  const bytes = Buffer.from(source, 'utf8');
  if (sha256(bytes) !== entry.sourceSHA256 || bytes.length !== entry.sourceBytes) throw new Error(`Source changed after metadata audit: ${entry.path}`);
  return { kind: 'test', path: entry.path, sourceSHA256: entry.sourceSHA256, source,
    metadata: entry.metadata, variants: entry.plan.variants, harness: entry.plan.harness,
    async: entry.plan.async, canBlock: entry.plan.canBlock, scope: entry.scope };
}
export function parseArguments(args) {
  const options = { output: defaultOutput, scope: 'es2025' }, seen = new Set();
  for (let index = 0; index < args.length; index++) {
    const flag = args[index], value = args[++index];
    if (!['--output', '--scope'].includes(flag) || seen.has(flag) || !value || value.startsWith('--')) throw new Error(`Unknown/duplicate/incomplete option: ${flag}`);
    seen.add(flag); options[flag.slice(2)] = value;
  }
  if (!validScopes.includes(options.scope)) throw new Error('Unknown scope; choose ' + validScopes.join(', '));
  options.output = resolve(options.output);
  return options;
}
function sameFile(a, b) {
  if (!existsSync(a) || statSync(a).size !== statSync(b).size) return false;
  const digest = file => {
    const fd = openSync(file, 'r');
    try {
      const bytes = Buffer.alloc(128 * 1024), hash = createHash('sha256');
      for (;;) { const count = readSync(fd, bytes); if (!count) break; hash.update(bytes.subarray(0, count)); }
      return hash.digest('hex');
    } finally { closeSync(fd); }
  };
  return digest(a) === digest(b);
}

export async function generatePackage({ corpus = defaultCorpus, output = defaultOutput, scope = 'es2025' } = {}) {
  if (!validScopes.includes(scope)) throw new Error('Unknown package scope');
  const directory = resolve(output);
  if (scope === 'es2025' && existsSync(join(directory, 'test262.jsonl.gz'))) {
    return verifyCachedPackage(directory);
  }
  const audit = auditCorpus({ corpus });
  if (audit.errors.length) throw new Error(`Audit has ${audit.errors.length} errors; run audit.mjs for inventory`);
  const selected = audit.cases.filter(entry => scope === 'all' || entry.scope === scope);
  mkdirSync(directory, { recursive: true });
  const nonce = randomUUID(), bodyFile = join(directory, `body.${nonce}.tmp`), temporary = join(directory, `package.${nonce}.tmp`);
  const path = join(directory, 'test262.jsonl'), gzipPath = `${path}.gz`, gzipTemporary = `${temporary}.gz`;
  const hash = createHash('sha256'); let bodyBytes = 0, sourceBytes = 0, duplicateVariantSourceBytes = 0;
  const descriptor = openSync(bodyFile, 'wx');
  const append = record => {
    const bytes = Buffer.from(JSON.stringify(record) + '\n');
    if (bodyBytes + bytes.length > maximumPackageBytes) throw new Error('Source package exceeds 256 MiB preparation limit');
    writeSync(descriptor, bytes); hash.update(bytes); bodyBytes += bytes.length;
  };
  try {
    try {
      for (const entry of selected) {
        const source = readFileSync(join(corpus, entry.path), 'utf8');
        append(testRecord(entry, source)); sourceBytes += entry.sourceBytes;
        duplicateVariantSourceBytes += entry.sourceBytes * entry.plan.variants.length;
      }
      // Include all pinned module/data fixtures, including fixtures for excluded
      // proposals. They are never standalone cases and do not enter counts.
      for (const name of audit.resourcePaths) {
        const bytes = readFileSync(join(corpus, name));
        append({ kind: 'resource', path: name, encoding: 'base64', sourceSHA256: sha256(bytes), bytes: bytes.length, source: bytes.toString('base64') });
      }
      fsyncSync(descriptor);
    } finally { closeSync(descriptor); }
    const header = { format: packageFormat, commit: audit.commit, testTreeSHA256: audit.testTreeSHA256,
      harnessTreeSHA256: audit.harnessTreeSHA256, specificationSHA256: audit.specificationSHA256,
      scope, scopePolicy: audit.policy, scopePolicySHA256: audit.policySHA256, bodySHA256: hash.digest('hex'),
      testSources: selected.length, variants: selected.reduce((sum, entry) => sum + entry.plan.variants.length, 0),
      resources: audit.resourcePaths.length, originalSourceBytes: sourceBytes,
      strictPrefix: '"use strict";\n',
      harnessOrder: 'assert.js, sta.js, doneprintHandle.js iff async, then includes in listed order; no harness for raw',
      sourcePolicy: 'Each original source once; only strict variants prepend strictPrefix. Modules/raw are never rewritten.',
      variantIsolation: 'fresh realm per variant; harness Scripts separate from test Script/Module',
      excludedScopes: Object.fromEntries(Object.entries(audit.byScope).filter(([name]) => scope !== 'all' && name !== scope)),
      harness: audit.harnessPaths.map(name => { const source = readFileSync(join(corpus, name), 'utf8'); return { path: name.slice(8), sourceSHA256: sha256(Buffer.from(source)), source }; }) };
    const out = openSync(temporary, 'wx');
    try { writeSync(out, JSON.stringify(header) + '\n'); } finally { closeSync(out); }
    await pipeline(createReadStream(bodyFile), createWriteStream(temporary, { flags: 'a' }));
    const changed = !sameFile(path, temporary);
    copyFileSync(join(corpus, 'LICENSE'), join(directory, 'LICENSE.test262'));
    if (changed) renameSync(temporary, path); else rmSync(temporary);
    await pipeline(createReadStream(path), createGzip({ level: 9, mtime: 0 }), createWriteStream(gzipTemporary, { flags: 'wx' }));
    renameSync(gzipTemporary, gzipPath);
    if (scope === 'es2025') await verifyCachedPackage(directory);
    const measurement = { path, gzipPath, changed, cacheHit: false, scope, testSources: header.testSources, variants: header.variants,
      bytes: statSync(path).size, gzipBytes: statSync(gzipPath).size, originalSourceBytes: sourceBytes,
      duplicateVariantSourceBytes, avoidedSourceDuplicationBytes: duplicateVariantSourceBytes - sourceBytes,
      bodySHA256: header.bodySHA256, bodyBytes, resources: header.resources,
      runtimeIntegration: 'Verified source package; execution results and native acceptance are separate evidence' };
    return measurement;
  } finally {
    for (const file of [bodyFile, temporary, gzipTemporary]) rmSync(file, { force: true });
  }
}
if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  generatePackage(parseArguments(process.argv.slice(2))).then(result => console.log(JSON.stringify(result, null, 2)))
    .catch(error => { console.error(error.message); process.exitCode = 1; });
}
