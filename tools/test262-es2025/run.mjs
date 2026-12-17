import { spawnSync } from 'node:child_process';
import { closeSync, constants, fstatSync, lstatSync, mkdirSync, openSync, readFileSync, readSync, writeFileSync, writeSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { auditCorpus, defaultCorpus, enumerateCases, manifest, prepareCase, repositoryRoot, sha256, validRelativePath } from './corpus.mjs';

const maximumPathsFileBytes = 1024 * 1024;
const maximumSelectionPaths = 4096;
// The VM limits every case of a run gets, and the parent wall deadline that
// leaves room for them: a conformance job may be active for 40 seconds.
const profileTimeouts = { conformance: 60000, production: 6000 };

export function parseArguments(args) {
  const result = { corpus: defaultCorpus, driver: join(repositoryRoot, 'target/release/examples/test262_modern'),
    output: join(repositoryRoot, 'artifacts/test262-es2025/mantle'), profile: 'conformance', scope: 'es2025', offset: 0 };
  const keys = { '--corpus': 'corpus', '--driver': 'driver', '--output': 'output', '--timeout-ms': 'timeout',
    '--limit': 'limit', '--offset': 'offset', '--filter': 'filter', '--feature': 'feature', '--specification': 'specification',
    '--paths-file': 'pathsFile', '--profile': 'profile' };
  const seen = new Set();
  for (let i = 0; i < args.length; i++) {
    const key = keys[args[i]];
    if (!key || !args[i + 1] || args[i + 1].startsWith('--')) throw new Error(`Unknown/incomplete option: ${args[i]}`);
    if (seen.has(key)) throw new Error(`Duplicate option: ${args[i]}`);
    seen.add(key);
    result[key] = args[++i];
  }
  for (const key of ['timeout', 'limit', 'offset']) if (result[key] !== undefined) {
    result[key] = Number(result[key]);
    if (!Number.isSafeInteger(result[key]) || result[key] < (key === 'offset' ? 0 : 1)) throw new Error(`Invalid ${key}`);
  }
  if (!Object.hasOwn(profileTimeouts, result.profile)) throw new Error('Profile must be conformance or production');
  result.timeout ??= profileTimeouts[result.profile];
  if (result.timeout > 60000) throw new Error('Deadline must not exceed 60000 ms');
  return result;
}

function validateSelectionPaths(paths) {
  if (!Array.isArray(paths) || paths.length === 0 || paths.length > maximumSelectionPaths) {
    throw new Error(`Paths selection must be an array of 1–${maximumSelectionPaths} paths`);
  }
  const seen = new Set();
  for (const path of paths) {
    if (!validRelativePath(path) || !path.startsWith('test/') || !path.endsWith('.js')) {
      throw new Error(`Invalid selection path: ${JSON.stringify(path)}`);
    }
    if (seen.has(path)) throw new Error(`Duplicate selection path: ${path}`);
    seen.add(path);
  }
  return seen;
}

export function readSelectionPaths(file) {
  const before = lstatSync(file);
  if (!before.isFile() || before.isSymbolicLink() || before.size > maximumPathsFileBytes) {
    throw new Error('Paths file must be a regular nonsymlink file of at most 1 MiB');
  }
  const descriptor = openSync(file, constants.O_RDONLY | (constants.O_NOFOLLOW ?? 0) | (constants.O_NONBLOCK ?? 0));
  let bytes;
  try {
    const after = fstatSync(descriptor);
    if (!after.isFile() || after.dev !== before.dev || after.ino !== before.ino || after.size > maximumPathsFileBytes) {
      throw new Error('Paths file changed or exceeded its regular-file bound');
    }
    // Bound the actual read too: a file growing after fstat must not allocate without limit.
    const buffer = Buffer.alloc(maximumPathsFileBytes + 1);
    let length = 0;
    while (length < buffer.length) {
      const count = readSync(descriptor, buffer, length, buffer.length - length, null);
      if (!count) break;
      length += count;
    }
    if (length > maximumPathsFileBytes) throw new Error('Paths file exceeded 1 MiB');
    bytes = buffer.subarray(0, length);
  } finally {
    closeSync(descriptor);
  }
  let paths;
  try { paths = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(bytes)); }
  catch { throw new Error('Paths file must contain a UTF-8 JSON array'); }
  validateSelectionPaths(paths);
  return paths;
}

export function selectCases(all, { filter, feature, paths, offset = 0, limit }) {
  const selectedPaths = paths === undefined ? undefined : validateSelectionPaths(paths);
  if (selectedPaths) {
    const auditedPaths = new Set(all.map(item => item.entry.path));
    for (const path of selectedPaths) {
      if (!auditedPaths.has(path)) throw new Error(`Unknown or out-of-scope selection path: ${path}`);
    }
  }
  const matched = all.filter(item => (!selectedPaths || selectedPaths.has(item.entry.path))
    && (!filter || item.id.includes(filter))
    && (!feature || (item.entry.metadata.features ?? []).includes(feature)));
  return matched.slice(offset, limit === undefined ? undefined : offset + limit);
}

