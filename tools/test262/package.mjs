// Offline source package for the live Mantle fixture. No results are bundled.
import { randomUUID } from 'node:crypto';
import { closeSync, existsSync, fsyncSync, mkdirSync, openSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { defaultCorpus, enumerateCases, loadHarness, manifest, repositoryRoot, sha256, verifyCorpus } from './corpus.mjs';

export const packageFormat = 'mantle-test262-es5-v1';
export const defaultOutput = join(repositoryRoot, 'artifacts/test262-es5/browser-pack');

// Pure encoding is exported for synthetic tests. Production generation below
// obtains entries only after verifyCorpus and fixes primary/non_strict policy.
export function encodePackage(entries, harness, provenance = manifest) {
  if (!Array.isArray(entries) || typeof harness !== 'string') throw new Error('Expected cases and harness text');
  if (!/^[a-f0-9]{40}$/.test(provenance.commit) || !/^[a-f0-9]{64}$/.test(provenance.suiteSHA256)) {
    throw new Error('Invalid corpus provenance');
  }
  const seen = new Set();
  const lines = entries.map(({ name, strict, record }) => {
    if (typeof name !== 'string' || !name.endsWith('.js') || name.startsWith('/') || /[\\\0\r\n]/.test(name)
        || name.split('/').some(part => !part || part === '.' || part === '..')) throw new Error('Invalid test path');
    if (typeof strict !== 'boolean' || typeof record?.test !== 'string') throw new Error(`Invalid test record: ${name}`);
    const id = `${name}#${strict ? 'strict' : 'non_strict'}`;
    if (seen.has(id)) throw new Error(`Duplicate test variant: ${id}`);
    seen.add(id);
    const packed = { path: name, strict };
    if (Object.hasOwn(record, 'negative')) {
      if (typeof record.negative !== 'string') throw new Error(`Invalid negative metadata: ${name}`);
      packed.negative = record.negative;
    }
    packed.test = record.test;
    return JSON.stringify(packed) + '\n';
  });
  const body = Buffer.from(lines.join(''), 'utf8');
  const header = {
    format: packageFormat,
    commit: provenance.commit,
    suiteSHA256: provenance.suiteSHA256,
    bodySHA256: sha256(body),
    variants: entries.length,
    harness,
    unmarkedMode: 'non_strict',
    scope: 'primary',
  };
  const bytes = Buffer.concat([Buffer.from(JSON.stringify(header) + '\n', 'utf8'), body]);
  return { header, bytes };
}

// Keep either the old complete file or the new complete file visible. A random
// same-directory temporary name also allows concurrent build-script invocations.
export function writeIfChanged(path, bytes) {
  if (existsSync(path) && readFileSync(path).equals(bytes)) return false;
  mkdirSync(dirname(path), { recursive: true });
  const temporary = `${path}.${randomUUID()}.tmp`;
  let descriptor;
  try {
    descriptor = openSync(temporary, 'wx', 0o644);
    writeFileSync(descriptor, bytes);
    fsyncSync(descriptor);
    closeSync(descriptor);
    descriptor = undefined;
    renameSync(temporary, path);
  } finally {
    if (descriptor !== undefined) closeSync(descriptor);
    rmSync(temporary, { force: true });
  }
  return true;
}

export function generatePackage({ corpus = defaultCorpus, output = defaultOutput } = {}) {
  // All upstream tests, harness resources and LICENSE must match the manifest.
  // Verification happens before any output is written, including directories.
  const files = verifyCorpus(corpus);
  const entries = enumerateCases(files, corpus, 'non_strict', 'primary');
  if (entries.length !== manifest.scope.primary.defaultVariants) throw new Error('Pinned primary variant count changed');
  const { header, bytes } = encodePackage(entries, loadHarness(corpus));
  const license = readFileSync(join(corpus, 'LICENSE'));
  const directory = resolve(output);
  const path = join(directory, 'test262.jsonl');
  const licensePath = join(directory, 'LICENSE.test262');
  // Publish the license before the package that requires it.
  const licenseChanged = writeIfChanged(licensePath, license);
  const changed = writeIfChanged(path, bytes);
  return {
    path, licensePath, changed, licenseChanged, bytes: bytes.length,
    variants: header.variants, commit: header.commit,
    suiteSHA256: header.suiteSHA256, bodySHA256: header.bodySHA256,
  };
}

export function parseArguments(args) {
  let output = defaultOutput;
  let supplied = false;
  for (let index = 0; index < args.length; index++) {
    if (args[index] !== '--output' || supplied || !args[index + 1] || args[index + 1].startsWith('--')) {
      throw new Error(`Unknown/incomplete option: ${args[index]}`);
    }
    output = args[++index];
    supplied = true;
  }
  return { output: resolve(output) };
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    console.log(JSON.stringify(generatePackage(parseArguments(process.argv.slice(2))), null, 2));
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
