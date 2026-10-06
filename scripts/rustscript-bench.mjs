// This host-side benchmark driver is not a guest API or a native-call adapter.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { spawnSync } from 'node:child_process';

if (process.argv[2] === '--warm-worker') {
  const [, , , file, expected, warmupArg, sampleArg] = process.argv;
  const { run } = await import(pathToFileURL(file));
  const warmups = Number(warmupArg);
  const samples = Number(sampleArg);
  const executionNs = [];
  for (let iteration = 0; iteration < warmups + samples; iteration += 1) {
    const start = process.hrtime.bigint();
    const output = String(await run());
    const elapsed = Number(process.hrtime.bigint() - start);
    assert.equal(output, expected, 'incorrect JavaScript benchmark result');
    if (iteration >= warmups) executionNs.push(elapsed);
  }
  console.log(JSON.stringify({ runtime: 'node', version: process.version, output: expected, warmups, samples, executionNs }));
} else {
  await suite();
}

function child(executable, args, options = {}) {
  const result = spawnSync(executable, args, {
    encoding: 'utf8', timeout: 60_000, maxBuffer: 1024 * 1024, ...options,
  });
  if (result.error || result.status !== 0) {
    throw new Error(`${executable} ${args.join(' ')} failed: ${result.error ?? result.stderr ?? result.status}`);
  }
  return result.stdout.trim();
}

function distribution(values) {
  const ordered = [...values].sort((a, b) => a - b);
  const middle = Math.floor(ordered.length / 2);
  return {
    medianMs: (ordered.length % 2 ? ordered[middle] : (ordered[middle - 1] + ordered[middle]) / 2) / 1e6,
    minMs: ordered[0] / 1e6,
    p10Ms: ordered[Math.floor((ordered.length - 1) * 0.1)] / 1e6,
    p90Ms: ordered[Math.floor((ordered.length - 1) * 0.9)] / 1e6,
    maxMs: ordered.at(-1) / 1e6,
    samplesNs: values,
  };
}

async function suite() {
  const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
  const binary = process.env.RUSTSCRIPT_BIN ?? path.join(root, 'target/release/rustscript');
  const node = process.env.RUSTSCRIPT_NODE ?? process.execPath;
  const args = process.argv.slice(2);
  let warmups = 5;
  let samples = 20;
  for (let index = 0; index < args.length; index += 2) {
    const value = Number(args[index + 1]);
    assert.ok(Number.isInteger(value) && value > 0 && value <= 1000, 'sample counts must be 1–1000');
    if (args[index] === '--warmups') warmups = value;
    else if (args[index] === '--samples') samples = value;
    else throw new Error(`unknown option ${args[index]}`);
  }
  const sha256 = async (file) => createHash('sha256').update(await readFile(file)).digest('hex');
  const report = {
    generatedAt: new Date().toISOString(),
    machine: { platform: os.platform(), release: os.release(), arch: os.arch(), cpu: os.cpus()[0]?.model },
    runtimes: { rustscript: child(binary, ['--version']), rustc: child('rustc', ['--version'], { cwd: root }), node: child(node, ['--version']), binarySha256: await sha256(binary) },
    warmups, samples,
    method: {
      cold: 'Child-process launch through source loading, compilation and checked result output; fresh process for every sample.',
      warm: 'Source compiled/imported once per worker, then repeated fresh VM execution or JavaScript function calls; Rust VM verification and setup remain inside execution timing.',
      limitations: 'Synthetic workloads, no CPU isolation, VM resource accounting enabled, JavaScript JIT enabled. Timer test includes host timer scheduling. Diagnostic arithmetic control is not a JavaScript native bridge or browser proof.',
      ratio: 'JavaScript median divided by Rustscript median; greater than 1 means Rustscript faster for that workload only.',
    },
    workloads: [],
  };
  const workloads = [
    ['numeric', '199990000'], ['records', '20000'], ['arrays', '8036'],
    ['allocation', '4000000'], ['tasks', '190'], ['diagnostic', '12502500'],
  ];
  for (const [name, expected] of workloads) {
    const rustFile = path.join(root, `benchmarks/rustscript/${name}.rts`);
    const jsFile = path.join(root, `benchmarks/rustscript/${name}.mjs`);
    const extra = name === 'diagnostic' ? ['--allow-diagnostic'] : [];
    const rustWarm = JSON.parse(child(binary, ['bench', rustFile, '--expect', expected, '--warmups', String(warmups), '--samples', String(samples), ...extra]));
    const jsWarm = JSON.parse(child(node, [fileURLToPath(import.meta.url), '--warm-worker', jsFile, expected, String(warmups), String(samples)]));
    const rustCold = [];
    const jsCold = [];
    const runCold = (runtime, destination) => {
      const start = process.hrtime.bigint();
      const output = runtime === 'rustscript'
        ? child(binary, ['run', rustFile, ...extra])
        : child(node, [path.join(root, 'benchmarks/rustscript/run-js.mjs'), jsFile]);
      const elapsed = Number(process.hrtime.bigint() - start);
      assert.equal(output, expected, `incorrect ${runtime} cold result for ${name}`);
      destination.push(elapsed);
    };
    for (let iteration = 0; iteration < warmups + samples; iteration += 1) {
      const rust = iteration < warmups ? [] : rustCold;
      const js = iteration < warmups ? [] : jsCold;
      // Alternate order to reduce a consistent first/second process bias.
      if (iteration % 2) { runCold('node', js); runCold('rustscript', rust); }
      else { runCold('rustscript', rust); runCold('node', js); }
    }
    const warm = { rustscript: distribution(rustWarm.executionNs), javascript: distribution(jsWarm.executionNs) };
    const cold = { rustscript: distribution(rustCold), javascript: distribution(jsCold) };
    const result = {
      name, category: name === 'diagnostic' ? 'diagnostic-host-control' : 'language', expected,
      sourceSha256: { rustscript: await sha256(rustFile), javascript: await sha256(jsFile) },
      warm, cold, instructions: rustWarm.instructions, peakHeapBytes: rustWarm.peakHeapBytes,
      javascriptOverRustscript: { warm: warm.javascript.medianMs / warm.rustscript.medianMs, cold: cold.javascript.medianMs / cold.rustscript.medianMs },
    };
    report.workloads.push(result);
    console.log(`${name}: warm Rustscript ${warm.rustscript.medianMs.toFixed(3)} ms / JS ${warm.javascript.medianMs.toFixed(3)} ms; cold Rustscript ${cold.rustscript.medianMs.toFixed(3)} ms / JS ${cold.javascript.medianMs.toFixed(3)} ms`);
  }
  const output = path.resolve(process.env.RUSTSCRIPT_BENCH_REPORT ?? path.join(root, 'artifacts/rustscript-bench.json'));
  await mkdir(path.dirname(output), { recursive: true });
  await writeFile(output, `${JSON.stringify(report, null, 2)}\n`);
  console.log(`Benchmark report: ${output}`);
}
