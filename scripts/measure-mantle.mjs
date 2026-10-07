import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdirSync, readFileSync, readdirSync, statSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const app = join(root, 'artifacts/Mantle.app');
const binary = join(app, 'Contents/MacOS/Mantle');
const offscreen = process.argv.includes('--offscreen');
const directory = process.env.MANTLE_MEASURE_DIR
  ? resolve(process.env.MANTLE_MEASURE_DIR)
  : join(root, offscreen ? 'artifacts/wgpu-offscreen-measurements' : 'artifacts/wgpu-measurements');
if (process.platform !== 'darwin' || process.arch !== 'arm64') throw new Error('Measure this app on an Apple Silicon Mac.');
mkdirSync(directory, { recursive: true });
function fileBytes(path) {
  return statSync(path).isDirectory()
    ? readdirSync(path).reduce((sum, name) => sum + fileBytes(join(path, name)), 0)
    : statSync(path).size;
}
function run(name, url, idleSeconds) {
  const output = join(directory, name);
  mkdirSync(output, { recursive: true });
  const beforeLaunchUnixSeconds = Date.now() / 1000;
  const result = spawnSync(binary, ['--metrics', '--url', url, '-showFPSCounter', 'NO', ...(offscreen ? ['--offscreen'] : [])], {
    cwd: root, encoding: 'utf8', timeout: 60_000, maxBuffer: 1024 * 1024,
    env: { ...process.env, MANTLE_REPORT_DIR: output, MANTLE_METRICS_SECONDS: String(idleSeconds) },
  });
  writeFileSync(join(output, 'process.log'), (result.stdout ?? '') + (result.stderr ?? ''));
  if (result.error || result.status !== 0) throw new Error(`${name} failed: ${result.error?.message ?? result.status}`);
  const native = JSON.parse(readFileSync(join(output, 'metrics.json'), 'utf8'));
  const scene = JSON.parse(readFileSync(join(output, 'metrics-scene.json'), 'utf8'));
  if (native.fpsCounterEnabled !== false) throw new Error('Baseline measurements require the FPS overlay to be disabled; rebuild the app.');
  if (idleSeconds > 0 && native.idleSampleValid !== true) {
    throw new Error(`${name} has no valid idle sample: ${native.idleSampleError || 'native quiescence was not verified; rebuild the app'}`);
  }
  if (scene.title.includes('Unable to load') || native.url !== url) throw new Error(`${name} did not load its document`);
  const launchToFirstPaintMs = 1000 * (native.firstPaintUnixSeconds - beforeLaunchUnixSeconds);
  const launchToReadyPaintMs = 1000 * (native.readyPaintUnixSeconds - beforeLaunchUnixSeconds);
  if (!(launchToFirstPaintMs >= 0) || !(launchToReadyPaintMs >= 0)) throw new Error('Native app lacks valid first-paint timestamps; rebuild it.');
  const idleDescription = idleSeconds > 0 ? `, idle CPU ${native.idleCpuPercentOneCore.toFixed(3)}%` : '';
  console.log(`${name}: launch→paint ${launchToFirstPaintMs.toFixed(1)} ms, physical ${(native.physicalFootprintAfterIdleBytes / 1048576).toFixed(2)} MiB${idleDescription}`);
  return { beforeLaunchUnixSeconds, launchToFirstPaintMs, launchToReadyPaintMs, ...native, idleSampleValid: idleSeconds > 0 && native.idleSampleValid === true };
}
const startup = [];
for (let index = 1; index <= 10; index++) startup.push(run(`startup-${index}`, 'mantle://fixture/counter/index.html', 0));
const blank = run('blank-idle', 'mantle://fixture/blank/index.html', 30);
const demo = run('counter-idle', 'mantle://fixture/counter/index.html', 30);
const values = startup.map(sample => sample.launchToFirstPaintMs).sort((a, b) => a - b);
const medianLaunchToFirstPaintMs = (values[4] + values[5]) / 2;
const readyValues = startup.map(sample => sample.launchToReadyPaintMs).sort((a, b) => a - b);
const medianLaunchToReadyPaintMs = (readyValues[4] + readyValues[5]) / 2;
const installedBytes = fileBytes(app);
const report = {
  recordedAt: new Date().toISOString(), scope: offscreen ? 'Offscreen Metal at 2x; does not verify CAMetalLayer presentation or visible-window performance' : 'Visible macOS window, wgpu Metal surface', platform: process.platform, architecture: process.arch,
  measurement: 'FPS counter disabled with a process-local defaults override; saved preferences unchanged. 10 fresh processes; parent wall timestamp immediately before spawn to native first GPU submission timestamp, includes dynamic loader; not a display-presentation timestamp; OS caches not cleared. App-private physical footprint, not RSS or peak. Idle CPU includes user+system time, percentage of one core over 30 seconds after native settling; zero-duration startup samples do not measure idle CPU.',
  binarySha256: createHash('sha256').update(readFileSync(binary)).digest('hex'), installedBytes,
  medianLaunchToFirstPaintMs, medianLaunchToReadyPaintMs, minimumLaunchToFirstPaintMs: values[0], maximumLaunchToFirstPaintMs: values.at(-1),
  startup, blank, demo,
  targets: {
    installed64MiB: installedBytes <= 64 * 1048576,
    blank64MiB: Math.max(blank.physicalFootprintBeforeIdleBytes, blank.physicalFootprintAfterIdleBytes) <= 64 * 1048576,
    demo96MiB: Math.max(demo.physicalFootprintBeforeIdleBytes, demo.physicalFootprintAfterIdleBytes) <= 96 * 1048576,
    medianLaunch500ms: medianLaunchToFirstPaintMs <= 500,
    blankIdleBelowHalfPercent: blank.idleCpuPercentOneCore < 0.5,
    demoIdleBelowHalfPercent: demo.idleCpuPercentOneCore < 0.5,
    blankIdleNoGpuSubmissions: blank.gpuBeforeIdle?.renderer?.submissions === blank.gpuAfterIdle?.renderer?.submissions,
    demoIdleNoGpuSubmissions: demo.gpuBeforeIdle?.renderer?.submissions === demo.gpuAfterIdle?.renderer?.submissions,
  },
};
writeFileSync(join(directory, 'summary.json'), JSON.stringify(report, null, 2) + '\n');
console.log(JSON.stringify({ installedBytes, medianLaunchToFirstPaintMs, targets: report.targets }, null, 2));
