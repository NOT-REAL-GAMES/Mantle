// Reference engine only: never used by the Mantle compatibility runtime.
import vm from 'node:vm';
import { readFileSync } from 'node:fs';
const maxSource = 1024 * 1024;
const names = ['Error','EvalError','RangeError','ReferenceError','SyntaxError','TypeError','URIError'];
const bounded = value => typeof value === 'string' ? value.slice(0, 2048) : undefined;
function exception(error, phase, prototypes = new Map()) {
  let valueType = error === null ? 'null' : typeof error;
  const code = error !== null && ['object','function'].includes(valueType) ? Object.getOwnPropertyDescriptor(error, 'code') : undefined;
  if (code && Object.hasOwn(code, 'value') && code.value === 'ERR_SCRIPT_EXECUTION_TIMEOUT') return { status: 'error', phase, category: 'resource', message: 'Node reference execution timeout' };
  let errorType;
  let reportedName;
  let message;
  if ((valueType === 'object' && error !== null) || valueType === 'function') {
    let current = error;
    const seen = new Set();
    for (let i = 0; current && i < 32 && !seen.has(current); i++) {
      seen.add(current);
      if (!errorType && prototypes.has(current)) errorType = prototypes.get(current);
      for (const key of ['name','message']) {
        const descriptor = Object.getOwnPropertyDescriptor(current, key);
        if (descriptor && Object.hasOwn(descriptor, 'value')) {
          if (key === 'name' && reportedName === undefined) reportedName = bounded(descriptor.value);
          if (key === 'message' && message === undefined) message = bounded(descriptor.value);
        }
      }
      current = Object.getPrototypeOf(current);
    }
  } else message = String(error).slice(0, 2048);
  if (phase.endsWith('_compile')) errorType = error instanceof SyntaxError ? 'SyntaxError' : errorType;
  return { status: 'error', phase, category: phase.endsWith('_compile') ? 'syntax' : 'runtime', ...(phase.endsWith('_compile') ? { compileStage: 'parser' } : {}), errorType, reportedName, message, valueType };
}
function realm() {
  const context = vm.createContext(Object.create(null));
  const prototypes = new Map(names.map(name => [vm.runInContext(`${name}.prototype`, context), name]));
  return { context, prototypes };
}
export function runNodeCase(request, timeout = 2000) {
  if (typeof request?.source !== 'string' || typeof request.harnessSource !== 'string' || !request.source.startsWith(request.harnessSource) || Buffer.byteLength(request.source) > maxSource) {
    return { status: 'error', phase: 'test_compile', category: 'protocol', message: 'Invalid or oversized combined source request' };
  }
  let combined;
  try { combined = new vm.Script(request.source, { filename: request.url }); }
  catch (error) {
    // A broken harness must not satisfy a negative merely because it also
    // breaks the combined Script. Prove parsing only; never execute it here.
    try { new vm.Script(request.harnessSource, { filename: request.url + '#harness-preflight' }); }
    catch (harnessError) { return exception(harnessError, 'harness_compile'); }
    return exception(error, 'test_compile');
  }
  let preflight;
  try { preflight = new vm.Script(request.harnessSource, { filename: request.url + '#harness-preflight' }); }
  catch (error) { return exception(error, 'harness_compile'); }
  const before = realm();
  try { preflight.runInContext(before.context, { timeout }); }
  catch (error) { return exception(error, 'harness_runtime', before.prototypes); }
  const test = realm();
  try { combined.runInContext(test.context, { timeout }); }
  catch (error) { return exception(error, 'test_runtime', test.prototypes); }
  return { status: 'ok', phase: 'complete' };
}
if (process.argv[1] === new URL(import.meta.url).pathname) {
  try {
    const input = readFileSync(0);
    if (input.length > 8 * 1024 * 1024) throw new Error('Input byte limit exceeded');
    const request = JSON.parse(input.toString('utf8'));
    if (Array.isArray(request.batch)) {
      if (request.batch.length < 1 || request.batch.length > 8) throw new Error('Batch must contain 1..8 cases');
      console.log(JSON.stringify({ results: request.batch.map(entry => runNodeCase(entry)) }));
    } else console.log(JSON.stringify(runNodeCase(request)));
  } catch (error) {
    console.log(JSON.stringify({ status: 'error', phase: 'test_compile', category: 'protocol', message: String(error.message).slice(0, 2048) }));
  }
}
