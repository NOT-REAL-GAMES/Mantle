import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createHash } from 'node:crypto';

// Acceptance scripts must remain upstream source, not rewritten probes.
test('HTML5test corpus matches the pinned upstream manifest', async () => {
  const root = new URL('./corpus/html5test/', import.meta.url);
  const manifest = JSON.parse(await readFile(new URL('SOURCE.json', root), 'utf8'));
  assert.equal(manifest.revision, '4b6f655486fd909c5d70e785656b3f142249ed20');
  assert.equal(manifest.license, 'MIT');
  assert.equal(manifest.files.length, 7);
  for (const entry of manifest.files) {
    const data = await readFile(new URL(entry.path, root));
    assert.equal(data.length, entry.bytes, entry.path);
    assert.equal(createHash('sha256').update(data).digest('hex'), entry.sha256, entry.path);
  }
});
