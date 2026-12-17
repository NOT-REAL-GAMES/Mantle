import { readFileSync, existsSync, mkdirSync, readdirSync, statSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { resolve, dirname, isAbsolute } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const pin = JSON.parse(readFileSync(resolve(root, 'engine/servo.json'), 'utf8'));
if (!/^[a-f0-9]{40}$/.test(pin.revision) || pin.repository !== 'https://github.com/servo/servo.git' || pin.checkout !== 'vendor/servo') throw new Error('Invalid engine pin');
const checkout = resolve(root, pin.checkout);

export const usage = 'Usage: node scripts/servo.mjs checkout|bootstrap|build|run [mach options] [URL]';

// Host platforms on which the pinned Servo revision documents a desktop build.
// macOS keeps its existing Xcode prerequisite; Linux uses Servo's own bootstrap.
export const supportedPlatforms = Object.freeze({
  darwin: Object.freeze({
    label: 'macOS',
    prerequisites: Object.freeze(['xcodebuild']),
    hints: Object.freeze({
      xcodebuild: 'Install full Xcode and select it with xcode-select.',
    }),
  }),
  linux: Object.freeze({
    label: 'Linux',
    prerequisites: Object.freeze(['uv', 'rustup']),
    hints: Object.freeze({
      uv: 'Install uv: curl -LsSf https://astral.sh/uv/install.sh | sh (./mach runs through uv).',
      rustup: 'Install Rustup: curl --proto \'=https\' --tlsv1.2 -sSf https://sh.rustup.rs | sh. Servo uses its own pinned toolchain.',
    }),
  }),
});

export function platformSupport(platform = process.platform) {
  const support = Object.hasOwn(supportedPlatforms, platform) ? supportedPlatforms[platform] : undefined;
  if (!support) {
    const labels = Object.values(supportedPlatforms).map(entry => entry.label).join(' and ');
    throw new Error(`Servo feasibility commands support ${labels}; '${platform}' is not a supported host platform`);
  }
  return { platform, ...support };
}

// Servo's mach launcher is ./mach on every supported Unix host.
export function machCommand() {
  return './mach';
}

const releaseFlags = new Set(['--release', '-r', '--dev', '-d', '--prod', '-p']);

// Map a Mantle action to the pinned Servo mach arguments. Extra arguments are
// forwarded to mach unchanged (for example `build --release`). For `run`, a
// trailing HTTP(S) URL is moved after mach options because mach treats
// positional arguments after the URL as pass-through Servo parameters.
export function machArguments(action, extra = [], platform = process.platform) {
  platformSupport(platform);
  if (action === 'bootstrap') return ['bootstrap', ...extra];
  if (action === 'build') return ['build', ...extra];
  if (action === 'run') {
    const rest = [];
    let url = 'http://127.0.0.1:8178/';
    let seenUrl = false;
    for (const arg of extra) {
      let protocol;
      try { protocol = new URL(arg).protocol; } catch { protocol = undefined; }
      if (['http:', 'https:'].includes(protocol)) {
        if (seenUrl) throw new Error('Expected a single HTTP(S) URL');
        url = arg; seenUrl = true;
      } else if (!arg.startsWith('-')) {
        throw new Error('Expected an HTTP(S) URL');
      } else rest.push(arg);
    }
    return ['run', ...rest, url];
  }
  throw new Error(usage);
}

export function requestedProfile(extra = []) {
  if (extra.some(arg => arg === '--release' || arg === '-r')) return true;
  if (extra.some(arg => releaseFlags.has(arg))) return false;
  return undefined;
}

// Candidate servoshell locations, matching Servo's get_binary_path for native
// desktop builds: <target dir>/<debug|release>/servoshell, honouring CARGO_TARGET_DIR.
export function servoBinaryCandidates({ checkoutDir = checkout, env = process.env, release } = {}) {
  const configured = env.CARGO_TARGET_DIR;
  const targetDir = configured ? (isAbsolute(configured) ? configured : resolve(checkoutDir, configured)) : resolve(checkoutDir, 'target');
  const profiles = release === true ? ['release'] : release === false ? ['debug'] : ['debug', 'release'];
  return profiles.map(profile => resolve(targetDir, profile, 'servoshell'));
}

export function findServoBinary(options = {}) {
  return servoBinaryCandidates(options).find(path => existsSync(path) && statSync(path).isFile());
}

function run(command, args, cwd = checkout, capture = false) {
  const result = spawnSync(command, args, { cwd, stdio: capture ? 'pipe' : 'inherit', encoding: 'utf8', shell: false });
  if (result.error || result.status !== 0) throw new Error(result.error?.message ?? `${command} exited ${result.status}: ${result.stderr ?? ''}`);
  return result.stdout?.trim();
}

function missingPrerequisites(support) {
  return support.prerequisites.filter(tool => {
    const probe = spawnSync(tool, ['--version'], { stdio: 'ignore', shell: false });
    return Boolean(probe.error) || probe.status !== 0;
  });
}

export function main(argv = process.argv.slice(2), platform = process.platform) {
  const [action, ...extra] = argv;
  if (!['checkout', 'bootstrap', 'build', 'run'].includes(action)) throw new Error(usage);
  if (action === 'checkout') {
    if (extra.length) throw new Error(usage);
    if (existsSync(checkout) && !existsSync(resolve(checkout, '.git'))) {
      if (readdirSync(checkout).length) throw new Error('Refusing to replace an existing non-Git directory');
    }
    mkdirSync(checkout, { recursive: true });
    if (!existsSync(resolve(checkout, '.git'))) {
      run('git', ['init']); run('git', ['remote', 'add', 'origin', pin.repository]);
    }
    if (run('git', ['remote', 'get-url', 'origin'], checkout, true) !== pin.repository) throw new Error('Existing checkout has another origin');
    if (run('git', ['status', '--porcelain'], checkout, true)) throw new Error('Preserve the existing engine changes before checkout');
    run('git', ['fetch', '--depth=1', 'origin', pin.revision]);
    run('git', ['checkout', '--detach', pin.revision]);
    return;
  }
  const support = platformSupport(platform);
  if (!existsSync(resolve(checkout, '.git'))) throw new Error(`No pinned Servo checkout at ${pin.checkout}. Run: node scripts/servo.mjs checkout`);
  if (run('git', ['rev-parse', 'HEAD'], checkout, true) !== pin.revision) throw new Error('Wrong Servo revision');
  const args = machArguments(action, extra, platform);
  const missing = missingPrerequisites(support);
  if (missing.length) {
    throw new Error(`Missing ${support.label} prerequisites for Servo: ${missing.join(', ')}.\n` +
      missing.map(tool => `  ${tool}: ${support.hints[tool]}`).join('\n'));
  }
  if (!existsSync(resolve(checkout, 'mach'))) throw new Error(`Pinned checkout is missing ./mach in ${pin.checkout}`);
  const release = requestedProfile(extra);
  if (action === 'run') {
    if (platform === 'linux' && !process.env.DISPLAY && !process.env.WAYLAND_DISPLAY && !extra.includes('--headless') && !extra.includes('-z')) {
      console.error('Note: no DISPLAY or WAYLAND_DISPLAY is set. Use `node scripts/servo.mjs run --headless [URL]` or run under a display (for example xvfb-run).');
    }
    const binary = findServoBinary({ release });
    if (!binary) {
      throw new Error('No Servo binary found. Build it first with: node scripts/servo.mjs build\nLooked for:\n' +
        servoBinaryCandidates({ release }).map(path => `  ${path}`).join('\n'));
    }
    console.error(`Using Servo binary: ${binary}`);
  }
  run(machCommand(), args);
  if (action === 'build') {
    const binary = findServoBinary({ release });
    console.error(binary ? `Servo binary: ${binary}` : 'Build finished, but no servoshell binary was found in the expected target directories.');
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    main();
  } catch (error) {
    console.error(error instanceof Error ? error.message : error);
    process.exit(1);
  }
}
