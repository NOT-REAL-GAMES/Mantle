import test from 'node:test';
import assert from 'node:assert/strict';
import { parseArguments, selfTestArguments, validateReport } from '../scripts/check-ios.mjs';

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
