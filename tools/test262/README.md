# Legacy ES5 Test262 baseline

This runner measures the JavaScript compatibility lane with unchanged upstream
ES5/ES5.1 tests. It does not execute tests through a native JavaScript adapter,
add polyfills, or claim browser API coverage. Node is a separate reference run.

The corpus is pinned to tc39/test262's `es5-tests` branch at
`7da91bceb9ce7613f87db47ddd1292a2dda58b42`, verified against `git ls-remote` on
2026-10-07. [manifest.json](manifest.json) records the commit, suite Git tree,
SHA-256 of every suite file through a sorted aggregate, individual harness and
metadata-tool hashes, and scope counts. [LICENSE.test262](LICENSE.test262)
retains the upstream Ecma BSD license. The checkout and results live in ignored
`vendor/` and `artifacts/`; the corpus is not copied into source control.

## Reproduce

Run from the repository root, using its pinned toolchain and existing cache:

```sh
node tools/test262/prepare.mjs
CARGO_BUILD_JOBS=1 cargo build --locked --release -p rustscript-js --example test262
node tools/test262/run.mjs --output artifacts/test262-es5/current
node tools/test262/run.mjs --engine node --output artifacts/test262-es5/node --compare artifacts/test262-es5/current
node tools/test262/compare.mjs artifacts/test262-es5/current artifacts/test262-es5/node
node --test tests/test262-runner.test.mjs
```

Preparation fetches the exact commit into a new cache. An existing different
revision or modified suite/harness is rejected, never reset. The runner verifies
all pinned bytes before every run. `--driver PATH` selects a saved binary; its
SHA-256 is recorded, so the original baseline can survive later implementation
changes. Preserve `summary.json`, `results.jsonl`, and that binary together.
A full run may take several minutes. One worker executes at a time. Do not run a
second compiler or native build on the development Mac while building the driver.

`--limit N` explicitly creates a partial run with `fullRun: false`.
`--unmarked both` adds the optional strict variants; `--scope bestPractice` and
`--scope intl402` run separate suites and never change the primary denominator.
`--timeout-ms N` changes only the parent's process deadline (default 6000 ms,
maximum 60000 ms), not Mantle's production compiler/VM limits.

## Live browser fixture

Open `mantle://fixture/test262/index.html`, or choose **Run live Test262** from
the counter fixture. **Run suite** starts the same 11,552 primary variants on
that device. A serial background worker executes the incremental shared runner
inside the app, with fresh preflight/test realms per case. No Node runtime,
JavaScript native-call adapter, stored scores, polyfills or source rewrites are
involved. The fixture uses trusted native diagnostics to update its document;
remote pages receive no test-runner or filesystem capability.

Counts distinguish pass, fail, unsupported, resource, timeout, harness and runner
errors. Pending tests stay untested. **Show non-passes**, **Previous** and **Next**
provide bounded ten-case pages. **Stop** preserves completed results; navigation
cancels the session. iOS backgrounding pauses between runner steps. A stop cannot
forcibly interrupt an individual compiler/native-builtin call.

The package generator verifies the original pin before creating
`artifacts/test262-es5/browser-pack/{test262.jsonl,LICENSE.test262}`. Both native
build paths bundle these files; the service checks pinned body and harness hashes
before execution. The package contains source, not results. One active native
worker also serializes latest-report writes across windows and navigation.

Normal runs keep bounded latest-run `summary.json` and `results.jsonl` files in
Mantle's cache. The native diagnostic harness puts them beside its GPU captures:

```sh
MANTLE_REPORT_DIR="$PWD/artifacts/test262-es5/live-macos" \
  artifacts/Mantle.app/Contents/MacOS/Mantle --self-test --offscreen-test --test262
node scripts/check-ios.mjs --device YOUR-IPHONE-UDID-OR-COREDEVICE-UUID \
  --configuration Release --test262 --output artifacts/test262-es5/live-iphone
```

The native six-second deadline measures cooperative active work across a case;
it differs from the CLI's six-second parent-process deadline. Production JS
limits remain 10 million units, two seconds active CPU and 16 MiB accounted VM
heap per job. A stalled native call or process crash cannot be recovered in this
in-process fixture; an incomplete report is never a successful full run. Raw
case reports are capped at 128 MiB. The UI's peak VM heap is not total process
memory or compiler allocation. Device timezone/locale are retained in native
reports; the CLI fixes `TZ=UTC`, so compare environments as well as categories.
Native Debug and Release timing outcomes may differ without a semantic change.