export function execute(command, request, timeout, args = []) {
  const child = spawnSync(command, args, { input: JSON.stringify(request), encoding: 'utf8', timeout,
    maxBuffer: 512 * 1024, killSignal: 'SIGKILL', env: { ...process.env, TZ: 'UTC' } });
  if (child.error?.code === 'ETIMEDOUT') return { category: 'timeout', reason: 'Parent process wall deadline exceeded' };
  if (child.error) return { category: 'protocol', reason: String(child.error.message).slice(0, 2048) };
  if (child.status !== 0 || child.signal) return { category: 'crash', reason: child.signal ?? `exit ${child.status}`, stderr: child.stderr.slice(0, 2048) };
  let evidence;
  try { evidence = JSON.parse(child.stdout); }
  catch { return { category: 'protocol', reason: 'Driver output was not one JSON result', stdout: child.stdout.slice(0, 2048) }; }
  const verdict = evidence?.verdict;
  if (evidence?.protocolVersion === 2 && evidence?.phase === 'input' && evidence?.category === 'protocol') {
    return { category: 'protocol', reason: evidence.message, evidence };
  }
  if (evidence?.protocolVersion !== 2 || evidence?.variant !== request.variant || !verdict || !['pass', 'fail', 'unsupported', 'resource', 'harness', 'protocol', 'internal', 'verification'].includes(verdict.category)) {
    return { category: 'protocol', reason: 'Driver omitted a valid modern verdict', evidence };
  }
  return { ...verdict, evidence };
}

export function runSuite(options) {
  const paths = options.pathsFile === undefined ? undefined : readSelectionPaths(options.pathsFile);
  const audit = auditCorpus({ corpus: options.corpus, specification: options.specification });
  if (audit.errors.length) throw new Error(`Corpus audit has ${audit.errors.length} errors: ${JSON.stringify(audit.errors.slice(0, 3))}`);
  const all = enumerateCases(audit, 'es2025');
  const selected = selectCases(all, { ...options, paths });
  if (!selected.length) throw new Error('No cases selected');
  const command = resolve(options.driver), driverSHA256 = sha256(readFileSync(command));
  const directory = resolve(options.output);
  mkdirSync(directory, { recursive: true });
  const summary = {
    format: 'mantle-test262-es2025-run-v1', edition: 2025, commit: manifest.commit,
    testTreeSHA256: audit.testTreeSHA256, harnessTreeSHA256: audit.harnessTreeSHA256,
    specificationSHA256: audit.specificationSHA256, scopePolicy: audit.policy, scopePolicySHA256: audit.policySHA256,
    scopeInventory: audit.byScope, driverSHA256,
    runnerSHA256: sha256(readFileSync(fileURLToPath(import.meta.url))),
    engine: 'Mantle Rustscript VM', workers: 1, timezone: 'UTC', parentTimeoutMs: options.timeout,
    limitProfile: options.profile,
    selection: { scope: 'es2025', filter: options.filter ?? null, feature: options.feature ?? null,
      offset: options.offset, limit: options.limit ?? null, ...(paths === undefined ? {} : { paths }) },
    expectedVariants: all.length, selectedVariants: selected.length, completedVariants: 0,
    fullRun: false, selectionCompleted: false, counts: {}, features: {}, missingCapabilities: {},
    ...(options.profile === 'conformance' ? { passesWithinProductionLimits: 0 } : {}),
    peakAccountedHeapBytes: 0, started: new Date().toISOString(),
  };
  const save = () => writeFileSync(join(directory, 'summary.json'), `${JSON.stringify(summary, null, 2)}\n`);
  // Publish incomplete state before replacing a previous run's case log.
  save();
  const output = openSync(join(directory, 'results.jsonl'), 'w');
  const started = Date.now();
  let bytes = 0;
  const increment = (map, key) => { map[key] = (map[key] ?? 0) + 1; };
  try {
    for (const item of selected) {
      const request = { ...prepareCase(item.entry, item.variant, options.corpus), limitProfile: options.profile };
      let result = execute(command, request, options.timeout);
      // A driver built before profiles existed would run every case under the production limits.
      if (result.evidence?.verdict && result.evidence.limitProfile !== options.profile) {
        result = { category: 'protocol', reason: 'Driver did not apply the requested limit profile', evidence: result.evidence };
      }
      const record = { id: item.id, path: item.entry.path, variant: item.variant,
        sourceSHA256: item.entry.sourceSHA256, metadata: request.metadata, ...result };
      const line = `${JSON.stringify(record)}\n`;
      bytes += Buffer.byteLength(line);
      if (bytes > 256 * 1024 * 1024) throw new Error('Raw report exceeded 256 MiB bound');
      writeSync(output, line);
      increment(summary.counts, result.category);
      if (result.category === 'pass' && result.evidence?.withinProductionLimits === true) summary.passesWithinProductionLimits++;
      for (const feature of request.metadata.features ?? []) {
        summary.features[feature] ??= {};
        increment(summary.features[feature], result.category);
      }
      if (result.evidence?.missingCapability) increment(summary.missingCapabilities, result.evidence.missingCapability);
      summary.peakAccountedHeapBytes = Math.max(summary.peakAccountedHeapBytes, result.evidence?.statistics?.peakHeapBytes ?? 0);
      summary.completedVariants++;
      if (summary.completedVariants % 25 === 0) {
        save();
        process.stderr.write(`ES2025: ${summary.completedVariants}/${selected.length} ${JSON.stringify(summary.counts)}\n`);
      }
    }
    summary.selectionCompleted = summary.completedVariants === selected.length;
    summary.fullRun = summary.selectionCompleted && selected.length === all.length;
  } catch (error) {
    summary.error = error.message;
    throw error;
  } finally {
    closeSync(output);
    summary.elapsedSeconds = (Date.now() - started) / 1000;
    summary.finished = new Date().toISOString();
    summary.reportBytes = bytes;
    save();
  }
  return summary;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  try { console.log(JSON.stringify(runSuite(parseArguments(process.argv.slice(2))), null, 2)); }
  catch (error) { console.error(error.message); process.exitCode = 1; }
}
