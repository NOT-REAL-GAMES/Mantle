import { spawn } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { createWriteStream } from 'node:fs';
import { access, copyFile, lstat, mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const bundleID = 'games.not-real.mantle.prototype.ios';
const maximumLogBytes = 2 * 1024 * 1024;
const maximumReportBytes = 4 * 1024 * 1024;
const reportTimeoutMs = 120_000;
const usage = `Usage: node scripts/check-ios.mjs --device UDID_OR_UUID [--configuration Debug|Release] [--skip-build] [--html5test|--drawable-ab] [--output PATH]
       node scripts/check-ios.mjs --simulator UUID [same options]

Prefer a connected, unlocked iPhone with Developer Mode and local Xcode signing configured.
Simulator checks require an explicitly selected, already booted simulator.
The runner never creates, boots, downloads or deletes simulators and never falls back to one.
Builds run serially and reuse artifacts/xcode. Reports default to artifacts/ios-device-checks
or artifacts/ios-simulator-checks. Physical-device builds use the project's signing team.
--drawable-ab compares two and three CAMetalLayer drawables on the spatial fixture,
then restores the original count. It is mutually exclusive with --html5test.
`;

export function parseArguments(args) {
  const options = { configuration: 'Debug', skipBuild: false };
  const seen = new Set();
  for (let index = 0; index < args.length; index++) {
    const flag = args[index];
    if (flag === '--help' || flag === '-h') return { help: true };
    if (seen.has(flag)) throw new Error(`Duplicate option: ${flag}`);
    seen.add(flag);
    if (flag === '--skip-build') { options.skipBuild = true; continue; }
    if (flag === '--html5test') { options.html5test = true; continue; }
    if (flag === '--drawable-ab') { options.drawableAB = true; continue; }
    if (!['--device', '--simulator', '--configuration', '--output'].includes(flag)) throw new Error(`Unknown option: ${flag}`);
    const value = args[++index];
    if (!value || value.startsWith('--')) throw new Error(`Provide a value for ${flag}.`);
    if (flag === '--device') options.device = value.toUpperCase();
    if (flag === '--simulator') options.simulator = value.toUpperCase();
    if (flag === '--configuration') options.configuration = value;
    if (flag === '--output') options.output = path.resolve(value);
  }
  if (Boolean(options.device) === Boolean(options.simulator)) throw new Error('Supply exactly one destination: --device UDID_OR_UUID (preferred), or --simulator UUID.');
  const uuid = /^[0-9A-F]{8}-[0-9A-F]{4}-[0-9A-F]{4}-[0-9A-F]{4}-[0-9A-F]{12}$/;
  const udid = /^(?:[0-9A-F]{8}-[0-9A-F]{16}|[0-9A-F]{40})$/;
  if (options.device && !uuid.test(options.device) && !udid.test(options.device)) throw new Error('Supply the physical device UDID or CoreDevice UUID from xcrun devicectl list devices.');
  if (options.simulator && !uuid.test(options.simulator)) throw new Error('Supply the UUID of an already booted iOS simulator.');
  if (!['Debug', 'Release'].includes(options.configuration)) throw new Error('--configuration must be Debug or Release.');
  if (options.html5test && options.drawableAB) throw new Error('--html5test and --drawable-ab use separate fixtures; choose one.');
  options.output ??= path.join(root, options.device ? 'artifacts/ios-device-checks' : 'artifacts/ios-simulator-checks');
  return options;
}

export function selfTestArguments(options, runID) {
  return ['--self-test', '--self-test-run-id', runID,
    ...(options.html5test ? ['--html5test'] : []), ...(options.drawableAB ? ['--drawable-ab'] : [])];
}

export function validateReport(report, { simulator, runID, drawableAB = false }) {
  if (report?.platform !== 'iOS' || report.simulator !== simulator || report.runID !== runID || !Array.isArray(report.tests) || report.tests.length === 0) {
    throw new Error('The report must be a nonempty iOS self-test report matching this destination and run ID. Rebuild the Mantle-iOS scheme.');
  }
  const failed = report.tests.filter(test => test?.passed !== true);
  if (report.passed !== true || failed.length > 0) {
    const names = failed.map(test => String(test?.name ?? 'unnamed check')).slice(0, 20).join(', ');
    throw new Error(`iOS self-tests failed (${failed.length}/${report.tests.length})${names ? `: ${names}` : ': overall passed flag is false'}.`);
  }
  if (drawableAB) {
    const names = new Set(report.tests.map(test => test.name));
    const required = [2, 3].flatMap(count => {
      const prefix = `ios_spatial_frame_cadence_${count}_drawables`;
      return [prefix, `${prefix}_counter_matches_renderer`, `${prefix}_observes_each_drawable`];
    }).concat('ios_spatial_drawable_ab_restores_configuration');
    if (required.some(name => !names.has(name))) throw new Error('The report is missing drawable A/B measurements or restoration checks. Rebuild Mantle-iOS with --drawable-ab support.');
  }
  return report.tests.length;
}

async function command(program, args, output, logName, { timeoutMs = 120_000, allowFailure = false } = {}) {
  const logPath = path.join(output, logName);
  const stream = createWriteStream(logPath, { flags: 'w' });
  let logError, logged = 0, truncated = false, tail = '', stdout = '', stdoutBytes = 0;
  stream.on('error', error => { logError = error; });
  const result = await new Promise(resolve => {
    const child = spawn(program, args, { cwd: root, env: { ...process.env, CARGO_BUILD_JOBS: '1' }, stdio: ['ignore', 'pipe', 'pipe'] });
    let spawnError, timedOut = false;
    const timeout = setTimeout(() => { timedOut = true; child.kill('SIGTERM'); }, timeoutMs);
    let forceKill;
    timeout.unref();
    function outputChunk(chunk, isStdout) {
      const bytes = Buffer.byteLength(chunk);
      tail = (tail + chunk).slice(-8192);
      if (isStdout) {
        stdoutBytes += bytes;
        // All captured device inventory JSON is bounded; build output only needs a log.
        if (stdoutBytes <= maximumReportBytes) stdout += chunk;
      }
      const available = maximumLogBytes - logged;
      if (available > 0) {
        const buffer = Buffer.from(chunk);
        const part = buffer.subarray(0, available);
        stream.write(part); logged += part.length;
      }
      if (bytes > available) truncated = true;
    }
    child.stdout.setEncoding('utf8'); child.stderr.setEncoding('utf8');
    child.stdout.on('data', chunk => outputChunk(chunk, true));
    child.stderr.on('data', chunk => outputChunk(chunk, false));
    child.on('error', error => { spawnError = error; });
    child.on('exit', () => { clearTimeout(timeout); clearTimeout(forceKill); });
    // Keep a stuck command from exceeding its timeout after ignoring SIGTERM.
    forceKill = setTimeout(() => { if (timedOut) child.kill('SIGKILL'); }, timeoutMs + 5000);
    forceKill.unref();
    child.on('close', (code, signal) => {
      clearTimeout(timeout); clearTimeout(forceKill);
      resolve({ code, signal, timedOut, error: spawnError, stdout, stdoutBytes, tail });
    });
  });
  if (truncated) stream.write(`\n[Log capped at ${maximumLogBytes} bytes; final output follows.]\n${tail}`);
  await new Promise(resolve => { stream.end(resolve); });
  if (logError) throw new Error(`Could not write ${logPath}: ${logError.message}`);
  if ((result.code !== 0 || result.error || result.timedOut) && !allowFailure) {
    throw new Error(`${program} ${args[0] ?? ''} ${result.timedOut ? 'timed out' : `failed (${result.error?.message ?? result.code ?? result.signal})`}. See ${logPath}.\n${result.tail.trim()}`);
  }
  return result;
}

async function readReport(reportPath, runID) {
  try {
    const stat = await lstat(reportPath);
    if (!stat.isFile() || stat.isSymbolicLink()) throw new Error(`Self-test report is not a regular file: ${reportPath}`);
    if (stat.size > maximumReportBytes) throw new Error('Self-test report exceeds the 4 MiB admission limit.');
    if (stat.size === 0) return null;
    const report = JSON.parse(await readFile(reportPath, 'utf8'));
    return report.runID === runID ? report : null;
  } catch (error) {
    if (error.code === 'ENOENT') return null;
    throw error;
  }
}

async function copyFromDevice(options, source, destination, logName, allowFailure = false) {
  return command('xcrun', ['devicectl', 'device', 'copy', 'from', '--device', options.device,
    '--domain-type', 'appDataContainer', '--domain-identifier', bundleID,
    '--source', source, '--destination', destination, '--timeout', '10'], options.output, logName,
  { timeoutMs: 15_000, allowFailure });
}

async function freshReport(options, reportPath, runID) {
  const timeoutMs = options.html5test ? 150_000 : reportTimeoutMs;
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (options.device) {
      await rm(reportPath, { force: true });
      const result = await copyFromDevice(options, 'Documents/Artifacts/self-test.json', reportPath, 'report-copy.log', true);
      if (result.code === 0 && !result.error && !result.timedOut) {
        const report = await readReport(reportPath, runID);
        if (report) return report;
      }
    } else {
      const report = await readReport(reportPath, runID);
      if (report) return report;
    }
    await delay(options.device ? 2000 : 500);
  }
  throw new Error(`No report matching this run ID arrived within ${timeoutMs / 1000} seconds. Inspect Mantle on the selected ${options.device ? 'iPhone' : 'simulator'} and the launch/report-copy logs; the app remains installed for inspection.`);
}

