import { spawnSync } from 'node:child_process';
import { closeSync, existsSync, mkdirSync, openSync, readFileSync, readdirSync, writeFileSync, writeSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { defaultCorpus, enumerateCases, loadHarness, manifest, prepareCase, repositoryRoot, sha256, verifyCorpus } from './corpus.mjs';
import { classifyResult } from './results.mjs';

export function toolingInventory(directory = fileURLToPath(new URL('.', import.meta.url))) {
  const files = Object.fromEntries(readdirSync(directory).filter(name => name.endsWith('.mjs')).sort().map(name => [name, sha256(readFileSync(join(directory, name)))]));
  const digest = sha256(Object.entries(files).map(([name, hash]) => `${name}\0${hash}\n`).join(''));
  return { version: 2, sha256: digest, files };
}

export function runDriver(command, args, request, timeoutMs = 6000) {
  const child = spawnSync(command, args, { input: JSON.stringify(request), encoding: 'utf8', timeout: timeoutMs, maxBuffer: 256 * 1024, killSignal: 'SIGKILL', env: { ...process.env, TZ: 'UTC' } });
  if (child.error?.code === 'ETIMEDOUT') return { transport: 'timeout', message: 'Parent process deadline exceeded' };
  if (child.error) return { transport: 'protocol', message: String(child.error.message).slice(0, 2048) };
  if (child.signal || child.status !== 0) return { transport: 'crash', signal: child.signal, exitCode: child.status, stderr: child.stderr.slice(0, 2048) };
  try {
    const result = JSON.parse(child.stdout);
    if (!result || typeof result !== 'object' || Array.isArray(result)) throw new Error('Expected one JSON object');
    return { result };
  } catch { return { transport: 'protocol', message: 'Driver stdout was not one JSON object', stdout: child.stdout.slice(0, 2048), stderr: child.stderr.slice(0, 2048) }; }
}

export function runNodeBatch(nodeDriver, requests, timeoutMs) {
  const batch = runDriver(process.execPath, [nodeDriver], { batch: requests }, Math.min(60_000, timeoutMs * requests.length));
  if (Array.isArray(batch.result?.results) && batch.result.results.length === requests.length) return batch.result.results.map(result => ({ result }));
  // A crash/deadline never discards unexecuted cases. Retry independently so the
  // offending case keeps its timeout/crash category and every peer is tested.
  return requests.map(request => runDriver(process.execPath, [nodeDriver], request, timeoutMs));
}

export function parseArguments(args) {
  const options = { engine: 'mantle', mode: 'non_strict', scope: 'primary', corpus: defaultCorpus, driver: join(repositoryRoot, 'target/release/examples/test262'), output: undefined, timeout: 6000, limit: undefined, compare: undefined };
  const keys = { '--engine': 'engine', '--unmarked': 'mode', '--scope': 'scope', '--corpus': 'corpus', '--driver': 'driver', '--output': 'output', '--timeout-ms': 'timeout', '--limit': 'limit', '--compare': 'compare' };
  for (let i = 0; i < args.length; i++) {
    const key = keys[args[i]];
    if (!key || !args[i+1] || args[i+1].startsWith('--')) throw new Error(`Unknown/incomplete option: ${args[i]}`);
    options[key] = args[++i];
  }
  if (!['mantle','node'].includes(options.engine)) throw new Error('Engine must be mantle or node');
  for (const key of ['timeout','limit']) if (options[key] !== undefined) {
    options[key] = Number(options[key]);
    if (!Number.isSafeInteger(options[key]) || options[key] <= 0) throw new Error(`Invalid ${key}`);
  }
  if (options.timeout > 60_000) throw new Error('Parent deadline must not exceed 60000 ms');
  options.output = resolve(options.output ?? join(repositoryRoot, 'artifacts/test262-es5', options.engine));
  return options;
}

function increment(object, key) { object[key] = (object[key] ?? 0) + 1; }
function comparison(path) {
  const summaryPath = path.endsWith('.json') ? path : join(path, 'summary.json');
  const summary = JSON.parse(readFileSync(summaryPath, 'utf8'));
  if (summary.corpus.commit !== manifest.commit || summary.corpus.sha256 !== manifest.suiteSHA256) throw new Error('Reference report uses a different corpus');
  const results = new Map();
  for (const line of readFileSync(join(dirname(summaryPath), 'results.jsonl'), 'utf8').split('\n')) {
    if (!line) continue;
    const entry = JSON.parse(line);
    results.set(entry.id, entry.category);
  }
  return { summary, results };
}
export function runSuite(options) {
  const files = verifyCorpus(options.corpus);
  const all = enumerateCases(files, options.corpus, options.mode, options.scope);
  const selected = options.limit === undefined ? all : all.slice(0, options.limit);
  const harness = loadHarness(options.corpus);
  const nodeDriver = fileURLToPath(new URL('./node-case.mjs', import.meta.url));
  const command = options.engine === 'node' ? process.execPath : resolve(options.driver);
  if (!existsSync(command)) throw new Error(`Build the Release driver first: ${command}`);
  const reference = options.compare ? comparison(options.compare) : undefined;
  if (reference && (reference.summary.unmarkedMode !== options.mode || reference.summary.scope !== options.scope)) throw new Error('Reference report variant/scope differs');
  mkdirSync(options.output, { recursive: true });
  const output = openSync(join(options.output, 'results.jsonl'), 'w');
  const started = new Date();
  const summary = {
    schemaVersion: 1, corpus: { repository: manifest.repository, commit: manifest.commit, sha256: manifest.suiteSHA256 },
    engine: options.engine, engineVersion: options.engine === 'node' ? process.version : undefined,
    tooling: toolingInventory(), harnessSyntaxProof: true,
    driverSHA256: sha256(readFileSync(command)), runnerSHA256: sha256(readFileSync(fileURLToPath(import.meta.url))),
    harnessPolicy: 'legacy-exact-concatenation-with-independent-preflight-v1', negativePolicy: 'phase-and-intrinsic-identity-v1',
    unmarkedMode: options.mode, scope: options.scope, excludedScopes: options.scope === 'primary' ? manifest.scope.excluded : undefined,
    timezone: 'UTC', workers: 1, casesPerProcess: options.engine === 'node' ? 8 : 1, parentTimeoutMs: options.timeout,
    expectedVariants: all.length, selectedVariants: selected.length, completedVariants: 0, fullRun: false,
    counts: {}, underlyingCategories: {}, chapters: {}, comparison: reference ? { engine: reference.summary.engine, fullReference: reference.summary.fullRun, pairs: {}, missing: 0 } : undefined,
    started: started.toISOString(),
  };
  const save = () => writeFileSync(join(options.output, 'summary.json'), JSON.stringify(summary, null, 2) + '\n');
  save();
  try {
    const batchSize = options.engine === 'node' ? 8 : 1;
    for (let offset = 0; offset < selected.length; offset += batchSize) {
      const batch = selected.slice(offset, offset + batchSize);
      const requests = batch.map(entry => prepareCase(entry.name, entry.record, entry.strict, harness));
      const executions = options.engine === 'node' ? runNodeBatch(nodeDriver, requests, options.timeout) : [runDriver(command, [], requests[0], options.timeout)];
      for (let index = 0; index < batch.length; index++) {
        const entry = batch[index];
        const execution = executions[index];
        const verdict = execution.transport ? { category: execution.transport, reason: execution.message ?? execution.signal ?? `exit ${execution.exitCode}` } : classifyResult(entry.record, execution.result);
        const id = `${entry.name}#${entry.strict ? 'strict' : 'non_strict'}`;
        const result = { id, path: entry.name, strict: entry.strict, negative: Object.hasOwn(entry.record, 'negative') ? entry.record.negative : undefined, ...verdict, evidence: execution.result ?? execution };
        writeSync(output, JSON.stringify(result) + '\n');
        increment(summary.counts, verdict.category);
        if (execution.result?.category) increment(summary.underlyingCategories, `${execution.result.phase}:${execution.result.category}`);
        const chapter = entry.name.split('/')[0];
        summary.chapters[chapter] ??= {};
        increment(summary.chapters[chapter], verdict.category);
        if (reference) {
          const other = reference.results.get(id);
          if (other === undefined) summary.comparison.missing++;
          else increment(summary.comparison.pairs, `${verdict.category}/${other}`);
        }
        summary.completedVariants++;
        if (summary.completedVariants % 100 === 0) {
          save();
          process.stderr.write(`${options.engine}: ${summary.completedVariants}/${selected.length} ${JSON.stringify(summary.counts)}\n`);
        }
      }
    }
    summary.fullRun = summary.completedVariants === summary.expectedVariants;
  } finally {
    closeSync(output);
    summary.finished = new Date().toISOString();
    summary.elapsedSeconds = (Date.now() - started.getTime()) / 1000;
    save();
  }
  return summary;
}
if (process.argv[1] === fileURLToPath(import.meta.url)) {
  try { console.log(JSON.stringify(runSuite(parseArguments(process.argv.slice(2))), null, 2)); }
  catch (error) { console.error(error.message); process.exitCode = 1; }
}
