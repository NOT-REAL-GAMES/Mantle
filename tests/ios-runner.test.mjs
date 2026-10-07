import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { parseArguments, selfTestArguments, reportWaitTimeout, validateReport, validateTest262Summary } from '../scripts/check-ios.mjs';
import { manifest } from '../tools/test262-es2025/corpus.mjs';
const nativePackage = JSON.parse(readFileSync(new URL('../tools/test262-es2025/native-package.json', import.meta.url), 'utf8'));

const device = '00008130-0012345678901234';

test('iOS drawable comparison forwards the opt-in flag and fresh run identity', () => {
  const options = parseArguments(['--device', device, '--configuration', 'Release', '--skip-build', '--drawable-ab']);
  assert.equal(options.device, device);
  assert.equal(options.configuration, 'Release');
  assert.equal(options.skipBuild, true);
  assert.equal(options.drawableAB, true);
  assert.deepEqual(selfTestArguments(options, 'fresh-run'), ['--self-test', '--self-test-run-id', 'fresh-run', '--drawable-ab']);
});

test('iOS comparison keeps explicit destination and duplicate-option restrictions', () => {
  assert.throws(() => parseArguments(['--drawable-ab']), /exactly one destination/);
  assert.throws(() => parseArguments(['--device', device, '--drawable-ab', '--drawable-ab']), /Duplicate option/);
  assert.throws(() => parseArguments(['--device', device, '--simulator', '11111111-2222-3333-4444-555555555555', '--drawable-ab']), /exactly one destination/);
});

test('iOS drawable comparison cannot select the unrelated live checklist fixture', () => {
  for (const flags of [['--drawable-ab', '--html5test'], ['--html5test', '--drawable-ab']]) {
    assert.throws(() => parseArguments(['--device', device, ...flags]), /separate fixtures/);
  }
});

test('ordinary and HTML5test iOS launch arguments do not enable drawable overrides', () => {
  assert.deepEqual(selfTestArguments(parseArguments(['--device', device]), 'ordinary'), ['--self-test', '--self-test-run-id', 'ordinary']);
  assert.deepEqual(selfTestArguments(parseArguments(['--device', device, '--html5test']), 'live'), ['--self-test', '--self-test-run-id', 'live', '--html5test']);
});

test('drawable A/B runs reject a passing ordinary report from an older app', () => {
  const report = { platform: 'iOS', simulator: false, runID: 'fresh', passed: true,
    tests: [{ name: 'ios_spatial_frame_cadence', passed: true }] };
  const context = { simulator: false, runID: 'fresh', drawableAB: true };
  assert.throws(() => validateReport(report, context), /missing drawable A\/B/);
  report.tests = [2, 3].flatMap(count => {
    const prefix = `ios_spatial_frame_cadence_${count}_drawables`;
    return [prefix, `${prefix}_counter_matches_renderer`, `${prefix}_observes_each_drawable`].map(name => ({ name, passed: true }));
  });
  assert.throws(() => validateReport(report, context), /missing drawable A\/B/);
  report.tests.push({ name: 'ios_spatial_drawable_ab_restores_configuration', passed: true });
  assert.equal(validateReport(report, context), 7);
});

test('live Test262 forwards its explicit mode and extends only its report deadline', () => {
  for (const destination of [['--device', device], ['--simulator', '11111111-2222-3333-4444-555555555555']]) {
    const options = parseArguments([...destination, '--test262', '--configuration', 'Release', '--skip-build']);
    assert.deepEqual(selfTestArguments(options, 'suite-run'), ['--self-test', '--self-test-run-id', 'suite-run', '--test262']);
    assert.equal(options.test262, true);
    assert.equal(reportWaitTimeout(options), 7_230_000);
  }
  assert.equal(reportWaitTimeout({}), 120_000);
  assert.equal(reportWaitTimeout({ html5test: true }), 150_000);
  assert.equal(reportWaitTimeout({ drawableAB: true }), 120_000);
});

