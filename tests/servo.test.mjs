import test from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  main, machArguments, machCommand, platformSupport, requestedProfile, servoBinaryCandidates, findServoBinary, supportedPlatforms, usage,
} from '../scripts/servo.mjs';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const script = resolve(root, 'scripts/servo.mjs');

function cli(args, env = {}) {
  const result = spawnSync(process.execPath, [script, ...args], { cwd: root, encoding: 'utf8', env: { ...process.env, ...env } });
  return { status: result.status, stdout: result.stdout, stderr: result.stderr };
}

test('importing the helper does not execute engine commands', () => {
  assert.deepEqual(Object.keys(supportedPlatforms).sort(), ['darwin', 'linux']);
});

test('macOS and Linux are supported hosts; other platforms fail with a clear message', () => {
  assert.equal(platformSupport('darwin').label, 'macOS');
  assert.equal(platformSupport('linux').label, 'Linux');
  assert.deepEqual([...platformSupport('darwin').prerequisites], ['xcodebuild']);
  assert.deepEqual([...platformSupport('linux').prerequisites], ['uv', 'rustup']);
  for (const platform of ['win32', 'freebsd', 'android', 'aix']) {
    assert.throws(() => platformSupport(platform), /support macOS and Linux/);
    assert.throws(() => main(['build'], platform), /not a supported host platform/);
  }
});

test('mach dispatch uses ./mach and forwards build and bootstrap arguments on both hosts', () => {
  assert.equal(machCommand(), './mach');
  for (const platform of ['darwin', 'linux']) {
    assert.deepEqual(machArguments('bootstrap', [], platform), ['bootstrap']);
    assert.deepEqual(machArguments('bootstrap', ['--skip-platform'], platform), ['bootstrap', '--skip-platform']);
    assert.deepEqual(machArguments('build', [], platform), ['build']);
    assert.deepEqual(machArguments('build', ['--release'], platform), ['build', '--release']);
    assert.deepEqual(machArguments('run', [], platform), ['run', 'http://127.0.0.1:8178/']);
    assert.deepEqual(machArguments('run', ['http://127.0.0.1:8178/'], platform), ['run', 'http://127.0.0.1:8178/']);
    assert.deepEqual(machArguments('run', ['https://not-real.games/wala/'], platform), ['run', 'https://not-real.games/wala/']);
  }
  assert.throws(() => machArguments('build', [], 'win32'), /not a supported host platform/);
  assert.throws(() => machArguments('package', [], 'linux'), /Usage:/);
});

test('run places mach options before the URL and rejects non-HTTP(S) targets', () => {
  assert.deepEqual(machArguments('run', ['--headless'], 'linux'), ['run', '--headless', 'http://127.0.0.1:8178/']);
  assert.deepEqual(machArguments('run', ['--headless', 'https://example.test/'], 'linux'), ['run', '--headless', 'https://example.test/']);
  assert.deepEqual(machArguments('run', ['https://example.test/', '--release'], 'linux'), ['run', '--release', 'https://example.test/']);
  for (const bad of ['ftp://example.test/', 'file:///etc/passwd', 'javascript:alert(1)', 'not-a-url']) {
    assert.throws(() => machArguments('run', [bad], 'linux'), /Expected an HTTP\(S\) URL/);
  }
  assert.throws(() => machArguments('run', ['http://a.test/', 'https://b.test/'], 'linux'), /single HTTP\(S\) URL/);
});

test('binary discovery follows Servo target layout and CARGO_TARGET_DIR', t => {
  const dir = mkdtempSync(join(tmpdir(), 'mantle-servo-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const checkoutDir = join(dir, 'servo');
  assert.deepEqual(servoBinaryCandidates({ checkoutDir, env: {} }), [
    join(checkoutDir, 'target', 'debug', 'servoshell'),
    join(checkoutDir, 'target', 'release', 'servoshell'),
  ]);
  assert.deepEqual(servoBinaryCandidates({ checkoutDir, env: {}, release: true }), [join(checkoutDir, 'target', 'release', 'servoshell')]);
  const absolute = join(dir, 'elsewhere');
  assert.deepEqual(servoBinaryCandidates({ checkoutDir, env: { CARGO_TARGET_DIR: absolute }, release: false }), [join(absolute, 'debug', 'servoshell')]);
  assert.deepEqual(servoBinaryCandidates({ checkoutDir, env: { CARGO_TARGET_DIR: 'custom-target' }, release: true }), [join(checkoutDir, 'custom-target', 'release', 'servoshell')]);

  assert.equal(findServoBinary({ checkoutDir, env: {} }), undefined);
  mkdirSync(join(checkoutDir, 'target', 'release'), { recursive: true });
  writeFileSync(join(checkoutDir, 'target', 'release', 'servoshell'), '');
  assert.equal(findServoBinary({ checkoutDir, env: {} }), join(checkoutDir, 'target', 'release', 'servoshell'));
  assert.equal(findServoBinary({ checkoutDir, env: {}, release: false }), undefined);
  mkdirSync(join(checkoutDir, 'target', 'debug'), { recursive: true });
  writeFileSync(join(checkoutDir, 'target', 'debug', 'servoshell'), '');
  assert.equal(findServoBinary({ checkoutDir, env: {} }), join(checkoutDir, 'target', 'debug', 'servoshell'));
  assert.equal(findServoBinary({ checkoutDir, env: {}, release: true }), join(checkoutDir, 'target', 'release', 'servoshell'));

  assert.equal(requestedProfile([]), undefined);
  assert.equal(requestedProfile(['--release']), true);
  assert.equal(requestedProfile(['-r']), true);
  assert.equal(requestedProfile(['--dev']), false);
});

test('CLI reports usage and missing checkouts without requiring a Servo build', t => {
  const bad = cli([]);
  assert.equal(bad.status, 1);
  assert.match(bad.stderr, new RegExp(usage.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')));
  const unknown = cli(['package']);
  assert.equal(unknown.status, 1);
  assert.match(unknown.stderr, /Usage:/);

  // Only meaningful when this working tree has no engine checkout.
  const hasCheckout = spawnSync('git', ['-C', resolve(root, 'vendor/servo'), 'rev-parse', '--git-dir'], { stdio: 'ignore' }).status === 0;
  if (hasCheckout) { t.skip('vendor/servo checkout present'); return; }
  for (const action of ['bootstrap', 'build', 'run']) {
    const result = cli([action]);
    assert.equal(result.status, 1);
    assert.doesNotMatch(result.stderr, /must run on macOS/);
    if (['darwin', 'linux'].includes(process.platform)) assert.match(result.stderr, /No pinned Servo checkout at vendor\/servo/);
    else assert.match(result.stderr, /not a supported host platform/);
  }
});
