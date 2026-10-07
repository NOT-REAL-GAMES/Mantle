import { existsSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
import { defaultCorpus, manifest, verifyCorpus } from './corpus.mjs';

if (!existsSync(defaultCorpus)) {
  const git = args => execFileSync('git', args, { stdio: 'inherit', timeout: 180_000 });
  git(['init', defaultCorpus]);
  git(['-C', defaultCorpus, 'remote', 'add', 'origin', manifest.repository]);
  git(['-C', defaultCorpus, 'fetch', '--depth', '1', 'origin', manifest.commit]);
  git(['-C', defaultCorpus, 'checkout', '--detach', manifest.commit]);
}
const revision = execFileSync('git', ['-C', defaultCorpus, 'rev-parse', 'HEAD'], { encoding: 'utf8', timeout: 10_000 }).trim();
if (revision !== manifest.commit) {
  throw new Error(`Cached revision ${revision} differs from pin ${manifest.commit}. Fetch/checkout the pin explicitly; preparation never resets an existing checkout.`);
}
const files = verifyCorpus();
console.log(JSON.stringify({ commit: revision, files: files.length, sha256: manifest.suiteSHA256, path: defaultCorpus }, null, 2));
