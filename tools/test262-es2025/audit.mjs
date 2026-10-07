import { mkdirSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { auditCorpus, repositoryRoot } from './corpus.mjs';

export function writeAudit({ output = join(repositoryRoot, 'artifacts/test262-es2025/audit'), ...options } = {}) {
  const audit = auditCorpus(options), directory = resolve(output);
  mkdirSync(directory, { recursive: true });
  const { cases, resourcePaths, harnessPaths, ...summary } = audit;
  writeFileSync(join(directory, 'summary.json'), JSON.stringify(summary, null, 2) + '\n');
  writeFileSync(join(directory, 'inventory.jsonl'), cases.map(entry => JSON.stringify(entry) + '\n').join(''));
  writeFileSync(join(directory, 'resources.json'), JSON.stringify({ resourcePaths, harnessPaths }, null, 2) + '\n');
  if (audit.errors.length) throw new Error(`Scope/metadata audit found ${audit.errors.length} errors; see ${join(directory, 'summary.json')}`);
  return summary;
}
if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    const args = process.argv.slice(2);
    if (args.length && (args.length !== 2 || args[0] !== '--output' || !args[1])) throw new Error('Usage: node tools/test262-es2025/audit.mjs [--output DIRECTORY]');
    const result = writeAudit(args.length ? { output: args[1] } : {});
    console.log(JSON.stringify({ ...result, byFeature: `${Object.keys(result.byFeature).length} feature inventories`, missingSpecAnchors: result.missingSpecAnchors.length }, null, 2));
  } catch (error) { console.error(error.message); process.exitCode = 1; }
}