test('live Test262 keeps destination, duplicate and mutually exclusive fixture restrictions', () => {
  assert.throws(() => parseArguments(['--test262']), /exactly one destination/);
  assert.throws(() => parseArguments(['--device', device, '--test262', '--test262']), /Duplicate option/);
  for (const flags of [['--test262', '--html5test'], ['--drawable-ab', '--test262'], ['--test262', '--drawable-ab']]) {
    assert.throws(() => parseArguments(['--device', device, ...flags]), /separate fixtures/);
  }
});

function test262Report() {
  const names = ['test262_native_session_ready', 'test262_native_run_button', 'test262_running_gpu_capture',
    'test262_live_progress', 'test262_full_primary_suite_completed', 'test262_case_counts_conserved',
    'test262_final_gpu_capture', 'test262_filter_button', 'test262_pagination_buttons'];
  return { platform: 'iOS', simulator: false, runID: 'fresh', passed: true,
    tests: names.map(name => ({ name, passed: true })),
    test262: { ...modernProvenance(), state: 'complete', running: false, completed: 80410, total: 80410, pending: 0,
      counts: { pass: 70000, fail: 9300, unsupported: 1000, resource: 50, timeout: 20, harness: 38, internal: 1, verification: 1, protocol: 0 },
      runId: 'native-fresh-run', environment: { timeZone: 'Atlantic/Reykjavik', secondsFromGMT: 0, locale: 'en_IS', platform: 'iOS' } } };
}

const test262Context = { simulator: false, runID: 'fresh', test262: true };

test('live Test262 accepts honest nonpass conformance results with complete native execution evidence', () => {
  assert.equal(validateReport(test262Report(), test262Context), 9);
  const old = test262Report(); old.tests = [{ name: 'ordinary_fixture', passed: true }];
  assert.throws(() => validateReport(old, test262Context), /missing live Test262/);
});

test('live Test262 rejects partial, active, malformed or unaccounted execution reports', () => {
  for (const change of [snapshot => { snapshot.state = 'cancelled'; }, snapshot => { snapshot.running = true; },
    snapshot => { snapshot.pending = 1; snapshot.completed--; }, snapshot => { snapshot.counts.pass--; },
    snapshot => { snapshot.counts.pass = -1; }, snapshot => { snapshot.counts.fake = 0; },
    snapshot => { snapshot.counts.pass = 9999.5; }, snapshot => { snapshot.counts = []; }]) {
    const report = test262Report(); change(report.test262);
    assert.throws(() => validateReport(report, test262Context), /complete all 80410/);
  }
});

function modernProvenance() {
  return { fullRun: true, freshRealms: true, edition: 2025, testSources: 42126, resources: 242,
    corpusCommit: manifest.commit, testTreeSHA256: manifest.test.sha256, harnessTreeSHA256: manifest.harness.sha256,
    specificationSHA256: manifest.specification.sha256, headerSHA256: nativePackage.headerSHA256,
    bodySHA256: nativePackage.bodySHA256, scopePolicySHA256: nativePackage.scopePolicySHA256,
    scope: 'es2025', scopePolicy: 'es2025-frozen-edition16-v1', variantPolicy: 'strict-sloppy-raw-module-v1',
    harnessPolicy: 'modern-separate-scripts-v2', negativePolicy: 'modern-phase-and-intrinsic-identity-v2',
    profile: { fuel: 10_000_000, activeMilliseconds: 2000, heapBytes: 16 * 1024 * 1024 },
    caseDeadline: { activeMilliseconds: 6000, cooperative: true }, reportBytes: 20000, reportLimitBytes: 128 * 1024 * 1024,
    diagnosticMemory: { retainedUIBytes: 2 * 1024 * 1024, uiLimitBytes: 64 * 1024 * 1024,
      sourceBufferBytes: 0, peakSourceBufferBytes: 1024 * 1024, sourceBufferLimitBytes: 16 * 1024 * 1024,
      uiReasonLimitBytes: 256, accounting: 'Separate bounded diagnostic buffers' } };
}
function test262Summary(snapshot) { return structuredClone(snapshot); }

