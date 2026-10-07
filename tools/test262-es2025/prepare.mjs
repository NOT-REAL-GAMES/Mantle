import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { defaultCorpus, manifest, repositoryRoot, sha256, verifyCorpus, verifySpecification } from './corpus.mjs';

export async function prepare() {
  const git = args => execFileSync('git', args, { stdio: 'inherit', timeout: 180_000 });
  if (!existsSync(defaultCorpus)) {
    git(['init', defaultCorpus]);
    git(['-C', defaultCorpus, 'config', 'core.autocrlf', 'false']);
    git(['-C', defaultCorpus, 'remote', 'add', 'origin', manifest.repository]);
    git(['-C', defaultCorpus, 'fetch', '--depth', '1', 'origin', manifest.commit]);
    git(['-C', defaultCorpus, 'checkout', '--detach', manifest.commit]);
  }
  const revision = execFileSync('git', ['-C', defaultCorpus, 'rev-parse', 'HEAD'], { encoding: 'utf8', timeout: 10_000 }).trim();
  if (revision !== manifest.commit) throw new Error(`Existing checkout ${revision} differs from ${manifest.commit}; preparation never resets user files.`);
  const files = verifyCorpus();
  const specification = resolve(repositoryRoot, manifest.specification.artifact);
  if (!existsSync(specification)) {
    const response = await fetch(manifest.specification.url, { signal: AbortSignal.timeout(60_000) });
    if (!response.ok) throw new Error(`Specification download failed: HTTP ${response.status}`);
    const chunks = []; let length = 0;
    for await (const chunk of response.body) {
      length += chunk.length;
      if (length > manifest.specification.bytes) { await response.body.cancel().catch(() => {}); throw new Error('Specification exceeds pinned byte count'); }
      chunks.push(chunk);
    }
    const bytes = Buffer.concat(chunks);
    if (length !== manifest.specification.bytes || sha256(bytes) !== manifest.specification.sha256) throw new Error('Downloaded specification differs from frozen manifest; review explicitly before updating any pin');
    mkdirSync(dirname(specification), { recursive: true });
    const temporary = `${specification}.${process.pid}.tmp`;
    try { writeFileSync(temporary, bytes, { flag: 'wx' }); renameSync(temporary, specification); }
    finally { rmSync(temporary, { force: true }); }
  }
  verifySpecification(specification);
  return { commit: revision, testFiles: files.test.length, harnessFiles: files.harness.length, corpus: defaultCorpus, specification };
}
if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  if (process.argv.length !== 2) throw new Error('Usage: node tools/test262-es2025/prepare.mjs');
  prepare().then(result => console.log(JSON.stringify(result, null, 2))).catch(error => { console.error(error.message); process.exitCode = 1; });
}