async function copyArtifacts(source, output, report) {
  if (!Array.isArray(report.artifacts) || report.artifacts.length > 32 || report.artifacts.some(name => typeof name !== 'string' || !/^[a-zA-Z0-9_-]+\.png$/.test(name))) {
    throw new Error('The self-test artifact list is missing or invalid. Rebuild Mantle-iOS.');
  }
  const copied = [];
  let bytes = 0;
  for (const name of new Set(['self-test.json', ...report.artifacts])) {
    const sourcePath = path.join(source, name);
    const stat = await lstat(sourcePath);
    if (!stat.isFile() || stat.isSymbolicLink()) throw new Error(`Self-test artifact is not a regular file: ${name}`);
    bytes += stat.size;
    if (stat.size > 32 * 1024 * 1024 || bytes > 128 * 1024 * 1024) throw new Error('Self-test artifacts exceed the bounded copy budget (32 MiB/file, 128 MiB total).');
    const destination = path.join(output, name);
    if (path.resolve(sourcePath) !== path.resolve(destination)) await copyFile(sourcePath, destination);
    copied.push(name);
  }
  return copied.sort();
}

async function destination(options) {
  if (options.device) {
    const result = await command('xcrun', ['devicectl', 'list', 'devices', '--json-output', '-'], options.output, 'devices.log');
    if (result.stdoutBytes > maximumReportBytes) throw new Error('Device inventory exceeds the 4 MiB admission limit.');
    const devices = JSON.parse(result.stdout).result?.devices ?? [];
    const entry = devices.find(device => [device.identifier, device.properties?.hardware?.udid, device.hardwareProperties?.udid]
      .some(id => id?.toUpperCase() === options.device));
    const hardware = entry?.properties?.hardware ?? entry?.hardwareProperties;
    if (!entry || hardware?.platform !== 'iOS' || hardware?.reality !== 'physical' || !hardware?.udid) {
      throw new Error('The selected physical iOS device is not in Xcode’s inventory. Connect and unlock the iPhone, then complete pairing and Developer Mode setup. No simulator will be started.');
    }
    return `platform=iOS,id=${hardware.udid}`;
  }
  const result = await command('xcrun', ['simctl', 'list', 'devices', '--json'], options.output, 'simulators.log');
  if (result.stdoutBytes > maximumReportBytes) throw new Error('Simulator inventory exceeds the 4 MiB admission limit.');
  const inventory = JSON.parse(result.stdout);
  const entry = Object.entries(inventory.devices ?? {}).flatMap(([runtime, devices]) => devices.map(device => ({ ...device, runtime })))
    .find(device => device.udid?.toUpperCase() === options.simulator);
  if (!entry || !entry.runtime.includes('.iOS-') || entry.isAvailable === false || entry.state !== 'Booted') {
    throw new Error('The explicitly selected UUID must be an available, already booted iOS simulator. This runner will not create, boot or download one.');
  }
  return `platform=iOS Simulator,id=${options.simulator}`;
}