test('live Test262 raw summary preserves pin, production limits, environment and run identity', () => {
  const snapshot = test262Report().test262;
  assert.doesNotThrow(() => validateTest262Summary(test262Summary(snapshot), snapshot));
  for (const change of [summary => { summary.corpusCommit = 'old'; }, summary => { summary.bodySHA256 = ''; },
    summary => { summary.bodySHA256 = 'a'.repeat(64); }, summary => { summary.headerSHA256 = 'a'.repeat(64); },
    summary => { summary.scopePolicySHA256 = 'a'.repeat(64); }, summary => { summary.testTreeSHA256 = 'a'.repeat(64); },
    summary => { summary.harnessTreeSHA256 = 'a'.repeat(64); }, summary => { summary.specificationSHA256 = 'a'.repeat(64); },
    summary => { summary.edition = 5; }, summary => { summary.testSources--; }, summary => { summary.resources--; },
    summary => { summary.harnessPolicy = 'legacy-exact-concatenation-with-independent-preflight-v1'; },
    summary => { summary.negativePolicy = 'phase-and-intrinsic-identity-v1'; }, summary => { summary.variantPolicy = 'sloppy-only'; },
    summary => { summary.fullRun = false; }, summary => { summary.freshRealms = false; },
    summary => { summary.profile.fuel++; }, summary => { summary.profile.heapBytes *= 2; },
    summary => { summary.caseDeadline.cooperative = false; }, summary => { summary.scope = 'sample'; },
    summary => { summary.runId = 'older-run'; }, summary => { summary.environment.timeZone = 'UTC'; },
    summary => { summary.environment.secondsFromGMT = 100000; }, summary => { delete summary.environment; }]) {
    const summary = test262Summary(snapshot); change(summary);
    assert.throws(() => validateTest262Summary(summary, snapshot), /pinned full suite/);
  }
  const mismatch = test262Summary(snapshot); mismatch.counts.pass--; mismatch.counts.fail++;
  assert.throws(() => validateTest262Summary(mismatch, snapshot), /counts differ/);
});

test('live Test262 rejects historical snapshots and unbounded diagnostic evidence', () => {
  for (const change of [snapshot => { snapshot.edition = 5; }, snapshot => { snapshot.scope = 'primary'; },
    snapshot => { delete snapshot.headerSHA256; }, snapshot => { delete snapshot.diagnosticMemory; },
    snapshot => { snapshot.reportBytes = snapshot.reportLimitBytes + 1; }, snapshot => { snapshot.reportLimitBytes *= 2; },
    snapshot => { snapshot.diagnosticMemory.retainedUIBytes = 64 * 1024 * 1024 + 1; },
    snapshot => { snapshot.diagnosticMemory.uiLimitBytes *= 2; }, snapshot => { snapshot.diagnosticMemory.sourceBufferBytes = 1; },
    snapshot => { snapshot.diagnosticMemory.peakSourceBufferBytes = 16 * 1024 * 1024 + 1; },
    snapshot => { snapshot.diagnosticMemory.sourceBufferLimitBytes *= 2; },
    snapshot => { snapshot.diagnosticMemory.uiReasonLimitBytes++; },
    snapshot => { snapshot.diagnosticMemory.retainedUIBytes = -1; }]) {
    const report = test262Report(); change(report.test262);
    assert.throws(() => validateReport(report, test262Context), /pinned full suite/);
    const snapshot = test262Report().test262;
    const summary = test262Summary(snapshot); change(summary);
    assert.throws(() => validateTest262Summary(summary, snapshot), /pinned full suite/);
  }
  const old = test262Report(); old.test262.total = old.test262.completed = 11552;
  old.test262.counts = { pass: 11552 };
  assert.throws(() => validateReport(old, test262Context), /complete all 80410/);
});
