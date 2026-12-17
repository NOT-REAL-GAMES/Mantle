import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { existsSync, lstatSync, readFileSync, readdirSync } from 'node:fs';
import { join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

export const repositoryRoot = resolve(fileURLToPath(new URL('../..', import.meta.url)));
export const defaultCorpus = join(repositoryRoot, 'vendor/test262-es2025');
export const manifest = JSON.parse(readFileSync(new URL('./manifest.json', import.meta.url), 'utf8'));
export const scopePolicy = JSON.parse(readFileSync(new URL('./scope.json', import.meta.url), 'utf8'));
export const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
const python = process.env.MANTLE_TEST262_PYTHON ?? 'python3';
const metadataScript = fileURLToPath(new URL('./metadata.py', import.meta.url));
const allowedFlags = new Set(['onlyStrict', 'noStrict', 'module', 'raw', 'async', 'generated', 'CanBlockIsFalse', 'CanBlockIsTrue', 'non-deterministic']);
const allowedErrors = new Set(['Error', 'EvalError', 'RangeError', 'ReferenceError', 'SyntaxError', 'TypeError', 'URIError', 'AggregateError', 'Test262Error']);

export function validRelativePath(name) {
  return typeof name === 'string' && name.length > 0 && !name.startsWith('/') && !/[\\\0\r\n]/.test(name)
    && name.split('/').every(part => part && part !== '.' && part !== '..');
}
export function listFiles(root, directory) {
  const result = [];
  function visit(path) {
    for (const entry of readdirSync(path, { withFileTypes: true })) {
      const full = join(path, entry.name);
      if (entry.isSymbolicLink()) throw new Error(`Unexpected corpus symlink: ${relative(root, full)}`);
      if (entry.isDirectory()) visit(full);
      else if (entry.isFile()) result.push(relative(root, full).split('\\').join('/'));
      else throw new Error(`Unexpected corpus file type: ${full}`);
    }
  }
  if (lstatSync(join(root, directory)).isSymbolicLink()) throw new Error(`Unexpected corpus root symlink: ${directory}`);
  visit(join(root, directory));
  return result.sort();
}
function fileDigest(root, name) {
  const file = join(root, name), stat = lstatSync(file);
  if (!stat.isFile() || stat.isSymbolicLink() || stat.size > 16 * 1024 * 1024) throw new Error(`Invalid/big corpus file: ${name}`);
  const data = readFileSync(file);
  return { bytes: data.length, sha256: sha256(data) };
}
export function verifyCorpus(root = defaultCorpus) {
  for (const [name, expected] of Object.entries(manifest.files)) {
    const actual = fileDigest(root, name);
    if (actual.bytes !== expected.bytes || actual.sha256 !== expected.sha256) throw new Error(`Pinned corpus checksum mismatch: ${name}`);
  }
  const result = {};
  for (const directory of ['test', 'harness']) {
    const files = listFiles(root, directory), hash = createHash('sha256');
    let bytes = 0;
    for (const name of files) {
      const digest = fileDigest(root, name); bytes += digest.bytes;
      hash.update(`${name}\0${digest.sha256}\n`);
    }
    if (files.length !== manifest[directory].files || bytes !== manifest[directory].bytes || hash.digest('hex') !== manifest[directory].sha256) {
      throw new Error(`Pinned ${directory} tree differs; restore the exact checkout`);
    }
    result[directory] = files;
  }
  return result;
}
export function parseMetadata(source, path = '<synthetic>', corpus = defaultCorpus) {
  const output = execFileSync(python, [metadataScript, corpus, '--stdin'], {
    input: JSON.stringify({ source, path }), encoding: 'utf8', timeout: 30_000, maxBuffer: 4 * 1024 * 1024,
  });
  return JSON.parse(output);
}
export function loadMetadata(corpus = defaultCorpus) {
  const output = execFileSync(python, [metadataScript, corpus], { encoding: 'utf8', timeout: 120_000, maxBuffer: 128 * 1024 * 1024 });
  return output.trimEnd().split('\n').filter(Boolean).map(line => JSON.parse(line)).sort((a, b) => a.path < b.path ? -1 : a.path > b.path ? 1 : 0);
}
export function featureCatalog(source) {
  const catalog = new Map();
  let section;
  for (const line of source.split(/\r?\n/)) {
    if (line.startsWith('## Proposed language')) section = 'proposal';
    if (line.startsWith('## Standard language')) section = 'standard';
    if (line.startsWith('## Test-Harness')) section = 'host';
    const feature = line.split('#')[0].trim();
    if (!feature) continue;
    if (!section || catalog.has(feature)) throw new Error(`Invalid/duplicate feature catalog entry: ${feature}`);
    const override = scopePolicy.featureOverrides[feature];
    const intl = feature.startsWith('Intl') || feature === 'intl-normative-optional' || feature === 'canonical-tz';
    catalog.set(feature, { upstreamSection: section, scope: override?.scope ?? (intl ? 'intl402' : section === 'proposal' ? 'proposal' : 'es2025'),
      reason: override?.reason ?? (intl ? 'ECMA-402 scope' : section === 'proposal' ? 'Proposal not published in frozen edition 16' : section === 'host' ? 'Host capability required for included language tests' : 'Published language feature retained in frozen edition 16') });
  }
  return catalog;
}
export function verifySpecification(file = join(repositoryRoot, manifest.specification.artifact)) {
  const bytes = readFileSync(file);
  if (bytes.length !== manifest.specification.bytes || sha256(bytes) !== manifest.specification.sha256) throw new Error('Frozen ES2025 specification checksum mismatch');
  const source = bytes.toString('utf8');
  const anchors = new Set([...source.matchAll(/\bid="([^"]+)"/g)].map(match => match[1]));
  for (const [feature, anchor] of Object.entries(scopePolicy.includedEditionAnchors)) {
    if (!anchors.has(anchor)) throw new Error(`Missing included ES2025 anchor: ${feature} / ${anchor}`);
  }
  for (const [feature, anchor] of Object.entries(scopePolicy.proposalAbsentAnchors)) {
    if (anchors.has(anchor)) throw new Error(`Proposal requires scope re-audit: ${feature} / ${anchor}`);
  }
  for (const [path, anchor] of Object.entries(scopePolicy.postEditionAbsentAnchors ?? {})) {
    if (anchors.has(anchor)) throw new Error(`Post-edition path requires scope re-audit: ${path}`);
  }
  for (const [feature, policy] of Object.entries(scopePolicy.featureOverrides)) {
    if ((policy.anchor && !anchors.has(policy.anchor)) || (policy.absentAnchor && anchors.has(policy.absentAnchor))
        || (policy.requiredText && !source.replace(/<[^>]*>/g, ' ').replace(/\s+/g, ' ').includes(policy.requiredText))) {
      throw new Error(`Frozen specification does not support feature override: ${feature}`);
    }
  }
  return { anchors, sha256: manifest.specification.sha256 };
}
export function executionPlan(metadata) {
  const list = key => {
    const value = metadata[key] ?? [];
    if (!Array.isArray(value) || value.some(v => typeof v !== 'string' || !v)) throw new Error(`Invalid ${key} metadata`);
    return value;
  };
  const flags = list('flags'), includes = list('includes'); list('features');
  if (flags.some(flag => !allowedFlags.has(flag)) || new Set(flags).size !== flags.length) throw new Error('Unknown/duplicate test flag');
  const strictness = ['onlyStrict', 'noStrict'].filter(flag => flags.includes(flag));
  if (strictness.length > 1 || (strictness.length && (flags.includes('module') || flags.includes('raw')))) throw new Error('Conflicting interpretation flags');
  if (flags.includes('CanBlockIsFalse') && flags.includes('CanBlockIsTrue')) throw new Error('Conflicting CanBlock flags');
  if (flags.includes('raw') && includes.length) throw new Error('Raw tests cannot request harness injection');
  if (includes.some(name => !validRelativePath(name) || !name.endsWith('.js'))) throw new Error('Invalid harness include path');
  if (metadata.negative !== undefined) {
    const negative = metadata.negative;
    if (!negative || typeof negative !== 'object' || Array.isArray(negative)
        || !['parse', 'resolution', 'runtime'].includes(negative.phase) || !allowedErrors.has(negative.type)
        || Object.keys(negative).some(key => !['phase', 'type'].includes(key))) throw new Error('Invalid negative metadata');
    if (negative.phase === 'resolution' && !flags.includes('module')) throw new Error('Resolution negative requires module mode');
  }
  const variants = flags.includes('module') ? ['module'] : flags.includes('raw') ? ['raw']
    : flags.includes('onlyStrict') ? ['strict'] : flags.includes('noStrict') ? ['sloppy'] : ['sloppy', 'strict'];
  const async = flags.includes('async');
  const harness = flags.includes('raw') ? [] : ['assert.js', 'sta.js', ...(async ? ['doneprintHandle.js'] : []), ...includes];
  return { variants, harness, async, canBlock: flags.includes('CanBlockIsTrue') ? true : flags.includes('CanBlockIsFalse') ? false : null,
    strictPrefix: '"use strict";\n', sourcePolicy: 'original-file-bytes; prepend strictPrefix only for strict variant',
    completion: async ? 'await Test262:AsyncTestComplete; failure marker/uncaught error/timeout is not a pass' : 'synchronous completion and exact negative phase/type' };
}
export function classifyScope(path, metadata, catalog) {
  const features = metadata.features ?? [];
  const decisions = features.map(feature => {
    const decision = catalog.get(feature);
    if (!decision) throw new Error(`Unknown feature ${feature}: ${path}`);
    return { feature, ...decision };
  });
  let scope, reason;
  for (const [prefix, category] of Object.entries(scopePolicy.separateDirectories)) {
    if (path.startsWith(prefix)) { scope = category; reason = `separate directory ${prefix}`; break; }
  }
  if (!scope && !scopePolicy.primaryDirectories.some(prefix => path.startsWith(prefix))) throw new Error(`Unaudited test directory: ${path}`);
  const outside = decisions.filter(decision => decision.scope !== 'es2025');
  const pathRule = Object.entries(scopePolicy.pathExclusions).find(([prefix]) => path.startsWith(prefix));
  if (!scope && pathRule) { scope = pathRule[1]; reason = `out-of-edition API path ${pathRule[0]}`; }
  if (!scope && outside.length) { scope = outside[0].scope; reason = `out-of-edition features: ${outside.map(d => d.feature).join(', ')}`; }
  return { scope: scope ?? 'es2025', reason: reason ?? 'frozen edition 16 language/built-in/web Annex B scope', featureDecisions: decisions };
}

export function enumerateCases(audit, scope = 'es2025') {
  if (audit.errors.length) throw new Error('Cannot enumerate a corpus with audit errors');
  return audit.cases.filter(entry => scope === 'all' || entry.scope === scope)
    .flatMap(entry => entry.plan.variants.map(variant => ({ entry, variant, id: `${entry.path}#${variant}` })));
}
// What a test may import, unchanged: the `_FIXTURE` files beside it, plus any
// sibling test file that it or one of those files names as './<file>'. All
// of them are in the pinned test tree that verifyCorpus checks; none is a
// case of its own here. Delivering a file grants no behavior: the driver
// still resolves, loads, links and evaluates every import itself.
const directoryCache = new Map();
function directoryFiles(corpus, directory) {
  const key = `${corpus}\0${directory}`;
  if (!directoryCache.has(key)) {
    const names = readdirSync(join(corpus, directory), { withFileTypes: true })
      .filter(item => item.isFile()).map(item => item.name).sort();
    directoryCache.set(key, { names: new Set(names), sources: new Map(), fixtures: names.filter(name => name.includes('_FIXTURE')) });
  }
  return directoryCache.get(key);
}
function importableResources(corpus, path, source) {
  const directory = path.slice(0, path.lastIndexOf('/')), own = path.slice(directory.length + 1);
  const files = directoryFiles(corpus, directory);
  const read = name => {
    if (!files.sources.has(name)) {
      files.sources.set(name, new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(readFileSync(join(corpus, directory, name))));
    }
    return files.sources.get(name);
  };
  const included = new Set(files.fixtures), pending = [source, ...files.fixtures.map(read)];
  while (pending.length) {
    for (const match of pending.pop().matchAll(/['"]\.\/([^'"\/\\]+)['"]/g)) {
      const name = match[1];
      if (name !== own && files.names.has(name) && !included.has(name)) { included.add(name); pending.push(read(name)); }
    }
  }
  return [...included].sort().map(name => ({ url: `test262://${manifest.commit}/${directory}/${name}`, source: read(name) }));
}
export function prepareCase(entry, variant, corpus = defaultCorpus) {
  if (!entry.plan.variants.includes(variant)) throw new Error('Variant is not part of the audited test plan');
  if (!validRelativePath(entry.path) || !entry.path.startsWith('test/')) throw new Error('Invalid audited test path');
  const bytes = readFileSync(join(corpus, entry.path));
  if (bytes.length !== entry.sourceBytes || sha256(bytes) !== entry.sourceSHA256) throw new Error('Source changed after audit');
  const source = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes);
  const resources = importableResources(corpus, entry.path, source);
  return { url: `test262://${manifest.commit}/${entry.path}`, source, variant,
    resources,
    harness: entry.plan.harness.map(name => {
      if (!validRelativePath(name)) throw new Error('Invalid harness path');
      return { url: `test262://${manifest.commit}/harness/${name}`, source: readFileSync(join(corpus, 'harness', name), 'utf8') };
    }), metadata: entry.metadata };
}

export function auditCorpus({ corpus = defaultCorpus, specification } = {}) {
  const files = verifyCorpus(corpus), spec = verifySpecification(specification), catalog = featureCatalog(readFileSync(join(corpus, 'features.txt'), 'utf8'));
  const records = loadMetadata(corpus), cases = [], errors = [], byScope = {}, byFeature = {}, missingSpecAnchors = [];
  const harness = new Set(files.harness.map(name => name.slice('harness/'.length)));
  const testPaths = new Set(files.test);
  for (const record of records) {
    const { path, metadata, diagnostics } = record;
    try {
      if (!testPaths.has(path)) throw new Error('Parser returned unknown source path');
      // License formatting warnings are evidence, not interpretation changes.
      const invalid = diagnostics.filter(message => !message.startsWith('No license found in:'));
      if (invalid.length) throw new Error(invalid.join('; '));
      const plan = executionPlan(metadata), scope = classifyScope(path, metadata, catalog);
      for (const include of plan.harness) if (!harness.has(include)) throw new Error(`Missing harness include ${include}`);
      const entry = { ...record, ...scope, plan };
      cases.push(entry);
      const count = byScope[scope.scope] ??= { files: 0, variants: 0, sourceBytes: 0, asyncVariants: 0, moduleVariants: 0, rawVariants: 0 };
      count.files++; count.variants += plan.variants.length; count.sourceBytes += record.sourceBytes;
      if (plan.async) count.asyncVariants += plan.variants.length;
      if (plan.variants.includes('module')) count.moduleVariants++;
      if (plan.variants.includes('raw')) count.rawVariants++;
      for (const feature of metadata.features ?? []) {
        const count = byFeature[feature] ??= { files: 0, variants: 0, ...catalog.get(feature) };
        count.files++; count.variants += plan.variants.length;
      }
      if (typeof metadata.esid === 'string' && !spec.anchors.has(metadata.esid)) missingSpecAnchors.push({ path, esid: metadata.esid, scope: scope.scope });
    } catch (error) { errors.push({ path, error: error.message }); }
  }
  const recordPaths = new Set(records.map(record => record.path));
  const resources = files.test.filter(name => !recordPaths.has(name));
  return { format: 'mantle-test262-es2025-audit-v1', commit: manifest.commit, testTreeSHA256: manifest.test.sha256,
    harnessTreeSHA256: manifest.harness.sha256, specificationSHA256: spec.sha256, policy: scopePolicy.version,
    policySHA256: sha256(readFileSync(new URL('./scope.json', import.meta.url))),
    metadataParser: manifest.files['tools/packaging/parseTestRecord.py'].sha256,
    files: files.test.length, testFiles: records.length, resources: resources.length,
    byScope, byFeature, errors, missingSpecAnchors,
    upstreamExcludelist: readFileSync(join(corpus, 'excludelist.xml'), 'utf8'),
    cases, resourcePaths: resources, harnessPaths: files.harness };
}
