import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { gzipSync } from 'node:zlib';
import { sha256 } from '../tools/test262-es2025/corpus.mjs';
import { nativePackage, verifyCachedPackage } from '../tools/test262-es2025/package-cache.mjs';

function fixture() {
  const directory = mkdtempSync(join(tmpdir(), 'mantle-modern-cache-'));
  const header = Buffer.from('{"format":"small-test"}\n'), body = Buffer.from('{"source":"東京"}\n');
  const raw = Buffer.concat([header, body]), gzip = gzipSync(raw), license = Buffer.from('test license\n');
  const path = join(directory, 'test262.jsonl.gz');
  writeFileSync(path, gzip); writeFileSync(join(directory, 'LICENSE.test262'), license);
  const pins = { ...nativePackage, headerBytes: header.length, bodyBytes: body.length, bytes: raw.length,
    headerSHA256: sha256(header), bodySHA256: sha256(body) };
  return { directory, path, raw, gzip, pins, licensePin: { bytes: license.length, sha256: sha256(license) },
    cleanup() { rmSync(directory, { recursive: true, force: true }); } };
}

test('compressed cache validates full uncompressed identity without corpus or plain file', async () => {
  const f = fixture();
  try {
    const result = await verifyCachedPackage(f.directory, f.pins, f.licensePin);
    assert.equal(result.cacheHit, true); assert.equal(result.bytes, f.raw.length);
    assert.equal(result.gzipBytes, f.gzip.length);
    assert.deepEqual(readFileSync(f.path), f.gzip);
  } finally { f.cleanup(); }
});

test('cache rejects CRC damage, truncation, extra members, trailing bytes and invalid headers', async () => {
  const f = fixture();
  try {
    const badCRC = Buffer.from(f.gzip); badCRC[badCRC.length - 8] ^= 1;
    const flags = Buffer.from(f.gzip); flags[3] = 8;
    for (const bytes of [badCRC, f.gzip.subarray(0, -1), Buffer.concat([f.gzip, gzipSync('')]),
      Buffer.concat([f.gzip, Buffer.from([0])]), Buffer.concat([f.gzip, Buffer.from('garbage')]), flags]) {
      writeFileSync(f.path, bytes);
      await assert.rejects(verifyCachedPackage(f.directory, f.pins, f.licensePin));
    }
  } finally { f.cleanup(); }
});

test('cache rejects changed identity, license and each compressed/inflated/header bound', async () => {
  const f = fixture();
  try {
    for (const change of [{ bodySHA256: '0'.repeat(64) }, { headerSHA256: '0'.repeat(64) },
      { bytes: f.pins.bytes + 1 }, { bodyBytes: f.pins.bodyBytes + 1 }, { headerBytes: f.pins.headerBytes + 1 },
      { maximumGzipBytes: f.gzip.length - 1 }, { maximumPlainBytes: f.raw.length - 1 },
      { maximumHeaderBytes: f.pins.headerBytes - 1 }]) {
      await assert.rejects(verifyCachedPackage(f.directory, { ...f.pins, ...change }, f.licensePin));
    }
    writeFileSync(f.path, gzipSync(Buffer.alloc(1024 * 1024, 65)));
    await assert.rejects(verifyCachedPackage(f.directory, { ...f.pins, maximumPlainBytes: 65536 }, f.licensePin), /exceeds limit/);
    writeFileSync(f.path, f.gzip);
    writeFileSync(join(f.directory, 'LICENSE.test262'), 'wrong');
    await assert.rejects(verifyCachedPackage(f.directory, f.pins, f.licensePin), /license identity/);
  } finally { f.cleanup(); }
});

test('cache refuses symlinks and non-regular package files', async () => {
  const f = fixture();
  try {
    const other = join(f.directory, 'other.gz'); writeFileSync(other, f.gzip);
    rmSync(f.path); symlinkSync(other, f.path);
    await assert.rejects(verifyCachedPackage(f.directory, f.pins, f.licensePin));
  } finally { f.cleanup(); }
});