## Scope and source preparation

The primary scope has **11,552 files** in `annexB` and `ch06` through `ch15`:
646 `@onlyStrict`, 406 `@noStrict`, and 10,500 unmarked tests. The original CLI's
`--unmarked_default non_strict` policy gives **11,552 variants**. Optional `both`
gives 22,052. The 20 nonnormative `bestPractice` tests and 153 `intl402` tests are
reported separately. The upstream exclusion file contains only an unmatched
`example` ID; no primary tests are excluded.

`corpus.mjs` follows the pinned `parseTestRecord.py` and `test262.py`, including
presence-only flags, duplicate-attribute rejection, the initial metadata block,
and the untrimmed test body. Harness order is exactly `cth.js`, `sta.js`, `ed.js`,
`testBuiltInObject.js`, `testIntl.js`. Only the upstream-prescribed initial line
comment stripping and harness CRLF normalization are applied. The whole harness
and test form **one Script**, with the original `strict_mode` prefix and, for
strict variants, a leading `"use strict"` directive. Test directives are not
moved ahead of the harness. `$INCLUDE` remains the upstream no-op: those helpers
are already bundled in `sta.js`. The Intl helper file is part of the original
harness even though Intl tests are outside the ES5 scope.

## Classification and limits

The Rust driver receives one bounded JSON request containing the exact combined
`source`, its `harnessSource` prefix, a URL, strictness metadata, and test start
line. It compiles the combined Script first. Genuine parser/semantic syntax
failures remain visible before harness execution. Otherwise, an independent
fresh realm preflights the unchanged harness; a second fresh realm executes the
combined Script. The preflight realm and its state are discarded. This prevents
missing harness prerequisites from being mislabeled as thousands of test-body
failures, while preserving early-error tests. Unsupported lowering is not a
syntax-negative pass. Mantle's usual fuel, CPU, heap, parser and source limits
remain enabled; results include both preflight and actual runtime statistics.

The result categories are `pass`, `fail`, `unsupported`, `resource`, `harness`,
`verification`, `internal`, `protocol`, `timeout`, and `crash`. Harness failures
retain their underlying category and any combined compile failure. A failed
harness preflight means the test body was not exercised. A successful syntax
negative means an early error was correctly rejected, not that the runtime
harness worked. Every selected variant appears in JSONL; no unsupported or
resource outcome is removed from the denominator. Summaries are checkpointed
at 100-case intervals and declare completion only after the whole selected run.

Negative matching is deliberately safer than the legacy harness: the Python CLI
accepted any nonzero process exit, and `gs.js` weakened most named expectations
to any exception. Here named errors require the actual intrinsic error prototype,
not a mutable `name` string. `NotEarlyError` requires the sentinel Error/message;
its inverse pattern requires a real parser/semantic early error. Empty and `.`
negatives accept genuine intrinsic errors or primitive throws, but not assertion
helper objects. Lowering rejection, unsupported dynamic compilation, quota
exhaustion, harness failure, crashes, and malformed output never pass a negative.
The pinned corpus's untyped runtime negatives throw intrinsic errors or primitives.
Unknown future metadata is an explicit harness error.

Some currently unsupported runtime operations may still throw ordinary guest
TypeErrors because the VM has not yet distinguished every missing API from a
standard TypeError. The baseline exposes those errors and does not infer feature
support merely from a named-negative pass. Review targeted semantic regressions
before treating a newly passing cluster as implemented compatibility.

Node runs the same untouched prepared source in fresh `vm` contexts, with a
2000 ms limit for each preflight/execution. Eight independent cases share only a
worker process to reduce startup overhead; realms never share state. The parent
deadline covers the batch. A batch failure retries every case individually, so
later cases are not discarded. One case/process remains the Mantle policy.
Node's environment is recorded and `TZ=UTC` is fixed in both modes. Its modern
semantics, context proxy behavior, and environment can differ from ES5; the
comparison matrix reports raw paired categories and **never excludes Node
failures** or changes Mantle's raw counts. Node is not an ES5 correctness oracle.

