const phases = new Set(['input','complete','harness_compile','harness_runtime','test_compile','test_runtime']);
const categories = new Set(['syntax','unsupported','resource','runtime','verification','internal','protocol']);
const intrinsicErrors = new Set(['Error','EvalError','RangeError','ReferenceError','SyntaxError','TypeError','URIError']);
const primitiveThrows = new Set(['undefined','null','boolean','number','string','symbol','bigint']);
export const earlyErrorPattern = '^((?!NotEarlyError).)*$';

export function classifyResult(record, result) {
  if (!result || !['ok','error'].includes(result.status) || !phases.has(result.phase)) return { category: 'protocol', reason: 'Invalid driver result envelope' };
  if (result.status === 'ok' && result.phase !== 'complete') return { category: 'protocol', reason: 'Success did not complete the test' };
  if (result.status === 'error' && (!categories.has(result.category) || result.phase === 'complete')) return { category: 'protocol', reason: 'Invalid error phase/category' };
  if (result.phase.startsWith('harness_')) return { category: 'harness', reason: result.category };
  if (result.status === 'error' && ['unsupported','resource','verification','internal','protocol'].includes(result.category)) return { category: result.category, reason: result.message };
  const negative = Object.hasOwn(record, 'negative');
  if (!negative) return { category: result.status === 'ok' ? 'pass' : 'fail', reason: result.status === 'ok' ? 'completed' : 'unexpected exception' };
  if (result.status === 'ok') return { category: 'fail', reason: 'Expected a guest exception, but the test completed' };
  const genuineSyntax = result.phase === 'test_compile' && result.category === 'syntax' && ['parser','semantic'].includes(result.compileStage) && result.errorType === 'SyntaxError';
  const genuineRuntime = result.phase === 'test_runtime' && result.category === 'runtime';
  if (!genuineSyntax && !genuineRuntime) return { category: 'unsupported', reason: 'Negative test did not produce a supported guest exception' };
  const expectation = record.negative.trim();
  let matches = false;
  if (expectation === earlyErrorPattern) matches = genuineSyntax;
  else if (expectation === 'NotEarlyError') matches = genuineRuntime && result.errorType === 'Error' && result.message === 'NotEarlyError';
  else if (intrinsicErrors.has(expectation)) matches = result.errorType === expectation;
  else if (expectation === '' || expectation === '.') {
    // Assertion-helper objects must not turn a negative into a pass. The pinned
    // corpus's untyped runtime negatives throw intrinsic errors or primitives.
    matches = genuineSyntax || (genuineRuntime && (intrinsicErrors.has(result.errorType) || primitiveThrows.has(result.valueType ?? result.thrown?.kind)));
  } else return { category: 'harness', reason: `Unsupported legacy negative metadata: ${expectation}` };
  return { category: matches ? 'pass' : 'fail', reason: matches ? 'expected guest exception' : 'Wrong exception kind or phase' };
}