export async function main(args = process.argv.slice(2)) {
  const options = parseArguments(args);
  if (options.help) { console.log(usage); return; }
  if (process.platform !== 'darwin' || process.arch !== 'arm64') throw new Error('Run this prototype iOS check with arm64 Node.js on an Apple Silicon Mac.');
  await mkdir(options.output, { recursive: true });
  const runID = randomUUID();
  const temporary = path.join(options.output, `.device-transfer-${runID}`);
  const summaryPath = path.join(options.output, 'runner.json');
  const summary = { startedAt: new Date().toISOString(), runID, device: options.device, simulator: options.simulator,
    configuration: options.configuration, skippedBuild: options.skipBuild, html5test: Boolean(options.html5test), drawableAB: Boolean(options.drawableAB), passed: false };
  await writeFile(summaryPath, JSON.stringify(summary, null, 2) + '\n');
  try {
    console.log(`Checking selected ${options.device ? 'physical iPhone' : 'booted iOS simulator'}…`);
    const buildDestination = await destination(options);
    const derivedData = path.join(root, 'artifacts/xcode');
    const platform = options.device ? 'iphoneos' : 'iphonesimulator';
    const app = path.join(derivedData, 'Build/Products', `${options.configuration}-${platform}`, 'Mantle.app');
    if (!options.skipBuild) {
      console.log(`Building Mantle-iOS ${options.configuration} with one build job; log: ${path.join(options.output, 'build.log')}`);
      await command('xcodebuild', ['-workspace', path.join(root, 'Mantle.xcworkspace'), '-scheme', 'Mantle-iOS', '-configuration', options.configuration,
        '-destination', buildDestination, '-derivedDataPath', derivedData, '-jobs', '1', 'OTHER_SWIFT_FLAGS=$(inherited) -j1',
        ...(options.device ? ['-allowProvisioningUpdates'] : ['CODE_SIGNING_ALLOWED=NO']), 'build'], options.output, 'build.log', { timeoutMs: 20 * 60_000 });
    }
    try { await access(path.join(app, 'Info.plist')); }
    catch { throw new Error(`iOS app missing at ${app}. Rerun without --skip-build for ${options.configuration}.`); }
    let source;
    if (options.device) {
      console.log('Installing the signed app on the selected iPhone…');
      await command('xcrun', ['devicectl', 'device', 'install', 'app', '--device', options.device, app], options.output, 'install.log');
      source = temporary;
      await mkdir(source, { recursive: true });
      console.log(`Launching physical-device self-tests; waiting up to ${options.html5test ? 150 : 120} seconds for a matching run ID…`);
      await command('xcrun', ['devicectl', 'device', 'process', 'launch', '--device', options.device, '--terminate-existing',
        bundleID, ...selfTestArguments(options, runID)], options.output, 'launch.log');
    } else {
      console.log('Installing the app on the explicitly selected simulator…');
      await command('xcrun', ['simctl', 'install', options.simulator, app], options.output, 'install.log');
      const container = (await command('xcrun', ['simctl', 'get_app_container', options.simulator, bundleID, 'data'], options.output, 'container.log')).stdout.trim();
      if (!path.isAbsolute(container) || container.includes('\n')) throw new Error('simctl returned an invalid app data container path.');
      source = path.join(container, 'Documents/Artifacts');
      console.log('Launching simulator self-tests; waiting up to 120 seconds for a matching run ID…');
      await command('xcrun', ['simctl', 'launch', '--terminate-running-process', options.simulator, bundleID,
        ...selfTestArguments(options, runID)], options.output, 'launch.log');
    }
    const report = await freshReport(options, path.join(source, 'self-test.json'), runID);
    // Only fetch PNGs that this fresh report says were successfully written.
    // A bounded manifest prevents stale files or arbitrary container paths entering the result.
    if (options.device) {
      if (!Array.isArray(report.artifacts) || report.artifacts.length > 32 || report.artifacts.some(name => typeof name !== 'string' || !/^[a-zA-Z0-9_-]+\.png$/.test(name))) {
        throw new Error('The self-test artifact list is missing or invalid. Rebuild Mantle-iOS.');
      }
      let transferBytes = (await lstat(path.join(source, 'self-test.json'))).size;
      for (const name of new Set(report.artifacts)) {
        await copyFromDevice(options, `Documents/Artifacts/${name}`, path.join(source, name), `copy-${name}.log`);
        const stat = await lstat(path.join(source, name));
        transferBytes += stat.size;
        if (stat.size > 32 * 1024 * 1024 || transferBytes > 128 * 1024 * 1024) throw new Error('GPU captures exceed the copy budget (32 MiB/file, 128 MiB total).');
      }
    }
    summary.artifacts = await copyArtifacts(source, options.output, report);
    summary.tests = validateReport(report, { simulator: Boolean(options.simulator), runID, drawableAB: options.drawableAB });
    summary.passed = true;
    console.log(`Passed ${summary.tests} iOS ${options.device ? 'physical-device' : 'simulator'} checks. GPU captures and report: ${options.output}`);
  } catch (error) {
    summary.error = error.message;
    throw error;
  } finally {
    await rm(temporary, { recursive: true, force: true });
    summary.finishedAt = new Date().toISOString();
    await writeFile(summaryPath, JSON.stringify(summary, null, 2) + '\n');
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main().catch(error => { console.error(`iOS check: ${error.message}`); process.exitCode = 1; });
}