The initial untouched Mantle harness is known to require Date methods beyond the
previous HTML5test slice (notably `getTimezoneOffset`). Keep that original result
before implementing prerequisites and rerunning; do not trim the harness to make
a compatibility percentage look better.

## Recorded initial runs (2026-10-07)

All three runs below completed the same 11,552 primary variants, unchanged corpus,
UTC timezone, and production Mantle limits. The baseline was frozen before any
new Date prerequisites were installed. It is not replaced by the second run.

| Run | Pass | Fail | Harness blocked | Unsupported | Resource | Parent timeout |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Original Mantle | 278 | 0 | 11,272 | 0 | 0 | 2 |
| Mantle with Date accessors | 8,787 | 2,476 | 0 | 233 | 56 | 0 |
| Node 18.16.1 reference | 11,212 | 333 | 0 | 0 | 2 | 5 |

Original Mantle's 278 passes are all syntax negatives; they do not demonstrate
harness/runtime execution. Its two parent timeouts reached the usual Date
harness blocker when retried individually in 22.76 ms and 13.57 ms with the same
6000 ms deadline. The retries are separate evidence; original raw counts stay
unchanged. Node's five parent timeouts are old array tests with infinite lengths;
modern array length conversion can make these impractically long. Its failures
also include changed Unicode rules and vm-context global-property behavior.

The Date-accessor run and Node share 8,744 passes. There are 2,203 Mantle-fail /
Node-pass pairs, 227 unsupported / Node-pass pairs and 38 resource / Node-pass
pairs. Conversely, 42 Mantle passes pair with Node failures, and one with a Node
timeout. These comparisons guide investigation; they do not remove tests or
establish that either implementation is correct on a disagreement.

Local evidence is in `artifacts/test262-es5/{baseline,date-accessors,node}/`,
`baseline-timeout-retries.json`, `baseline-vs-node.json`, and
`date-accessors-vs-node.json`. Frozen original driver SHA-256:
`b57b676df3c315f92776309396df9139431ac176960be007b5656b51b2a8b89f`;
Date-accessor driver SHA-256:
`643dd1f6f970a13b59fef7069a19be012d5cff9acdf1cce16147c919d671d495`.
Optional both-mode, best-practice and Intl runs remain unexecuted in this initial
baseline. No Apple build or device result is implied by these command-line runs.

The recorded initial reports above used the first runner revision. They remain
unchanged. Tooling revision 2 additionally proves that the harness alone parses
before accepting a combined-source syntax negative; the pinned harness parses
in both strictness modes, so this safeguard does not invalidate the recorded
reference. New reports contain `harnessSyntaxProof: true` and a `tooling` inventory
with SHA-256 for every `.mjs` runner/helper module plus a sorted aggregate digest.
The original reports do not retroactively claim those extra fields or checks.

## First implementation checkpoint

After the Date, intrinsic metadata, Script grammar, strict-eval and array
descriptor fixes, the complete version-2 run records **9,503 pass, 1,762 fail,
233 unsupported, 53 resource, and one parent timeout**: **82.26%** of 11,552,
716 more passes than the first harness-unblocked run. No test is excluded. The
one timeout (`ch11/11.12/S11.12_A3_T4.js`) passed separately under the same
deadline; the original full-run result remains a timeout. Node and Mantle share
9,460 passes, with 1,489 Mantle-fail / Node-pass pairs still unresolved.

Evidence: `artifacts/test262-es5/batch1`, `batch1-vs-node.json`,
`batch1-vs-date-accessors.json`, and `batch1-timeout-retries.json`.
Driver SHA-256:
`85809448eab6bec415f268c61b705509257325a7c3e134bd4f966636c02dd96a`.
Remaining gaps include descriptor accessors and coercion callbacks in native
builtins, `with`, identifier deletion, JSON and missing standard methods. ES5
parity is not complete. See [STATUS.md](../../docs/STATUS.md) for the separately
verified portable, Apple build, app and physical-device gates.

The native shell registers generic bundle and diagnostic roots once through
`mantle_native_resources`; the Rust embedding selects the known Test262 asset,
reads/verifies it and writes reports. `mantle_native_active` supplies lifecycle
state across navigation. This is trusted embedding setup, not a page filesystem
API. The legacy ES5 workflow below remains historical while the separately
pinned `tools/test262-es2025` workflow is developed.
