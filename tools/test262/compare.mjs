import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

export function readReport(path) {
  const summaryPath = path.endsWith('.json') ? path : join(path, 'summary.json');
  const summary = JSON.parse(readFileSync(summaryPath, 'utf8'));
  const results = new Map();
  for (const line of readFileSync(join(dirname(summaryPath), 'results.jsonl'), 'utf8').split('\n')) {
    if (!line) continue;
    const entry = JSON.parse(line);
    if (results.has(entry.id)) throw new Error(`Duplicate result: ${entry.id}`);
    results.set(entry.id, entry.category);
  }
  if (results.size !== summary.completedVariants) throw new Error('Summary/result count differs; wait for the run to finish');
  return { summary, results };
}
export function compareReports(left, right) {
  for (const key of ['commit','sha256']) if (left.summary.corpus[key] !== right.summary.corpus[key]) throw new Error('Corpus mismatch');
  for (const key of ['scope','unmarkedMode','harnessPolicy','negativePolicy']) if (left.summary[key] !== right.summary[key]) throw new Error(`Report policy mismatch: ${key}`);
  const pairs = {};
  let leftOnly = 0;
  let rightOnly = 0;
  for (const [id, category] of left.results) {
    if (!right.results.has(id)) { leftOnly++; continue; }
    const key = `${category}/${right.results.get(id)}`;
    pairs[key] = (pairs[key] ?? 0) + 1;
  }
  for (const id of right.results.keys()) if (!left.results.has(id)) rightOnly++;
  return {
    schemaVersion:1, corpus:left.summary.corpus,
    left:{engine:left.summary.engine,driverSHA256:left.summary.driverSHA256,counts:left.summary.counts,fullRun:left.summary.fullRun},
    right:{engine:right.summary.engine,driverSHA256:right.summary.driverSHA256,counts:right.summary.counts,fullRun:right.summary.fullRun},
    pairs,leftOnly,rightOnly,
    note:'Raw categories are paired by test/variant. No reference failures are excluded from either denominator.',
  };
}
if (process.argv[1] === fileURLToPath(import.meta.url)) {
  if (process.argv.length !== 4) { console.error('Usage: node tools/test262/compare.mjs LEFT_REPORT_DIRECTORY RIGHT_REPORT_DIRECTORY'); process.exitCode = 1; }
  else {
    try { console.log(JSON.stringify(compareReports(readReport(process.argv[2]), readReport(process.argv[3])), null, 2)); }
    catch (error) { console.error(error.message); process.exitCode = 1; }
  }
}
