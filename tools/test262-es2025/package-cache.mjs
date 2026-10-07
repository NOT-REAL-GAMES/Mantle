// The app ships only a small gzip. Reuse it only after checking the complete,
// pinned uncompressed identity; compressor implementation is not part of the pin.
import { createHash } from 'node:crypto';
import { constants, readFileSync } from 'node:fs';
import { open } from 'node:fs/promises';
import { join } from 'node:path';
import { Writable } from 'node:stream';
import { pipeline } from 'node:stream/promises';
import { createGunzip, createInflateRaw } from 'node:zlib';
import { manifest, sha256 } from './corpus.mjs';

export const nativePackage = JSON.parse(readFileSync(new URL('./native-package.json', import.meta.url), 'utf8'));
const unchanged = (a, b) => ['dev', 'ino', 'size', 'mtimeMs', 'ctimeMs'].every(key => a[key] === b[key]);
async function regularFile(path, cap) {
  const file = await open(path, constants.O_RDONLY | constants.O_NOFOLLOW);
  try {
    const stat = await file.stat();
    if (!stat.isFile() || stat.size > cap) throw new Error(`Not a bounded regular file: ${path}`);
    return { file, stat };
  } catch (error) { await file.close(); throw error; }
}

// Alternate pins are for small corruption tests. Build callers always use the
// checked-in identity. There is deliberately no command-line pin override.
export async function verifyCachedPackage(directory, pins = nativePackage, licensePin = manifest.files.LICENSE) {
  const gzipPath = join(directory, 'test262.jsonl.gz');
  const { file, stat } = await regularFile(gzipPath, pins.maximumGzipBytes);
  try {
    const { file: license, stat: licenseStat } = await regularFile(join(directory, 'LICENSE.test262'), licensePin.bytes);
    try {
      const buffer = Buffer.alloc(licensePin.bytes + 1);
      let length = 0;
      while (length < buffer.length) {
        const { bytesRead } = await license.read(buffer, length, buffer.length - length, length);
        if (!bytesRead) break;
        length += bytesRead;
      }
      const bytes = buffer.subarray(0, length);
      if (length !== licensePin.bytes || sha256(bytes) !== licensePin.sha256 || !unchanged(licenseStat, await license.stat())) throw new Error('Cached Test262 license identity mismatch');
    } finally { await license.close(); }
    const fixedHeader = Buffer.alloc(10);
    const { bytesRead } = await file.read(fixedHeader, 0, 10, 0);
    if (bytesRead !== 10 || fixedHeader[0] !== 31 || fixedHeader[1] !== 139 || fixedHeader[2] !== 8 || fixedHeader[3] !== 0) throw new Error('Unsupported gzip header');
    const headerHash = createHash('sha256'), bodyHash = createHash('sha256');
    let total = 0, headerBytes = 0, headerDone = false;
    await pipeline(file.createReadStream({ start: 0, end: stat.size - 1, autoClose: false }), createGunzip(), new Writable({
      write(chunk, _encoding, callback) {
        try {
          total += chunk.length;
          if (total > pins.maximumPlainBytes) throw new Error('Inflated Test262 package exceeds limit');
          if (!headerDone) {
            const lf = chunk.indexOf(10), length = lf < 0 ? chunk.length : lf + 1;
            headerBytes += length;
            if (headerBytes > pins.maximumHeaderBytes) throw new Error('Test262 header exceeds limit');
            headerHash.update(chunk.subarray(0, length));
            if (lf >= 0) { headerDone = true; bodyHash.update(chunk.subarray(length)); }
          } else bodyHash.update(chunk);
          callback();
        } catch (error) { callback(error); }
      },
    }));
    if (!headerDone || headerBytes !== pins.headerBytes || total !== pins.bytes || total - headerBytes !== pins.bodyBytes ||
        headerHash.digest('hex') !== pins.headerSHA256 || bodyHash.digest('hex') !== pins.bodySHA256) throw new Error('Cached Test262 package identity mismatch');
    // Gunzip validates CRC/ISIZE but accepts concatenated members. Verify that
    // exactly one raw DEFLATE stream and its eight-byte trailer fill this file.
    const inflater = createInflateRaw(); let inflated = 0;
    await pipeline(file.createReadStream({ start: 10, end: stat.size - 1, autoClose: false }), inflater, new Writable({
      write(chunk, _encoding, callback) {
        inflated += chunk.length;
        callback(inflated > pins.maximumPlainBytes ? new Error('Inflated Test262 package exceeds limit') : undefined);
      },
    }));
    if (inflater.bytesWritten + 18 !== stat.size || inflated !== total) throw new Error('Test262 gzip has extra members or trailing bytes');
    if (!unchanged(stat, await file.stat())) throw new Error('Test262 package changed during validation');
    return { gzipPath, cacheHit: true, changed: false, scope: pins.scope, bytes: total, gzipBytes: stat.size,
      testSources: pins.testSources, variants: pins.variants, resources: pins.resources,
      headerSHA256: pins.headerSHA256, bodySHA256: pins.bodySHA256, bodyBytes: pins.bodyBytes,
      runtimeIntegration: 'Verified source package; execution results and native acceptance are separate evidence' };
  } finally { await file.close(); }
}
