// Legacy parsing portions: Copyright 2011 by Google, Inc.
// Distributed under the BSD terms retained in LICENSE.test262.
// Legacy metadata/source handling follows the pinned parseTestRecord.py and
// test262.py. The upstream license is retained alongside the manifest.
import { createHash } from 'node:crypto';
import { readFileSync, readdirSync, lstatSync } from 'node:fs';
import { join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

export const repositoryRoot = resolve(fileURLToPath(new URL('../..', import.meta.url)));
export const defaultCorpus = join(repositoryRoot, 'vendor/test262-es5');
export const manifest = JSON.parse(readFileSync(new URL('./manifest.json', import.meta.url), 'utf8'));
export const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
const headerPattern = /^(?:(?:\s*\/\/[^\n]*)?\s*\n)*/;
const recordPattern = /^((?:(?:\s*\/\/[^\n]*)?\s*\n)*)(?:\/\*\*?([\s\S]*?)\*\/\s*\n)?([\s\S]*)$/;
const stripStars = text => text.replace(/\s*\n\s*\*\s?/g, '\n').trim();
export const stripHeader = source => source.slice(source.match(headerPattern)[0].length);

export function parseTestRecord(source, name = '<test>') {
  const match = recordPattern.exec(source);
  if (!match) throw new Error(`Unrecognized legacy metadata: ${name}`);
  const record = { header: match[1].trim(), test: match[3] };
  if (match[2]) {
    const properties = match[2].split(/\s*\n\s*\*\s*@/);
    record.commentary = stripStars(properties.shift());
    for (const property of properties) {
      const nameMatch = /^\w+/.exec(property);
      if (!nameMatch) throw new Error(`Malformed metadata in ${name}`);
      const key = nameMatch[0];
      if (Object.hasOwn(record, key)) throw new Error(`Duplicate ${key} in ${name}`);
      record[key] = stripStars(property.slice(key.length));
    }
  }
  if (Object.hasOwn(record, 'onlyStrict') && Object.hasOwn(record, 'noStrict')) {
    throw new Error(`Conflicting strictness metadata in ${name}`);
  }
  return record;
}

export function listSuiteFiles(root) {
  const files = [];
  function visit(directory) {
    for (const entry of readdirSync(directory, { withFileTypes: true }).sort((a,b) => a.name < b.name ? -1 : a.name > b.name ? 1 : 0)) {
      if (entry.name.startsWith('.') || entry.name === 'CVS') continue;
      const full = join(directory, entry.name);
      if (entry.isSymbolicLink()) throw new Error(`Unexpected corpus symlink: ${relative(root, full)}`);
      if (entry.isDirectory()) visit(full);
      else if (entry.isFile() && entry.name.endsWith('.js')) files.push(full);
    }
  }
  visit(join(root, 'test/suite'));
  return files.sort();
}

export function verifyCorpus(root = defaultCorpus) {
  const files = listSuiteFiles(root);
  const entries = files.map(path => `${relative(root, path).split('\\').join('/')}\0${sha256(readFileSync(path))}\n`).join('');
  if (files.length !== manifest.suiteFiles || sha256(entries) !== manifest.suiteSHA256) {
    throw new Error('Test262 corpus differs from the pinned manifest; restore the exact checkout before running');
  }
  for (const [name, expected] of Object.entries(manifest.files)) {
    const path = join(root, name);
    if (!lstatSync(path).isFile()) throw new Error(`Unexpected corpus resource: ${name}`);
    const bytes = readFileSync(path);
    if (bytes.length !== expected.bytes || sha256(bytes) !== expected.sha256) throw new Error(`Pinned resource changed: ${name}`);
  }
  return files;
}

export function variants(record, mode = 'non_strict') {
  if (!['non_strict', 'strict', 'both'].includes(mode)) throw new Error(`Invalid unmarked mode: ${mode}`);
  if (Object.hasOwn(record, 'onlyStrict')) return [true];
  if (Object.hasOwn(record, 'noStrict')) return [false];
  return mode === 'both' ? [true, false] : [mode === 'strict'];
}

export function loadHarness(root = defaultCorpus) {
  return manifest.harness.map(name => stripHeader(readFileSync(join(root, 'test/harness', name), 'utf8')).replace(/\r\n/g, '\n') + '\n').join('');
}

export function prepareCase(relativePath, record, strict, harness) {
  const prefix = strict ? '"use strict";\nvar strict_mode = true;\n' : 'var strict_mode = false; \n';
  const harnessSource = prefix + harness;
  return {
    url: `test262://${manifest.commit}/${relativePath}`,
    source: harnessSource + record.test + '\n',
    harnessSource,
    strict,
    testStartLine: harnessSource.split('\n').length,
  };
}

export function enumerateCases(files, root, mode = 'non_strict', scope = 'primary') {
  if (!['primary','bestPractice','intl402'].includes(scope)) throw new Error(`Invalid suite scope: ${scope}`);
  const cases = [];
  for (const path of files) {
    const name = relative(join(root, 'test/suite'), path).split('\\').join('/');
    const directory = name.split('/')[0];
    if (scope === 'primary' ? !manifest.scope.primary.directories.includes(directory) : directory !== scope) continue;
    if (manifest.upstreamExcludedIds.includes(name.split('/').at(-1).slice(0, -3))) continue;
    const record = parseTestRecord(readFileSync(path, 'utf8'), name);
    for (const strict of variants(record, mode)) cases.push({ name, strict, record });
  }
  return cases;
}
