# Mantle implementation status

Date: 2026-10-16. Current continuation: shared macOS/iPhone arm64 prototype. The earlier Windows
baseline is retained below; it does not establish Servo or Apple runtime support.

## Atomics: fixed shared-storage foundation

The first implementation checkpoint adds a trusted Rust shared-memory kernel
and routes existing nonshared binary accesses through bounded copied-scalar,
chunk and ordered-byte APIs. The kernel uses uniform `AtomicU64` cells, explicit
byte order, SeqCst operations, no unsafe code and bounded masked-CAS retries.
Allocation admission precedes fallible payload reservation; initialization is
limited to 4 KiB per step, and canceled builders/final owners refund storage
after freeing it. Naturally aligned scalar accesses cannot tear. See
[SHARED_MEMORY.md](SHARED_MEMORY.md) for the implemented boundary and remaining
integration, including separate Arc/wrapper admission.

**JavaScript SharedArrayBuffer, Atomics, growable shared buffers, waiters and
Test262 agents remain absent.** The unchanged source-defined Atomics selection
contains **594 sources / 1,184 variants: 830 fail / 354 unsupported**, with zero
category or diagnostic changes. This checkpoint establishes storage machinery,
not JavaScript compatibility gains. The next work is VM/shared-buffer integration
and aggregate admission, followed by nonblocking Atomics, waiting and real agents.

All **1,763 Rust tests / 3,512 Node tests** pass, with two existing Rust ignores.
Fourteen new tests cover storage boundaries, raw NaN payloads, real concurrent
RMW totals/returned values, neighboring subwords, publication, aligned no-tear
access and admission/cancellation cleanup. Formatting, workspace/all-target
Clippy, WASM build/Clippy and the standalone native probe pass. The initial
517-test VM run passed with a deprecated test API warning; the revised candidate
uses the pinned Rust 1.99 API without suppression. Independent source reviews
found no concrete defects. The standalone probe remains separate from page-WASM.

The complete binary CLI selection runs **5,778 variants from 2,912 sources**:
**5,478 pass / 238 fail / 56 unsupported / 2 resource / 4 parent-wall timeouts**.
Those four formerly passing cases make its regression comparison fail; the raw
run and failed exit are preserved. Three repeats of both variants of all four
sources pass **24/24** with identical binary, sources and six-second parent wall
deadline. Their original timeout cause is not established.

The subsequent native macOS Release run completes **80,410/80,410** variants:
**71,257 pass / 3,523 fail / 5,427 unsupported / 134 harness / 69 resource**.
Every ordered ID/source/variant, category and semantic diagnostic matches
committed `cbefb6d`; all **71,257 prior passes remain**, with no native timeout,
internal, verification or protocol outcome. All 69 resource cases are retained.
The unchanged production profile is **10M units / 2 s active / 16 MiB heap**;
native cases retain their six-second active-work deadline. Native completion
does not retroactively relabel the separate CLI wall-timeout evidence. Active
work is **234.665 s**, versus 249.082 previously, with identical **6,200,127-byte**
peak VM heap; this uncontrolled observation establishes no speedup.

All five serial Apple builds pass: CLI macOS and Xcode macOS/iOS Debug/Release.
Both macOS fixture modes pass **199 assertions plus dispatch**; Release HTML5test
passes **15/15**, score **23/588**, maximum job **375,324 us**; native Test262 UI
checks pass **10/10**. These four native modes are offscreen. The prior Debug
HTML5test active-time failure remains unresolved and was not rerun here. Physical
iPhone testing remains pending: the device is unavailable, and no discovery,
installation, launch or simulator action occurred. Logical Release bundles,
including the corpus, measure **19.7374 MiB CLI / 22.6559 MiB macOS / 22.4768 MiB
iOS**, below 64 MiB. Startup/idle calibration was not repeated for this storage
checkpoint; prior measurements remain separately recorded below.

Evidence is under `artifacts/test262-es2025/atomics/`: `baseline-cbefb6d` binds
the complete source selections to the committed baseline; `foundation-01`
preserves the initial source/VM run; `foundation-02` contains portable results,
CLI runs, timeout investigation, native comparisons, source/orchestration hashes,
independent reviews and the final reproducible patch. Its verified source tree
is `76c3371aa4578a520f4a59942e23f54650635e4c`; the final patch adds this status
record. Existing Xcode-generated edits retain their hashes and stay excluded.
The agent admission audit identifies four children plus parent as a demonstrated
capacity requirement, with indefinite waits and broadcast acknowledgements still
requiring real scheduling. It is not a proven whole-program concurrency bound.
Browser-runtime, physical-device and worldwide-distribution gates remain open.

## Weak collections and Symbol reachability

WeakMap/WeakSet now use identity-only indexed storage and genuine ephemeron
collection, including object and nonregistered Symbol keys. Strong Symbol
tracing covers property keys, class records, suspended frames and queued calls.
Weak-entry GC indexes/event queues are pre-admitted; sparse arena scans and
lookup work consume the active job's existing budget. Cancelled-job cleanup
does not reopen that job's budget. Native host-object weak keys remain explicitly
unsupported. WeakRef, FinalizationRegistry, post-edition upsert APIs and
machine-code JIT are absent.

Final candidate-02 completes **80,410/80,410** native macOS Release variants:
**71,257 pass / 3,523 fail / 5,427 unsupported / 134 harness / 69 resource**,
with zero timeout, internal, verification or protocol outcomes. All **70,829
previous passes remain**, with **428 gains**, all formerly failing. Raw pass
share is **88.62%**, not ES2025 conformance or project completion. Ordered case
identities, sources, metadata, corpus and resource profile were checked against
committed `fedefe4`. No corpus, harness, verdict policy or resource ceiling changed.
All 69 prior resource cases remain resource, with unchanged diagnostics. Four
remaining Map/Set failures now reach absent WeakRef instead of absent WeakMap;
all changed diagnostics and counters remain in the supplemental comparison.

The preselected focus has **1,830 variants from 919 sources**, including all
edition-16 WeakMap/WeakSet cases and Map/Set/Symbol/adjacent controls. Its CLI run
records **1,629 pass / 158 fail / 42 unsupported / 1 parent-wall timeout**, against
1,202 / 586 / 42 previously. All 370 direct WeakMap/WeakSet variants other than
four foreign-realm cases pass. The Set variant that reached the six-second parent
wall deadline passes both variants in three isolated repeats and in the final
native run. The original timeout and failed comparison exit remain preserved;
subsequent passes do not retroactively change that focused report.

Portable verification passes **1,749 Rust tests / 3,512 Node tests**, with two
existing Rust ignores and no Node skips. Formatting, workspace/all-target
Clippy, WASM build/Clippy and the standalone native probe pass. All **34 local
semantic fixtures** pass in Release against both Node18 and Node24 observations,
with three explicitly labeled reference-version differences for Symbol weak
keys. The standalone probe does not establish the page-WASM native-import gate.
Development checks found and corrected seven cleanup regressions caused by
charging an exhausted job during collection; the revised VM suite passes 503
tests. Candidate-01's three Clippy unwrap failures and original source/results
remain saved; candidate-02 fixes them without warning suppression. Independent
static source and verification reviews found no concrete actionable defects.

All five serial Apple builds pass: command-line macOS, Xcode macOS Debug/Release
and generic-device iOS Debug/Release. Both macOS configurations pass **199 fixture
assertions plus dispatch**. Release HTML5test passes **15/15**, score **23/588**,
maximum job **403,153 us**. **Debug HTML5test still fails**, reaching **2,014,001 us**
at `base.js:773:57`; its 12 failed/blocked assertions remain recorded. Native
Test262 UI checks pass **10/10**. Completed Test262, nonpass-filter and HTML5test
score/final-category GPU readbacks were inspected. Native acceptance remains
four passed modes, one failed mode and five blocked physical modes. The iPhone
is unavailable; no device discovery, installation, launch or simulator was
attempted. Offscreen pixels do not establish physical presentation or touch.

Full-suite active work is **249.082 seconds**, versus **191.152** previously;
that increase is retained, and this uncontrolled run establishes no speedup.
Peak accounted VM heap is **6,200,127 bytes**, versus 6,186,994. Source buffers
peak at **2,771,357 bytes** and return to zero; retained diagnostic UI uses
**8,223,644 bytes**, separately from VM heap. The raw report is **91,267,307 bytes**.

Logical Release bundles including the corpus are **19.7370 MiB CLI / 22.6395 MiB
macOS / 22.4761 MiB iOS**, below **64 MiB**. Corpus plus license remain **7,897,161
bytes**, **33.27% of macOS / 33.51% of iOS**. All eight offscreen targets pass.
Ten fresh processes on the cached host yield **237.186 ms median first GPU
submission / 238.117 ms ready**, range **207.759–1,229.240 ms**, retaining the slow
sample. Blank/demo settled footprint is **36,914,136 / 41,747,416 bytes**; valid
30-second idle CPU is **0.04441% / 0.25605%** of one core. VM frame calls stay
**1 / 3**, GPU submissions **2 / 3**, textures **12,443,201 / 13,491,777 bytes** and
buffers **832 / 66,112 bytes**, excluding swapchain storage. These are offscreen
Metal 2x observations; saved FPS preferences are unchanged.

Evidence is under `artifacts/test262-es2025/weak-collections/`: `candidate-02`,
`apple-final-02`, `native-comparison-candidate-02.json`,
`native-check-summary-candidate-02-after-measure.json`, `timeout-investigation-01`,
`size-and-measurement-candidate-02.json`, `gpu-inspection-candidate-02.json` and `review`
identify final source and results. Earlier candidates and failed exits remain
preserved. Candidate-02 freezes 40 changed files and 584 source/build inputs;
its source tree is `65b5ec0432b6609e900b47b88645bc05850c851a`. The final reproducible
patch under `final/` includes this status record. Existing Xcode-generated files retain their
recorded hashes and are excluded. Browser-runtime, physical-device and worldwide
distribution gates remain separate and open.

The user's next priority is **SharedArrayBuffer and Atomics**. The source-defined
audit selects **1,184 variants from 594 sources**: 960 direct variants and 224
binary/reflection controls. The committed pre-weak baseline contains 830 fail /
354 unsupported; these counts are not a gain forecast. Implement real shared
storage across DataView/typed arrays, atomic operations, concurrent VM agents,
wait/notify, then waitAsync. Agent-group admission must bound aggregate memory
and work; waits need host wakeups, cancellation and complete thread teardown.
Browser Workers and browser exposure/isolation remain separate gates. The
architecture, source selection and pinned specification inconsistency audit are
saved under `artifacts/test262-es2025/atomics/`. This is the next implementation
milestone; no Atomics implementation or test gain is claimed here.

## Broad compatibility milestone: connected BigInt support

Exact BigInt primitives, yielding arithmetic and string conversion,
BigInt64Array/BigUint64Array and DataView BigInt accessors now run in the existing
bytecode interpreter. JSON, collections, property keys, descriptors and numeric
conversion share the primitive. Small values use inline storage; larger values
share immutable, accounted limbs. Work resumes in bounded chunks, and suspended
scratch ownership is released on completion, exceptions, cancellation and fatal
termination. No machine-code JIT or VM arithmetic dependency is added. Authored
Rustscript retains its execution behavior and limits.

Final candidate-03 completes **80,410/80,410** native macOS Release cases:
**70,829 pass / 3,951 fail / 5,427 unsupported / 134 harness / 69 resource**, with
zero timeout, internal, verification or protocol outcomes. All **67,975 previous
passes remain**, with **2,854 gains**: 2,652 formerly unsupported and 202 formerly
failing. Raw pass share is **88.08%**, not ES2025 conformance or project completion.
Original case identities, sources, metadata and package pins were validated
against committed `90e6efc`. Upstream tests, harness and production verdict policy
are unchanged. Limits remain ten million units, two seconds active work, 16 MiB
accounted VM heap, one million parser-work units and the six-second active-work
diagnostic case deadline.

Portable verification passes **1,728 Rust tests / 3,478 Node tests**, with two
existing Rust ignores and no Node skips. Formatting, workspace/all-target Clippy,
WASM build/Clippy and the standalone native probe pass. All **97 local semantic
cases** pass in Release against both Node18 and Node24 observations. These
include guarded positive behavior, coercion order, binary storage, string
conversion, arithmetic and constructor metadata. The standalone probe remains
separate from the browser page-WASM native-import gate. Failed development runs,
their corrections and raw exits remain under `development/portable-01` through
`portable-06` and the adjacent development logs.

Preliminary candidate-01's frozen **21,521-variant** focus records **19,545 pass /
1,467 fail / 503 unsupported / 6 resource**, retaining all 16,777 selected prior
passes and adding 2,768, with no parent timeout. Its 94 local cases passed both
references. Candidate-02 fixes BigInt.prototype.toString's length metadata
and lastIndexOf's NaN-position rule, adds three guarded comparison cases, and
receives an initial complete native suite. Candidate-03 repeats the full suite
after the accounting correction below. The final run adds 2,774 passes inside the
focus and 80 outside it. Preliminary results and their original inputs remain
preserved; they are not relabeled as final-candidate measurements.

Assertion-strength review remains partial. All 80 gains outside the selection
are source-qualified: 28 behavioral, 40 error-only and 12 mixed assertions.
Getter-TypeError and relational RegExp checks retain their narrower evidentiary
scope. This does not classify every selected gain. The 30 preexisting DataView
TypeError-only passes are qualified separately because an absent BigInt API
could previously satisfy their exception assertion. Sparse upstream unsigned
setter coverage and error-only tests do not establish complete binary semantics;
local controls additionally assert actual bytes and successful conversions.
Newly reached failures still expose absent SharedArrayBuffer, Atomics, Proxy,
WeakMap, newer String methods and guest Function.prototype.toString source
retention. Cross-realm BigInt probes remain unsupported. Custom Symbol string
protocol paths and Intl behavior remain outside this implementation.

Two newly reached RegExp.exec failures expose an existing repeated-alternation
matching error after object coercion succeeds. This checkpoint does not repair
that matcher behavior.

All 65 prior resource outcomes remain resource, with four newly reached cases
previously unsupported: two TypedArray.set resizable-buffer matrix variants reach
the fuel limit, and two exponentiation variants exceed the unchanged parser-work
budget while admitting long hexadecimal literals. The latter are parser
admission failures, not runtime exponentiation failures. Existing String.repeat
stress cases still exhaust fuel while constructing their expected string before
the final assertion. The complete diagnostic comparison preserves all changed
messages, locations and resource envelopes, including same-category changes;
no resource outcome is waived. Ten preexisting resource diagnostics change:
two RegExp messages report different available-work counters and eight URI
failures reach different source locations. Eighteen Atomics cases keep the same category and public reason while their
diagnostic details expose later missing dependencies.

Final review found stale owned-byte accounting when a power continuation
failed heap admission after publishing a large intermediate. Candidate-03 keeps
that intermediate in its scratch owner until admission succeeds and adds a
regression requiring exact cancellation cleanup before GC. The unchanged test
fails on candidate-02 with a 64-byte accounting residue and passes on the fix.
Only the kernel and its regression file change between those candidates; both
source snapshots and all earlier results are retained. Final verification below
uses candidate-03.

All five serial Apple builds pass: command-line macOS, Xcode macOS Debug/Release
and generic-device iOS Debug/Release. Both macOS configurations pass **199 fixture
assertions plus dispatch**. Release HTML5test passes **15/15**, score **23/588**,
maximum job **319,887 us**. **Debug HTML5test still fails**, reaching **2,000,346 us**
at `base.js:757:15`; all 13 failed/blocked assertions are retained. The full native
Test262 UI checks pass **10/10**. Completed Test262, nonpass-filter and HTML5test
GPU readbacks were inspected. Native acceptance remains four passed modes, one
failed mode and five blocked physical modes. The iPhone is unavailable; no device
discovery, installation, launch or simulator was attempted. Offscreen pixels do
not establish visible-surface presentation or physical touch behavior.

Full-suite active work is **191.152 seconds**, versus 173.673 previously; increased
execution coverage and uncontrolled host conditions prevent a speedup claim.
Peak accounted VM heap is **6,186,994 bytes**, versus 6,177,408. Source buffers peak
at **2,771,357 bytes** and return to zero; retained diagnostic UI uses **8,242,656
bytes**, separately from VM heap. The raw report is **91,410,451 bytes**.

Logical Release bundles including the corpus are **19.6717 MiB CLI / 22.5794 MiB
macOS / 22.4003 MiB iOS**, below **64 MiB**. Corpus plus license remain **7,897,161
bytes**, **33.35% of macOS / 33.62% of iOS**. All eight offscreen targets pass.
Ten fresh processes on the cached host yield **182.396 ms median first GPU
submission / 183.218 ms ready**, range **177.705–1,191.988 ms**, retaining the slow
sample. Blank/demo settled footprint is **36,832,216 / 42,402,752 bytes**; valid
30-second idle CPU is **0.06640% / 0.05821%** of one core. VM frame calls stay
**1 / 3**, GPU submissions **2 / 3**, textures **12,443,201 / 13,491,777 bytes** and
buffers **832 / 66,112 bytes**, excluding swapchain storage. These are offscreen
Metal 2x observations; saved FPS preferences are unchanged.

Evidence is under `artifacts/test262-es2025/bigint/`: `candidate-03`,
`development/portable-06`, `apple-final-03`, `native-comparison-candidate-03.json`,
`native-check-summary-candidate-03.json` and the candidate-03 reports in `review`
identify final source and outcomes. `candidate-01`, `candidate-02`, `apple-final`,
`focused-comparison.json` and the original `*-final.json` reports retain earlier
evidence. Supplemental review helper directory-guard adaptation failures and
corrections are preserved under `review/candidate03-path-adaptation/`. The
reproducible source patch based on `90e6efc`, including this status record, is
under `final/`; existing Xcode-generated edits remain untouched and excluded.
ES2025 parity, broader browser-runtime, physical-device and worldwide-distribution
gates remain open.

## Broad compatibility milestone: Map, Set and synchronous Iterator helpers

Strong `Map`/`Set`, `Map.groupBy`, the seven Set algebra methods, the abstract
`Iterator` constructor, `Iterator.from`, lazy helpers and terminal consumers now
run in the existing bytecode interpreter. Two AVL indexes share a reusable
collection arena: lookup is logarithmic, live cursors preserve insertion order,
and deletion releases key/value payloads without retaining tombstones. Iterator
helpers retain bounded state across yielding callbacks and release owners on
cancellation or fatal termination. No dependency or machine-code JIT is added.
WeakMap, WeakSet and Object.groupBy remain absent. Authored Rustscript is unchanged.

The full macOS native Release suite completes **80,410/80,410** with **67,975 pass /
4,007 fail / 8,229 unsupported / 134 harness / 65 resource** and zero timeout,
internal, verification or protocol outcomes. All **66,139 previous passes remain**,
with **1,836 additional passes**, all previously failing. Raw pass share is
**84.54%**, not an ES2025 conformance or project-completion percentage. Exact
ordered identities, original sources and package pins were validated against
committed `209b3ab`. No upstream tests, harness, verdict policy or production
quota changed: ten million units, two seconds active work, 16 MiB accounted heap,
and a six-second active-work diagnostic case deadline remain in force.

The frozen source-selected focus covers **15,132 sources / 29,811 variants**:
**28,055 pass / 665 fail / 1,065 unsupported / 24 harness / 2 resource**. All 26,231
selected prior passes remain, with 1,824 gains and no parent wall timeouts.
The full native run adds 12 gains outside the selection. The direct Map, Set and
Iterator directories have **1,766 pass / 34 fail / 88 unsupported**; all 34 failures
require the still-absent WeakMap or WeakSet in receiver-brand probes. These
dependencies remain explicit failures. No new full-suite resource outcome occurs.
The supplemental raw-diagnostic comparison retains four fail-to-fail message
changes: the WeakMap size-brand probes and Symbol.species getter-name probes now
reach later blockers. All 65 resource cases retain their non-statistical diagnostics.

Original-source review distinguishes behavior, metadata, error-only, smoke and
mixed assertions for every gain. TypeError-only probes can remain ambiguous
without an existence guard; some purported iterator-close tests assert only an
exception, and some helper tests complete without asserting their produced
values. Four outside gains only smoke-test Object.seal, four assert subclass
storage behavior, and four combine omitted-super errors with successful-super
construction smoke. The 14 preexisting helper TypeError probes that passed while
the helpers were absent remain qualified separately. Shared local controls use
presence guards and assert successful operations, ordering and cleanup. Earlier
async-test qualifications below still apply to the accumulated raw pass total.

Portable verification passes **1,674 Rust tests / 3,381 Node tests**, formatting,
workspace/all-target Clippy, WASM build/Clippy and the standalone native probe.
Two old Rust ignores remain; Node skips none. All 56 shared local semantic cases
also pass in Release with Node18 and Node24 reference observations. Node18's
missing modern APIs are reported explicitly while Mantle executes every case.
Additional VM tests cover storage-index invariants, slot reuse, actual payload
release, long-key work charging, helper ownership and cancellation. Endless
constructor/callback/helper controls yield and terminate uncatchably. Development
compile, fixture-authoring and Clippy failures are retained with their corrections.
Standalone probes do not establish the page-WASM native-import gate.

All five serial Apple builds pass. Both macOS configurations pass **199 fixture
assertions plus dispatch**. Release HTML5test passes **15/15**, score **23/588**,
maximum job **281,599 us**. **Debug HTML5test still fails**, reaching **2,004,454 us**
at `base.js:773:18`; all 13 failed/blocked assertions are retained. Full native
Test262 UI checks pass **10/10**. Completed Test262, nonpass-filter and HTML5test
GPU readbacks were inspected. Aggregate native acceptance remains four passed
modes, one failed mode and five blocked physical modes. The iPhone is unavailable;
no discovery, installation, launch or simulator was attempted. Offscreen pixels
do not establish visible-surface presentation or physical touch behavior.

Full-suite active work is **173.673 seconds**, versus 165.836 previously; increased
execution coverage and uncontrolled host conditions prevent a speedup claim.
Peak accounted VM heap is **6,177,408 bytes**, versus 6,140,873. Source buffers peak
at **2,771,357 bytes** and return to zero; retained diagnostic UI uses **8,539,216
bytes**, separately from VM heap. The raw report is **92,218,190 bytes**.

Logical Release bundles including the corpus are **19.6810 MiB CLI / 22.5570 MiB
macOS / 22.3936 MiB iOS**, below **64 MiB**. Corpus plus license remain **7,897,161
bytes**, **33.39% of macOS / 33.63% of iOS**. All eight offscreen targets pass.
Ten fresh processes on the cached host yield **185.315 ms median first GPU
submission / 186.270 ms ready**, range **170.887–1,138.845 ms**, retaining the slow
sample. Blank/demo settled footprint is **36,832,216 / 42,910,680 bytes**; valid
30-second idle CPU is **0.07867% / 0.07450%** of one core. VM frame calls stay
**1 / 3**, GPU submissions **2 / 3**, textures **12,443,201 / 13,491,777 bytes** and
buffers **832 / 66,112 bytes**, excluding swapchain storage. These are offscreen
Metal 2x observations; saved FPS preferences are unchanged.

Evidence and the reproducible source patch based on `209b3ab` are under
`artifacts/test262-es2025/collections-iterators/`: `candidate-01`,
`development/portable-02`, `apple-final`, `focused-comparison.json`,
`native-comparison-final.json`, `native-check-summary-final.json`, `review` and
`final` identify source and results. Existing Xcode-generated edits remain
untouched. ES2025 parity, broader browser runtime, physical-device validation
and worldwide distribution remain open.

## Broad compatibility milestone: async generators and asynchronous iteration

Async-generator declarations, expressions, public/private methods and dynamic
AsyncGeneratorFunction now run in the existing bytecode interpreter. Parameters
initialize synchronously; an initial `next` starts the body. Intrinsic Promises
queue `next`/`return`/`throw`, and movable frames retain await/cleanup state without
a native call stack. `for await`, async delegation and async-from-sync adapters
reuse the existing Promise jobs and iterator machinery. Yield-result settlement
preserves reentrant request order. Cancellation drops actual queue/frame storage
and invalidates stale reactions. Iterator copies admit owning payloads before
cloning. No dependency or machine-code JIT is added.

The full macOS native Release suite completes **80,410/80,410** with **66,139 pass /
5,843 fail / 8,229 unsupported / 134 harness / 65 resource**, and zero timeout,
internal, verification or protocol outcomes. All **57,448 previous passes remain**.
All **8,691 gains** were previously unsupported; raw pass share is **82.25%**, not
an ES2025 conformance or project-completion percentage. Exact source hashes,
metadata, ordered identities and package pins were validated against committed
`8756d27`. No upstream test, harness, verdict policy or production quota changed.
The profile remains ten million units, two seconds active work and 16 MiB
accounted heap; the diagnostic case deadline remains six seconds active work.

The frozen focused selection covers **10,742 sources / 21,020 variants**:
**20,662 pass / 51 fail / 261 unsupported / 46 harness**. All 12,109 selected prior
passes remain, with 8,553 additional passes and no parent wall timeouts. The
independent full native run adds 138 further gains outside that selection.
The CLI parent wall deadline and native cooperative active-work deadline remain
separate evidence. Full-suite gains have 8,689 positive-metadata variants and two
runtime-negative lexical-scope variants. Positive metadata includes property,
error-only, smoke and definition checks as well as actual async execution.

Source review preserves original-test caveats: conditional legacy caller probes,
uncalled-generator/definition checks, two rejection-message variants using an
assignment assertion, and 48 variants with unreturned nested async assertion
chains. Their raw outcomes are retained; they do not independently establish full
behavioral coverage. Shared local controls separately exercise queues, returns,
throws, awaited cleanup, reentrancy, brands and resource ownership. The two newly
reached failing variants depend on absent Proxy after their direct/bound async
nonconstructor checks. Twenty newly reached harness variants stop in the unchanged
4,096-unit regex source limit for `nativeFunctionMatcher.js`; their bodies never
run. These are explicit blockers, not regressions in previous passes.

Portable verification passes **1,648 Rust tests / 3,325 Node tests**, formatting,
workspace/all-target Clippy, WASM build/Clippy and the standalone native probe.
Two old Rust ignores remain; Node skips none. All 51 shared semantic cases also
pass in Release with both Node18 and Node24 reference observations. Pinned
edition-16 behavior remains normative where those specific Node versions differ;
Mantle assertions are not weakened to match them. Initial stale syntax-rejection
controls and Clippy failures are retained in the development evidence. Corrected
controls test successful async execution or real synchronous-iteration TypeErrors,
while unrelated unsupported syntax and fatal resource checks remain intact.
Standalone probes do not establish the browser page-WASM native-import gate.

All five serial Apple builds pass. Both macOS configurations pass **199 fixture
assertions plus dispatch**. Release HTML5test passes **15/15**, score **23/588**,
maximum job **281,853 us**. **Debug HTML5test still fails**, reaching **2,000,342 us**
at `base.js:757:15` against the unchanged two-second limit; all 13 failed/blocked
assertions are retained. Full native Test262 UI checks pass **10/10**, and the
completed Test262/HTML5test GPU readbacks were inspected. Native acceptance remains
four passed modes, one failed mode and five blocked physical modes. The iPhone
remains unavailable; no device discovery, installation, launch or simulator was
attempted. Offscreen pixels do not establish physical presentation/touch behavior.

Full-suite active work is **165.836 seconds**, versus 146.505 previously; greater
execution coverage and uncontrolled host conditions prevent a speedup claim.
Peak accounted VM heap is **6,140,873 bytes**, versus 6,133,764. Source buffers peak
at **2,771,357 bytes** and return to zero; retained diagnostic UI uses **8,604,102
bytes**, separately from VM heap. The raw report is **92,887,099 bytes**.

Logical Release bundles including the corpus are **19.5200 MiB CLI / 22.3854 MiB
macOS / 22.2533 MiB iOS**, below **64 MiB**. Corpus plus license remain **7,897,161
bytes**, **33.64% of macOS / 33.84% of iOS**. All eight offscreen targets pass.
Ten fresh processes on the cached host yield **184.710 ms median first GPU
submission / 185.432 ms ready**, range **177.026–1,362.066 ms**, preserving the slow
sample. Blank/demo settled footprint is **36,635,608 / 42,484,672 bytes**; valid
30-second idle CPU is **0.06746% / 0.07358%** of one core. VM frame calls stay
**1 / 3**, GPU submissions **2 / 3**, textures **12,443,201 / 13,491,777 bytes** and
buffers **832 / 66,112 bytes**, excluding swapchain storage. These are offscreen
Metal 2x observations; saved FPS preferences are unchanged.

Evidence and the reproducible source patch based on `8756d27` are under
`artifacts/test262-es2025/async-iteration/`: `candidate-01`, `development/portable-05`,
`apple-final`, `focused-comparison.json`, `native-comparison-final.json`,
`native-check-summary-final.json`, `review` and `final` identify source and results.
Existing Xcode-generated edits remain untouched. ES2025 parity, broader browser
runtime, physical-device validation and worldwide distribution remain open.

## Broad compatibility milestone: Promises and ordinary async functions

Promises and ordinary async declarations, expressions, arrows and methods now run
in the existing verified bytecode interpreter. This adds no machine-code JIT.
Async functions create their intrinsic Promise before parameter initialization,
execute eagerly until `await`, and resume through microtasks. Suspended frames
retain lexical/private environments, receivers, arguments and pending finally
completions without retaining a native call stack. Dynamic AsyncFunction uses
the same bounded frontend as other dynamic constructors. At this earlier
checkpoint, async generators, `for await`, module evaluation and other
unsupported dependencies remained explicit blockers.

Promise construction, resolving pairs, thenable assimilation, reactions, species,
`then`/`catch`/`finally`, `resolve`/`reject`, `all`/`allSettled`/`any`/`race`,
`try` and `withResolvers` are implemented with resumable helpers. AggregateError
supports construction/calls, message/cause/errors iteration and newTarget
prototypes. Error prototype objects now have their ordinary-object brands;
instances retain ErrorData. Callback properties follow length-before-name order.
GC traces promises, reactions and paused frames; cancellation releases actual
frame/combinator buffers. Native yields and awaits do not reset job budgets.
Production fuel, active time, heap and case deadlines are unchanged.

Private-name scopes now store sorted identity tables with bounded, charged
comparisons and binary lookup, replacing conservative quadratic admission fees.
All **32 formerly resource-limited Unicode private-name variants now pass**.
Their original tests define large classes without instantiating or accessing
fields; this demonstrates bounded class-definition admission, not universal
private-field throughput.

The full macOS native Release suite completes **80,410/80,410** with **57,448 pass /
5,841 fail / 16,942 unsupported / 114 harness / 65 resource**, and zero timeout,
internal, verification or protocol outcomes. All **55,062 previous passes remain**.
The **2,386 gains** comprise 626 formerly failing, 1,728 unsupported and 32 resource
variants. Raw pass share is **71.44%**, not a conformance or project-completion
percentage. Original sources, metadata, ordered identities and package pins were
compared against committed `657b814`. No upstream test or verdict was rewritten.

The unchanged focused Release CLI selection covers **7,408 sources / 14,243
variants**: **4,446 pass / 30 fail / 9,745 unsupported / 22 harness**, with no
resource outcomes or parent wall timeouts. All 2,110 selected prior passes remain;
2,336 additional variants pass. The CLI's UTC/external wall deadline and native
cooperative active-work deadline remain separate evidence. Source qualifications
cover all focused gains and the 50 further native gains: 2,384 full-suite gains
have positive metadata and two have runtime-negative metadata. Positive metadata
also includes property checks, error assertions and grammar-only checks.

Source review retains two genuine incidental passes in the original
`Promise/prototype/then/S25.4.5.3_A2.1_T2.js`: it calls absent `Promise.then`, so its
TypeError does not establish the intended prototype behavior. Other error-only
tests can be ambiguous in isolation, and eight Object.seal gains are construction
smoke checks without a sealed-state assertion. Shared local controls separately
exercise real callbacks, fulfillment, ordering, brands and descriptors. The
remaining focused failures concern Proxy (14), Atomics (14) and original
Function.toString source retention (2); 18 further newly reached native failures
use async function objects as computed keys and need that source retention.
Twenty-two newly reached harness outcomes hit the unchanged 4,096-unit regex
source bound in the original nativeFunctionMatcher helper. These remain blockers.

Async Test262 execution now uses the unchanged completion-print harness. A
positive async pass requires exactly one success notification, no failure
notification, and a drained VM job/microtask checkpoint. Missing completion at
closed-queue quiescence is an explicit incomplete-test failure, not an invented
timeout. Unhandled rejections are bounded diagnostics, not thrown exceptions or
automatic Test262 failures: original tests intentionally leave rejections
unhandled. Native document diagnostics likewise permit subsequent scripts to run.
This does not implement browser rejection events. Fatal resource/unsupported
outcomes after completion remain fatal; notification failures cannot satisfy
runtime-negative exception metadata.

Portable verification passes **1,617 Rust tests / 3,274 Node tests**, formatting,
workspace/all-target Clippy, WASM build/Clippy and the standalone native probe.
The two old Rust ignores remain; Node skips none. The 47 shared Promise/async
controls use Node24 for their reference while existing differential suites retain
Node18. New tests also cover frontend contexts, microtask/parser order, native
async events, cancellation and heap bounds. Initial failures remain preserved:
a diagnostic test mistakenly accumulated retained snapshots, and an older
generator test's fixed cap no longer admitted installed intrinsics. Its corrected
test uses measured setup plus fixed headroom and proves real retention precedes
uncatchable heap exhaustion. Production limits were not raised. The first focused
run exposed 14 callback property-order failures; the corrected candidate reran
the entire selection and full portable suite. Standalone probes do not establish
the browser page-WASM native-import gate.

All five serial Apple builds pass. Both macOS configurations pass **199 fixture
assertions plus dispatch**. Release HTML5test passes **15/15**, score **23/588**
(previously 17/588), maximum job **289,913 us**. **Debug HTML5test still fails** at
`base.js:773:18`, reaching **2,005,901 us** against the unchanged two-second limit;
all 13 failed/blocked assertions remain recorded. Full native Test262 UI checks
pass **10/10**, including filtering, pagination and work-activity lifetime. The
completed Test262 and HTML5test GPU captures were inspected. Offscreen execution
does not establish visible-surface presentation or physical touch behavior.
All five physical checks remain **pending because the iPhone is unavailable**;
no device discovery, install, launch or simulator was attempted. Native acceptance
therefore remains four passed modes, one failed mode and five blocked modes.

Full-suite active work is **146.505 seconds**, versus 137.096 previously; increased
execution coverage and uncontrolled host conditions prevent a speedup claim.
Peak accounted VM heap is **6,133,764 bytes**, versus 4,656,580. Source buffers peak
at **2,771,357 bytes** and return to zero; retained diagnostic UI uses **9,203,121
bytes**, separately from the VM heap. The full raw report is **94,086,984 bytes**.

Logical Release bundles including the corpus are **19.3908 MiB CLI / 22.2366 MiB
macOS / 22.1045 MiB iOS**, below **64 MiB**. Corpus plus license remain **7,897,161
bytes**, **33.87% of macOS / 34.07% of iOS**. All eight existing offscreen targets
pass. Ten fresh processes on the cached host yield **182.433 ms median first GPU
submission / 183.262 ms ready**, range **176.169–1,476.568 ms**, preserving the slow
sample. Blank/demo settled footprint is **37,143,512 / 42,533,824 bytes**; valid
30-second idle CPU is **0.08453% / 0.08312%** of one core. VM frame calls remain
**1 / 3**, GPU submissions **2 / 3**, textures **12,443,201 / 13,491,777 bytes** and
buffers **832 / 66,112 bytes**, excluding swapchain storage. These are offscreen
Metal 2x observations, not display or iPhone performance. Saved FPS preferences
are unchanged.

Evidence and the reproducible source patch based on `657b814` are under
`artifacts/test262-es2025/async-promises/`: `candidate-04`, `apple-final`,
`native-comparison-final.json`, `native-check-summary-final.json`, `review` and
`final` identify the verified source and results. `attempt-03` retains the prior
focused run and three completed macOS builds; its iOS build collection was
intentionally interrupted to repair callback ordering, with exit 130 preserved.
Existing Xcode-generated edits remain untouched. ES2025 parity, broader browser
runtime, physical-device validation and worldwide distribution remain open.

## Broad compatibility milestone: class elements and private names

Public/private instance and static fields, private methods/accessors, private-in
checks and static blocks now execute in the existing stackless VM. Computed names
precede static work; private methods precede fields; base fields precede parameter
initialization and derived fields follow successful `super()` binding. Public
fields create own data properties. Private identities are fresh per class
execution and remain distinct from properties, prototypes and extensibility.
Initializer failures preserve earlier side effects and stop later fields.

Class records, private values, pending receivers and lexical identities participate
in existing GC, resource accounting, yields and cancellation. Optional boxed
private metadata keeps ordinary object/environment additions pointer-sized.
Anonymous field function/class naming occurs before nested static initialization.
Superclass prototype getters can yield before computed names. Direct eval uses
the caller's private names, `super`, `new.target` and initializer context through
the bounded frontend, preserving authored source locations; indirect eval and
Function constructors do not acquire that context. Native host values without a
private-storage/own-property contract remain explicitly unsupported. This does
not establish complete class or ES2025 conformance.

The full macOS native Release suite completes **80,410/80,410** with **55,062 pass /
6,425 fail / 18,734 unsupported / 92 harness / 97 resource**, and zero timeout,
internal, verification or protocol outcomes. All **49,578 prior passes remain**;
**5,484 additional variants pass** (5,472 formerly unsupported, 12 failing).
The raw pass share is **68.48%**, not a conformance or project-completion measure.
Original sources, metadata, ordered IDs, package pins and limits were compared
against committed `f6ace3e`. The unchanged Release CLI selection covers **9,261
sources / 18,108 variants** and records **12,982 pass / 154 fail / 4,932 unsupported /
8 harness / 32 resource**, retaining all 7,498 selected prior passes with zero
parent wall timeouts. CLI UTC/external wall deadlines and native cooperative
active-work deadlines remain distinct. No upstream tests or verdicts were changed.

All 5,484 gains have positive metadata. A source audit distinguishes **4,273 direct
value-assertion variants, 804 mixed value/error, 213 error-only, 26 property-helper
and 168 grammar/evaluation-only variants**. No new absent-API incidental pass was
identified; historical qualifications remain. Six static `prototype` variants
only establish eventual TypeError, so separate local tests verify initializer
ordering before that error. The 1,952 generated private-method destructuring
variants include an outer call-count assertion.

Newly reachable nonpasses remain explicit: **20 missing Proxy failures, 16 missing
original Function.toString source failures, and eight missing Annex B accessor
lookup failures**. Eight harness outcomes stop at the unchanged 4,096-unit regex
bound: nativeFunctionMatcher's literal has 7,508 UTF-16 source units. **All 32 new
resource outcomes are a private-name work-accounting limitation**, not elapsed
CPU time or actual memory exhaustion. Large Unicode classes with 1,724–8,327
private fields exhaust fuel at the conservative quadratic scope-admission fee;
lookup charging is similarly conservative. This needs a measured dictionary-work
optimization. Production fuel, active time, heap and case deadlines were not
raised to hide it. Async behavior and other previously unsupported dependencies
remain visible in the unchanged selection.

Portable verification passes **1,575 Rust tests / 3,227 Node tests**, formatting,
workspace/all-target Clippy, WASM build/Clippy and the standalone native probe.
The two existing Rust ignores remain; Node skips none. There are **63 new Rust
and 41 new Node controls** covering ordering, brands, descriptors, private eval,
GC, cancellation and resource rejection. A new cancellation test originally
assumed host retain handles survived cancellation; the corrected test roots the
class through a guest global, still verifies unfinished-receiver collection, and
then verifies collection after clearing that global. Initial compile, formatting,
Clippy and fixture failures remain in development evidence. Standalone probes do
not establish the page-WASM native-import gate.

The full differential suite uses the prior baseline's Node18. A supplemental
Node24 run retained four failures in unchanged tests: legacy nested block-function
bridging, two superclass-capture controls and JSON reviver argument count. The
pinned edition16 specification supports the existing Mantle expectations in each;
no test expectation was weakened. New class controls also preserve documented
Node18/24 differences for heritage/static-prototype ordering, plus Node18's
Symbol-keyed function-name difference. Reference behavior and normative
expectations are recorded separately.

All five serial Apple builds pass with cached dependencies and one compiler job.
Both macOS configurations pass **199 fixture assertions plus dispatch**. Release
HTML5test passes **15/15**, score **17/588**, maximum job **306,161 us**. **Debug
HTML5test still fails** at the unchanged two-second active limit, this run at
`base.js:773:18` (**2,001,707 us**); all 13 failed/blocked assertions remain.
The full Test262 UI passes **10/10** checks, including filtering and pagination.
The completed GPU capture was inspected and displays the new counts. All five
physical checks remain **pending because the user reports the iPhone unavailable**;
no device discovery, install, launch or simulator command was attempted. Native
acceptance remains four passed modes, one failed mode and five blocked modes,
separate from the successful Apple build gate. Offscreen checks do not establish
visible-window presentation or physical touch behavior.

Full-suite active work is **137.096 seconds**, versus 126.362 previously; more
executed tests and uncontrolled host conditions prevent a speed comparison.
Peak accounted VM heap is **4,656,580 bytes** (15,849 more); source buffers peak
at **2,771,357 bytes** and return to zero. Retained diagnostic UI bytes are
**9,749,905**, and the full raw report is **84,009,639 bytes**. Host report/source
buffers remain separately accounted from VM heap.

Logical Release bundles including the corpus are **19.1955 MiB CLI / 22.0222 MiB
macOS / 21.8900 MiB iOS**, below **64 MiB**. Growth is **152,720 / 179,552 / 179,568
bytes** respectively. Corpus plus license remain **7,897,161 bytes**, **34.20% of
macOS / 34.41% of iOS**. All eight existing offscreen measurement targets pass.
Ten fresh processes on the cached host yield **189.144 ms median first GPU
submission / 189.833 ms ready**, range **177.849–1,199.460 ms**, retaining the slow
sample. Blank/demo settled footprint is **36,914,136 / 42,370,008 bytes**; valid
30-second idle CPU is **0.10780% / 0.07084%** of one core. VM frame calls remain
**1 / 3**, GPU submissions **2 / 3**, textures **12,443,201 / 13,491,777 bytes** and
buffers **832 / 66,112 bytes**, excluding swapchain storage. These are offscreen
Metal 2× observations, not display or iPhone performance. Saved FPS preferences
are unchanged.

Evidence, source/spec audits and the reproducible patch based on `f6ace3e` are
under `artifacts/test262-es2025/class-elements/`; `candidate-03`, `apple-final`,
`native-comparison-final.json`, `native-check-summary-final.json` and `final`
identify the verified source and results. Existing Xcode-generated edits remain
untouched. ES2025 parity, private-name accounting optimization, broader browser
runtime, physical-device verification and worldwide distribution remain open.

## Compatibility foundation: IsHTMLDDA

The VM now supplies a real callable IsHTMLDDA object for the modern Test262
host. Internal Object/IsCallable checks are separate from observable `typeof`:
the object is false under Boolean conversion, reports `"undefined"` under
`typeof`, and compares loosely equal to null/undefined without conversion.
Strict identity, properties, argument defaults, prototypes and GC roots retain
ordinary Object behavior. Calls with no argument or an empty first String return
null; other calls return undefined without coercion. This test host does not
implement DOM `document.all` or HTMLAllCollection, and installs no page API.

The guest-unforgeable brand uses a reserved object-identity bit, preserving the
existing value representation and complete heap identities. Realm allocation
cannot wrap into that bit. Calls validate the actual local heap kind; stale,
foreign and fabricated handles are not callable. Creation, properties, callbacks
and saved roots use existing resource accounting. Primitive conversion, JSON,
array/typed-array callbacks, descriptors, bind/apply and reflection use actual
callability. IteratorClose and Object.assign now exclude only exact null and
undefined; loose nullish checks would incorrectly skip this real object.

The unchanged **35-source / 70-variant** selection records **48 pass / 2 fail /
20 unsupported** in both the Release CLI and complete native run. All 70 had
been unsupported. Of the 60 previously stopped by host admission, 48 now pass,
two reach the missing `String.prototype.matchAll`, and ten reach explicit custom
String symbol-protocol guards. The other ten retain earlier nullish-coalescing,
logical-assignment or async-iteration syntax blockers. All 48 gains have positive
metadata: **36 normal-behavior checks and 12 expected-TypeError validations**.
No absent-API incidental gain was found. Error-only iterator assertions alone do
not prove invocation; separate positive VM and frontend tests cover actual calls.
CLI UTC/external wall deadlines and native cooperative active-work deadlines
remain distinct. No original test source, variant, quota or verdict was changed.

The full macOS native Release run completes **80,410/80,410** with **49,578 pass /
6,393 fail / 24,290 unsupported / 84 harness / 65 resource**, and zero timeout,
internal, verification or protocol outcomes. All **49,530 previous passes remain**;
all 48 gains and both newly reachable failures are in the frozen selection.
There are no new resource outcomes. Ordered identities, metadata, source hashes,
package pins and unchanged limits were compared with committed `4cf7e0f`.
The raw pass share is **61.66%**, not a conformance or project-completion measure.
Historical incidental-pass qualifications remain. The first report-comparison
attempt failed because its wrapper omitted an eagerly read phone argument default;
that tooling failure is preserved, the wrapper was corrected, and the unchanged
terminal report passed comparison without another guest run.

Portable verification passes **1,512 Rust tests / 3,186 Node tests**, formatting,
all-target workspace Clippy, WASM build/Clippy and the standalone native probe.
The two existing Rust ignores remain; Node skips none. The **29 new tests** cover
coercion, genuine callability, descriptors, JSON, exact defaults, iteration,
nonconstruction, realm identity, GC, allocation rejection and cancellation.
Ordinary Node has no real IsHTMLDDA host object; its value was not replaced with
an undefined shim for differential testing. Standalone probes do not establish
the page-WASM native-import gate.

All five serial Apple builds pass with cached dependencies and one compiler job.
Both macOS configurations pass **199 fixture assertions plus dispatch**. Release
HTML5test passes **15/15**, score **17/588**, maximum job **309,499 us**. **Debug
HTML5test still fails** at the unchanged two-second active limit, this run at
`base.js:757:15` (**2,000,016 us**); all 13 failed/blocked assertions are retained.
The full Test262 UI passes **10/10** checks, including filtering and pagination;
the final GPU capture was inspected and displays the completed counts. iOS
Debug/Release builds pass, but **all five physical checks remain pending** because
the user reports the iPhone unavailable. No device command, install, launch or
simulator was attempted. Aggregate native acceptance is four passed modes, one
failed mode and five blocked modes; Apple builds are separately successful.

Full-suite active work is **126.362 seconds** versus 125.653 at the prior checkpoint;
changed executed work and uncontrolled host conditions prevent a speed claim.
Peak accounted VM heap is **4,640,731 bytes**; source buffers peak at **2,771,357
bytes** and return to zero. Retained diagnostic UI bytes are **10,167,121** and
the complete report is **85,259,021 bytes**. These host buffers remain separately
accounted. Production fuel, active time, heap and the cooperative case deadline
remain unchanged.

Logical Release bundles including the corpus are **19.0499 MiB CLI / 21.8510 MiB
macOS / 21.7188 MiB iOS**, below **64 MiB**. Growth is **272 / 1,776 / 1,760 bytes**
respectively. Corpus plus license remain **7,897,161 bytes**, **34.47% of macOS /
34.68% of iOS**. All eight existing offscreen measurement targets pass. Ten cached-
host launches yield **176.753 ms median first GPU submission / 177.920 ms ready**,
range **172.820–1,296.953 ms**, retaining the slow sample. Blank/demo settled
footprint is **37,012,440 / 42,877,912 bytes**; valid 30-second idle CPU is
**0.06553% / 0.04741%** of one core. VM frame calls remain **1 / 3**, GPU submissions
**2 / 3**, textures **12,443,201 / 13,491,777 bytes** and buffers **832 / 66,112
bytes**, excluding swapchain storage. These are offscreen Metal 2× observations,
not display-presentation or iPhone performance; saved FPS preferences are unchanged.

Evidence, source/spec audits and the reproducible patch based on `4cf7e0f` are
under `artifacts/test262-es2025/ishtmldda/`; `candidate-01`, `apple-final`,
`native-comparison-final.json` and `native-check-summary-final.json` identify the
verified code and results. Existing Xcode-generated edits remain untouched.
ES2025 parity, broader browser runtime, physical-device verification and worldwide
distribution remain open. A read-only inventory identifies class elements/private
names as a substantial next foundation: 8,115 prior first-blocker variants, with
async and other dependencies retained. Those counts are not predicted passes.

## Broad compatibility milestone: synchronous generators

Synchronous generator declarations, expressions and object/class methods now
execute in the existing stackless VM. Parameter/default and declaration work
precedes suspension; `next`, `throw`, `return`, yielding cleanup and `yield*`
preserve their distinct completion rules. GeneratorFunction uses the same
bounded frontend as ordinary dynamic Function code. Suspended frames retain GC
roots, captured references and pending completions; admission, cancellation and
job budgets remain bounded. Async functions/generators remain unsupported.

The final macOS native Release run completes **80,410/80,410** with **49,530 pass /
6,391 fail / 24,340 unsupported / 84 harness / 65 resource**, and zero timeout,
internal, verification or protocol outcomes. All **45,062 prior passes remain**;
**4,468 additional variants pass** (4,392 formerly unsupported, 76 failing).
The raw pass share is **61.60%**, not an ES2025 conformance or project-completion
percentage. There are no new resource outcomes. Source hashes, metadata, ordered
case identities and quotas were independently compared against the committed
`20439db` baseline. No upstream test, variant, quota or verdict rule was changed.
**Physical iPhone verification of this checkpoint remains pending**: Apple’s
preflight could not establish a connection, then the user confirmed the phone
was unavailable. No install, launch or simulator operation followed.

Gains include **4,466 positive-metadata variants and two runtime negatives**:
the switch-block generator tests correctly throw ReferenceError when `x` is read
outside its scope. Positive metadata does not imply complete feature support.
**Fourteen new Iterator-helper passes are incidental**: absent helpers produce
the TypeError expected by non-callable-argument tests. They do not establish
Iterator-helper implementation. Historical incidental-pass qualifications remain.
Two retained caller tests explicitly bypass unsupported reflection when a read
returns undefined; they are not new gains or evidence of live caller support.

The shared Function.prototype restricted accessors are now installed. Ordinary
non-strict functions shadow them with immutable, nonenumerable, undefined-valued
`caller`/`arguments` placeholders, preserving previous read behavior. Strict
functions, arrows, methods, generators, bound functions and built-ins retain the
throwing inherited accessors. This permitted legacy policy does not expose live
stack/argument reflection; own-property presence differs from the older absent
properties. Initial candidates exposed 21 caller-read regressions, then two
conditional-reflection regressions; both failed runs remain preserved. The final
full run retains every prior pass.

The original frozen CLI selection covers **27 directories / 6,017 sources /
11,624 unique variants**, preserving async/module and other unsupported cases.
Its first candidate records **8,221 pass / 94 fail / 3,204 unsupported / 84 harness /
8 resource / 13 external parent timeouts**, with 4,321 new passes and the 21
caller regressions above. This failed pre-fix result was not overwritten or
substituted with native verdicts. The final source was verified through the
complete native suite, which includes every selected ID. Its selected-ID projection
is **8,253 pass / 73 fail / 3,206 unsupported / 84 harness / 8 resource**, retaining
all **3,921 selected prior passes** and gaining **4,332**. This is a native
projection, not a CLI rerun. CLI UTC/external wall deadlines and native
system-timezone/cooperative active deadlines remain separate.

Newly reachable failures include missing Iterator/helpers (**262**), Set (**62**)
and Proxy (**4**), plus global eval declaration validation (**3**), anonymous
generator assignment names (**2**) and class property-key ordering (**4**).
These **337 unsupported-to-fail transitions** remain failures. Ten newly reached
harness cases stop at the existing nativeFunctionMatcher.js regex source limit;
all 84 harness and 65 resource outcomes remain visible. ES2025 parity is open.

Final portable checks pass **1,483 Rust tests / 3,186 Node tests**, formatting,
all-target workspace Clippy, WASM build/Clippy and the standalone native probe.
Two pre-existing Rust ignores remain; Node skips none. Seventy-four local
semantic cases pass with Node 18/24 checks. Two explicit reference differences
are retained: Node/V8 reads a generator prototype before default-parameter
side effects, contrary to the pinned EvaluateGeneratorBody order; Mantle's
permitted undefined legacy placeholders differ from Node's inactive null values.
The latter tests implementation policy, not a mandated undefined value. Separate
VM tests cover GC ownership, failed frame admission, cancellation, private opcode
rejection, shared job fuel, heap limits and immediate getter completions.
Standalone probes do not establish the page-WASM native-import gate.

All five final serial Apple builds pass using existing caches and one compiler
job. Both macOS configurations pass **199 fixture assertions plus dispatch**;
Release HTML5test passes **15/15**, score **17/588**, maximum job **308,302 us**.
**macOS Debug HTML5test still fails** at the unchanged two-second active limit
at `base.js:773:57`; all 13 failed/blocked assertions remain recorded. The full
Test262 UI passes **10/10** checks, including filtering and pagination; its GPU
completion capture was inspected. The iOS Debug/Release builds pass, while all
five physical modes remain pending. Build success is not physical validation.

Full-suite active work is **125.653 seconds**, versus 117.309 seconds in the
previous macOS checkpoint; different executed work and uncontrolled host
conditions prevent a like-for-like speed claim. Peak accounted VM heap is
**4,642,390 bytes**; source buffers peak at **2,771,357 bytes** and return to zero.
Retained diagnostic UI bytes are **10,172,969**; complete report bytes are
**85,262,594**. Source/UI buffers remain separately accounted from VM heap.

Logical Release bundles including the corpus are **19.0496 MiB CLI / 21.8493 MiB
macOS / 21.7171 MiB iOS**, below **64 MiB**, growing **67,168 / 78,016 / 94,448
bytes** from the preceding checkpoint. Corpus plus license remain **7,897,161
bytes**, **34.47% of macOS / 34.68% of iOS**. All eight existing offscreen targets
pass. Ten launches give **185.427 ms median first GPU submission / 186.301 ms
ready**, range **174.247–1,130.723 ms**, retaining the slow sample. These cached-host
observations are not an isolated generator speedup or display-presentation timing.
Blank/demo settled footprint is **36,701,144 / 42,468,312 bytes**; valid 30-second
idle CPU is **0.06612% / 0.11148%** of one core. VM frame calls remain **1 / 3**,
GPU submissions **2 / 3**, textures **12,443,201 / 13,491,777 bytes**, and buffers
**832 / 66,112 bytes**, excluding swapchain storage.

Evidence and the reproducible patch based on `20439db` are preserved under
`artifacts/test262-es2025/generators/`; `candidate-03`, `apple-final`,
`native-comparison-final.json` and `native-check-summary-final.json` identify
final verification. Earlier candidates and failed CLI/native comparisons remain
historical evidence. Aggregate acceptance is not all-green: macOS Debug HTML5test
fails and physical iPhone checks are pending. Existing Xcode-generated edits
remain separate; browser-runtime and worldwide distribution gates remain open.

The user selected **IsHTMLDDA for the next implementation turn**. The planning
inventory contains **35 sources / 70 variants**, all still unsupported: **60**
now stop directly at missing host support, and **10** at earlier syntax. It maps
shared callability,
Boolean conversion, typeof, loose equality and strict internal null checks.
A callable object whose typeof is undefined needs real core semantics; simply
adding a harness value would break existing callable/type shortcuts. The
Test262 host object and DOM document.all remain distinct capabilities.

## Broad compatibility milestone: parameters, bindings and destructuring

The interpreter now supports synchronous default/rest parameters and recursive
array/object binding and assignment patterns, including declarations, catch
bindings, loop heads, arrows, methods and dynamic `Function` code. Parameter
initialization preserves TDZ, unmapped arguments and separate parameter/body
environments when required. Destructuring preserves reference capture, key/value
ordering, iterator closing and object-rest exclusions. Concise object methods and
accessors retain their home object for `super` and are not constructors. Authored
Rustscript behavior and the production JavaScript profile remain unchanged.

This is a feature-family checkpoint rather than an isolated test-count fix.
Both full native Release runs complete **80,410/80,410**, with **45,062 pass /
6,130 fail / 29,079 unsupported / 74 harness / 65 resource**, and zero timeout,
internal, verification or protocol outcomes. All **39,880 prior passes remain**;
**5,182 additional variants pass** (5,118 previously unsupported, 64 previously
failing). Every gain has positive Test262 metadata; positive tests can still
contain expected-error assertions. All historical incidental-negative
qualifications remain. The raw pass share is **56.04%**, not a conformance or
project-completion percentage. macOS and physical iPhone agree on every case's
category, reason and non-timing evidence. No upstream source, variant, resource
quota or outcome classification was changed to obtain these results.

The frozen focused selection covers **27 directories / 14,526 sources / 27,793
variants**, selected before execution by complete directories and five feature
tags. It records **17,833 pass / 495 fail / 9,369 unsupported / 74 harness /
9 resource / 13 external parent timeouts**. It gains 5,033 passes and retains
12,800/12,802 selected prior native passes. The two prior-pass losses are CLI
wall-deadline failures with no VM verdict; they remain a failed gate despite
their independent native passes. The CLI's six-second parent wall deadline and
UTC environment differ from the native cooperative active-work case deadline.

Newly reachable native failures remain explicit: missing `Set` (22), iterator
helpers/`Iterator` (14), `Proxy` (8), and `Atomics` (4), plus two Annex B semantic
gaps. `var-env-lower-lex-catch-non-strict.js` rejects the first ordinary function
declaration in direct eval under a simple catch binding; later generator/async
probes are not reached. `block-decl-func-skip-arguments.js` incorrectly copies a
legacy block function named `arguments` into the outer binding. These were
previously whole-source unsupported and are not prior-pass regressions. Two new
harness failures reach the existing `nativeFunctionMatcher.js` regex limit.
The remaining 72 harness failures and all 65 resource outcomes are retained.

Portable checks pass **1,454 Rust tests / 3,112 Node tests**, formatting,
all-target workspace Clippy, WASM build/Clippy and standalone native probe.
Two pre-existing Rust ignores remain; Node skips none. Sixty local semantic
cases pass against Mantle, with Node 18 and Node 24 reference checks. Two explicit
Node/V8 differences retain specification-based expected results for assignment
references captured before defaults/getters change scope; the fixture records
both reference outcomes rather than silently accepting them. Separate VM tests
exercise rest-copy yielding, GC roots, cancellation, resource termination and
allocation-debt cleanup after GC. Existing local rejection controls were updated
for newly supported syntax; pinned Test262 tests were unchanged. Standalone WASM
and native probes do not establish the page-WASM native-import gate.

All five serial Apple builds pass using existing caches and one compiler job.
Both macOS configurations pass **199 fixture assertions plus native dispatch**;
Release HTML5test passes **15/15**, score **17/588**, maximum job **304,523 us**.
**macOS Debug HTML5test remains blocked** by the two-second active limit at
`base.js:773:57`; all 13 failed/blocked assertions remain recorded. The physical
iPhone passes **113 fixture assertions and 15 HTML5test checks in each
configuration**, with maximum HTML jobs **1,923,133 / 251,885 us** (Debug/Release).
The Debug run has only 76.9 ms headroom. Ten desktop and nine phone full-run UI
checks pass, including filtering and pagination. GPU completion captures were
inspected on both platforms. The verified Release app remains installed on the
iPhone. No simulator was started; these automated checks do not establish manual
touch quality or worldwide distribution eligibility.

Full-suite active work is **117.309 seconds macOS / 95.619 seconds iPhone**.
Different completed work and uncontrolled host conditions prevent an equal-work
speedup claim. Both runs peak at **4,628,316 bytes accounted VM heap** and
**2,771,357 bytes source buffers**, with source buffers returning to zero.
Retained diagnostic UI bytes are **10,498,764 / 10,498,761**; complete reports are
**86,136,962 / 86,054,115 bytes** (macOS/iPhone).

Logical Release bundles including the corpus are **18.9856 MiB CLI / 21.7749 MiB
macOS / 21.6270 MiB iOS**, below **64 MiB**. Compared with the preceding checkpoint,
they grow **67,520 / 55,824 / 55,888 bytes** respectively. Corpus plus license
remain **7,897,161 bytes (7.5313 MiB)**, **34.59% of macOS / 34.82% of iOS**.
All eight existing offscreen performance targets pass. Ten launches give
**240.966 ms median first GPU submission / 242.154 ms ready**, range
**198.479–1,564.812 ms**, retaining the slow sample. This is higher than the prior
198.514 ms median; it is an uncontrolled observation, not an isolated cost of
this feature. Blank/demo settled footprint is **36,979,648 / 42,091,456 bytes**;
30-second idle CPU is **0.16324% / 0.08406%** of one core. VM frame calls stay
**1 / 3**, GPU submissions **2 / 3**, textures **12,443,201 / 13,491,777 bytes**,
and buffers **832 / 66,112 bytes**, excluding swapchain storage. These measurements
use offscreen Metal, not physical display refresh.

Evidence, exact identities/transitions, independent source reviews, initial
development failures and the reproducible patch based on `badbe68` are retained
in `artifacts/test262-es2025/bindings/`. Aggregate acceptance remains failed for
macOS Debug HTML5test and the two prior-pass CLI timeouts; native passes do not
waive either. Existing Xcode-generated edits remain separate. The next broad
language milestone is synchronous generators: exact source/span-matched analysis
identifies at least 3,897 focused first blockers, not a promised pass count.
ES2025 parity, browser-runtime feasibility, manual interaction and worldwide iOS
distribution remain open. Earlier checkpoint results below are historical.

## Compact interpreter: Array fill proof accounting

The VM now admits each fill proof using actual bounded key lengths. It charges
the metadata pass before reading key variants/lengths, then charges all property
visits and short-key character work before parsing. Both passes count; Symbols
and keys longer than ten UTF-16 units reject without traversing their contents.
The existing 1,024-write chunk, 32,768-property proof cap, descriptor/prototype
checks, fallback, storage admission and production limits remain unchanged.
There is no persistent proof cache or new language API.

The ten-constructor setup workload now completes under the unchanged profile,
using **8,227,657 maximum job units**, with a **152.674 ms median wall time** over
three fresh Release processes. Its previously incomplete runs receive no speedup
ratio. A single 10,000-element fill falls from **642,881 to 400,271 maximum job
units**; instructions and peak heap are unchanged. Its observed median wall time
is essentially unchanged, **6.017 to 5.998 ms**. These are local cached-host
observations including process startup, not general or iPhone throughput claims.

Both full native Release runs complete **80,410/80,410** with **39,880 pass /
6,144 fail / 34,249 unsupported / 72 harness / 65 resource**. Exactly six resource
cases become passes, retaining all **39,874 prior passes**, with no new resource
cases or native timeout/internal/verification/protocol outcomes. The six unchanged
variants from three source files finish all ten Number typed-array constructor callbacks and the
intended detached `copyWithin` assertions. A separate three-realm positive
control checks populated contents, real buffer detachment, exactly one coercion,
the intrinsic TypeError, prototype barriers and complete callback counts. Successful
upstream jobs use **8,232,136–8,232,286 units**. All 66 historical incidental-negative
qualifications remain; this recovery establishes these specific paths, not broad
new typed-array support. Raw pass share is **49.60%**, not conformance or project
completion. macOS and iPhone agree on every category, reason and non-timing field.

The frozen **18-directory / 10,309-source / 20,316-variant** CLI selection records
**16,251 pass / 580 fail / 3,467 unsupported / 7 resource / 11 parent timeouts**.
Seven former passes and four unsupported cases hit the CLI wall deadline. Those
seven prior-pass losses remain a failed gate despite their independent native
passes. Original sources, variants, prerequisites and raw results are preserved.

Portable checks pass **1,428 Rust tests / 3,052 Node checks**, formatting,
all-target workspace Clippy, WASM build/Clippy and standalone native probe (42,
three native calls). Two existing Rust ignores remain; Node skips none. All 62
local Array checks pass with both Node 18 and 24 reference wrappers, retaining the
four documented reference qualifications. The seven new Rust tests cover proof
admission boundaries and complete end-to-end setup/detachment. Standalone probes
remain separate from the page-WASM native-import gate.

All five serial Apple builds pass. Both macOS configurations pass **199 fixture
assertions plus native dispatch**. Release HTML5test passes **15/15**, **17/588**,
maximum job **311,074 microseconds**. **macOS Debug HTML5test remains blocked** by
the two-second active limit, now at `base.js:754:15`; all 13 failed/blocked
assertions remain recorded. The physical iPhone passes **113 fixture assertions
and 15 HTML5test checks in both configurations**, including expansion, filtering,
navigation and reload. Maximum HTML jobs are **1,926,108 / 257,389 microseconds**
(Debug/Release); Debug has only **73.9 ms** headroom. Ten desktop and nine phone
full-run UI checks pass. GPU score/completion captures were inspected on both
platforms. The verified Release build remains installed. No simulator was started;
automated physical execution does not establish manual touch quality.

The full suite records **137.912 seconds wall / 122.909 seconds active** on macOS
and **87.241 seconds active** on iPhone. These totals differ in completed work from
the resource-failing baseline and are not an equal-work speed comparison. Both
peak at **4,629,688 bytes** VM heap and **2,771,357 bytes** source buffers, with
source buffers returning to zero. Retained diagnostics are **11,297,712 /
11,297,709 bytes** and reports **87,854,055 / 87,770,512 bytes** (macOS/iPhone).
Final desktop process footprint is **139,330,592 bytes**.

Logical Release bundles including the corpus are **18.9212 MiB CLI / 21.7216 MiB
macOS / 21.5737 MiB iOS**, below **64 MiB**. CLI size is unchanged; both Xcode
bundles grow **128 bytes**. Corpus plus license remain **7,897,161 bytes (7.5313
MiB)**, **34.67% of macOS / 34.91% of iOS**. All eight offscreen performance
targets pass. Ten launches give **198.514 ms median first GPU submission /
199.178 ms ready**, range **189.671–1,319.857 ms**, retaining the slow sample.
Blank/demo idle footprint is **36,848,576 / 42,337,216 bytes**; 30-second idle CPU is
**0.08612% / 0.11873%** of one core. VM frame calls stay **1 / 3**, GPU submissions
**2 / 3**, owned textures **12,443,201 / 13,491,777 bytes** and buffers **832 /
66,112 bytes**, excluding swapchain storage. These are offscreen observations,
not display refresh measurements.

Evidence, qualifications and the reproducible source patch are retained in
`artifacts/test262-es2025/fill-proof/` (`source.patch`, `source-reproduction.json`,
based on `12287a2`). Aggregate verification exits **1** for macOS Debug HTML5test
and seven prior-pass CLI timeouts; native success does not waive them. Existing
Xcode-generated edits remain separate. ES2025 parity, browser-runtime feasibility,
manual interaction and worldwide iOS distribution remain open. Earlier checkpoint
results below, including the former six fuel failures, are historical.

## Compact interpreter: bounded Array setup optimization

The shared interpreter now checks validated numeric slots before scanning Array
properties, performs safe `fill` writes in batches of at most 1,024, and handles
one plain Array iterator step without its former helper frames. Exact current
keys/descriptors are checked; failed slot probes use the full search, and
accessor-sensitive fill/iteration and generic/custom iteration use existing paths.
Fill proofs scan at most 32,768 properties and do not
survive a native call. Payload/capacity admission uses checked arithmetic. There
is no new object cache, dependency, JIT tier, corpus rewrite or quota change.
See [JAVASCRIPT.md](JAVASCRIPT.md) for the semantic boundaries.

Three fresh Release processes per unchanged local workload measured these median
wall times on this Mac, including process startup:

| 10,000-element workload | Before | After |
| --- | ---: | ---: |
| Fill | 308.528 ms | 5.572 ms |
| Fill and indexed reads | 512.484 ms | 23.602 ms |
| Fill and public iterator reads | 600.908 ms | 26.739 ms |
| Fill and one Float64Array construction | 658.449 ms | 19.822 ms |

These are cached-host observations, not general JavaScript or iPhone throughput
claims. One-constructor instructions fall from 701,043 to 121,076, charged units
from 2,550,902 to 1,171,203, and peak VM heap from 2,778,644 to 2,301,910 bytes.
The ten-constructor workload **still fails**: the former two-second active limit
is now fuel exhaustion at about 138 ms wall time. Its incomplete work gets no
speedup ratio. The six motivating upstream cases likewise now stop on fuel at
`array.fill(7, 0)`, without completing all detached `copyWithin` assertions; they have not
recovered. Repeated conservative proof scans are the next optimization candidate,
not a reason to raise the unchanged 10-million-unit/two-second/16-MiB profile.

Portable verification passes **1,421 Rust tests and 3,052 Node checks**, formatting,
all-target workspace Clippy, the WASM build/Clippy and standalone native probe
(42, three native calls). Two existing Rust ignores remain and Node skips none.
All 62 new local cases pass in Mantle with both Node 18.16.1 and 24.19.0 reference
wrappers. Three iterator cases retain known Node discrepancies against the pinned
edition-16 generator rules; one shrinking-start fill case additionally qualifies
an exact Node18 bug. Node24 and Mantle must give the correct fill result. Original
failed preflights, reference observations and fixes remain preserved; the final
candidate passed all gates above. These standalone probes do not establish the
page-WASM native-import gate.

The frozen selection contains **18 complete directories, 10,309 unchanged sources
and 20,316 variants**. Focused CLI results are **16,240 pass / 579 fail / 3,467
unsupported / 13 resource / 17 parent timeouts**. All 17 category changes are
parent timeouts: **12 previous passes, four unsupported and one fail**. Completed
cases keep their former classifications. Those 12 prior-pass losses remain a
failed retention gate even though their independent native counterparts pass.
All 66 previously qualified incidental negative passes retain that qualification.

Both full native Release runs complete **80,410/80,410**, preserving all **39,874
prior passes** and every category: **39,874 pass / 6,144 fail / 34,249 unsupported /
72 harness / 71 resource**. There are no new passes, native timeouts, internal,
verification or protocol failures. Raw pass share remains **49.59%**, not project
completion or standards conformance. Only the six resource reasons change from
active time to fuel against the prior checkpoint. macOS and iPhone agree on every
category, reason and non-timing evidence field. Unsupported/resource outcomes
remain nonpasses, including the previously documented Date locale limitations.

macOS takes **122.631 seconds wall / 108.179 seconds active test work**; the iPhone
records **87.123 seconds active**. These totals include different resource failure
endpoints from the baseline and are not equal-work performance comparisons. Both
peak at **4,629,688 bytes** accounted VM heap and **2,771,357 bytes** source buffers;
source buffers return to zero. Retained UI diagnostics are **11,299,188 / 11,299,185
bytes**, and reports occupy **87,856,527 / 87,773,642 bytes** (macOS/iPhone).
Final macOS process footprint is **130,221,112 bytes**. Ten desktop and nine phone
native runner/UI checks pass, including filtering, pagination and GPU readback.
Completed-run GPU pixels were inspected on both platforms.

All five serial Apple builds pass. Each macOS configuration passes **199 fixture
assertions plus native button dispatch**. Release HTML5test passes **15/15** at
**17/588**, maximum job **327,433 microseconds**. **macOS Debug HTML5test remains
blocked** at `base.js:712:31` by the two-second active limit; its 13 failed/blocked
assertions, including capture, are retained. The physical iPhone passes **113
fixture assertions and 15 HTML5test checks in both Debug and Release**, including
expansion, filtering, navigation and reload. Maximum job times are **1,922,562 /
252,562 microseconds**; Debug has only 77.4 ms headroom. Both phone score captures
were inspected. The verified Release build remains installed. No simulator was
started; automated execution does not replace manual touch-quality approval.

Logical Release sizes including the corpus are **18.9212 MiB CLI / 21.7215 MiB
macOS Xcode / 21.5736 MiB iOS**, below **64 MiB**. Corpus plus license remain
**7,897,161 bytes (7.5313 MiB)**: **34.67% of macOS / 34.91% of iOS**. Both Xcode
bundles grew by **17,520 / 17,504 bytes** (macOS/iOS) from the preceding checkpoint. All eight offscreen
performance targets pass. Ten launches give **185.510 ms median first GPU
submission / 186.263 ms ready**, range **177.229–1,389.859 ms**; the slow sample
is retained. Blank/demo idle footprint is **36,766,656 / 42,992,600 bytes**, and
30-second idle CPU **0.05211% / 0.06650%** of one core. VM frame calls remain
**1 / 3**, GPU submissions **2 / 3**, owned textures **12,443,201 / 13,491,777 bytes**
and buffers **832 / 66,112 bytes**, excluding swapchain storage. These are
macOS offscreen observations with retained caches, not display refresh results.

Evidence and the reproducible source patch are in
`artifacts/test262-es2025/array-setup/` (`source.patch` and
`source-reproduction.json`, based on `f1edfa8`). Production, verification and native
build inputs remained frozen through final validation; the three Xcode-generated
files remain separate. Aggregate verification exits **1**, preserving the Debug
HTML5test failure and **12 prior-pass CLI timeout regressions**. Independent native
success does not waive them. ES2025 parity, browser-runtime feasibility, manual
physical interaction and worldwide iOS distribution remain open.

## Compact interpreter: generic Array completion

The shared VM now implements Array.of, at, copyWithin, fill, the four find
methods, toLocaleString, toReversed, toSorted, toSpliced, with, flat and flatMap.
Observable coercion, property access and callbacks use verified yielding frames;
stable sorting and iterative flattening have bounded, traced scratch storage
released on normal, exceptional, fatal and cancelled completion. The shared sort
comparator completes left ToString before converting the right operand.
Object.prototype.toLocaleString supplies the non-Intl prerequisite, and the
standard sixteen Array unscopables flags are installed. Dependencies, the single
VM architecture and production quotas are unchanged. Proxy, Array.fromAsync,
cross-realm behavior, Date locale formatting and `with` syntax remain limitations;
this is not full Array or ES2025 conformance. See [JAVASCRIPT.md](JAVASCRIPT.md).

Portable verification passes **1,386 Rust tests and 2,990 Node checks**, formatting,
workspace/all-target Clippy, WASM build/Clippy and the standalone native probe
(42, three native calls). Two existing Rust ignores remain; Node has zero skips.
The VM suite has 313 tests, including 25 new operation/resource tests; the frontend
adds 22 group/resource tests. All 163 local Mantle cases pass under both Node
18.16.1 and 24.19.0 reference wrappers. Node 24 agrees on 162; one intentionally
checks ECMA-262's non-Intl zero-argument locale invocation, differing from Node's
ECMA-402 behavior. Node 18 additionally lacks APIs used by 38 cases. No Mantle
assertions are skipped. Earlier oracle mistakes and a test statistics-access
compile error remain preserved, with corrections preceding candidate validation.
These probes do not establish the preserved page-WASM native-import gate.

The frozen selection has **12 groups, 6,329 unchanged sources and 12,312 variants**.
Baseline projection from `40f99f6` is **9,072 pass / 807 fail / 2,431 unsupported /
2 resource**. The focused CLI run records **9,625 pass / 244 fail / 2,431 unsupported /
8 resource / 4 parent timeouts**. Its **557 fail-to-pass gains** comprise 413
behavior/abrupt-completion assertions, 106 builtin metadata checks, 30 actual
nonconstructor probes and eight unscopables metadata checks. All 66 historical
absent-method TypeError passes remain explicitly qualified: their negative
assertions alone do not trace the intended rejection. Eight typed-array locale
gains unblock existing behavior through Array locale setup, and eight resize
callback gains allow caught resize errors; neither establishes new resize support.

**Four previous passes hit the CLI parent wall deadline**, without retained VM
evidence. Their independent native counterparts pass, but the original failed
CLI retention checks remain. All 12,308 focused VM outcomes agree with native
categories and reasons. The 64 remaining Array failures comprise 62 requiring
missing Proxy and two reaching existing Function.prototype.toString source
retention limits through Array.at conversion. The source audit found no new
Array algorithm defect in those failures; unsupported checks remain nonpasses.

The full macOS Release run completes **80,410/80,410** with **39,874 pass /
6,144 fail / 34,249 unsupported / 72 harness / 71 resource**. All **39,299 prior
native passes remain**, with **575 fail-to-pass gains**. Raw passes are **49.59%**,
not a conformance or project-completion percentage. The 18 gains beyond the
focused selection are ten genuine Object locale controls and **eight incidental
inherited-Date metadata/type passes**: Date.prototype still lacks its own locale
method. All 65 earlier resource identities remain, plus six new setup resource
outcomes. No native timeout, internal, verification or protocol errors occur.

Those six newly reached resources stop at **typed-array construction after a
10,000-element Array.fill**, without completing all intended detached copyWithin assertions.
They formerly failed calling the absent fill method. The counters and source
locations do not establish fill as the dominant cost. Read-only inspection found
repeated linear property scans in both stages; a checked numeric-slot lookup
with complete fallback is a candidate for measurement in a subsequent checkpoint.
The unchanged two-second active limit is retained, and these remain optimization
blockers rather than passes. See `generic-fill-cost-review.md` in the evidence.

The offscreen Metal full run takes **135.224 seconds wall / 120.781 seconds active
test work**. Peak accounted VM heap is **4,629,688 bytes**; source buffers peak at
**2,771,357 bytes** and return to zero. UI diagnostics retain **11,299,187 bytes**,
the report occupies **87,776,882 bytes**, and final process footprint is
**135,939,128 bytes**. All ten native runner/UI assertions pass, including filtering,
pagination, GPU readback and activity ownership. The completed GPU capture was
inspected. Newly reached test work prevents an equal-work speed comparison;
offscreen execution does not prove physical Mac input or visible presentation.

All five serial Apple builds pass: CLI macOS plus Xcode macOS/iOS Debug and
Release. Each macOS configuration passes **199 fixture assertions plus native
button dispatch**. Release HTML5test passes **15/15**, scores **17/588**, and records
**315,419 microseconds** maximum job time. **macOS Debug HTML5test remains blocked**
by the unchanged two-second limit at `base.js:757:15`, recording **2,000,145
microseconds** maximum job time. Its 13 failed/blocked assertions, including GPU
capture, remain recorded.
The successful Release score capture was inspected independently.

The physical iPhone passes **113 fixture assertions and 15 HTML5test checks in
both Debug and Release**, including expansion, filtering, navigation and reload.
Maximum HTML5test job time is **1,938,451 microseconds Debug / 264,600 microseconds
Release**; Debug remains marginal with 61.5 ms headroom. Its full Release run
completes **80,410/80,410** in **106.501 seconds active test work**, with identical
per-case categories and reasons to macOS and all 39,299 prior passes retained.
The six active-time resource cases have different instruction/fuel counters at
termination; those differences are preserved, not normalized away. Peak VM heap
is **4,629,688 bytes**, source buffers return to zero, retained UI diagnostics are
**11,299,185 bytes**, and the report is **87,775,069 bytes**. All nine physical
runner/UI assertions pass. Fresh run identities and binary provenance identify
the installed candidate. Debug/Release HTML5test score and completed Test262 GPU
captures were inspected. Release remains installed. Automated device actions do
not replace manual touch-quality approval; no simulator was started.

Logical installed Release sizes including Test262 are **18.9207 MiB CLI /
21.7048 MiB macOS Xcode / 21.5569 MiB iOS**, below **64 MiB**. Corpus and license
remain **7,897,161 bytes (7.5313 MiB)**, **34.70% of macOS / 34.94% of iOS**.
All eight offscreen performance targets pass. Ten fresh processes record
**185.983 ms median launch to first GPU submission** (188.540 ms to ready), versus
182.956 ms previously, with range **176.206–1,394.904 ms**. The slow sample is
retained. Blank/demo footprint after idle is **36,864,984 / 42,615,768 bytes**,
versus 37,028,824 / 42,386,368 previously. Valid 30-second idle CPU is **0.06985% /
0.07586%** of one core. VM frame calls remain **1 / 3**, GPU submissions **2 / 3**,
owned textures **12,443,201 / 13,491,777 bytes** and buffers **832 / 66,112 bytes**,
excluding swapchain storage. These are uncontrolled macOS offscreen observations
with caches retained, not physical iPhone refresh measurements.

Evidence is in `artifacts/test262-es2025/array-completion/`, including source
selection, exact initial/final oracle records, failed preflight and replay proofs,
focused/full source audits and original timeout/resource envelopes. Production
and verification inputs remained frozen through candidate validation. Existing
Xcode-generated edits stay separate. Aggregate verification exits **1**, retaining
the macOS Debug HTML5test failure and all **four prior-pass CLI timeout
regressions**; independent successful native checks do not waive either gate.
The reproducible patch is `artifacts/test262-es2025/array-completion/source.patch`,
with exact replay metadata in `source-reproduction.json` against `40f99f6`.
ES2025 parity, browser-runtime feasibility, manual touch quality and worldwide
iOS distribution remain unresolved.

## Compact interpreter: remaining Reflect operations and shared descriptors

All thirteen ES2025 Reflect entry points now have implementations for the VM's
supported object types. Reflect.apply shares the bounded, yielding array-like
argument collector with construction. Property definitions share ordered
descriptor normalization and distinguish an internal Boolean rejection from
guest exceptions or fatal resource termination. Array length definitions perform
both observable numeric conversions before reading the current length descriptor,
preserving partial-shrink rollback and readonly state. Typed-array definitions
retain validity, attribute and detachment ordering. Queries preserve virtual
string indices and live mapped arguments. Object.setPrototypeOf and Reflect use
one implementation for cycle rejection and Object.prototype immutability.
Object.getOwnPropertyDescriptor's existing yielding key conversion is retained
through a shared helper. No dependency, second runtime or quota was added.

Proxy, module namespace objects and unsupported native internal methods remain
limitations. The Reflect selection still has 20 failures that reach missing
Proxy before the operation, plus two unsupported rest-parameter cases. This is
not a full Reflect or ES2025 conformance claim. See [JAVASCRIPT.md](JAVASCRIPT.md).

Portable checks pass **1,339 Rust tests and 2,827 Node checks**, formatting,
workspace/all-target Clippy, WASM build/Clippy and the standalone native probe
(42, three native calls). Two existing Rust ignores remain; Node has zero skips.
All **126 local Reflect/descriptor cases** pass Mantle's assertions under both
Node 18.16.1 and 24.19.0 reference wrappers. Node 24 agrees on all 126; Node 18
lacks newer APIs used by three cases, recorded without skipping Mantle assertions.
The VM unit suite passes 288 tests, including 24 new internal-operation,
descriptor and resource tests; the frontend adds 14 group/resource tests.
These checks do not establish the preserved page-WASM native-import gate.

The frozen upstream selection contains **12 complete families, 9,718 sources and
19,091 variants**. Baseline projection from `5e385ee` is **14,844 pass / 1,342 fail /
2,903 unsupported / 2 resource**. The focused CLI run records **15,075 pass /
1,123 fail / 2,874 unsupported / 2 resource / 17 parent timeouts**. Its 244 gains
comprise 218 fail-to-pass and 26 unsupported-to-pass cases. The source audit
qualifies 164 as behavioral, 54 as builtin metadata, 18 as nonconstructor checks,
and eight as weak conditional ordinary-property invariants. Those eight do not
establish dynamic function caller/arguments or legacy RegExp static captures.
All 38 previously incidental direct-Reflect TypeError checks remain passes;
independent positive checks now establish method presence, while the original
assertions retain their limited coverage. One upstream preventExtensions file
actually calls isExtensible, explicitly recorded in the source audit.

**Thirteen baseline passes became parent wall timeouts in the CLI run**. Three previous
unsupported cases and one failure also timed out. All 17 original envelopes
remain without retained VM evidence; they are not excused or selectively rerun.
Host swap usage was observed but does not establish a cause. All 19,074 focused
VM results agree with the independent macOS native categories and reasons.
Native counterparts of the timeouts are 14 passes and three unsupported; this
does not replace the original failed CLI regression checks.

The full macOS Release run completes **80,410/80,410** with **39,299 pass /
6,725 fail / 34,249 unsupported / 72 harness / 65 resource**. All **39,052 prior
native passes remain**, with **247 gains** (221 fail-to-pass, 26 unsupported-to-pass).
Resource identities are unchanged and there are no timeout, internal,
verification or protocol errors. Raw passes are **48.87%**, not conformance or
project completion. The three gains beyond the focused CLI total are one
timed-out HasProperty case and two new.target-via-Reflect.apply variants outside
the focused selection, which observe an actual call and undefined new.target.
The full gain audit counts 167 behavioral, 54 metadata, 18 nonconstructor and
eight weak conditional checks; it does not infer complete algorithms from totals.

The offscreen Metal full run takes **120.662 seconds wall / 106.264 seconds active
test work**. Peak accounted VM heap is **4,613,875 bytes**, source buffers peak at
**2,771,357 bytes** and return to zero, retained UI diagnostics are **11,328,256
bytes**, and the report is **88,066,471 bytes**. End-of-run process footprint is
**137,659,424 bytes**, separate from VM heap and blank/demo targets. All ten native
runner/UI assertions pass, including filtering, pagination, readback and activity
ownership. The completed GPU capture was inspected. Changed test coverage prevents
an equal-work speed claim; offscreen execution does not prove physical Mac input
or visible surface presentation.

All five serial Apple builds pass: CLI macOS and Xcode macOS/iOS Debug and
Release. Each macOS configuration passes **199 fixture assertions plus native
button dispatch**. Release HTML5test passes **15/15**, scores **17/588** and records
**312,907 microseconds** maximum active job time. **macOS Debug HTML5test remains
blocked** at `base.js:773:57`, with **2,005,834 microseconds** maximum job time
against the unchanged two-second limit. Its 13 failed/blocked assertions, including
the failed GPU capture, remain recorded; no successful Debug capture is inferred.

The physical iPhone passes **113 fixture assertions and 15 HTML5test checks in
both Debug and Release**, including expansion, filtering, navigation and reload.
Maximum HTML5test job time is **1,936,424 microseconds Debug / 261,840 microseconds
Release**; Debug remains marginal, with 63.6 ms headroom. Its full Release run
completes **80,410/80,410** in **85.421 seconds active test work**, with the same
per-case categories, reasons and non-timing evidence as macOS. All 39,052 prior
native passes remain; peak VM heap is **4,613,875 bytes**, source buffers return
to zero, UI diagnostics retain **11,328,253 bytes** and the report is **87,981,757
bytes**. All nine physical runner/UI checks pass. Fresh run identities and
installed binary provenance identify the build; the HTML5test score and completed
Test262 GPU captures were inspected. Release remains installed. No simulator was
started. Automated device actions do not replace manual touch-quality approval.

Logical installed Release sizes, including Test262, are **18.7927 MiB CLI /
21.5832 MiB macOS Xcode / 21.4354 MiB iOS**, all below **64 MiB**. Corpus and
license remain **7,897,161 bytes (7.5313 MiB)**, **34.89% of macOS / 35.13% of iOS**.
All eight offscreen performance targets pass. Ten fresh processes record
**182.956 ms median launch to first GPU submission** (184.602 ms to ready), versus
219.746 ms previously, with range **176.441–1,262.084 ms**. The slow sample remains
in the report. Blank/demo footprint after idle is **37,028,824 / 42,386,368 bytes**,
versus 36,766,680 / 40,960,984 previously. Valid 30-second idle CPU is **0.07199% /
0.08972%** of one core, versus 0.28826% / 0.14858%. VM frame calls remain **1 / 3**,
GPU submissions **2 / 3**, owned textures **12,443,201 / 13,491,777 bytes** and
buffers **832 / 66,112 bytes**, excluding swapchain storage. These are uncontrolled
macOS offscreen observations with caches retained, not iPhone refresh measurements.

Evidence is in `artifacts/test262-es2025/reflect-completion/`, including the first
compile's helper-visibility error and exact source replay. The visibility fix
preceded final validation. Production sources and verification inputs remained
frozen through the focused and native runs. Existing Xcode-generated edits stay
separate. Aggregate verification exits **1**, retaining the macOS Debug HTML5test
failure and all **13 prior-pass CLI timeout regressions**; successful independent
native runs do not waive those gates. The reproducible patch is
`artifacts/test262-es2025/reflect-completion/source.patch`, with replay metadata
in `source-reproduction.json` against `5e385ee`. ES2025 parity, browser-runtime
feasibility, manual touch quality and worldwide iOS distribution remain separate
unresolved gates.

## Compact interpreter: receiver-aware Reflect and construction

`Reflect.get`, `Reflect.set` and `Reflect.construct` now execute in the existing
VM. Shared property operations preserve receiver identity, yielding key
conversion, descriptors and exotic array/string/arguments/typed-array behavior.
Denied writes return false; setter exceptions retain their identity. Super
property access uses the same rules, with a denied super write throwing TypeError.
Construction preserves observable argument-list, prototype and conversion order,
including distinct `newTarget` and supported built-in subclasses. Error messages
retain UTF-16 and inherited cause handling. Temporary argument storage has one
owner across yields, exceptions, cancellation and fatal termination. Duplicate
legacy RegExp/Error/Date construction paths were removed. No dependency, second
execution engine or quota was added. See [JAVASCRIPT.md](JAVASCRIPT.md).

Portable checks pass **1,301 Rust tests and 2,701 Node checks**, formatting,
workspace/all-target Clippy, WASM build/Clippy and the standalone native probe
(42, three native calls). Two existing Rust ignores remain; Node has zero skips.
All **152 local Reflect cases** pass Mantle's assertions under Node 18.16.1 and
24.19.0 reference wrappers. Both references agree on 151; one records independently
audited edition-16 behavior for an invalid typed-array index with a distinct
receiver. The 151 RegExp property checks also pass under both references. Twenty-two
new VM tests cover property/constructor ordering, bounds and actual backing-store
release; the VM unit suite passes 264 tests. These portable probes do not establish
the preserved page-WASM native-import gate.

The frozen source-selected scope covers **25 groups, 8,927 sources and 17,597
variants**, including all 902 variants using the unchanged `isConstructor.js`
helper. Baseline projection from `bbc605d` was **12,298 pass / 1,343 fail / 3,942
unsupported / 14 resource**. The focused CLI result is **13,282 pass / 1,303 fail /
2,996 unsupported / 14 resource / 2 parent timeouts**. There are 986 gains
(320 fail-to-pass and 666 unsupported-to-pass), 280 newly reached unsupported-to-fail
cases, and 12,296 retained baseline passes. Two previous passes hit the six-second
parent wall deadline, without a retained VM result:

- `test/built-ins/TypedArray/prototype/sort/sort-tonumber.js#strict`
- `test/built-ins/ArrayBuffer/isView/arg-is-typedarray-constructor.js#strict`

Both complete as passes independently in the macOS and iPhone native runs. All
17,595 focused VM results agree with native categories and reasons. The original
CLI timeouts remain failed regression gates; no selective rerun replaces them and
their cause is unproven.

Both complete native Release runs finish **80,410/80,410**:
**39,052 pass / 6,946 fail / 34,275 unsupported / 72 harness / 65 resource**.
All **38,058 prior native passes remain**, with **994 gains** (328 fail-to-pass,
666 unsupported-to-pass). Resource case identities are unchanged, and timeout,
internal, verification and protocol counts are zero. All ordered case identities,
source hashes, categories, reasons and non-timing evidence agree between macOS
and the physical iPhone. This is **48.57% raw passes**, not conformance or project
completion. The source audit classifies the gains as **596 callable/constructor
metadata checks and 398 behavior/abrupt-path checks**. No new absent-method
incidental pass was identified; four focused variants have documented limits on
what their source actually exercises. Metadata passes do not establish whole
algorithms. All 280 newly reached failures remain nonpasses.

The macOS Release offscreen Metal run takes **127.485 seconds wall / 108.438
seconds active test work**. Peak accounted VM heap is **4,608,654 bytes**; peak
source buffers **2,771,357 bytes**, retained UI diagnostics **11,339,298 bytes**,
and the report **88,150,066 bytes**. Source buffers return to zero. End-of-run
process footprint is **139,789,344 bytes**, separate from VM heap and blank/demo
targets. All ten native runner/UI assertions pass, including progress, filtering,
pagination, readback and activity ownership; the completed GPU capture was
inspected. These are offscreen checks, not physical macOS input/presentation proof.
Changed test coverage prevents an equal-work speed claim.

All five serial Apple builds pass: CLI macOS, Xcode macOS Debug/Release and iOS
Debug/Release. Both macOS configurations pass **199 fixture assertions plus native
button dispatch**. Release HTML5test passes **15/15 checks**, scores **17/588**,
and records **307,172 microseconds** maximum active job time. **macOS Debug
HTML5test remains blocked** by `active execution time exceeded` at
`https://html5test.co/scripts/base.js:773:19`: **2,001,931 microseconds** maximum
active job time against the unchanged two-second limit. Required dependencies
loaded; 13 failed/blocked checks and the failed GPU capture remain preserved.
The aggregate verification exits 1 for this failure and the two CLI regressions.
No quota was raised and no failure was waived.

The reconnected physical iPhone 15 Pro Max passes **113 fixture assertions and
all 15 HTML5test checks in each of Debug and Release**, including expansion,
filtering, navigation and reload. Maximum active HTML5test job time is
**1,985,205 microseconds Debug / 254,457 microseconds Release**: Debug has only
14.8 ms headroom and remains marginal. Fresh run IDs, installed binary provenance
and GPU captures identify this build. The physical full Release run takes
**89.408 seconds active test work**, retains the same **4,608,654-byte** peak VM
heap, and passes all nine native runner/UI checks. Its report is **88,065,964
bytes**, retained UI diagnostics **11,339,295 bytes**, and final source retention
zero. The completed GPU capture was inspected. Release remains installed; no
simulator was started. Automated device actions do not replace manual touch-quality
approval or establish full text-input parity.

Logical installed Release sizes including Test262 are **18.7593 MiB CLI /
21.5301 MiB macOS Xcode / 21.3979 MiB iOS**, all below **64 MiB**. Corpus and license
remain **7,897,161 bytes (7.5313 MiB)**, **34.98% of macOS / 35.20% of iOS**.
All eight offscreen performance targets pass. Ten fresh processes record
**219.746 ms median launch to first GPU submission** (221.562 ms to ready), versus
204.600 ms in the previous checkpoint. The range is **189.463–1,546.697 ms**;
the slow startup remains recorded. Blank/demo footprint after idle is
**36,766,680 / 40,960,984 bytes**, versus 36,783,040 / 42,320,832 previously.
Valid 30-second idle CPU is **0.28826% / 0.14858%** of one core, versus
0.20283% / 0.12511%. VM frame calls stay **1 / 3**, GPU submissions **2 / 3**,
owned texture bytes **12,443,201 / 13,491,777** and buffer bytes **832 / 66,112**,
excluding swapchain storage. OS caches were retained; these are uncontrolled
offscreen macOS observations, not iPhone refresh-rate measurements.

Earlier failed attempts remain under `artifacts/test262-es2025/reflect-core/`.
They include a new-test Clippy lint, invalid JSON encoding of a surrogate test,
stale Date/RegExp expectations, and internal VM tests that lacked live-job or
continuation setup. Corrections preserve or strengthen semantic and ownership
assertions; Node controls independently establish the updated conversion and
RegExp subclass expectations. Production code stayed frozen after the focused
run, and rebuilt Release example binaries are byte-identical. Original logs,
patches, reference disagreements and both timeout envelopes remain alongside
`continuation-2/completion.json`, the final pass audits and cross-platform report.

Remaining Reflect methods, Proxy, foreign realms, native-function superclasses,
custom superclass prototype accessors, BigInt and shared memory remain outside
this checkpoint. Native descriptor operations and Error options need bridge
capabilities not yet provided. Date's ordinary calendar-string call and existing
regex mode limitations remain explicit. The unchanged profile is **10 million
units / two seconds active execution / 16 MiB accounted heap**, with the separate
cooperative six-second Test262 case deadline. Full ES2025 parity is incomplete.
Apple builds, browser runtime, physical/manual input, page-WASM imports and
worldwide iOS distribution remain separate gates. The three existing Xcode-generated
project/scheme edits are unchanged and excluded. A binary source patch against
`bbc605d` is preserved and replayed to the identical Git tree using temporary
indexes; `source-reproduction.json` records its hash and included files.

## Compact interpreter: Number typed-array algorithms

This and subsequent sections preserve historical checkpoint results and limits.

Number typed arrays now implement iteration, static `from`/`of`, species
construction and 27 prototype algorithms in the existing VM and buffer storage.
Sorting uses a stable numeric merge. Alias-sensitive copying retains the
separate rules for `set`, `slice` and `copyWithin`; iterators read internal view
bounds and stay completed after an abrupt end. Frame-owned, GC-traced scratch is
released on return, exception, cancellation and fatal resource termination.
`TypedArray.of` transfers admitted argument storage without a second copy;
retained storage and allocation debt have separate ownership, including bound,
spread, apply and queued-call paths. The shared integer conversion normalizes
truncated zero, and null/undefined loose equality no longer coerces other values.
No dependency, execution engine or quota was added. See [BINARY_DATA.md](BINARY_DATA.md).

Portable checks pass **1,271 Rust tests and 2,549 Node checks**, formatting,
workspace/all-target Clippy, the WASM build and WASM Clippy, and the standalone
native probe. Two existing Rust ignores remain; Node has zero skips. Eleven
ownership regressions execute in the workspace run. The selected frontend run
passes 68 tests. All **145 local algorithm cases** pass Mantle's expectations
under both Node reference wrappers. Node 24 agrees on 141; four retain independently
audited edition-16 behavior for iterator completion, shrinking copyWithin and
subarray species argument count. Node 18 records 30 reference differences,
including APIs it lacks; none skips Mantle's assertions.

The frozen focused selection covers **22 groups, 7,731 sources and 15,327
variants**, with unchanged upstream sources and helpers. The final CLI run is
**10,879 pass / 1,098 fail / 3,347 unsupported / 3 parent timeouts**. All **9,578**
baseline passes remain, with **1,301 fail-to-pass** transitions. The three parent
timeouts were one prior failure and two prior unsupported cases; they have no VM
result. They independently finish as pass/unsupported/unsupported in the native
run. All 10,879 focused passes remain native passes, and all other categories and
reasons agree. Native evidence does not replace the CLI timeouts or establish
their cause.

The complete **macOS Release, offscreen GPU** run finishes **80,410/80,410**:
**38,058 pass / 6,994 fail / 35,221 unsupported / 72 harness / 65 resource**.
All **36,740** prior native passes remain. All **1,318** transitions are
fail-to-pass; there are no new resource failures. Timeout, internal, verification
and protocol counts are zero. This is **47.33% raw passes**, not a conformance or
project-completion percentage. The new gains include 920 algorithm checks, 200
metadata/alias checks, 128 implemented negative paths, 56 iterator consumers,
six reflection checks newly reached and eight nullish equality checks.

The previous 368 incidental-pass watchlist was re-audited: 302 now exercise
implemented negative paths; 54 remain metadata-only assertions; two toSorted
checks permit zero callbacks and remain weak evidence. Ten remain incidental:
two upstream `findlast` spelling cases, two absent Reflect.construct cases and
six absent BigInt DataView cases. Earlier BigInt qualifications remain explicit.
No raw verdict was rewritten, and no adjusted conformance score is claimed.

Ten macOS native assertions pass, including live progress, filtering, pagination,
GPU readback and balanced activity ownership. The completed GPU image was
inspected. The full run takes **138.662 seconds wall / 122.363 seconds active test
work**. Peak accounted VM heap is **4,606,887 bytes**; peak source buffers are
**2,771,357 bytes**, retained UI diagnostics **11,488,063 bytes**, and the report
**88,458,194 bytes**. Source buffers return to zero. End-of-run process footprint
is **133,727,264 bytes**, separate from VM heap and blank/demo targets. More
algorithms now execute; this is not an equal-work speed comparison.

All five serial Apple builds pass: CLI macOS, Xcode macOS Debug/Release and iOS
Debug/Release. Both macOS configurations pass **199 fixture assertions plus
native button dispatch**. Release HTML5test passes all **15 checks** and scores
**17/588**, with **293,815 microseconds** maximum active job time. The initial
Debug HTML5test run is blocked by a rejected required response for
`https://html5test.co/assets/modules.js`: **“Resource response rejected (status,
origin, or byte limit)”**. Its exact status/origin/byte cause was not captured.
This run stopped before the score. A separately recorded Debug recheck loads
the dependency and passes all **15 checks**, including reload, with **1,947,630
microseconds** maximum active job time. That leaves little headroom beneath the
unchanged two-second budget and does not establish a fix for the earlier timeout
or a cause for the rejected response. The original response and all 13 failed or
blocked assertions remain preserved; the original aggregate pipeline exits 1.

The user returned during verification. On the connected physical iPhone 15 Pro
Max, **Debug and Release each pass 113 fixture checks and all 15 HTML5test checks**,
including score 17/588, expansion, filtering, navigation and reload. Maximum active
HTML5test job time is **1,710,868 microseconds Debug / 233,426 microseconds Release**.
Fresh run IDs and GPU captures prove these are current-build device results.
The physical Release run completes all **80,410 cases**, with **84.519 seconds
active test work**. Every case matches macOS in identity, source hash, category,
reason and non-timing evidence. All nine native runner/UI checks
pass; the completed GPU capture was inspected. Peak accounted VM heap remains
**4,606,887 bytes**. The report is **88,449,471 bytes**, with **11,488,061 bytes**
of retained UI diagnostics and zero final source-buffer retention. These new
checks supersede the original frozen pipeline's AFK markers; no simulator was
started. Automated responder/control actions remain distinct from new human
touch-quality approval and full text-input parity.

Logical installed Release sizes including Test262 are **18.6469 MiB CLI /
21.4201 MiB macOS Xcode / 21.2722 MiB iOS**, below **64 MiB**. The corpus and license
remain **7,897,161 bytes (7.5313 MiB)**: **35.16% of macOS / 35.40% of iOS**.
All eight offscreen performance targets pass. Ten fresh starts record
**204.600 ms median launch to first GPU submission** (208.749 ms to ready),
ranging **192.662–1,421.110 ms**; the first outlier remains. Blank/demo footprint
before idle is **35.9697 / 40.8447 MiB**, falling to **35.0790 / 40.3603 MiB**.
Valid 30-second idle CPU is **0.20283% / 0.12511%** of one core. VM frame calls stay
**1 / 3**, GPU submissions **2 / 3**, owned texture bytes **12,443,201 / 13,491,777**,
and buffer bytes **832 / 66,112**, excluding swapchain storage. OS caches were
retained. These measurements are offscreen macOS observations, not iPhone or
physical-presentation performance results.

The first attempt's eight species regressions exposed the shared nullish equality
bug; two further failures exposed negative fractional index normalization. That
attempt also stopped at formatting, and a second preflight stopped at Clippy's
slice-argument lint before guest execution. Both exact source patches, binaries
where built, reports and original timeout records remain under `attempt-1/` and
`attempt-2/`. Corrections were made without relaxing assertions or quotas.
Current evidence is in `artifacts/test262-es2025/typed-array-algorithms/`.

BigInt, shared memory, Proxy, foreign realms and other missing dependencies remain
explicit blockers. The 38 remaining failures in the main TypedArray family stop
at Reflect.set, Array.fill/toLocaleString, SharedArrayBuffer or Function source
prerequisites. Full ES2025 parity remains incomplete. Apple builds, browser
runtime, physical-device checks, page-WASM native imports and worldwide iOS
distribution remain separate gates. The three pre-existing Xcode-generated
project/scheme edits remain unchanged and excluded from this checkpoint. A binary
source patch against `aefa6e5` is preserved and replayed to the identical Git tree
using temporary indexes; its manifest is `source-reproduction.json` in the
checkpoint evidence directory.

## Compact interpreter: Number typed-array foundation

This and the sections below preserve earlier checkpoint evidence. Superseded
limitations and AFK markers describe those earlier runs.

The ten Number typed-array families now use the existing ArrayBuffer backing
store, including Float16Array and ties-to-even Uint8ClampedArray conversion.
Views retain buffer identity, offset, element format and fixed or tracking
length; they do not allocate an ordinary property per element. Constructor
branches handle primitive lengths, buffers, typed views, iterables and array-like
objects with their specified conversion and observable lookup order. Same-kind
copies retain raw bits. Integer-indexed reads, writes, descriptors, deletion,
prototype barriers and ordinary-property fallback share one implementation
across reflection, Object.assign, spread and generic Array species writes.
Construction and conversions use bounded VM continuations and add no dependency
or separate execution engine. Production quotas remain unchanged.

Private iterable lists and unpublished buffers are frame-owned, including fatal
quota and cancellation exits. The first verification attempt exposed retained
iterator-list storage when fatal termination bypassed guest finally blocks;
explicit frame ownership now releases that storage on every exit. Two VM tests
inspect the actual allocation before collection, not only the accounting total.
That failed attempt and the exact source/binaries remain preserved. A second
attempt reached all focused upstream cases but stopped at a stale unit test that
still expected Number typed-array constructors to be absent. Only its cfg(test)
expectations were updated; the production harness policy and helper lists were
not changed. The test-only correction produced byte-identical Release executables;
all 1,222 Rust tests then passed, before Clippy found two mechanical style issues.
Those issues were corrected without suppressing the lints. The prior failures,
source patches, binaries and reports remain in the three attempt directories;
the corrected source passed the complete portable and Apple build sequence.

The local fixture contains **95 cases**, all passing in Mantle under the Node
18.16.1 and 24.19.0 reference runs. Node 24 agrees on **92**. Three controls retain
pinned edition-16 behavior where both references disagree: two invalid numeric
writes through a different receiver and Object.isSealed after preventing
extensions on a nonempty typed array. Node 18 lacks APIs used by another **19**
cases; those reference observations remain explicit while Mantle must still pass
every expected result. See [BINARY_DATA.md](BINARY_DATA.md).

Final portable checks pass **1,222 Rust tests and 2,404 Node checks**, formatting,
workspace/all-target Clippy, the WASM build and standalone native probe. Two
existing Rust ignores remain; Node has zero skips. The new coverage includes
13 frontend and 11 VM tests. These probes do not establish the separate
page-WASM native-import gate.

All five serial Apple builds pass. Both macOS configurations pass **199 fixture
assertions plus native button dispatch**. Release HTML5test passes all **15
checks**, with **17/588** rather than 15/588 and **300,420 microseconds** maximum
active job time. Debug passes its first 14 checks, including the initial score,
but reload exceeds the unchanged two-second active budget at `base.js:773:18`
(**2,006,962 microseconds** maximum job time). Its 241 collections account for
**1,239,756 of 2,289,614 active microseconds** across jobs. This failed gate is
retained separately while independent Release checks complete.

The frozen focused selection contains **11 complete groups, 6,738 sources and
13,410 variants**. The final CLI run reports **8,963 pass / 2,262 fail /
2,184 unsupported / 1 parent timeout**, compared with **7,910 / 1,108 / 4,392**.
The **1,054 new raw passes** include **634** foundation/interoperability checks
and **52** checks of existing buffer/DataView behavior newly reached with real
typed arrays. **368 are incidental noncoverage:** 312 absent-target TypeErrors,
54 missing-property/undefined-equality assertions and two swallowed toSorted
errors accepting zero callbacks. The earlier 24 incidental BigInt DataView
passes remain qualified; six additional ones are included in the new 368.
These are source qualifications alongside unchanged verdicts, not an adjusted
conformance score.

The final CLI timeout is
`DataView/prototype/setFloat32/index-is-out-of-range.js#strict`, a prior pass,
with no VM evidence. The earlier two CLI timeouts remain recorded separately:
`Object/assign/strings-and-symbol-order.js#sloppy` was a prior pass, and
`TypedArray/prototype/filter/callbackfn-set-value-during-iteration.js#strict`
was previously unsupported. They complete as pass and fail respectively in the
final CLI and native runs. The current DataView timeout passes independently in
the native run with 935 microseconds of VM active work. The other **13,409** final
focused categories/reasons agree with native results. The native result does not
replace the CLI timeout or establish its cause; no native timeout occurred.

The full **macOS Release, offscreen GPU** run completes **80,410/80,410**:
**36,740 pass / 8,312 fail / 35,221 unsupported / 72 harness / 65 resource**.
All **35,628** prior passes remain. The **1,112 additional raw passes** comprise
322 fail-to-pass and 790 unsupported-to-pass transitions. Source review qualifies
**692** foundation/interoperability checks, **52** existing buffer/DataView checks
newly reached, and the **368** incidental noncoverage cases described above.
The 58 gains outside the focused selection cover 42 subclass variants, 14 generic
Array callback/resize interactions and two small-concat variants. The resize
cases do not establish which caught resize branch executed.

Another **1,534** previously unsupported cases now reach visible failures.
The two new resource outcomes are the strict/sloppy large typed-array concat
case: they previously stopped at missing Uint8Array and now exhaust the unchanged
10-million-unit fuel budget during that workload. These remain nonpasses;
no quota was raised. Timeout, internal, verification and protocol counts are zero.
Ten native assertions pass, including progress, filtering, pagination, GPU
readback and balanced activity ownership; the completed GPU image was inspected.

The native run takes **112.368 seconds wall / 98.729 seconds active test work**.
Peak accounted VM heap is **4,586,112 bytes**, peak source buffers **2,771,357
bytes**, retained UI diagnostics **11,570,660 bytes**, and the full report
**89,002,058 bytes**. Source buffers return to zero. End-of-run process footprint
is **138,888,224 bytes**, separate from VM heap and blank/demo targets. The run
executes more cases than its predecessor; it is not an equal-work speed benchmark.

Logical installed sizes including Test262 are **18.5335 MiB CLI / 21.2777 MiB
macOS Xcode / 21.1298 MiB iOS**, below **64 MiB**. The Apple bundles grow by about
**91 KiB**. The unchanged corpus and license occupy **7,897,161 bytes (7.5313 MiB)**:
**35.40% of macOS / 35.64% of iOS**. All eight offscreen performance targets pass.
Ten fresh starts record **216.027 ms median launch to first GPU submission**
(217.437 ms to ready), ranging **187.766–1,465.896 ms**; the first outlier remains.
Blank/demo footprint before idle is **45.2509 / 49.5634 MiB**, falling to
**35.7040 / 40.3134 MiB** afterward. Valid 30-second idle CPU is **0.06185% /
0.06089%** of one core. VM frame calls remain **1 / 3**, GPU submissions **2 / 3**,
owned texture bytes **12,443,201 / 13,491,777**, and buffer bytes **832 / 66,112**,
excluding swapchain storage. OS caches were retained. These observations do not
verify physical presentation or iPhone performance.

Typed-array iterators, static from/of and separate prototype algorithms remain
absent. BigInt, shared memory, Proxy, foreign realms and other missing dependencies
remain explicit blockers. Raw passes do not establish complete typed-array or
ES2025 compatibility. Current evidence is in
`artifacts/test262-es2025/typed-array-foundation/`. Aggregate verification remains
**exit 1** for the Debug HTML5test reload failure; the independent Release gates
complete. Physical iPhone readiness, installation, runtime and touch checks remain
**pending while AFK**; none was attempted and no simulator was started. A replayable
source patch is preserved against `56b914f`; the three pre-existing Xcode-generated
project/scheme edits remain excluded and unchanged. Apple builds, browser runtime,
physical devices, page-WASM native imports and worldwide iOS distribution remain
separate gates. Full ES2025 parity remains incomplete.

## Compact interpreter: shared UTF-16 constants

String constants now retain immutable `Arc<[u16]>` backing from admitted
bytecode through runtime values. Dispatch no longer copies the constant's UTF-16
payload into a temporary vector and a new runtime allocation on every execution.
There is one program image, with no added dependency or executable-memory tier.
NUL, lone surrogates and original JavaScript string behavior are preserved.
Six new VM tests cover actual repeated dispatch across yields and collection,
shared ownership, last-reference release, rejected admission, caller mutation
isolation and capacity accounting. Other instruction operands remain unchanged;
the inline `JsInstruction` size is still **56 bytes**.

Admission conservatively charges each operand/program for its slice, Arc
counters and alignment, including when programs share backing. Existing live
value charges, allocation debt, safepoints, instruction order and production
limits remain unchanged. Accounted memory is not physical footprint. The package
is slightly larger, so this checkpoint claims reduced repeated copying, not a
smaller executable or a measured process-memory reduction.

The five checked-in [interpreter workloads](../benchmarks/interpreter/README.md)
and their checksums were frozen against `6234741` before changing the VM. Node
24 verifies all five unchanged sources. Preserved baseline and candidate Release
executables ran serially in the declared **ABBAABBA** order: four invocations per
version, each with one cold job and 15 repeated jobs. Every job's checksum,
instruction/work-unit sequence and collection count match. The following are
medians of the four invocation medians, in active microseconds:

| Workload | Baseline | Shared constants | Change |
| --- | ---: | ---: | ---: |
| UTF-16 constants | 8,030.5 | 7,171.5 | -10.70% |
| Object/string churn | 5,994.5 | 5,718.0 | -4.61% |
| Sparse transforms | 5,166.0 | 5,164.0 | -0.04% |
| DataView numbers | 80,844.0 | 77,879.0 | -3.67% |
| Numeric control | 7,009.0 | 7,262.5 | +3.62% |

The numeric result triggered one separately declared ABBAABBA diagnostic with
32 repeated jobs: **7,164.75 → 7,107.25 microseconds (-0.80%)**, with overlapping
invocation ranges. Both experiments and all outliers remain recorded; the second
does not replace the first or prove equivalence. The clearest observed benefit
is the targeted UTF-16 workload. No universal speedup or iPhone improvement is
claimed. Peak accounted bytes change by **-224 to +1,056 bytes** across these
workloads, and collection counts are unchanged.

Portable checks pass **1,198 Rust tests and 2,309 Node checks**, formatting,
workspace/all-target Clippy, the WASM build and standalone native probe. Two
existing Rust ignores remain; Node has zero skips. All five serial Apple builds
pass. Both macOS configurations pass **199 fixture assertions plus native button
dispatch**. Release HTML5test passes all **15 checks**, retaining **15/588**;
its final realm records **285,458 microseconds** maximum job time.

Debug HTML5test passes the first **14 checks**, including its initial score and
interaction checks, but reload exceeds the unchanged two-second active budget
at `base.js:757:15` (**2,000,083 microseconds** maximum job time). Its 239
collections account for **1,217,411 of 2,240,229 active microseconds** across jobs.
The original verification helper recognized only initial-score timeouts and
stopped here. Its failure and evidence are preserved unchanged; a separate,
hash-checked continuation ran only the unfinished independent Release checks.
Aggregate verification remains **exit 1**. Physical iPhone readiness, install,
runtime and touch checks remain **pending while AFK**; no simulator was started.

The full **macOS Release, offscreen GPU** run completes **80,410/80,410**:
**35,628 pass / 7,102 fail / 37,545 unsupported / 72 harness / 63 resource**.
Every category and diagnostic reason matches the preceding checkpoint; all
35,628 prior passes remain. Timeout, internal, verification and protocol counts
are zero. The preceding checkpoint's **24 incidental missing-BigInt-method
passes remain qualified**, and these totals do not establish ES2025 conformance.
Ten native assertions pass, including progress, filtering, pagination, GPU
readback and balanced activity ownership; the final GPU image was inspected.
The run takes **106.734 seconds wall / 92.505 seconds active test work**, with
**4,568,232 bytes** peak accounted VM heap, **2,771,357 bytes** peak source
buffers, **11,809,179 bytes** retained UI diagnostics and an **89,340,612-byte**
full report. Source buffers return to zero. End-of-run process footprint is
**180,454,432 bytes**, separate from VM heap and the blank/demo targets.

Logical installed sizes including Test262 are **18.4517 MiB CLI / 21.1892 MiB
macOS Xcode / 21.0413 MiB iOS**, below **64 MiB**. All eight offscreen performance
targets pass. Ten fresh starts record **204.294 ms median launch to first GPU
submission** (204.926 ms to ready), ranging **186.634–1,169.718 ms**; the first
outlier remains. Blank/demo footprint before idle is **35.9697 / 48.9385 MiB**,
and afterward **35.1884 / 40.5166 MiB**. Valid 30-second idle CPU is
**0.05902% / 0.05961%** of one core. VM frames remain **1 / 3**, GPU submissions
**2 / 3**, owned texture bytes **12,443,201 / 13,491,777**, and buffer bytes
**832 / 66,112**, excluding swapchain storage. OS caches were retained. These
measurements do not verify physical presentation or iPhone performance.

Raw experiments, source audits, build provenance and the original failure plus
continuation are in `artifacts/test262-es2025/compact-constants/`. A replayable
source patch is preserved against `6234741`; the three existing Xcode-generated
project/scheme edits remain excluded and unchanged. Apple build, browser-runtime,
physical-device, page-WASM native imports and worldwide iOS distribution gates
remain separate. Full ES2025 parity remains incomplete.

## Compact interpreter: ArrayBuffer and DataView foundation

The JavaScript lane now owns nonshared ArrayBuffer storage and DataView objects,
with construction, metadata, species-aware slicing, resize, transfer,
detachment and all nine Number-valued load/store formats, including Float16.
Views retain buffer identity and bounds without copying its bytes. Shared
conversion, storage and numeric paths add no dependency or separate execution
engine. Float16 rounds directly from binary64, preserving ties-to-even and
signed zero. Callback order, subclass `newTarget`, detached/out-of-bounds views,
and fixed versus automatic view lengths are covered by the new tests.

Zeroing/copying advances in 4 KiB chunks through normal VM continuations.
Replacement storage remains private until successful commit; exceptions,
cancellation and fatal resource exits release unpublished storage. Capacity and
old/replacement overlap are accounted. The portable backing-block domain ends
at `i32::MAX`, matching wasm32 `Vec` addressability on all targets; this is
separate from logical `ToIndex` and the unchanged, fatal production quotas.
See [BINARY_DATA.md](BINARY_DATA.md) for the ownership and admission contract.
Test262's `$262.global` is the actual realm global, and its trusted detach
function operates on this same storage. Other host capabilities remain explicit
blockers; ordinary pages receive no detachment host function.

The unchanged focused selection contains **11 complete groups, 1,058 sources
and 2,116 variants**. Results are **1,578 pass / 356 fail / 182 unsupported**,
against **512 / 1,248 / 356** previously. All 512 prior passes remain. The core
ArrayBuffer group is **266 pass / 84 fail / 34 unsupported**; DataView is
**800 / 194 / 106**. Reviewed core failures depend on missing typed arrays,
shared buffers, BigInt methods or `Reflect.construct`.

**24 of the DataView passes are incidental:** calling an absent BigInt method
throws the TypeError expected by those tests. They are retained in the raw
results and explicitly qualified, not claimed as BigInt support. Source review
of all newly passing variants found no additional such cases. Raw Test262
outcomes are not a percentage of language conformance. Typed arrays, BigInt,
SharedArrayBuffer, Atomics, Proxy and foreign realms remain incomplete.

Portable checks pass **1,192 Rust tests and 2,309 Node checks**, formatting,
workspace/target Clippy, the WASM build and standalone native probe. Two existing
Rust ignores remain; Node has zero skips. New coverage includes 35 frontend,
16 VM/codec and six runner tests. **114 local JavaScript checks** pass against
both Node 18.16.1 and Node 24.19.0: 64 ordinary differentials and 50 modern
specification assertions, also compared to Node 24 where its APIs are present.
Node 18's missing modern APIs are recorded rather than skipped. The first
build's two compile errors and source-review accounting correction remain in
`attempt-1/`; no guest result was produced by that attempt. The corrected source
passed the complete verification sequence. These probes do not establish the
separate page-WASM native-import gate.

All five serial Apple builds pass with four existing nonfatal AppIntents
warnings. Both macOS configurations pass **199 fixture assertions plus native
button dispatch**. Release HTML5test passes **15 checks**, retaining **15/588**
and **303,772 microseconds** maximum active job time. Debug HTML5test still
reaches the unchanged two-second active limit: maximum job time is **2,000,000
microseconds**, with **1,226,863 microseconds** in 241 collections across jobs.
Its failed score/interaction checks and pending-frame GPU capture remain failed.
The aggregate verification exit is **1**, retaining this blocker while
independent Release checks complete. Physical iPhone readiness, installation,
runtime and touch checks remain **pending while the user is AFK**; none was
attempted and no simulator was started.

The full **macOS Release, offscreen GPU** run completes **80,410/80,410**:
**35,628 pass / 7,102 fail / 37,545 unsupported / 72 harness / 63 resource**.
All **34,540** prior passes remain. **924 fail-to-pass and 164 unsupported-to-pass**
transitions give **1,088 additional raw passes**, including the 24 caveats above.
Thirty previously unsupported variants now fail at missing dependencies; those
failures remain visible. The 22 gains outside the core families cover
`Array.from` with buffers, sealing checks and buffer/view subclass construction.
No new resource outcomes occur, and timeout, internal, verification and protocol
counts are zero. All 2,116 focused native categories/reasons match the CLI.
Ten native assertions pass, including progress, filtering, pagination, GPU
readback and one balanced native activity token. The completed GPU image was
inspected.

The native run took **106.229 seconds wall / 93.300 seconds active test work**.
Peak VM heap was **4,468,740 bytes**, peak source buffers **2,771,357 bytes**,
retained UI diagnostics **11,809,180 bytes**, and the full report **89,421,342
bytes**. Source buffers returned to zero. End-of-run process footprint was
**175,850,528 bytes**, separate from VM heap and blank/demo targets. The run
executes newly reachable tests, so its duration is not an equal-work VM benchmark.

Logical installed sizes including Test262 are **18.4206 MiB CLI / 21.1557 MiB
macOS Xcode / 21.0079 MiB iOS**, below the **64 MiB** target. All eight offscreen
performance targets pass. Ten fresh processes record **208.623 ms median launch
to first GPU submission** (209.467 ms to ready), ranging **192.765–1,349.750 ms**;
the first-start outlier remains recorded. Blank/demo footprint before idle is
**41.9384 / 40.0635 MiB**, falling to **35.1259 / 39.5635 MiB** afterward.
Valid 30-second idle CPU is **0.06795% / 0.05545%** of one core. VM frames remain
**1 / 3** and GPU submissions **2 / 3**. Owned texture bytes are
**12,443,201 / 13,491,777**, buffer bytes **832 / 66,112**, excluding swapchain
storage. OS caches were retained. These are offscreen measurements, not physical
presentation or iPhone results.

The compact portable interpreter remains the priority. The existing Release
HTML5test run spends **138,178 of 382,371 active microseconds** in GC; this
supports investigating allocation/collection costs before adding a native
compiler. [EXECUTION_TIERS.md](EXECUTION_TIERS.md) records the measurement and
specialization sequence. No JIT, executable-memory entitlement, broad bytecode
compaction or claimed interpreter speedup is introduced by this checkpoint.

Frozen selections, oracle review, exact raw results, source audits, Apple
provenance and measurements are preserved in
`artifacts/test262-es2025/binary-data/`. A replayable source patch is preserved
against `12ec0ed`; existing Xcode-generated project/scheme edits are excluded
and unchanged. Apple build, browser-runtime, physical-device, page-WASM and
worldwide iOS distribution gates remain separate. Full ES2025 parity is incomplete.

## Bound-function metadata and prototype capture

`Function.prototype.bind` now captures the target's internal prototype before
metadata getters, performs an own-length check and an ordered ordinary name
read, and installs readonly/nonenumerable/configurable
own metadata. Number-only length handling retains infinity and large integers;
names retain UTF-16 and lone surrogates. Getter callbacks use resumable frames.
Bound targets, receivers, arguments, helper caches and descriptor/name storage
remain rooted and accounted. Existing invocation and `newTarget` forwarding and
all production limits remain unchanged.

Opaque native `HostFunction` values lack a complete descriptor/prototype
contract. Binding those values now produces explicit unsupported evidence before
native invocation, replacing the earlier metadata-free admission. Heap-backed VM
intrinsics remain supported. Proxy, foreign realms and restricted inherited
Function `caller`/`arguments` accessors remain incomplete.

The selection is frozen before execution: **eight complete source families,
340 sources and 663 variants**, with a baseline of **567 pass / 60 fail / 36
unsupported**. Release CLI results are **583 pass / 44 fail / 36 unsupported**:
16 fail-to-pass transitions, all 567 previous passes retained, no resource or
timeout outcomes, and unchanged upstream sources/metadata. The 28 new frontend
tests and existing Array-species tests pass; **103 Node differentials** pass on
both Node 18.16.1 and Node 24.19.0. Portable checks pass **1,135 Rust tests and
2,195 Node checks**, formatting, workspace/target Clippy, the WASM build and
standalone native probe. Two existing Rust ignores remain; Node has zero skips.
New coverage includes nine VM tests. These probes do not establish page-WASM
native imports. All five serial Apple builds pass, with four existing nonfatal
AppIntents metadata warnings. Both macOS configurations pass **199 fixture
assertions plus native button dispatch**; Release HTML5test passes **15 checks**
with its **15/588** score and **306,955 microseconds** maximum active job time.

Debug HTML5test remains blocked: **2,006,685 microseconds** maximum job time
exceeds the unchanged two-second limit. Its 238 collections total **1,218,013
microseconds** across jobs; result/interaction assertions and the pending-frame
GPU capture remain failed. Independent Release verification completed while the
aggregate native gate retains exit **1**. The user is AFK; physical readiness,
installation, runtime and touch checks remain pending and are not attempted.
No simulator was started.

The full **macOS Release, offscreen GPU** run completes **80,410/80,410**:
**34,540 pass / 7,996 fail / 37,739 unsupported / 72 harness / 63 resource**.
All **34,524** previous passes remain. The **16 fail-to-pass** transitions are
exactly the focused gains; every other category and reason remains unchanged.
There are zero timeout, internal, verification and protocol outcomes. All 663
focused native categories/reasons match the CLI. Ten native assertions pass,
including progress, filter/pagination, GPU capture and balanced native activity.
The completed GPU image was inspected. One activity token was acquired and
released, with no token active after completion.

The run took **94.523 seconds wall / 81.568 seconds active test work**. Peak VM
heap was **4,428,419 bytes**, peak source buffers **2,771,357 bytes**, retained UI
diagnostics **11,870,490 bytes**, and the full report **89,713,834 bytes**. Source
buffers returned to zero. End-of-run process footprint was **183,305,248 bytes**,
separate from VM heap accounting and blank/demo targets.

Logical installed sizes including Test262 are **18.3408 MiB CLI / 21.0648 MiB
macOS Xcode / 20.9169 MiB iOS**, below 64 MiB. All eight offscreen performance
targets pass. Ten fresh processes record **204.034 ms median launch to first GPU
submission** (204.862 ms to ready), ranging **192.294–1,279.578 ms**; the median
meets 500 ms despite the first-start outlier. Blank/demo footprints before idle
are **41.6259 / 49.5478 MiB**, falling to **35.0009 / 40.7197 MiB** afterward.
Valid 30-second idle CPU is **0.06159% / 0.06773%** of one core. VM frames stay at
**1 / 3** and GPU submissions at **2 / 3**. Owned texture bytes are
**12,443,201 / 13,491,777**, buffer bytes **832 / 66,112**; swapchain storage is
excluded. OS caches were retained; these are offscreen submission timings, not
physical presentation or iPhone measurements.

Frozen selections, initial oracle sources/spec extracts, raw reports, build
provenance and measurements remain in `artifacts/test262-es2025/bound-functions/`.
The source patch is preserved against `ad91dec`; existing Xcode-generated project
and scheme edits remain excluded and unchanged. Apple build, browser-runtime,
physical-device, page-WASM and worldwide iOS distribution gates remain separate.
Full ES2025 parity is incomplete.

## Array species, concat spreadability and native work scheduling

`map`, `filter`, `slice`, `splice` and `concat` now construct results through
resumable Array species resolution. Constructor and species getters, custom
construction, indexed reads and checked own-property definitions preserve
ordering, exceptions and yields.
`map`/`filter` do not set a custom result's final length; the other three methods
do. Null constructors throw while nullish species uses the captured intrinsic
Array. `concat` resolves each input's spreadability hook, preserving live reads,
holes, UTF-16 contents and safe-integer growth checks. Array subclasses retain
`newTarget`; ordinary function name/length/prototype descriptors were corrected
as a construction prerequisite. Proxy, cross-realm transfer, bound-function
name/length metadata and other native builtin subclasses remain incomplete.

The trusted frame bridge separately reports actual native worker activity.
macOS owns a scoped `ProcessInfo.userInitiatedAllowingIdleSystemSleep` activity
while document work is running, unpaused and uncancelled. Repeated frames reuse
one token; completion, pause, cancellation, navigation, invalid bridge responses,
window close and destruction release it. Error frames retain factual work state,
and the shell polls active work even when the page VM reports an error. iOS
lifecycle pausing and all production execution/resource limits remain unchanged.

A worker could finish during layout after the progress revision had painted.
The bridge previously reported `finished` with a pending wake that both shells
ignored, leaving the page visually running. Runtime state and wake scheduling
now use the same pending-revision snapshot, independently of worker activity.
A deterministic regression forces that timing window: it fails before the fix
and passes after, then verifies that the next frame paints the terminal status
and returns to idle. Both raw runs and the prior native attempt are preserved.

A diagnostic comparison used the same executable and cached `b17adb1` Rust
library, with only the optional activity declaration differing. The complete
80,410-case control took **219.614 seconds wall / 173.460 seconds active**;
the activity run took **97.314 / 82.673 seconds**. Every case retained its identity,
source hash and outcome category: **34,339 pass / 8,064 fail / 37,872 unsupported /
72 harness / 63 resource**. Six resource reasons changed from active-time to fuel
exhaustion, without becoming passes. After approximately 30 seconds, control
process QoS time was entirely background; the activity run spent about **0.000738%**
of subsequent QoS time in background and the rest in utility. This is one serial
diagnostic pair, not an interleaved benchmark, current-checkpoint acceptance or
an iPhone measurement. It establishes a scheduling contribution to native
slowdown without changing VM limits. Full raw reports and OS counters remain in
`artifacts/test262-es2025/array-species/native-qos/`.

The first local differential run preserved **162 passes / one mismatch** on each
Node version. ES2025 and the unchanged upstream concat
`arg-length-near-integer-limit.js` require the first indexed getter to throw when
length equals `2^53−1`; both Node 18.16.1 and Node 24.19.0 skip it in this case.
The exact original guest now remains a specification-based assertion with both
reference observations recorded, and an otherwise-identical length-two control
is a normal differential. No VM change or upstream exclusion was made for this
discrepancy. The original sources, both Release binaries, logs and oracle rationale
are preserved under `attempt-1/` and `oracle-review/`.

The frozen upstream selection is **29 complete directories/exact own-file
families, 3,525 sources and 6,742 variants**. It extends the earlier full Array
selection with complete ordinary Function metadata/declaration/expression and
bind controls. Original selection v1 and scripts remain preserved; outcomes and
unsupported prerequisites never determine inclusion. Focused Release CLI results
are **5,604 pass / 144 fail / 991 unsupported / two resource / one timeout**, versus
**5,447 / 168 / 1,125 / two resource**. All 5,447 previous passes remain: **28 fail
to pass and 129 unsupported to pass**, for 157 gains. Four other unsupported
variants now reach the missing `Proxy` global and fail; their raw failures remain.

One `unscopables-with-in-nested-fn.js#sloppy` Function-expression variant hit the
external CLI parent wall deadline without returning VM evidence. A separate,
unchanged diagnostic rerun returned unsupported syntax in **19 ms**; this does
not replace the original timeout or establish its cause. The comparison helper
initially assumed every CLI row contained VM evidence. Its original failure is
preserved; it now validates the exact runner-owned timeout envelope and records
absent evidence explicitly. Native rows still require protocol-v2 VM evidence.
No successful group was rerun or outcome rewritten during verification resume.

Portable checks pass **1,098 Rust tests / 2,092 Node checks**, formatting,
workspace/target Clippy, the WASM build and standalone native probe. Two existing
Rust ignores remain, with zero Node skips. New coverage comprises 12 VM tests,
31 frontend tests, six native worker-lifetime/repaint tests, **163 Node differentials
and one specification-based Node-observed check**, passing against both Node
18.16.1 and 24.19.0. These checks do not establish the separate page-WASM gate.
The final native-only correction rebuilt byte-identical Release JavaScript test
executables and retained unchanged VM, frontend, runner and oracle inputs. The
6,742-case focused and dual-Node results are therefore reused evidence, not fresh
executions; the complete portable suite was rerun after the correction.

All five Apple builds pass serially with one compiler job and existing caches.
Both macOS configurations pass **199 fixture assertions plus native button
dispatch**. Release HTML5test passes **15 checks**, retaining **15/588**.
**Debug HTML5test remains blocked by the unchanged two-second active job
budget.** Both native verification attempts failed: maximum job times were
**2,008,195 / 2,000,294 microseconds**. The final attempt spent **1,208,245
microseconds** in 235 garbage collections across its jobs. Missing results and
dependent interaction failures remain failures; no budget was raised. The final
Debug attempt also failed its GPU capture because a current frame was unavailable;
that assertion remains failed. Four existing nonfatal AppIntents metadata warnings
remain. Current physical iPhone runtime/touch checks are **pending while the user
is AFK**; no readiness, installation or launch was attempted in the final
continuation. No simulator was started.

The full **macOS Release, offscreen GPU** run completes **80,410/80,410**:
**34,524 pass / 8,012 fail / 37,739 unsupported / 72 harness / 63 resource**,
with zero timeout, internal, verification and protocol outcomes. All **34,336**
previous passes remain; **56 fail-to-pass, 129 unsupported-to-pass and three
resource-to-pass** give **188 additional passes**. The four unsupported-to-fail
transitions are the same missing-Proxy cases in the focused run. Ten native suite
assertions pass, including progress, filtering, pagination, GPU capture and
balanced worker activity. The completed GPU image was inspected. The activity
token was acquired once, released once and inactive after completion.

All 157 focused gains survive native execution. The additional 28 fail-to-pass
variants cover ordinary function metadata and Array subclass/super behavior.
The sole focused/native category difference is the preserved CLI parent timeout:
native execution reports unsupported syntax, as did its separate CLI diagnostic.
The three resource-to-pass variants are URI tests, including both strict variants
that regressed in the previous checkpoint. These timing observations do not prove
that all future native runs will stay within the deadline.

This full run took **95.558 seconds wall / 80.760 seconds active test work**.
Peak accounted VM heap was **4,428,403 bytes**, peak source buffers **2,771,357
bytes**, retained UI diagnostics **11,871,620 bytes**, and the full report
**89,715,684 bytes**. Source buffers returned to zero. End-of-run process footprint
was **174,359,584 bytes**, separate from the VM heap and the ordinary blank/demo
performance targets.

Logical installed sizes, including Test262, are **18.3243 MiB CLI / 21.0474 MiB
macOS Xcode / 20.9151 MiB iOS**, below 64 MiB. All eight existing offscreen targets
pass. Ten fresh processes measure **219.943 ms median launch to first GPU
submission** (221.710 ms to ready submission), ranging **193.843–1,179.947 ms**.
The median meets 500 ms despite the first-start outlier. Blank/demo physical
footprints are **36.1259 / 48.3759 MiB before idle** and **34.9072 / 40.3916 MiB
after idle**. Valid 30-second idle samples use **0.11079% / 0.05627%** of one CPU
core. VM frame calls remain **1 / 3**, GPU submissions **2 / 3**; owned GPU textures
are **12,443,201 / 13,491,777 bytes** and buffers **832 / 66,112 bytes**. Swapchain
storage is excluded from these owned GPU counters. These are offscreen Metal
measurements with caches retained, not physical display-presentation timings or
iPhone performance evidence.

Raw evidence is retained in `artifacts/test262-es2025/array-species/`, including
all original failed attempts, unchanged focused outcomes, native reports,
dependency/build hashes and performance samples. The verification coordinator
initially stopped on the additional failed Debug capture; its original helper,
logs and reports are archived under `pending-frame-gate-before/`. Independent
Release checks continued without rerunning completed fixtures or rewriting their
outcomes. The overall native verification still exits **1** for the Debug gate.
Browser-runtime, Apple build, physical-device, page-WASM and worldwide iOS
distribution gates remain separately reported. This checkpoint does not establish
full ES2025 parity. The source patch is preserved against `b17adb1`; existing
Xcode-generated project and scheme edits remain excluded and unchanged.

## Large logical array-like lengths and resumable Array operations

Generic Array operations now use ES2025 `ToLength`: truncate and clamp logical
length to `0..2^53−1`, with positive infinity clamped to the maximum. Logical
length is no longer rejected solely because it exceeds the heap budget or wraps
at `2^32`. Searches and callbacks keep exact safe-integer indices. Actual Arrays
retain their separate `2^32−1` length limit; an oversized `map` result throws
before callbacks, while a sparse `filter` can inspect high indices without
allocating the input's logical length. Execution and allocation budgets remain
enforced on the work and storage actually required.

Eleven Array methods—`push`, `pop`, `shift`, `unshift`, `join`, `toString`, `slice`,
`concat`, `includes`, `reverse`, and `splice`—now execute observable steps through
verified helper frames. Length getters, number/string conversions, indexed reads,
setters and deletes can yield and reenter normally. Existing search, reduce, sort
and callback helpers share the modern length normalization. Sparse callback scans
recognize canonical safe-integer keys and recheck live properties/prototypes after
callbacks; uncertain or host-backed objects retain ordinary observable lookup.

`Function.prototype.apply` builds a bounded private argument List through ordered
array-like reads, without consulting the iterator protocol. `join` retains UTF-16
pieces in private storage and admits both temporary and retained output storage,
including the Vec-to-Arc overlap. Lists are rooted across callbacks and released
on completion or abrupt exits. Omitted arguments become `undefined` directly;
inherited numeric getters cannot intercept the helpers' omitted argument reads.
Final string assembly remains atomic, so this does not establish universal
four-millisecond preemption. The existing 10-million-unit/2-second job profile,
16 MiB heap profile, six-second cooperative case deadline and authored Rustscript
behavior remain unchanged.

Short global identifier reads now use fixed stack storage instead of allocating
a temporary UTF-16 property key each time. Every read still checks the current
global object and descriptor, with ordinary accessor/prototype fallback after
lexical lookup. Long names retain the previous path. No guest value is cached.

Earlier preflight and verification attempts remain preserved. Review caught an
omitted-argument lookup observing poisoned Array prototype indices and insufficient
admission for temporary/retained join output overlap; both were fixed before final
verification. The first portable attempt then stopped on an obsolete expectation
that nested `parseInt([inner])` conversion was unsupported. The new resumable path
correctly invokes `inner[Symbol.toPrimitive]` with a string hint. Tests now check
that behavior while retaining the synchronous `trim` rejection, with six added
Node cases for ordering, exceptions and reentry. The entire first attempt,
original test, sources, binaries and focused reports are archived; no upstream
test sources or resource limits changed.

Portable checks pass **1,049 Rust tests and 1,928 Node checks**, formatting,
workspace/target Clippy, the WASM build and standalone native probe. Two existing
ignored Rust checks remain excluded; Node has zero skips. New coverage includes
11 VM tests, 26 frontend array-like tests, the split coercion test, and **172 Node
differentials**, all also passing on both Node 18.16.1 and Node 24.19.0. Two existing
Array expectations were explicitly updated from ES5 wrapping to ES2025 lengths.
These checks do not establish the separate page-WASM gate.

The frozen selection contains all **2,497 unchanged sources / 4,958 variants**
in the complete directories for the 21 installed Array prototype methods and
`Function.prototype.apply`, without prerequisite/outcome exclusions. Both Release
CLI and native runs produce **4,575 pass / 60 fail / 323 unsupported / 0 resource**,
against **4,323 / 182 / 385 / 68** at `a82f94b`. All 4,323 previous passes remain:
**122 fail-to-pass, 62 unsupported-to-pass and 68 resource-to-pass**. Native and CLI
categories and reasons match for every selected variant. Exact ordered identities,
source hashes, metadata, harness plans, build provenance and verdict conservation
are independently audited.

The full **macOS Release, offscreen GPU** run completes **80,410/80,410**:
**34,336 pass / 8,064 fail / 37,872 unsupported / 72 harness / 66 resource**, with
zero timeout, internal, verification and protocol outcomes. It retains **34,083
of 34,085 previous passes** and gains 253, for **251 net additional passes**. All
252 focused gains survive native; a further URI resource case passes. There are
no new semantic fail outcomes. Nine native suite assertions pass, including
progress, filtering, pagination and GPU capture; the completed GPU image was
also inspected. Active test work totals **177,148,097 microseconds**, peak VM heap
**4,427,681 bytes**, peak source buffers **2,771,357 bytes**, retained UI diagnostics
**11,894,994 bytes**, and the complete report **89,833,596 bytes**. Source buffers
return to zero. These counts are distinct from total process footprint.

**Native URI timing remains a blocker.** Two previously passing strict variants
hit the unchanged active-time ceiling, with their raw outcomes retained:

| Variant | Previous completed instructions / max job microseconds | Current instructions / max job microseconds |
| --- | ---: | ---: |
| decodeURI `S15.1.3.1_A1.11_T2.js#strict` | 2,883,019 / 1,019,335 | 2,610,174 / 2,000,002 |
| decodeURIComponent `S15.1.3.2_A1.11_T1.js#strict` | 2,883,019 / 1,108,767 | 2,596,403 / 2,000,002 |

The previously limited decodeURIComponent A2.4_T1 strict variant now completes
4,669,436 instructions at 1,486,126 maximum job microseconds. A2.5_T1 in both modes
remains a resource failure, changing from active-time to fuel exhaustion; those
are not gains. A sampled repeat of the unchanged baseline binary also changed
which URI variants hit the deadline; sampling perturbs timing and is not acceptance
evidence. Stack samples identified allocation beneath global-name lookup, but a
scheduler, App Nap or thermal cause is not established. Five sequential CLI runs
per variant before/after this entire checkpoint complete all four selected URI
variants with identical instructions/fuel. Median wall times change from
364.213/356.583/600.743/587.076 ms to 335.068/335.361/546.428/534.988 ms. These
noninterleaved CLI diagnostics do not isolate the lookup change or prove a native
application speedup; they do not resolve the two native regressions.

All five Apple builds pass serially with one compiler job and existing caches.
Each macOS configuration passes **194 fixture assertions plus native button
dispatch** and **15 live HTML5test checks**, retaining the **15/588** score.
Debug/Release HTML5test maximum job active times are **1,893,159 / 256,542
microseconds**, with 225 collections each. Four nonfatal AppIntents metadata
warnings remain. The connected iPhone still requires its passcode for launch.
The final Release bundle **installed successfully without launch**; current
physical Debug/Release runtime, full-device corpus and manual-touch checks remain
pending. No simulator was started.

Logical installed sizes, including Test262, are **18.2921 MiB CLI / 21.0077 MiB
macOS Xcode / 20.8804 MiB iOS**, below 64 MiB. All eight existing offscreen targets
pass. Ten starts measure **207.817 ms median** to first GPU submission, ranging
from **200.275 to 1,179.219 ms**; the median target passes despite that first-start
outlier. Blank/demo physical footprints are **35.5322 / 39.2197 MiB**; valid
30-second idle samples use **0.07454% / 0.08448%** of one CPU core. VM frame calls
stay at **1 / 3**, and GPU submissions at **2 / 3** during idle. Owned GPU textures
are **12,443,201 / 13,491,777 bytes**, with buffers **832 / 66,112 bytes**. Offscreen
submission measurements do not establish visible presentation or iPhone speed.

Custom Array species and concat spreadability remain explicitly unsupported.
The 60 focused failures still require Proxy (44 variants), Uint8Array (four),
correct null-constructor/species behavior (ten), or guest-function length
descriptors (two). Huge ranges requiring actual iteration or materialization
can still exhaust the unchanged limits. ES2025 parity, native URI headroom,
page-WASM, physical-device validation and worldwide iOS distribution remain
separate unfinished gates. Evidence and the replay-verified source patch are in
`artifacts/test262-es2025/array-like-lengths/`, including `source.patch` and
`source-reproduction.json`; existing Xcode edits remain intact and excluded.

## Number statics, numeric parsing and execution-clock overhead

The VM implements immutable `Number.EPSILON`, `MAX_SAFE_INTEGER` and
`MIN_SAFE_INTEGER`, the noncoercing `isSafeInteger` predicate, and `Number.parseInt`
/ `parseFloat` aliases to the original global intrinsic objects. Their names,
lengths, descriptors and nonconstructibility are checked. Global parser input
conversion now suspends through ordinary VM frames; `parseInt` converts input
with a string hint before converting its radix with a number hint, including for
empty/invalid input. Callback ordering, exceptions, cancellation, reentry and GC
retention are covered without consulting mutable global conversion functions.

Primitive-string ToNumber now shares exact UTF-16 StringNumericLiteral scanning
with parser radix conversion. It trims ECMAScript whitespace, requires complete
numeric grammar, preserves signed zero, rejects incorrectly cased Infinity and
accepts correctly rounded nondecimal integers beyond u64. Prefix parsers retain
their distinct rules. Integer conversion uses fixed bounded storage and one
nearest-even binary64 rounding; decimal conversion uses the pinned Rust parser
after grammar validation and accounted scratch admission. Number object coercion,
BigInt conversion and Number.prototype formatting remain incomplete.

On 64-bit Apple targets, instruction-boundary deadline gating now reads raw Mach
uptime with a cached validated timebase. Checked integer products avoid repeated
Instant/timespec conversion; anomalous readings, invalid scales, overflows and
near deadlines force the existing precise CPU sample. The one-microsecond
sampling margin, final CPU accounting, worker charging, 1,024-instruction/4 ms
quantum, 10-million-unit/2-second job profile and 16 MiB heap profile are unchanged.
Authored Rustscript execution is unchanged. Nine standalone clock tests pass.
An interleaved gate-only microbenchmark measures **21.8444 ns before / 7.3634 ns
after** median CPU per boundary, including clock setup/final sampling every 1,024
calls. This does not establish an application speedup or resolve native URI
headroom; exact source hashes, primary API evidence and the reviewed bound are
preserved under the checkpoint's `clock/` directory.

Portable checks pass **1,011 Rust tests and 1,756 Node checks**, formatting,
workspace/target Clippy, the WASM build and standalone native probe. Two existing
ignored Rust checks remain excluded; Node has zero skips. New coverage comprises
10 VM and 28 frontend Number tests, three additional clock tests, and 261 Node
checks. Both Node 18.16.1 and Node 24.19.0 pass the same 258 guest differentials and
three separately labelled exact-integer-accumulation policy checks. Both references
agree on those three observations, but edition 16 permits implementation choices
there. Neither these checks nor the standalone probe establish page-WASM.

Earlier attempts remain preserved. The first Node harness mishandled JSON's
negative-zero transport and a raw U+0085 in a TAP test name; only result transport
and displayed names changed, with all guest programs and expectations byte-identical.
The initial upstream run exposed two new parseInt fuel failures: small exact
integers were charged for an unexecuted wide-rounding loop. Charging the actual
constant-time branch fixes both while retaining all scans, limb charges and wide
rounding admission. The unchanged A8 cases complete **4,388,516 instructions /
6,679,937 maximum job units**. A public-parser low-budget test also checks that
small batches fit and long scans still terminate. The interrupted portable attempt
is not final acceptance evidence; the complete final pipeline rebuilt and reran
all required checks without changing quotas or upstream sources.

The immutable **392-source/784-variant** focused selection completes **748 pass /
2 fail / 30 unsupported / 4 resource**, against **706 / 36 / 36 / 6** at `33214af`.
All 706 baseline passes within this selection are retained in the focused CLI run;
34 failures and six unsupported coercion cases now pass. Two additional URI
completions compare a CLI run with a native baseline and are separately tracked.
The remaining semantic failures require original guest function source for
`Function.prototype.toString`; unsupported prerequisites stay selected. Four
exhaustive URI cases reach the unchanged fuel limit. Exact ordered identities,
source hashes, metadata, harnesses and denominator are verified.

The final **macOS Release, offscreen GPU** run completes **80,410/80,410**:
**34,085 pass / 8,186 fail / 37,934 unsupported / 72 harness / 133 resource**, with
zero timeout, internal, verification and protocol outcomes. Compared with
`33214af`, **36 fail-to-pass, six unsupported-to-pass and two resource-to-pass**
transitions are offset by **two pass-to-resource** transitions: a net gain of
**42 passes**, retaining **34,041 of 34,043 prior passes**. There are no new semantic
fail outcomes. Nine native suite assertions pass, including progress, filtering,
pagination and GPU readback; full EOF, identity/order, metadata, profile and raw
verdict conservation are independently audited.

Outside the focused selection, two Math.trunc sample variants pass because their
EPSILON prerequisite now exists. Eight near-MAX_SAFE_INTEGER Array variants move
from failure to **explicit iteration-capacity resources**, covering indexOf,
lastIndexOf, push and reduceRight. These are newly exposed limits, not successful
checks. Their intended few operations at large logical indices are blocked by the
existing `array_length` guard; no general large-array-like-length support is claimed.
The same focused cases in native produce **746 pass / 2 fail / 30 unsupported /
6 resource**. The two category discrepancies and two resource-reason discrepancies
with CLI are retained rather than normalized away.

**Native URI headroom remains a blocker.** The preceding checkpoint's A1.2_T1 strict
and A1.2_T2 sloppy failures now pass at **1,001,316 / 993,580 microseconds**, but two
other prior passes reach the active-time ceiling:

| decodeURIComponent variant | Previous completed instructions / max job microseconds | Current instructions / max job microseconds | Current max job units |
| --- | ---: | ---: | ---: |
| S15.1.3.2_A1.11_T1.js#sloppy | 2,883,019 / 1,170,959 | 2,357,304 / 2,000,003 | 5,517,576 |
| S15.1.3.2_A2.4_T1.js#strict | 4,669,436 / 1,799,883 | 4,175,316 / 2,000,003 | 6,892,217 |

Their unchanged guest loops do not call the new parsers; CLI completes the same
workloads. The native cause is not established, and the lost completed work must
not be dismissed as deadline rounding or counted as a performance fix. Eight
same-resource diagnostic changes also remain recorded. The full run measures
**176,629,734 microseconds active work**, **4,427,673 bytes peak VM heap**,
**2,771,357 bytes peak source buffers**, **11,931,159 bytes retained UI diagnostics**
and an **89,935,439-byte** report. Source buffers return to zero; these VM/diagnostic
counts are separate from process footprint.

All five Apple builds pass serially with one compiler job and existing caches.
Both macOS configurations pass **194 fixture assertions plus native button
dispatch** and **15 live HTML5test checks**, retaining the honest **15/588** score.
Debug/Release HTML5test maximum job active time is **1,609,569 / 242,888
microseconds**, with 191 collections each. Four nonfatal AppIntents metadata
warnings remain. The connected iPhone required its passcode during runtime
readiness checks; a later readiness read was unavailable. The final Release bundle
**installed successfully without launch**. Current physical Debug/Release runtime,
full-device corpus and manual-touch checks remain pending. No simulator was started.

Logical installed sizes including the Test262 package are **18.2762 MiB CLI /
21.0104 MiB macOS Xcode / 20.8674 MiB iOS**, below the 64 MiB target. All eight
existing offscreen performance targets pass. Ten starts measure **206.618 ms median**
launch-to-first-submission latency (range **199.347–1,242.069 ms**), which is not
visible display latency. Blank/counter footprint is **35.1572 / 40.6728 MiB**, with
idle CPU **0.049882% / 0.100015%** of one core. GPU submissions stay at **2 / 3** and
VM frames at **1 / 3** during idle. Owned textures are **12,443,201 / 13,491,777 bytes**
and buffers **832 / 66,112 bytes**, excluding swapchain storage.

Evidence, failed attempts, reference and work-accounting reviews, source hashes,
the source patch and temporary-index replay proof are preserved under
`artifacts/test262-es2025/number-builtins/`. The three existing Xcode edits remain
excluded and their saved hashes are unchanged. Apple builds, browser runtime,
physical devices, page-WASM and worldwide distribution remain separate gates.
The original page-WASM/native capability proof and worldwide iOS distribution
remain unresolved. Typed arrays/buffers, Proxy, generators/async/private methods,
remaining RegExp behavior and other ES2025 facilities remain gaps; parity is not
complete.

The following sections retain earlier checkpoints.

## RegExp prototype accessors and generic presentation

The VM now gives fresh RegExp instances only their own `lastIndex` property.
The ordinary prototype supplies ten configurable, nonenumerable accessors:
`source`, `flags`, and the eight flag properties. Slot getters check the receiver
brand and retain the exact intrinsic-prototype exceptions. Generic `flags` reads
all eight public properties in edition-16 order; generic `toString` gets and
converts `source` before getting and converting `flags`. Both can suspend through
guest getters/coercion, preserve exceptions and retain their live values across
collection. Source presentation escapes delimiters and line terminators while
preserving UTF-16 units and the admitted matcher's behavior.

Annex B `compile` replaces matcher slots before the strict `lastIndex` reset,
including when that reset throws, and preserves ordinary public-property shadows.
Flag getters borrow matcher state instead of cloning it. Presentation buffers
admit overlapping output storage and charge source scans/output; the private
formatter is traced and accounted. No execution limits, collection thresholds or
matcher admission limits changed. Instruction-atomic native work and the existing
limits of universal preallocation/preemption remain documented.

The bounded CLI `--paths-file` option selects exact audited primary sources,
retaining corpus order, original variants, metadata and harnesses. Unknown,
duplicate, noncanonical and out-of-scope paths fail before other filters. The
optional JSON file is bounded to 1 MiB/4,096 paths; default report selection fields
remain unchanged. This permits reproducible noncontiguous selections without
excluding tests based on their outcomes or missing prerequisites.

Portable checks pass **970 Rust tests and 1,495 Node checks**, formatting,
workspace/target Clippy, the WASM build and standalone native probe. Two existing
ignored Rust checks remain excluded; Node has zero skips. Added coverage includes
seven VM tests, 19 frontend tests, 150 RegExp behavior cases, one explicitly
labelled known-limitation guard, and four runner tests. A passing limitation guard
does not establish conformance, and the standalone probe does not prove page-WASM.

Both Node 18.16.1 and Node 24.19.0 run the same 150 guest programs: 130 differential
assertions and 20 predeclared edition-16 assertions with recorded reference
observations. Node 18 lacks the modern observations; Node 24 agrees on 16 of 20.
Its four differences read `sticky` before `unicodeSets`; frozen section 22.2.6.4
steps 16 and 18 require the reverse. The selected upstream order test observes
only seven getters, so local side-effect checks cover that distinction. The
normative expectations were not changed to match either reference.

Initial failed local fixtures and reference evidence remain preserved: one guest
had a missing brace, one used the still-unsupported intrinsic-subclass declaration,
and one VM test exceeded the existing 128-term matcher bound before its intended
buffer assertion. The corrected property test uses ordinary prototype mutation;
the exact original subclass guest remains a separate runtime-TypeError limitation
guard. The resource test now uses 64 admitted terms with the same admission/fuel
assertions. A preliminary run with a stale Release driver was stopped and archived,
and contributes no final acceptance evidence. No upstream sources were edited.

The immutable **295-source/590-variant** selection completes **404 pass / 12 fail /
174 unsupported**, versus **260 / 174 / 156** before this checkpoint. All 260 prior
passes remain; **144 failures become passes** and **18 reach the missing cross-realm
capability** after previously failing at the getter lookup. The 12 unchanged
failures concern repeated-capture reset (two), skipped nonglobal/nonsticky
`lastIndex` coercion (four), nonwritable `lastIndex` reset (four), and an initial
missing `Number.MAX_SAFE_INTEGER` prerequisite (two). Original ordered identities,
source hashes, byte counts, complete metadata and raw verdicts were independently
checked. No focused resource, timeout, internal, verification or protocol outcomes
occurred. The constructor/realm prerequisites remain selected.

The final **macOS Release, offscreen GPU** run completes **80,410/80,410**:
**34,043 pass / 8,230 fail / 37,940 unsupported / 72 harness / 125 resource**, with
zero timeout, internal, verification and protocol outcomes. Relative to `7d15274`,
there are **156 fail-to-pass, 18 fail-to-unsupported, two resource-to-pass and two
pass-to-resource transitions**: a net gain of **156 passes**, with **33,885 of
33,887 prior passes retained** and no new semantic-failure category outcomes.
All 590 focused cases match the native run's original identity, category and full
verdict reason. Streaming audits check complete EOF, ordered sources, metadata,
profile identity and count conservation; nine native suite checks pass, including
progress, filtering, pagination and GPU readback.

Eight of the 12 pass gains outside the focused selection verify RegExp accessor
descriptors. Two `matchAll` variants pass incidentally because calling the still
absent method produces their expected TypeError. Two `replaceAll` negative cases
now reach its existing nonglobal-slot rejection after flags shadowing becomes
legal; they do not establish public flags access/coercion or protocol correctness.
These observed passes remain in the original denominator and do not justify
claiming either String method's full implementation.

**Two timing regressions remain blockers:**
`decodeURIComponent/S15.1.3.2_A1.2_T1.js#strict` and
`decodeURIComponent/S15.1.3.2_A1.2_T2.js#sloppy` reach the unchanged two-second
active-work limit. The previously failing `decodeURI/S15.1.3.1_A2.4_T1.js` pair
now passes, but that is not evidence of a causal performance fix. The exact
before/after instructions, charged units, active times and diagnostics are saved.
The newly failing variants previously completed at **1,185,243 / 1,266,535
microseconds** maximum job time and now stop at **2,000,001 microseconds**, below
their fuel and heap caps. They must not be dismissed as rounding at the deadline.
The full run records **182,997,735 microseconds active work**, **4,426,339 bytes peak
VM heap**, **2,771,357 bytes peak native source buffers**, **11,932,984 bytes retained
UI diagnostics**, and an **89,951,062-byte** report. Source buffers return to zero;
VM heap is not the process footprint.

Separate profiling used the prior committed binary, not this RegExp build. Six
same-binary main/worker URI probes all pass at roughly 626–667 ms despite differing
QoS classes; no worker penalty was established. Native, CLI and probe share the
same 1,024-instruction/4 ms VM slicing and job accounting. Sampled native stacks
identify wall-clock gating and global lookup as optimization candidates; exact
thread-CPU queries were a small part of the gate's samples. The sampler perturbs
timings, and final linkage/process context still differs between executables.
No clock, scheduling, QoS, budget or optimization change was made from that evidence.

All five Apple builds pass with one compiler job and existing caches. Both macOS
configurations pass **194 fixture assertions plus native button dispatch**, and
**15 live HTML5test checks**, retaining the honest **15/588** score. Debug/Release
HTML5test maximum job active time is **1,641,398 / 239,480 microseconds**; each
records 191 collections. Four nonfatal AppIntents metadata warnings remain.
The connected iPhone requires its passcode. The final Release bundle **installed
successfully but was not launched**; Debug/Release physical runtime checks, a full
device corpus run and manual touch acceptance are pending for this checkpoint.
No simulator was started. Earlier device evidence remains historical.

Logical installed sizes, including the unchanged Test262 package, are **18.2758
MiB CLI / 20.9923 MiB macOS Xcode / 20.8650 MiB iOS**, below the 64 MiB target.
All eight existing offscreen performance targets pass. Ten starts record a
**201.733 ms median** launch-to-first-submission time (range **197.605–1,262.625
ms**); this does not establish visible display latency or a speedup. Blank/counter
footprint is **35.3134 / 40.7041 MiB**, with idle CPU **0.053759% / 0.046760%** of
one core. Idle GPU submissions stay at **2 / 3** and VM frames at **1 / 3**.
Owned textures are **12,443,201 / 13,491,777 bytes** and buffers **832 / 66,112 bytes**;
swapchain storage is excluded and these counts are separate from process memory.

Evidence, failed attempts, reference audits, source hashes, the source patch and
temporary-index replay proof live under
`artifacts/test262-es2025/regexp-properties/`. The patch excludes the three existing
Xcode edits, whose saved hashes remain unchanged. Apple build, browser-runtime,
physical-device, page-WASM and worldwide-distribution gates remain separate;
worldwide distribution and the original page-WASM/native capability proof are
unresolved. A read-only Number-method follow-up inventory is preserved without
claiming its implementation or test results.

The `d`, `u` and `v` matcher modes, RegExp constructor/newTarget/subclass behavior,
Symbol protocols and remaining matching semantics are still incomplete. Typed
arrays/buffers, Proxy, generators/async/private methods and other ES2025 facilities
remain gaps. ES2025 parity is not complete.

The next section records the previous checkpoint.

## Object utility methods and current own descriptors

The JavaScript VM now implements `Object.is`, `Object.hasOwn`,
`Object.fromEntries` and `Object.getOwnPropertyDescriptors`, including standard
metadata and nonconstructibility. SameValue preserves NaN, signed-zero and
object/Symbol identity. `hasOwn` boxes the target before converting its key and
checks presence without reading a getter. `fromEntries` acquires and caches its
iterator, reads each entry's key then value before key conversion, and defines
own data properties without invoking inherited setters or changing `__proto__`.

Iterator-step failures propagate without closing; entry-processing failures close
while preserving the original throw. Continuation frames retain live values across
yields and clear completed entry temporaries. Descriptor snapshots retain original
key order, recheck each current descriptor, preserve mapped Arguments and UTF-16
string indices, and expose accessor identity without calling getters. Snapshot
storage releases on completion, exceptions, cancellation and admission failure.

New descriptor-dependent operations on native host targets explicitly report the
missing own-descriptor capability; ordinary native reads in `fromEntries` remain
supported. Existing `assign`, `entries` and `values` are regression coverage,
not rewritten implementations. No quotas or collection thresholds changed.
Native scans, snapshot sorting and definition remain instruction-atomic; linear
property storage can still produce aggregate quadratic work. Hard universal
four-millisecond preemption and universal preallocation admission are not claimed.

Five initial Node 18 differentials disagreed on iterator-step failures. The frozen
ES2025 AddEntriesFromIterable and IteratorStepValue algorithms require Mantle's
no-close behavior. All 122 guest programs remain byte-identical: 117 retain Node
differentials and five assert fixed edition-16 results while recording Node's
observations. Initial failing logs, exact clauses and source hashes are retained.
Upstream tests with throwing `return` methods alone cannot detect a suppressed
close; local side-effect checks observe whether `return` was accessed. No runtime
behavior changed to match the older reference. The initial missing-helper compile
failure and later Clippy private-helper naming failure are also preserved.

Portable verification passes **944 Rust tests and 1,340 Node checks**, formatting,
workspace/target Clippy, the WASM build and standalone native probe. Two existing
ignored Rust checks are excluded; Node has zero skips. New tests comprise nine
VM checks, 20 frontend checks and 122 Node cases. The standalone probe does not
establish page-WASM execution.

The immutable eight-group selection covers **339 sources and 646 unique variants**.
It completes **548 pass / 28 fail / 70 unsupported**, versus **312 pass / 264 fail /
70 unsupported** before this change: **236 additional passes**, preserving all 312
prior passes. No source, metadata, harness, execution profile or verdict policy
changed. Both pre- and post-Clippy-rename attempts match all identities and raw
outcomes. Six prior `hasOwn` and two prior descriptor passes were expected-TypeError
tests that passed even with the methods missing; new existence and valid-argument
nonconstructor checks prevent treating that as proof of implementation.

Remaining selected failures are **26 Proxy-dependent variants** and **two existing
RegExp instance-property-layout failures**, now exposed by correct descriptor
reflection. Unsupported prerequisites comprise 14 `Reflect.construct` harness
cases and 56 generator/async/private-method syntax cases. The seven Object-method
directories and object-spread group remain selected without capability-based exclusions.
There are no focused resource, timeout, internal, verification or protocol outcomes.

The first complete native attempt recorded **33,887 pass / 8,404 fail / 37,922
unsupported / 72 harness / 125 resource**. Its 236 fail-to-pass gains were accompanied
by two prior-pass `decodeURIComponent/S15.1.3.2_A2.4_T1.js` variants crossing the
unchanged two-second active-work limit. Both failed records remain preserved.
The new methods now dispatch through the existing builtin match, avoiding an
extra classification check on unrelated calls. Three before/after CLI samples
per variant retain identical instructions and charged units and all pass; their
timings overlap, so they establish neither a speedup nor native recovery. No
resource limits or upstream tests changed.

The final **macOS Release, offscreen GPU** run completes **80,410/80,410** variants:
**33,887 pass / 8,404 fail / 37,922 unsupported / 72 harness / 125 resource**, with
**zero timeout, internal, verification or protocol outcomes**. There are **236
fail-to-pass and two pass-to-resource transitions**, a net gain of **234 passes**;
**33,651 of 33,653 prior passes are retained**, and **80,172 categories are unchanged**.
The original decodeURIComponent pair now passes at **1,987,687 / 1,969,206
microseconds**, but the corresponding `decodeURI/S15.1.3.1_A2.4_T1.js` pair hits the
two-second limit. **These two regressions remain unresolved performance blockers.**
The two attempts have identical aggregate counts but different failing URI pairs;
no causal performance improvement is established by the dispatch change.

All **646 selected variants** agree with the completed native report in original
ID, source hash, category and raw verdict reason. Streaming full-report validation
checks ordered source identity, original metadata, count conservation and complete
EOF. Matching reports alone do not prove semantics. All nine native suite checks
pass, including progress, filtering, pagination and GPU readback. The generic
null/undefined message remains in **354 other failing variants**; its wording
does not identify one universal cause. The original screenshot's legacy builtin
families were fixed in `a644c07`.

The full run records **186,486,024 microseconds active work**, **4,420,253 bytes peak
VM heap**, **2,771,357 bytes peak native source buffers**, **11,942,504 bytes retained
UI diagnostics**, and a **90,014,377-byte** disk report. Source buffers return to zero.

All five Apple builds pass, using one compiler job and existing caches. Both
macOS configurations pass **194 fixture assertions plus native button dispatch**;
both physical iPhone configurations pass **113 fixture assertions**. All four
configurations pass **15 live HTML5test checks**, retaining the honest **15/588**
score and unsupported HTML/CSS diagnostics. Final reload maximum job active time
is **1,647,638 / 247,169 microseconds** on macOS Debug/Release and **1,463,594 /
202,717 microseconds** on iOS Debug/Release. Both macOS runs record 193 collections;
GC active time is **1,002,775 / 112,850 microseconds**, peak accounted heap
**9,620,873 / 9,620,393 bytes**. These are individual observations, not general
performance claims. Four nonfatal AppIntents metadata-extraction warnings remain.

The iPhone became available during verification. An earlier successful 113-check
Debug run was initially rejected by the evidence wrapper because iOS uses the
runtime label `Document-owned Rustscript VM`; macOS prefixes that label with
`Mantle`. The wrapper now validates the platform's actual source-defined label,
with all other run-ID, assertion, physical-device and freshness checks unchanged.
Its original report and revalidation remain preserved. No simulator or new
manual-touch acceptance is claimed; existing Xcode files retain their saved hashes.

The user's separate complete phone report was copied and validated against every
original source identity. It records **33,845 pass / 8,404 fail / 37,922 unsupported /
72 harness / 167 resource**, **398,035,391 microseconds active work**, and **4,420,253
bytes peak VM heap**. Relative to the initial Mac report, exactly 42 passes become
active-time resource outcomes; all other categories and nonresource diagnostics
match. The most recent agent install was Debug, but this manual run's executable
identity is not independently proven. It is not final-source Release evidence.

The final Release app is installed. Its fixture and HTML5test executions above
are verified; the phone required its passcode before the additional full Release
conformance run could start, so **that full physical Release run remains pending**.
The separate saved manual report must not substitute for this final-source gate.

Release logical bundles, including the compressed suite and license, are
**19,146,417 bytes CLI / 21,994,160 bytes Xcode macOS / 21,860,695 bytes iPhone**
(**18.26 / 20.98 / 20.85 MiB**), all below 64 MiB. All eight offscreen performance
targets pass. Median launch-to-first-submission is **220.70 ms** (previous 204.52),
range **209.41–1,638.35 ms**, retaining the slow sample. Blank/counter post-idle
footprint is **35.16 / 40.67 MiB** (previous 34.97 / 40.77); idle CPU is **0.049% /
0.055%** of one core over 30 seconds (previous 0.051% / 0.066%). GPU submissions
remain **2/3**, VM frame calls **1/3**, textures **12,443,201 / 13,491,777 bytes** and
buffers **832 / 66,112 bytes**, excluding swapchain bytes. Neither these measurements
nor the accounted VM heap establish total iPhone memory or display-presentation
performance.

Evidence is under `artifacts/test262-es2025/object-builtins/`: immutable selection,
focused/native comparisons, both complete native attempts, initial failed checks,
reference-oracle review, physical-device records, the copied user run, GPU captures,
source hashes, build logs and measurements. The reproducible source patch and
temporary-index replay proof exclude the three preserved Xcode edits. No tests,
limits, unsupported verdicts or elapsed-time failures were hidden to increase the
score. Apple builds, browser-runtime checks, physical execution, page-WASM and
worldwide distribution remain distinct gates.

ES2025 parity remains incomplete. Proxy, RegExp reflection, typed-array/buffer
support, generators/async/private methods and other facilities remain gaps.
`ArrayBuffer`, `DataView`, numeric typed arrays, `SharedArrayBuffer` and `Atomics`
are currently absent; the unchanged TypedArray directory has **0 pass / 28 fail /
2,824 unsupported variants**, many blocked by missing harness prerequisites.
A read-only RegExp prototype/accessor follow-up inventory is preserved separately.
The next section records the previous checkpoint.

## Object literal spread and strict Arguments descriptors

The JavaScript frontend now lowers object literal spread into a verified
`CopyDataProperties` instruction. Each source is evaluated once, then its own
keys are captured in index/string/Symbol order. Every captured key uses its
current own descriptor and normal property read, so getter mutation, mapped
Arguments, original receivers and UTF-16 string indices retain their behavior.
Copies define writable/enumerable/configurable own data without invoking
inherited setters; copied `__proto__` keys do not change the prototype. Nullish
sources are empty. Literal prototype initializers, object rest, destructuring
and native host-object/function spread remain explicit unsupported paths.

Private, GC-traced snapshots belong to continuation frames and release their
storage on normal return, exception unwinding, cancellation and failed admission.
Source/target roots and Symbol identity survive yields. Snapshot/target growth,
actual key capacities, overlapping buffers and long UTF-16 comparisons are
charged. Ordinary-object spare property capacity now survives collection recount.
Three fixed helper intrinsics are cached and rooted. No execution limits or
collection thresholds changed. Individual native scans and snapshot sorting
remain instruction-atomic; aggregate ordinary-property scans can be quadratic.
This does not establish universal preallocation admission or hard 4 ms preemption.

Initial focused testing exposed an existing strict Arguments bug: generic
accessor creation made `callee` enumerable/configurable. The descriptor itself
now uses the shared realm `%ThrowTypeError%` with both flags false; ordinary
reads/writes still throw. Existing thrower metadata was already correct. The
original two failed Node cases and log are retained; unchanged cases pass after
the descriptor correction. Function `caller`/`arguments` reflection remains a
separate gap.

Portable verification passes **915 Rust tests and 1,218 Node checks**, formatting,
workspace/target Clippy, the WASM build and standalone native probe. Two existing
ignored Rust checks are excluded; Node has zero skips. New coverage comprises
12 VM tests, 15 frontend tests, 64 Node differential checks and two selection
checks. The standalone probe does not establish page-WASM execution.

The runner now supports an exact metadata `--feature` selector, intersected with
an optional ID filter before offset/limit, preserving corpus order and variants.
The unchanged six-group selection has **414 unique variants from 223 sources**;
overlapping groups are not added together. It completes **328 pass / 14 fail /
72 unsupported**, versus **184 pass / 230 unsupported** before the change.
The pure `object-spread` metadata selection completes **238 variants: 168 pass /
14 fail / 56 unsupported**, versus 24 expected-parse-error passes and 214
unsupported previously. Eight newly reached failures require missing `Object.is`,
six require Proxy. Unsupported prerequisites include generators/async and private
methods. No source, metadata, harness, resource or verdict policy was changed.

All **414 unique selected variants** agree with the completed native report in
ID, original source hash, category and raw verdict reason. The report comparison
also checks original metadata/harness ordering and preserves the six selection
plans, including async/generator/private-method/Proxy prerequisites.

The **macOS Release, offscreen GPU** run completes **80,410/80,410** variants:
**33,653 pass / 8,640 fail / 37,922 unsupported / 72 harness / 123 resource**, with
**zero timeout, internal, verification or protocol outcomes**. All **33,499 prior
passes are retained**. There are **144 unsupported-to-pass, 9 fail-to-pass and
1 resource-to-pass** transitions, adding **154 passes**; **80,242 outcomes are
unchanged** and there are **no new resource failures**. The nine recovered
failures concern strict Arguments descriptors/enumeration. The single decodeURI
resource-to-pass observation does not establish a performance improvement. The
14 newly reached failures remain explicit, and the 123 resource outcomes remain
blockers. The generic null/undefined diagnostic still occurs in **356 other
failing variants**; its text does not identify one universal cause. The original
screenshot's legacy builtin families were fixed in `a644c07`.

All nine native suite checks pass, including progress, filtering, pagination and
GPU readback; the completed capture was inspected. Streaming validation confirms
ordered source identities, original negative metadata, count conservation and
complete EOF; matching reports do not independently prove semantics. This run
records **179,000,470 microseconds active work**, **4,417,845 bytes peak VM heap**,
**2,771,357 bytes peak native source buffers**, **11,950,306 bytes retained UI
diagnostics** and a **90,092,968-byte** disk report. Source buffers return to zero.

All five Apple builds pass: CLI macOS and Xcode macOS/iOS Debug and Release,
serially with one compiler job and existing caches. Both macOS configurations
pass **194 ordinary assertions plus native button dispatch and 15 live HTML5test
checks**. Debug/Release HTML5test maximum job active time is **1,665,785 / 257,611
microseconds**, with **193 collections** each. GC active time is **1,012,244 /
111,419 microseconds**; peak accounted VM heap is **9,618,465 / 9,617,985 bytes**.
The approximately 0.77 MiB increase in retained heap accounting follows the
ordinary-property capacity recount, which allocates no larger vectors; process
footprint is measured separately. Apple-build, browser-runtime, physical-device,
page-WASM and worldwide-distribution gates remain separate.

The connected iPhone requires its passcode. The final Release app installed
successfully without launch; **current physical execution remains pending**.
No simulator or new manual-touch acceptance is claimed. Existing Xcode project
and scheme files retain their saved hashes.

Release logical bundles, including the compressed suite and license, are
**19,111,473 bytes CLI / 21,956,512 bytes Xcode macOS / 21,823,063 bytes iPhone**
(**18.23 / 20.94 / 20.81 MiB**), all below 64 MiB. All eight offscreen performance
targets pass. Median launch-to-first-submission is **204.52 ms** (previous 201.36),
range **196.74–1,186.17 ms**, retaining the slow sample. Blank/counter post-idle
footprint is **34.97 / 40.77 MiB** (previous 35.19 / 40.66); idle CPU is **0.051% /
0.066%** of one core over 30 seconds (previous 0.141% / 0.086%). GPU submissions
remain **2/3**, VM frame calls **1/3**, textures **12,443,201 / 13,491,777 bytes** and
buffers **832 / 66,112 bytes**, excluding swapchain bytes. These measurements do
not establish visible presentation, iPhone performance or a general speedup.

Evidence is under `artifacts/test262-es2025/object-spread/`, including the initial
failed checks, corrected checks, immutable selection, focused/native comparisons,
full native records, captures, build logs and measurements. The source patch and
temporary-index replay proof exclude the three preserved Xcode edits. ES2025
parity remains incomplete. The next section records the previous checkpoint.

## Spread arguments, invocation storage and clock costs

The JavaScript frontend now supports spread arguments in calls, constructors,
direct eval and explicit super calls. It captures the callee/receiver before
argument effects, exhausts each spread in order, and checks callability or
constructibility afterward. Spread failures skip later arguments without
IteratorClose. Direct eval retains the caller environment and strictness; bound
construction preserves argument order and new.target. Implicit derived
constructors forward their original internal argument list without acquiring an
Array or Arguments iterator.

Verified compatibility instructions use private GC-traced argument lists with
checked capacity growth, copied-payload accounting, single consumption and
same-frame exceptional cleanup. Bound chains combine admitted storage once and
use a bounded iterative walk. Fresh Arguments and Array properties are populated
linearly; sparse arrays reserve only present-property storage. Object.keys and
related snapshots no longer pay an obsolete quadratic construction charge. The
initial 6,000-argument regression exposed that stale charge; its original failed
log is retained. Production limits, authored Rustscript behavior and upstream
sources remain unchanged.

The initial native run also exposed five prior-pass URI active-time regressions
and a Debug HTML5test timeout. Newly admitted synchronous argument buffers now
release their exact live charge and collection debt at instruction return,
including fault paths. A per-buffer ledger promotes only the buffer retained by
constructor forwarding; it cannot release an unrelated private list. Ordinary
unbound dispatch avoids bound-chain setup, and URI decoding uses four stack bytes
for each UTF-8 sequence. Limits and GC thresholds are unchanged. The six targeted
URI CLI variants pass before and after; their approximately 0.74–0.82-second
job timings show no consistent speedup, so they did not establish native recovery.
The second full native run fixed those five URI regressions and the Debug timeout,
but exposed six different prior-pass URI time-limit failures; both full attempts
remain preserved.

The final Apple-only optimization skips a thread-CPU read at an instruction
boundary only when a checked raw-uptime upper bound, with a one-microsecond
early-sampling margin, proves both deadlines are still distant. It recomputes the
remaining job budget after external worker CPU, samples precisely near a deadline
and at every return, and keeps all other platforms on the existing path.
Suspension is not charged. This relies on pinned Rust 1.99's Apple CLOCK_UPTIME_RAW
implementation and needs re-auditing when that backend changes. Gate boundary,
fallback, sleep, active expiry, quantum, microtask and separate-job checks pass.
The same six URI CLI variants now use **416,721–460,691 microseconds**, versus
**743,693–822,640** before the clock change, with identical instructions, charged
units, sources and outcomes. These single-run focused measurements do not
establish a universal speedup.

This does not establish universal preallocation admission: existing fixed-array
literal temporaries and generic property-vector mutation remain broader gaps.
Native invocation startup and descriptor construction remain instruction-atomic;
the four-millisecond scheduling target is cooperative, not a hard bound on every
native operation.

Portable verification passes **888 Rust tests and 1,152 Node checks**, formatting,
Clippy, WASM build/target Clippy and the standalone native probe. Two existing
ignored Rust checks are excluded; Node has zero skips. The new Node file contains
77 differential checks and seven fixed ES2025 assertions. The initial installed
Node 18 reference disagrees on six spread-eval cases and implicit constructor
forwarding; those observations are retained and are still printed diagnostically.
Pinned edition-16 algorithms and unchanged Test262 cases establish the required
results. [V8's published bug-5690 fix](https://chromium.googlesource.com/v8/v8/+/0aeec0ba5ff5211bd2ec0d57e31527a819ec6f0d) independently identifies the spread-eval
reference defect. No guest source was altered to avoid the disagreement, and no
runtime behavior was changed to match it. The standalone probe does not establish
page-WASM execution.

The unchanged focused selection completes **256 variants: 130 pass and 126
unsupported**, preserving its two baseline passes and adding 128. All eight eval
variants pass. The unsupported variants retain their object-spread (114) or
generator (12) prerequisites; no variants were removed. There are no focused
fail, resource, timeout, internal, verification or protocol outcomes.

All 256 original IDs, source hashes, categories and raw reasons agree with the
completed native report.

The final **macOS Release, offscreen GPU** run completes **80,410/80,410** variants:
**33,499 pass / 8,635 fail / 38,080 unsupported / 72 harness / 124 resource**, with
**zero timeout, internal, verification or protocol errors**. All **33,346 previous
passes are retained**. There are **144 unsupported-to-pass and 9 resource-to-pass**
transitions, giving **153 additional passes**, **80,255 unchanged outcomes** and
no new resource failures. Two newly reached TypedArray-constructor failures report
missing ArrayBuffer and remain failures. ES2025 parity remains incomplete; the
remaining 124 resource outcomes are blockers, not low conformance scores.

The first two complete native attempts are preserved: **33,491/8,635/38,080/72/132**
and **33,487/8,635/38,080/72/136** (pass/fail/unsupported/harness/resource).
All eleven distinct prior-pass URI regressions across those attempts now pass at
**1,042,783–1,208,469 microseconds** of maximum job active time, under the unchanged
two-second limit. These are native results, separately from the faster CLI
measurements above. There were no quota, source, harness, scope-policy or
verdict-policy changes between attempts.

All nine native suite checks pass, covering live progress, filtering, pagination
and GPU readback; the completed capture was inspected. Streaming validation
confirms ordered IDs, original hashes, package identity, negative metadata,
count conservation and complete EOF. It does not independently prove semantics.
The full run reports **177,519,221 microseconds active work**, **4,048,699 bytes
peak VM heap**, **2,771,357 bytes peak native source buffers**, **11,957,935 bytes
retained UI diagnostics** and a **90,122,587-byte** disk report. Source buffers
return to zero. The generic null/undefined property exception still appears in
**356 other failing variants**; this is a diagnostic-text count, not a single
cause. The screenshot's escape, unescape and toGMTString families were already
fixed in `a644c07`; legitimate TypeErrors remain observable.

All five Apple builds pass: CLI macOS and Xcode macOS/iOS Debug and Release,
serially with one compiler job and existing caches. Both macOS configurations
pass **194 ordinary assertions plus native button dispatch and 15 live HTML5test
checks**. Debug/Release HTML5test maximum job active time is **1,655,028 / 262,912
microseconds**, with **193 collections** each. Their GC active time is
**1,001,335 / 110,502 microseconds**; peak VM heap is **8,846,953 / 8,847,615 bytes**.
Apple-build, browser-runtime, physical-device, page-WASM and worldwide-distribution
gates remain separate. Existing Xcode project and scheme files retain their
saved hashes.

The connected iPhone still requires its passcode. The final Release build
installed successfully without launch; **current physical execution remains
pending**. No simulator or new manual-touch acceptance is claimed.

Release logical bundles, including the compressed suite and license, are
**19,043,649 bytes CLI / 21,898,400 bytes Xcode macOS / 21,764,951 bytes iPhone**
(**18.16 / 20.88 / 20.76 MiB**), all below 64 MiB. All eight offscreen performance
targets pass. Median launch-to-first-submission is **201.36 ms** (previous committed
205.71), range **188.18–1,397.10 ms**, retaining the long sample. Blank/counter
post-idle footprint is **35.19 / 40.66 MiB** (previous 35.16 / 40.44); idle CPU is
**0.141% / 0.086%** of one core over 30 seconds (previous 0.070% / 0.063%). GPU
submissions remain **2/3**, VM frame calls **1/3**, textures **12,443,201 / 13,491,777
bytes** and buffers **832 / 66,112 bytes**, excluding swapchain bytes. These
measurements do not establish visible presentation or iPhone performance.

Evidence is under `artifacts/test262-es2025/call-spread/`: both earlier attempts
(`apple/`, `apple-final/`) and their source patches are retained separately from
`apple-verified/`, `focused-verified/` and the final clock comparison/audits.
Portable checks, exact report comparisons, GPU captures, measurements and review
notes are preserved. The final source patch and temporary-index replay proof
exclude the three existing Xcode edits. Object spread is the next planned
consumer; Iterator helpers, destructuring, async/generators, collections, typed
arrays and broader host behavior remain outstanding. The following section
records the prior committed checkpoint and its then-current blockers.

## Array.from, array spread and execution costs

The compatibility VM now implements `Array.from` for iterable and array-like
inputs, optional mapping, and ordinary/bound/class constructors. Iterator-method
lookup and construction preserve their distinct ordering. Own data definitions,
strict final length assignment and IteratorClose follow their specified error
boundaries; getters, mappers, constructors and cleanup can yield without losing
rooted values or the original exception. A verified method-based iterator
instruction shares the existing protocol. Native constructor capability metadata
and native-object data definitions remain explicitly unsupported.

Array literal spread now uses that protocol in source order, preserves literal
holes and defines fresh own elements without calling mutable Array/push helpers.
Spread failures do not close iterators or evaluate later elements. Fresh arrays
append new indices without repeatedly searching previously created properties.
Call/new/super spread, object spread and destructuring remain incomplete.

The initial full run exposed three prior-pass resource regressions, retained in
`array-from/apple/`. The VM now shares one clock sample between instruction-boundary
deadline checks and avoids redundant global data-property lookups. There is no
cached global slot across guest operations: lexical/TDZ lookup, accessors,
readonly properties and descriptor replacement retain their normal behavior and
charges. Sparse `map`, `forEach`, `filter`, `every` and `some` use charged bounded
property/prototype scans after holes; candidates are reconsidered after guest
code. Host objects and scan-cap overflow fall back to observable per-index checks.
The run also exposed a preexisting `substr` bug: relative positions now truncate
before testing their sign, so `-0.5` denotes zero. No corpus/harness sources,
scope policy, parser quotas, VM limits or authored Rustscript behavior changed.

Portable verification passes **849 Rust tests and 1,068 Node checks**, formatting,
Clippy, the WASM build/target Clippy and standalone native probe. The two existing
ignored Rust checks are not counted as passes; Node has zero skips. New boundary
tests cover active expiry, quantum yielding, shared microtask budgets, separate
jobs, live global descriptors, sparse mutation and fractional indices. Three
initial Node sandbox-global mismatches remain saved; isolated ordinary Script
globals agree with Mantle without a production semantic change. The standalone
probe does not establish page-WASM execution.

The unchanged focused selections complete **174 variants: 124 pass / 2 fail /
48 unsupported** (including both formerly failing fractional `substr` variants).
The Array.from/array-spread selections alone are **122/2/48**, retaining all eight
baseline passes and adding 114. Two failures require missing ArrayBuffer; the
unsupported variants require object spread (38), generators (6), Reflect.construct
harness prerequisites (2) or another realm (2). There are no focused resource,
timeout, internal, verification or protocol outcomes. All 174 original IDs,
source hashes, categories and raw reasons agree with the completed native report.

The final **macOS Release, offscreen GPU** run completes **80,410/80,410** variants:
**33,346 pass / 8,633 fail / 38,226 unsupported / 72 harness / 133 resource**,
with **zero timeout, internal, verification or protocol errors**. All **33,197
previous passes are retained**, with **42 unsupported-to-pass, 74 fail-to-pass
and 33 resource-to-pass** transitions: **149 additional passes**. There are
**80,163 unchanged outcomes** and no new resource failures. The 98 newly reached
failures all report missing `Set` in difference/intersection/symmetricDifference/
union tests; they are retained as failures. Full ES2025 parity remains incomplete.

The preserved initial run was **33,308 pass / 8,635 fail / 38,226 unsupported /
72 harness / 169 resource**. The final run retains all of its passes, fixes its
two `substr` failures and converts 36 resource outcomes to passes, including all
three initial regressions. Serial Release CLI repetitions use identical sources
and unchanged limits: sparse-map median maximum-job active time changes from
**1,950,893.5 to 148 microseconds**, and decodeURI from **828,352.5 to 508,323.5
microseconds**. Native map strict/sloppy completes at **147/148 microseconds**;
native decodeURI at **1,119,057/1,119,347 microseconds**, below its unchanged
two-second budget. These are focused measurements, not a universal speedup claim.
The remaining 133 resource outcomes remain blockers.

All nine native suite checks pass, including live progress, filtering, pagination
and GPU readback; the completed capture was inspected. Streaming validation
confirms ordered IDs, original hashes, package identity, negative metadata,
count conservation and complete EOF. It does not independently prove semantics.
The full run reports **220,921,101 microseconds active work**, **3,688,849 bytes
peak VM heap**, **2,771,357 bytes peak native source buffers**, **11,966,860 bytes
retained UI diagnostics** and a **90,146,585-byte** disk report. Source buffers
return to zero. The generic null/undefined property exception remains on **356
other nonpassing variants**, down from 370. The legacy screenshot's failing
escape, unescape and toGMTString families were already fixed in `a644c07`;
all six related legacy checks and their modern counterparts were re-audited.
Missing
properties were implemented; legitimate TypeErrors were not suppressed.

All five Apple builds pass: CLI macOS plus Xcode macOS/iOS Debug and Release,
serially with one compiler job and existing caches. Both macOS configurations
pass **194 ordinary assertions plus native button dispatch and 15 live HTML5test
checks**. The connected iPhone requires its passcode, so **current physical
execution remains pending**. The final Release app installed successfully without
launch. No simulator or new manual acceptance is claimed. Existing Xcode project
and scheme files retain their saved hashes. Apple-build, browser-runtime,
physical-device, page-WASM and worldwide-distribution gates remain separate.

Release logical bundles, including the compressed suite and license, are
**19,025,089 bytes CLI / 21,860,304 bytes Xcode macOS / 21,726,871 bytes iPhone**
(**18.14 / 20.85 / 20.72 MiB**), all below 64 MiB. All eight offscreen performance
targets pass. Median launch-to-first-submission is **205.71 ms** (previous
committed 211.78), range **202.32–1,136.42 ms**, retaining the long sample.
Blank/counter post-idle footprint is **35.16 / 40.44 MiB** (previous 35.25 / 39.63);
idle CPU is **0.070% / 0.063%** of one core over 30 seconds (previous 0.119% / 0.059%).
GPU submissions remain **2/3**, VM frame calls **1/3**, textures **12,443,201 /
13,491,777 bytes** and buffers **832 / 66,112 bytes**, excluding swapchain bytes.
These measurements do not establish visible presentation or iPhone performance.

Evidence is under `artifacts/test262-es2025/array-from/`: original `apple/` and
`focused/` results are preserved separately from final `apple-final/` and
`focused-final/`, alongside portable checks, exact comparisons, captures,
measurements and review notes. The final source patch and temporary-index replay
proof exclude the three preserved Xcode files. Call/new/super spread is the next
planned consumer; Iterator helpers, destructuring, async/generators, collections,
typed arrays and broader host behavior remain outstanding. The following section
records the prior committed checkpoint and its then-current blockers.

## Synchronous iteration ES2025 foundation

The compatibility VM now implements synchronous iterator records and `for...of`
with cached next methods, ordered protocol access, lexical head TDZ and fresh
iteration bindings. Assignment/body exits close iterators with the specified
throw precedence; stepping errors, exhaustion and same-loop continue do not.
Getters, conversions and cleanup can yield without losing pending completions or
original source locations. Private records, suspended state and exception origins
are traced and charged; internal rethrows and helper lookup require trusted
program provenance.

Array keys/values/entries and the default iterator alias use live ToLength.
Branded iterator state rejects reentry and completes after escaping getter errors,
following edition 16's generator-backed algorithms. String iterators combine
surrogate pairs and retain lone surrogates. Mapped and unmapped Arguments objects
have their own nonenumerable iterator property, using a permanently rooted
canonical Array values function even after guest replacement or deletion.
The first upstream run exposed that Arguments omission; its original results
remain preserved separately.

Sort comparator results now use intrinsic numeric conversion without an
unconditional extra ToPrimitive helper frame. Percent-free URI decoders retain
their immutable UTF-16 buffer after unchanged coercion and proportional charging;
escaped input and encoder errors keep their existing behavior. No corpus files,
harness files, scope rules, parser quotas or production VM limits changed.

Portable verification passes **803 Rust tests and 899 Node checks**, formatting,
Clippy, the WASM build and standalone native probe. Node reports zero skips;
existing ignored integration checks are not counted as passing Rust tests.
Two iterator checks use explicit ES2025 expectations because Node 18.16.1 retains
older reentrant-next and abrupt-length behavior. The standalone probe does not
establish page-WASM execution. Initial compile, accounting-review and differential
failures are retained with their corrections.

The unchanged focused Release selection completes **1,684 variants: 379 pass /
160 fail / 1,143 unsupported / 2 timeout**. All **172 baseline passes are retained**;
**109 unsupported-to-pass and 98 fail-to-pass** transitions add 207 passes.
The two parent-process six-second wall deadlines occurred while compiling
unsupported destructuring cases. Both produce their expected unsupported-syntax
result in three independent repetitions and in the full native run. The original
timeouts remain in the selection; their transient cause is not established.
No timeout is counted as a pass or erased by retrying.

The full **macOS Release, offscreen GPU** run completes **80,410/80,410** variants:
**33,197 pass / 8,609 fail / 38,366 unsupported / 72 harness / 166 resource**,
with **zero timeout, internal, verification or protocol errors**. All **32,926
previous passes are retained**. **167 unsupported, 102 failed and 2 resource
outcomes become passes**, for a net gain of **271**. Another 90 unsupported cases
and 22 former harness blockers now reach failing test bodies. There are **80,027
unchanged outcomes**. Full ES2025 parity remains incomplete; these newly reachable
failures remain real nonpasses.

Review of those 112 failures finds 86 missing globals, 18 missing RegExp/String
matchAll methods, two missing RegExp.escape cases, two missing Array unscopables
cases and four preexisting RegExp flags-descriptor failures. The latter still
install an own nonconfigurable flags property and prevent normal shadowing.
No introduced iterator defect was found in that review. All 1,684 focused case
IDs and hashes match the full native report; only the two CLI timeouts differ
in category, with native unsupported results in 94 and 66 microseconds.

All nine native suite checks pass, including live progress, filtering, pagination
and GPU readback; the completed capture was inspected. Streaming validation
confirms exact ordered IDs, original source hashes, package identity, negative
metadata, count conservation and complete report EOF. This validates evidence
integrity, not independent semantic correctness. The run reports **290,537,721
microseconds active work**, **3,688,291 bytes peak VM heap**, **2,771,357 bytes peak
native source buffers**, **11,972,786 bytes retained UI diagnostics** and a
**90,100,596-byte** disk report. Source buffers return to zero. The generic
null/undefined property error remains on **370 other nonpassing variants**
(previously 376); disabling that exception would conceal missing behavior.

Both resource regressions from the Symbol checkpoint now pass at unchanged
budgets. Native strict sort completes in **989,135 microseconds** and sloppy
decodeURI in **1,890,590 microseconds**; decodeURI still has narrow headroom under
two seconds. Serial CLI repetitions of both strict/sloppy variants all pass.
Median CLI sort time changes from **524,006.5 to 412,711 microseconds**; decodeURI
changes from **833,868.5 to 824,867 microseconds**, a small timing difference rather
than evidence of a broad speedup. The CLI and native execution contexts remain
separate. The other **166 resource outcomes remain blockers**.

All five Apple builds pass: CLI macOS and Xcode macOS/iOS Debug and Release,
serially with one compiler job and existing caches. Both macOS builds pass
**194 ordinary assertions plus native button dispatch and 15 live HTML5test
checks**. The paired iPhone is connected but requires its passcode, so **current
physical-device execution remains pending**. No simulator was started or new
manual input acceptance claimed. The latest Release app installed successfully
without launch; installation does not establish runtime acceptance. The existing Xcode-generated project/scheme
files retain their saved hashes. Browser-runtime, Apple-build, physical-device,
page-WASM and worldwide-distribution gates remain separate.

Release logical bundles, including the authenticated compressed suite and license,
are **18,991,009 bytes CLI / 21,825,728 bytes Xcode macOS / 21,692,279 bytes iPhone**
(**18.11 / 20.81 / 20.69 MiB**), all below 64 MiB. Final offscreen measurements pass
all eight targets: median launch-to-first-submission **211.78 ms** (previous
204.01), range **195.33–1,106.63 ms**, retaining the long sample; blank/counter
post-idle footprint **35.25 / 39.63 MiB** (previous 35.08 / 40.41); idle CPU
**0.119% / 0.059%** of one core over 30 seconds (previous 0.068% / 0.138%). GPU
submissions stay **2/3**, VM frame calls **1/3**. Owned textures remain
**12,443,201 / 13,491,777 bytes**, buffers **832 / 66,112 bytes**, excluding
swapchain bytes. These are offscreen measurements, not visible presentation or
physical-device performance claims.

Global Iterator/helpers, Array.from, destructuring/spread, async/generator syntax,
typed arrays, collections and unscopables metadata remain incomplete. The next
consumer work needs a no-value iterator step for destructuring elisions and
separate iterator-method lookup/invocation for Array.from's constructor ordering.
No smaller subset has replaced the full ES2025 goal.

Reproduction evidence: `artifacts/test262-es2025/iterators/` contains portable and
Apple checks, unchanged focused/full reports, baseline comparisons, timeout and
resource repetitions, GPU captures, measurements and review notes. Initial
focused results remain in `initial-focused/`; current results are separate.
A source patch and temporary-index replay proof are retained there, excluding
the three preserved Xcode files. The following Symbol section records the prior
checkpoint and its then-current blockers.

## Symbol and property-key ES2025 foundation

The compatibility VM now implements opaque Symbol identities, UTF-16 descriptions,
the bounded agent registry, wrappers, Symbol prototype methods and all thirteen
well-known Symbol values. String and Symbol keys remain distinct throughout
objects, descriptors, arrays, computed object/class members, super access and
native DOM expandos. Own-key ordering and string-only enumeration are preserved;
Object.getOwnPropertySymbols and Reflect.ownKeys expose symbol keys. Assign,
descriptor processing and JSON handle Symbols according to their key/value roles.

ToPropertyKey and ToPrimitive run through yielding VM continuations, including
observable Symbol.toPrimitive and Symbol.toStringTag getters, receivers, throws
and source locations. Computed references preserve ES2025 evaluation order and
once-only coercion; duplicate literal keys retain their original ordering.
Native inherited Symbol accessors, readonly properties, own-undefined shadowing
and membership checks share the appropriate object semantics. Registry metadata,
keys and host expandos remain charged under existing limits.

The existing Math methods now use intrinsic yielding numeric conversions and
consume exactly their specified arguments: unary methods one, pow/atan2 two,
random none, and min/max all arguments before checking NaN. Branded primitive
methods do not accidentally invoke user coercion hooks. This does not add wider
Math coverage.

Exposing well-known Symbols does not complete their consuming protocols.
Iterators, custom instanceof, species/concat and RegExp protocols remain deferred;
consulted custom hooks in guarded paths retain sticky unsupported evidence.
Older synchronous builtin paths explicitly reject guest conversions they cannot
yet resume. Proxy, collections, BigInt, broader Reflect/intrinsic subclassing,
async execution and related-realm host services remain incomplete. No corpus,
harness, denominator, parser quota or VM resource budget was changed.

Portable verification passes **774 Rust tests and 820 Node checks**, formatting,
Clippy, the WASM build and standalone native probe. Additional native regressions cover inherited-Symbol membership.
The first full run exposed Date-copy, data-tag and native-function guard
regressions; six new tests cover their fixes, and all eight unchanged upstream
strict/sloppy variants now pass in a separately recorded Debug CLI check. The standalone
probe is not evidence of page-WASM execution. Initial failed attempts, fixed
Clippy diagnostics and source-review findings are retained with the evidence.

The unchanged focused Release run completes **2,609 executions / 2,539 unique
variants**: **2,101 pass / 140 fail / 298 unsupported**, with no harness, resource,
timeout, internal or protocol outcomes. All **1,749 previous passes are retained**;
**344 fail-to-pass and 8 unsupported-to-pass** transitions add 352 passes.
Another 38 failures reach explicit unsupported paths. Two formerly unsupported
super-delete cases now compile and fail at the older intrinsic-subclassing gap;
they are retained as failures. Overlapping selections agree in all 70 variants.
Exact case IDs and original source hashes match the previous macOS report.

The direct Symbol family is **132 pass / 42 unsupported / 6 fail**. Its six
failures are three tests in strict/sloppy modes that reach missing Proxy,
default species getters or RegExp subclassing. Date setters improve from
362 to **380 pass / 32 unsupported / zero fail**; their former 18 missing-Symbol
failures pass. Remaining reflection failures include Proxy, absent builtin
descriptors and the older primitive-string getOwnPropertyNames length omission.
These focused results overlap and are not a full conformance score.

The corrected full **macOS Release, offscreen GPU** live run completes
**80,410/80,410** variants: **32,926 pass / 8,599 fail / 38,623 unsupported /
94 harness / 168 resource**, with **zero timeout, internal, verification or
protocol errors**. Against the previous Mac checkpoint, **920 failures and
8 unsupported cases become passes**; **755 failures become unsupported**, and
2 unsupported cases now reach an intrinsic-subclassing failure. All focused
CLI variant categories agree with the final native report. There are **78,709
unchanged outcomes** and a net gain of **912 passes**.

The **14 previous passes now marked unsupported** expose preexisting incomplete
behavior: two splice/getter cases, six guest-function source conversions and six
replace/split callback conversions. Earlier shortcuts produced matching results
or TypeErrors without performing the required operations. These outcomes remain
nonpasses; the errors are not suppressed. The eight actual guard regressions
found in the initial full run all pass after correction. That initial complete
report and its measurements remain under `initial-native/`.

**Two additional resource outcomes remain optimization blockers** at the
unchanged two-second active-work job ceiling: strict
`Array/prototype/sort/stability-2048-elements.js` and sloppy
`decodeURI/S15.1.3.1_A2.1_T1.js`. Baseline maximum job times were 1.200 and 1.849
seconds; the current runs stop at 2.000001 seconds. Aggregate counters and passing
opposite modes do not establish a timing-only explanation. No limit was raised,
case removed or resource error relabeled as unsupported. Detailed previous/current
statistics and the initial run's differing near-limit failures are preserved.

All nine live-suite native checks pass, including progress, nonpass filtering,
pagination and GPU readback; the completed capture was inspected. Streaming
validation confirms ordered IDs, original source hashes, negative metadata,
run identity, count conservation, package integrity and complete report EOF.
This verifies evidence integrity, not independent semantic correctness. The run
reports **284,965,928 microseconds active work**, **3,682,423 bytes peak VM heap**,
**2,771,357 bytes peak native source buffers**, **11,937,857 bytes retained
UI diagnostics** and a **90,124,759-byte** complete disk report. Source buffers
return to zero. The generic null/undefined property error remains on **376 other
nonpassing variants** (previously 320), as more tests reach further missing APIs;
it is not a single error that can safely be disabled. The screenshot's original
missing legacy built-ins were fixed in earlier checkpoints.

All five corrected Apple builds pass: CLI macOS and Xcode macOS/iOS Debug and
Release, serially with one compiler job and existing caches. Both macOS builds
pass **194 ordinary assertions plus native button dispatch and 15 live HTML5test
checks**. The paired iPhone remains connected but requires its passcode, so
**current physical-device execution is pending**. The latest Release app was
installed successfully without launch; installation does not establish runtime
acceptance. No simulator was started or new manual-input acceptance claimed.
Existing Xcode-generated project/scheme files retain their saved hashes.

Release logical bundles, including the authenticated compressed suite and license,
are **18,906,753 bytes CLI / 21,736,000 bytes Xcode macOS / 21,602,551 bytes iPhone**
(**18.03 / 20.73 / 20.60 MiB**), all below 64 MiB, with no stale plain/ES5 package.
The final offscreen measurements pass all eight targets: median launch-to-first-
submission **204.01 ms** (previous 220.18), range **197.56–1,172.30 ms**, retaining
the long sample; blank/counter post-idle physical footprint **35.08 / 40.41 MiB**
(previous 35.28 / 39.41); idle CPU **0.068% / 0.138%** of one core over 30 seconds
(previous 0.093% / 0.143%). Idle GPU submissions remain **2/3**, VM frame calls
**1/3**. Owned textures remain **12,443,201 / 13,491,777 bytes**, buffers
**832 / 66,112 bytes**; swapchain bytes are excluded. These are offscreen
measurements after tests/builds, not visible presentation or iPhone timing.

Evidence, failed initial attempts, reviews, focused/full comparisons and current
measurements are under `artifacts/test262-es2025/symbols/`. `source.patch` and
`source-reproduction.json` preserve an exactly replayed temporary-index source
tree excluding the existing Xcode edits. The Symbol/key foundation is implemented;
ES2025 parity, current physical execution, full browser compatibility and worldwide
iOS distribution remain separate incomplete gates.

## Previous Date and Function checkpoint (`3d61f0c`)

All sixteen Date setters now perform yielding intrinsic `ToNumber`, preserving
receiver validation, the specified original-date snapshot, optional argument
order, callback mutations and thrown values. Ordinary setters whose captured
date was invalid return NaN without overwriting a callback's repair; the full-
year and legacy-year recovery paths remain distinct. Local-time conversion is
placed at each algorithm's specified point.

The ordinary `Function` constructor now converts parameter arguments left to
right before the body, using intrinsic yielding `ToString`. A dedicated bounded
frontend separately admits parameters and body, then validates their combined
early errors under one cumulative parser/arena/AST quota. Exact expression and
delimiter spans reject fragment escape. The VM directly creates the compiled
function in the global environment, with its name as metadata rather than an
extra self binding; it never executes the synthetic wrapper. Function subclasses
preserve `new.target`/prototype selection and normal super completion. Browser,
legacy Test262, modern Test262 and CLI hosts use the same compiler interface.

Unchanged Release CLI selections, compared by case ID and source hash with the
previous physical-iPhone baseline:

| Selection | Variants | Previous pass | Current pass | Fail | Unsupported | Harness |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Date setters | 412 | 210 | 362 | 18 | 32 | 0 |
| Function, including Annex B | 905 | 583 | 623 | 104 | 106 | 72 |
| First 200 smoke | 200 | 128 | 136 | 14 | 50 | 0 |

These overlap and are not a full score. The remaining 18 Date failures all reach
missing Symbol before the setter assertions; its 32 unsupported cases require
Reflect.construct. Function failures include restricted caller/arguments
properties, Symbol, bound-function metadata, apply/getter behavior, Reflect,
Proxy, other intrinsic subclassing and callable-Date formatting. Genuine
null/undefined TypeErrors remain visible; missing APIs are not fabricated.

Portable checks pass **664 Rust tests and 750 Node checks**, formatting, Clippy,
the WASM build and the standalone native diagnostic probe. The new checks cover
GC/yielding/reentrancy, coercion order and throws, global scope, dynamic-source
breakout, metadata, subclass construction, UTF-16 boundaries, shared compiler
quotas and uncatchable resource termination. Node 18.16.1/V8 10.2 on this Mac is
not an oracle for ES2025 Date snapshot and invalid-date optional-conversion
ordering. Ordinary Node differentials remain; those cases use explicit ES2025
expectations and independent unmutated native Dates for calendar arithmetic.
Initial reference-test failures and probe evidence are preserved. No VM limit
was raised and no failing conformance cases were removed.

The full **macOS Release, offscreen GPU** live run completes **80,410/80,410** variants:
**32,014 pass / 10,272 fail / 37,864 unsupported / 94 harness / 166 resource**,
with **zero timeout, internal, verification or protocol errors**. Compared by
original case ID and source hash with the preceding iPhone run, **206 failures
become passes**, **43 passes become resource outcomes**, and **80,161 outcomes
are unchanged**. All 43 additional resource outcomes are runtime active-time
exhaustion at the unchanged two-second job limit: **3 Array, 36 URI decoding
and 4 numeric parsing variants**, with no external compiler CPU and ample fuel/
heap headroom. They do not hit new compiler, fuel or heap limits. They remain optimization blockers/nonpasses. This compares
different hardware/presentation contexts and is not evidence of a same-hardware
regression or speedup;
the current iPhone run is blocked below. No resource allowance was expanded.

All nine native live-suite checks pass, including intermediate progress,
filter/pagination and GPU readback; the completed capture was inspected.
Independent streaming verification confirms ordered IDs, original source hashes,
negative-test metadata, run identity, conserved counts, package integrity and
complete report EOF. That verifies evidence integrity, not independent semantic
correctness. The run reports **278,376,524 microseconds active work**, **3,672,502
bytes peak VM heap**, **2,771,357 bytes peak native source buffers** and
**11,912,346 bytes retained diagnostic UI**. The full report occupies **90,509,775
bytes**; source buffers return to zero. All remain within their separate caps.
The generic null/undefined property reason remains on **320 other variants**;
the screenshot's original missing legacy built-ins were fixed previously.

All five Apple builds pass: CLI macOS and Xcode macOS/iOS Debug/Release, serially
with one compiler job and existing caches. Both macOS configurations pass
**194 ordinary assertions plus native button dispatch and 15 live HTML5test
checks**. **Current physical-iPhone execution is pending:** the device is paired
and connected, but Debug launch was denied by iOS because it was locked
(CoreDevice 10002 / FBSOpenApplicationErrorDomain 7). The latest Release app is
installed again successfully; its launch and current Debug/Release device checks
are not claimed. No simulator was started and no manual-input reacceptance was
performed. Existing Xcode-generated project/scheme files retain their saved hashes.

Release logical bundles, including the authenticated gzip and license, are
**18,670,353 bytes CLI / 21,465,552 bytes Xcode macOS / 21,315,639 bytes iPhone**
(**17.81 / 20.47 / 20.33 MiB**), all below 64 MiB with no stale plain/ES5 package.
Offscreen Metal measurements meet all eight existing targets: median
launch-to-first-submission **220.18 ms** (previous 224.95), range **200–1,220 ms**
with the long outlier retained; blank/counter post-idle physical footprint
**35.28 / 39.41 MiB** and 30-second idle CPU **0.093% / 0.143%** of one core.
Idle GPU submissions remain **2/3**, VM frame calls **1/3**, respectively.
Owned texture bytes are **12,443,201 / 13,491,777**, buffer bytes **832 / 66,112**;
swapchain bytes are excluded. These runs occurred after builds and the full suite,
without concurrent native checks; they do not measure visible presentation.

Evidence, initial failing test attempts, focused/full comparisons and audits are
under `artifacts/test262-es2025/date-function/`. `source.patch` and
`source-reproduction.json` preserve a reproducible temporary-index tree proof,
excluding the preserved Xcode edits. Apple builds, the macOS browser runtime,
current physical-device execution and worldwide distribution remain separate gates.

Default/rest/destructured Function parameters, raw lone-surrogate dynamic source,
original guest Function source-toString, Symbol and larger ES2025 facilities
remain incomplete. The Symbol representation audit and exact 94-harness-blocker
inventory are retained for the next foundation work. ES2025 parity and worldwide
shipping gates remain open.

## Previous live ES2025 checkpoint (`ebff69e`)

The live fixture now selects the pinned **80,410 ES2025 variants / 42,126
sources / 242 resources**, using the shared modern runner. Native loading is in
Rust: three bounded gzip passes authenticate all bytes, validate all metadata
and resources, then execute with per-record hashes and final CRC/EOF checks.
The app bundles the **7,894,948-byte gzip** and upstream license; it does not
retain the **110,140,397-byte** inflated corpus. Builds fully verify and reuse
the compressed cache. The prior ES5 package is removed from generated bundles.

Results retain all selected cases, fresh realms, source/variant identity,
separate harness scripts and explicit unsupported outcomes. The UI has a 64 MiB
retention cap and 256-byte displayed reasons; source/index/request buffers have
a separate conservative 16 MiB cap, and complete disk evidence has a 128 MiB cap.
These host diagnostic limits are separate from the unchanged global VM profile
(10 million units, two seconds active work, 16 MiB accounted heap) and six-second
cooperative active-work per-case deadline. Native full-suite automation has its
own two-hour deadline; it cannot report a partial run as complete.

All thirteen Annex B String HTML methods now implement yielding intrinsic
CreateHTML, preserving UTF-16 and receiver-before-attribute coercion. The
unchanged focused modern family contains **164 variants: 138 pass, 26
unsupported, zero failures**. Those 26 require missing `Reflect.construct`.
The broader Annex B String selection has **222 variants: 158 pass, 22 fail,
42 unsupported**; its failures are in other methods. The same 200-case smoke
used at the previous checkpoint improves from **74 to 128 passes**, with **22
failures / 50 unsupported**. These are overlapping subsets, not a full score.

Current evidence is under `artifacts/test262-es2025/live-modern/`. Portable checks
pass **629 Rust tests / 677 Node tests**, formatting, Clippy, the WASM build and
standalone native diagnostic probe. A separate actual-pin native test validates
all 42,126 sources, 80,410 variant plans and 242 resources through complete EOF.
All five Apple builds pass: command-line macOS plus Xcode macOS/iOS Debug and
Release, serially with one compiler job. The paired physical iPhone passes
**113 ordinary checks and 15 live HTML5test checks in each configuration**;
both macOS configurations pass **194 ordinary assertions plus native button
dispatch and 15 HTML5test checks**. This is automated evidence, not a new manual
touch/keyboard acceptance claim. No simulator was started; pre-existing Xcode
project/scheme edits retain their original hashes.

Release logical bundles are **18,584,353 bytes CLI / 21,381,600 bytes Xcode Mac /
21,215,207 bytes iPhone**, including the modern gzip and license. All remain
below 64 MiB and contain no stale legacy package. Updated offscreen Metal
measurements pass all eight targets: median launch-to-first-submission **224.95
ms** (previous 232.85 ms), blank/counter physical footprint **35.25 / 40.63 MiB**,
and 30-second idle CPU **0.217% / 0.135%** of one core. Startup samples range
**210–1,233 ms**; the long outlier is retained. Idle GPU submissions stay **2/3**
and VM frame calls **1/3**, respectively. Owned texture bytes are **12,443,201 /
13,491,777**, buffer bytes **832 / 66,112**; swapchain bytes are excluded. This
offscreen measurement is not visible-window presentation timing. The phone ran
on separate hardware during measurement, with small host report polls and no
concurrent builds.

The first full modern **physical-iPhone Release** run completes all **80,410**
variants: **31,851 pass / 10,478 fail / 37,864 unsupported / 94 harness /
123 resource**, with **zero timeout, internal, verification or protocol errors**.
All nine native live-suite checks pass, including filter/pagination and GPU
readback; the completed capture was inspected. Independent streaming evidence
validation confirms exact ordered case IDs, original source hashes and negative
metadata, fresh-run identity, conserved counts, report bytes and package EOF.
This validates evidence integrity, not independent JavaScript semantics or
full standards conformance. The device's CreateHTML family agrees with the
focused CLI: **138 pass / 26 unsupported / zero fail** across 164 variants.

The run reports **124,474,190 microseconds active work**, **3,672,502 bytes peak
VM heap**, **2,771,357 bytes peak accounted native source buffers** and
**11,921,320 bytes retained diagnostic UI**. Complete evidence occupies
**90,483,281 bytes**, below its 128 MiB cap. Current source buffers return to
zero after completion. Reports/captures are under `live-modern/apple/ios-release-test262`;
`live-modern/native-analysis.json` retains the identity/accounting audit and
failure groups. No saved result replaces live execution in the app.

Large remaining groups include missing Symbol, ArrayBuffer/DataView, Proxy,
Promise, Map/Set, Reflect and iterator facilities, unsupported syntax/host
services, and incomplete yielding coercion. The 94 harness outcomes include
72 regular-expression-limit failures and 22 unsupported helper statements;
they remain nonpasses. **320** modern variants still report the generic
null/undefined property error at other missing APIs; the screenshot's specific
legacy built-ins were fixed in the preceding checkpoint, not by suppressing
valid JavaScript TypeErrors. Date.setYear yielding conversion and independent
Function parameter/body grammar admission are documented next steps. ES2025
parity, modern async/module/host support, and worldwide distribution stay pending.
The verified Release app is reopened normally to the live fixture. A reproducible
patch and temporary-index tree proof are retained as `live-modern/source.patch`
and `live-modern/source-reproduction.json`, excluding the preserved Xcode edits.

## Previous ES2025 preparation checkpoint (`a644c07`)

The conformance target is now ECMAScript 2025 (ECMA-262, 16th edition).
The ES5 corpus and results below remain historical checkpoints, not an ES2025
score. `tools/test262-es2025` pins Test262 revision
`6a73fa8f114611269ce4442e8f19a31239cb3827`, hashes the frozen specification and
uses the verified upstream metadata parser. The reviewed primary inventory is
**42,126 original tests / 80,410 variants**. Proposal, post-edition, Intl, staging
and harness tests have explicit separate inventories; implementation gaps never
remove tests from the primary denominator.

The shared modern Rust runner uses fresh realms, separate ordered harness
Scripts, strict/sloppy variants, unchanged raw source and Module grammar for
raw modules. It records exact negative phases and retains the trusted
`Test262Error` prototype to distinguish genuine harness exceptions from forged
names or replaced constructors, including across collection. Async completion,
module linking/evaluation, `$262`, cross-realm and agents remain explicit runner
blockers. All **80,410 variants pass request admission**; that is a protocol and
metadata check, not execution or a conformance score.

The missing `escape`, `unescape`, `Date.prototype.toGMTString` and
`RegExp.prototype.compile` built-ins behind the screenshot's undefined
property-descriptor failures are implemented. The first **12/12 unchanged legacy
Annex B cases pass** in a Release smoke run. `toGMTString` shares the actual
`toUTCString` function; string coercions yield and preserve UTF-16. Modern
`Date.prototype` is ordinary, intentionally differing from historical ES5.
Valid but unimplemented RegExp constructs produce catchable `UnsupportedError`
with bounded sticky evidence. The Test262 runners cannot count a caught gap as a
pass or expected SyntaxError; resource failures remain primary. Live dynamic
compilation likewise distinguishes unsupported features from genuine syntax.

Untagged template literals now preserve cooked UTF-16, immediate string-hint
coercion, callback order and yielding. Conversion is intrinsic, independent of a
shadowed `String`. Tagged templates remain unsupported. Private helper-program
provenance makes internal exceptions/resource failures identify the nearest
authored callsite, including through yields and `finally`; guest URLs cannot
forge that provenance.

The final Release smoke of 200 unchanged modern variants reports **74 pass /
76 fail / 50 unsupported**, with no harness/resource/timeout/runner errors. This
is a subset, not an ES2025 score. The focused unchanged families report:

| Modern test family | Variants | Pass | Fail | Unsupported |
| --- | ---: | ---: | ---: | ---: |
| `escape` | 32 | 22 | 6 | 4 |
| `unescape` | 38 | 28 | 6 | 4 |
| `RegExp.prototype.compile` | 42 | 28 | 8 | 6 |
| `Date.prototype.toGMTString` | 6 | 4 | 0 | 2 |
| Template literals | 116 | 88 | 0 | 28 |

These 234 focused variants overlap the 200-case smoke; they are not additive
coverage. Missing Symbol/Reflect facilities, RegExp property representation,
legacy String HTML methods, Date coercion and Function-constructor parsing remain
visible gaps. No full ES2025 execution result exists.

The initial attempt had 178 harness failures because unchanged `assert.js` uses
templates. After implementing templates, review found that `isConstructor.js`
catches a missing `Reflect.construct` binding and can falsely pass nonconstructor
tests. The runner now checks audited prerequisites of the actually supplied
harness helpers before executing any helper; absence becomes an explicit
unsupported result without removing the test from the denominator. The contract
also covers helpers that conditionally omit intrinsic/typed-array branches. Raw
suppression and parse-negative precedence are preserved. Existence is not a proof
of correct semantics. Earlier raw attempts and the false-pass audit are retained.
One initial `unescape` strict case hit the six-second parent wall deadline; its
unchanged two-variant retry completed in 19 ms, and the final family has no timeout.
Both attempts remain evidence; no execution quota was raised.

Final portable verification passes **609 Rust tests / 638 Node tests**, workspace
formatting and Clippy, the WASM probe build and the standalone native diagnostic
probe. All **80,410 modern variants** also pass final request admission, without
executing guest code. `artifacts/test262-es2025` retains `focused-results-final.json`,
the individual `*-final` result directories, `admission-final-summary.json`,
`focused-harness-audit.json` and `portable-checks-final-checkpoint.json`.

The source-once modern package is **110,140,397 bytes raw / 7,894,948 gzip bytes**,
including fixture resources; it avoids 57,838,963 bytes of duplicated test source.
Native compressed-package integration is still pending. The live browser page
continues to run its labeled historical ES5 corpus. Modern scope/admission,
portable checks and targeted execution evidence are in
`artifacts/test262-es2025`.

All five final Apple build gates pass: command-line macOS plus Xcode macOS/iOS
Debug and Release, serially with one compiler job. The physical iPhone passes
**113 ordinary fixture checks and 15 live HTML5test checks in each configuration**.
Both macOS configurations pass 194 ordinary assertions plus one successful native
button-dispatch record, and 15 live checklist checks. The live HTML5test score is
**15/588**; GPU readbacks are retained. These automated checks do not establish a
new manual touch/keyboard acceptance result. No simulator was started, and the
existing Xcode project/scheme files retain their original hashes.

Release logical bundle sizes are **18,932,839 bytes CLI / 21,673,158 bytes Xcode
Mac / 21,524,189 bytes iPhone**, including the legacy source package. All remain
below 64 MiB. Offscreen Metal measurements pass all eight existing targets:
median launch-to-first-GPU-submission **232.85 ms**, blank physical footprint
**35.74 MiB**, counter footprint **40.45 MiB**, and 30-second idle CPU **0.339% /
0.150%** of one core respectively. The ten startup samples range from **216 ms
to 1,586 ms**; the long outlier is retained. The previous recorded median was
226.76 ms, with blank/counter footprint about 35.03/41 MiB. No visible-window or
display-presentation timing is claimed by this offscreen measurement.
Blank/counter GPU submissions stay at **2/3**, and VM frame calls at **1/3**
during idle. Owned texture bytes are **12,443,201 / 13,491,777** and buffer bytes
**832 / 66,112**, reported separately from physical footprint; swapchain bytes
are excluded. Final build, native check, bundle and measurement reports are under
`artifacts/test262-es2025/final-native`.

The final physical-iPhone Release run completed all **11,552** historical ES5
variants: **10,663 pass / 643 fail / 207 unsupported / 39 resource**, with no
timeout/harness/verification/internal/protocol outcomes. All nine native live-suite
checks pass, including filtering, pagination and GPU captures. The screenshot's
first **12/12** cases pass on the actual device. Independent source/metadata,
verdict replay, run identity, count and resource-conservation checks pass. The
device reports **297.372 seconds active work** and **4,962,307 bytes peak VM heap**.
Against the preceding phone run, 13 failures now pass; four previous passes are
explicitly unsupported legacy regexp escapes, three failures become unsupported,
and one prior pass now fails the historical expectation that `Date.prototype`
itself has Date internal slots. That last change follows the modern edition's
ordinary prototype; it is retained as an ES5 failure, not removed or adjusted.
Evidence includes `final-native/ios-release-test262`, `ios-release-analysis.json`
and `legacy-native-transition-audit.json`. The verified Release app was reopened
normally to the Test262 fixture after the diagnostic run. A reproducible source
patch and temporary-index reproduction proof are retained in
`artifacts/test262-es2025/source.patch` and `source-reproduction.json`; existing
Xcode project/scheme edits are excluded and preserved separately by hash.

The modern compressed package/live-fixture integration, complete ES2025 baseline,
async/module/host services and remaining language semantics stay pending. Browser
runtime, Apple builds, physical interaction and worldwide distribution remain
separate gates.

## Live Test262 fixture and historical ES5 continuation

Open `mantle://fixture/test262/index.html`, or follow **Run live Test262** from
the counter page. **Run suite** executes the 11,552 pinned ES5 primary variants
on the current device. The page displays completed/pending counts, pass/fail,
unsupported, resource, timeout, harness and runner errors, a non-pass filter,
and ten-case pagination. Stop preserves partial results; navigation cancels the
worker. iOS backgrounding pauses between cooperative steps. UI text, controls
and captures use the existing document/wgpu path.

Execution is shared Rust code in `rustscript-js`; standard Rust file reading,
package verification, worker lifetime and report writes are in `mantle-native`.
Apple shells discover bundle/cache locations and supply lifecycle and GPU-capture
integration. Generic native-root registration now moves fixture path selection
into Rust, including bounded roots, bundle containment and explicit missing-asset
errors. These modules make no Apple API calls, but the current native renderer/
build targets are Apple-only; other platform execution has not been established.
Ordinary HTML/image transport is still supplied by the shell.
Remote documents receive no filesystem or test-runner capability.

The build verifies and bundles the original corpus and Ecma BSD license.
Package body and harness SHA-256 values are pinned independently in the native
service. Fresh preflight/test realms, original source/strict/negative metadata,
production limits and classification policies are retained. The shared incremental
runner also backs the command-line example. The native fixture uses a six-second
**cooperative active-work** deadline; the CLI has a separate process wall deadline.
Individual native calls cannot be forcibly interrupted, and a process crash is
not recoverable inside this fixture. Incomplete runs are never full-run passes.
Reports include run identity and native timezone/locale, replace stale completion
state before writing a new log, cap raw evidence at 128 MiB, and keep only the
latest normal-cache run. Peak VM heap excludes compiler and native process memory.

The physical iPhone Release run completed all cases: **10,655 pass / 658 fail /
200 unsupported / 39 resource** (**92.24%** raw passes), with no timeout,
harness, verification, internal or protocol outcomes. Its nine native live-fixture
checks pass, including progress, conservation, GPU captures, filtering and
pagination. Independent replay of every verdict through the unchanged JavaScript
classifier matches, with exact source identities and conserved resource totals.
Compared with the previous Mac CLI checkpoint, 466 failures and 33 unsupported
cases now pass; 12 resource cases also pass on this faster device/deadline path.
There are no prior-pass regressions on this phone run. **This is not full ES5
conformance, and hardware/resource outcomes are not interchangeable.**

The continuation adds yielding/coercible ES5 `indexOf`, `lastIndexOf`, `forEach`,
`map`, `filter`, `every` and `some`; non-strict identifier deletion with eval-binding
configurability; UTF-16 JSON parsing/stringification with reviver/replacer and
`toJSON` callbacks; generic Date `toJSON`; and intrinsic object brands. JSON
scratch capacity is charged before growth. The complete JSON chapter passes
**103/103** on iPhone. The global profile is unchanged: 10 million units, two
seconds active CPU and 16 MiB accounted heap. Remaining gaps include `with`,
numeric radix conversion, strict function semantics and property-key coercion.

Portable verification passes **535 Rust tests / 559 Node tests**, formatting,
Clippy with warnings denied, the WASM probe build and native standalone diagnostic
probe. All five Apple builds pass: CLI macOS plus Xcode macOS/iOS Debug and Release,
serially with one compiler job. Existing Xcode project/scheme edits remain intact.
Release logical bundle bytes are **18,881,575 CLI / 21,571,590 Xcode Mac /
21,422,685 iPhone**, all below 64 MiB, including the 8,444,640-byte source package.
No simulator was started. Browser runtime, Apple builds, physical input and
worldwide distribution remain separate gates.

The macOS native full-suite attempt hit its 1,200-second outer self-test
deadline and stopped at **11,321 / 11,552** cases: 10,448 pass, 609 fail,
200 unsupported and 64 resource outcomes, with 231 pending. It is an incomplete,
cancelled run, not a full-suite result. iPhone Debug and Release each separately
pass **113 ordinary fixture checks and 15 live HTML5test checks**; the live score
is **14/588**. Mac native regressions and updated startup/idle measurements for
this checkpoint remain pending. Evidence so far is in
`artifacts/test262-es5/batch3`, especially `ios-release-test262`,
`ios-release-analysis.{json,md}`, `portable-checks.json`, `apple-builds.json`
and `bundle-sizes.json`. The iPhone reports 280.739 seconds active test work and
4,959,813 bytes peak accounted VM heap. Manual fixture touches are not established
by the automated native-control checks.

## iPhone keyboard dismissal

Tapping noninteractive document space now ends editing, including the address
field. The page recognizer leaves text-input taps/selection to the input's own
recognizers. Button/link activation and native Back/Reload/Settings actions
dismiss editing; pending marked text commits through the existing input path.
The target is resolved before dismissal can change document geometry.

Serial Xcode iOS **Debug and Release builds pass**, and the paired physical
iPhone passes **113 fixture checks in each configuration**. Five new checks
cover retained input focus, blank-space dismissal with composition commit,
address dismissal, button dispatch and link navigation. These are native-dispatched
checks; the user separately confirmed that real outside taps hide the keyboard
and inside taps still work. The Release build was restored and opened to the
form fixture. No simulator was started. Evidence is in
`artifacts/ios-keyboard-dismissal/{builds.json,checks.json,debug,release}`.

This Swift-only checkpoint preserves the existing Xcode signing/scheme changes.
The tested apps also contain the pending seven-method ES5 Array continuation
changes (15 targeted Rust tests pass); their exact diff and base are retained in
`artifacts/ios-keyboard-dismissal/runtime-under-test.{patch,json}`. The broader
ES5 changes and their portable/corpus verification remain a separate checkpoint.
The keyboard source patch and clean-index reproduction proof are preserved in
`artifacts/ios-keyboard-dismissal/{source.patch,source-reproduction.json}`.

## ES5 Test262 second checkpoint: 10,144 / 11,552

The final full Release run of the same pinned, unchanged ES5/ES5.1 corpus records
**10,144 pass / 1,124 fail / 233 unsupported / 51 resource failures**: **87.81% raw
passes**, a net gain of 641 over the first checkpoint. There are no missing cases,
parent timeouts, crashes, harness failures or internal/verification failures.
The separate Node reference pairs 10,092 passes with Mantle; 860 ordinary Mantle
failures, 227 unsupported cases and 33 resource failures pass Node. Raw counts
retain all 11,552 selected variants. **ES5 parity remains incomplete.**

This batch adds observable descriptor conversion for `Object.defineProperty`,
`Object.defineProperties` and `Object.create`: getter/key-coercion order, immediate
accessor validation, inherited fields, and conversion of all descriptors before
applying any of them. Canonical records have null prototypes. Guest callbacks run
through verified VM continuations, including exceptions and yields. The restricted
`ThrowTypeError` function now has stable per-realm identity and remains GC-rooted.

`reduce`, `reduceRight` and stable `sort` now support guest callbacks/coercions,
sparse and inherited indices, length snapshots, and generic receivers. Sorting
uses private traced scratch buffers and bounded merge comparisons, with strict
writeback/deletion. Ordinary property lookup/writeback still scans vectors, so
total large-array sorting work can remain quadratic; comparison-count tests do
not establish overall asymptotic performance. Boxed strings expose immutable
UTF-16 character descriptors and length without allocating a heap property per
character. Reflection, enumeration, inheritance, assignment and deletion share
those descriptors. `new String(object)` uses yielding string-hint conversion.

All source checks pass: **489 Rust workspace tests and 425 Node tests**, formatting,
Clippy with warnings denied, the WASM probe build and native diagnostic probe.
The Node total includes 54 array-method and eight String-exotic differential cases.
New regressions cover callback order, nested sorting, poisoned prototypes, sparse
arrays, lone surrogates, GC roots and uncatchable resource termination. Authored
Rustscript and the global JS profile remain unchanged: 10 million units, two
seconds of active CPU and 16 MiB accounted heap; no URL-specific allowances.

Compared with the first checkpoint, 643 prior nonpasses now pass, while two
prior passes terminate at the active-time ceiling: `S15.1.3.3_A2.5_T1`
(`encodeURI`) and `S15.1.3.4_A2.5_T1` (`encodeURIComponent`). No semantic
pass-to-failure regression was identified. The first full run of this batch
had 10,143 passes and 52 resource failures.
Removing a redundant object lookup brought normal property access back to one
heap lookup. Unicode URI stress loops remain close to the two-second ceiling:
paired unchanged-profile retries include both passes and resource termination in
the previous and current binaries. Preserve these as resource blockers, not
semantic passes or evidence that timing is deterministic. The final raw report
and saved driver are in `artifacts/test262-es5/batch2`; the preceding report/binary
remain in `batch2/pre-lookup`, with separate retry evidence and paired reports.

The next general gaps are yielding getters/coercion in remaining native builtins,
`with` environments and identifier deletion, and bounded UTF-16 JSON parsing and
stringification with observable callbacks. Several remaining Date/Number/String
behaviors and historical-versus-modern edition differences also remain visible.
All five Apple build gates pass: command-line macOS plus Xcode macOS/iOS
Debug and Release, serially with one compiler job and the existing caches.
The three unrelated Xcode project/scheme edits remain intact. The macOS CLI
Release app passes **195 fixture checks**; Xcode Debug and Release each pass
**15 live HTML5test checks**. The physical iPhone passes **108 fixture + 15 live checklist checks in each
configuration**. The verified Release app was restored and launched afterward.
No simulator was started. The full Test262 corpus ran on the Mac; these phone
results are app regressions, not a second full language-corpus run.

The live checklist remains **12/588**. Maximum JS job CPU is **1,632,286 µs
Debug / 308,353 µs Release on Mac** and **1,441,883 µs Debug / 250,024 µs Release
on iPhone**. The maximum job charges 8,822,160 units; peak accounted heap is
8,608,963 bytes on Mac, within the unchanged profile. Release bundle logical
bytes are **9,687,770 CLI / 12,176,425 Xcode Mac / 12,026,672 iPhone**, all below
64 MiB. Browser-runtime, Apple build, physical-device and worldwide-distribution
gates remain distinct; manual input parity and shipping eligibility are not
inferred from these automated results.

Fresh 2× offscreen measurements record median first GPU submission **226.76 ms**
(previous checkpoint 239.25 ms), range **215.65–1,331.44 ms**, retaining the first
launch outlier. Blank/counter settled footprints are **35.03 / 41.00 MiB**
(previously 35.09 / 40.66 MiB). Blank idle CPU is **0.060%** of one core. The
counter's first 30-second sample is **0.539%**, missing the **0.5%** target;
**seven of eight targets pass in that original report**. One separate controlled
counter repeat records **0.096%**. Neither run advances VM frames or GPU
submissions, and both report a valid quiescent sample. The first miss remains
in the evidence rather than being replaced by the repeat. These are offscreen
GPU submissions, not display-presentation timing or iPhone power measurements.
Evidence is `artifacts/test262-es5/batch2/{apple-builds.json,app-results.json,
bundle-sizes.json,measure/summary.json}`, with captures and per-platform reports.
The reproducible patch and clean-index reapplication proof are
`artifacts/test262-es5/batch2/source.patch` and `source-reproduction.json`.

## ES5 Test262 checkpoint: 9,503 / 11,552

The JavaScript-to-Rustscript lane now has a reproducible Test262 runner, pinned to
the upstream `es5-tests` revision `7da91bceb9ce7613f87db47ddd1292a2dda58b42`.
Its primary denominator is **11,552 ES5/ES5.1 variants**, following the original
runner's strictness selection and exact combined harness/test Script. The
unmodified corpus stays in ignored `vendor/`; its license, hashes, metadata
policy and commands are in [tools/test262/README.md](../tools/test262/README.md).
Tests run in fresh bounded Rustscript realms. Node is only an independent
reference run, never the page runtime or an adapter.

The original full run recorded **278 syntax-negative passes, 11,272 harness
blockers and 2 parent-process timeouts**. Missing Date accessors stopped the
upstream harness before most bodies ran. Both timeouts reproduced separately
as the same harness failure in under 23 ms; the original report is unchanged.
After adding calendar accessors, the first full harness-unblocked run recorded
**8,787 pass / 2,476 fail / 233 unsupported / 56 resource failures**: **76.06% raw
passes**, not an ES5 conformance claim. All 11,552 cases remain in the denominator.

The separate Node 18.16.1 run recorded **11,212 pass / 333 fail / 2 resource /
5 timeouts**. Modern grammar, property attributes, global-context behavior and
array length conversion differ from historical ES5 expectations. These results
are paired with Mantle's outcomes, without automatically excluding tests or
treating every Node difference as an edition exemption. The first paired run has
8,744 passes in both engines and 2,203 Mantle failures where Node passes.

The verified first batch reaches **9,503 pass / 1,762 fail / 233 unsupported /
53 resource / 1 timeout**, or **82.26% raw passes**, improving 716 cases. The
timeout passed in a separate retry under the unchanged deadline; the full-run
count is not rewritten. The new run pairs 9,460 passes with Node and retains
1,489 Mantle failures where Node passes. ES5 parity is **not complete**.

Implemented and tested: real array `length` descriptors, nonwritable growth
rules, sparse truncation rollback and protected mutator writes; intrinsic
arities/attributes/constants and constructor restrictions; actual Script grammar;
strict eval's inherited parsing context and isolated declarations; Date calendar
getters/setters and a checked inverse for ancient dates rejected by macOS
`mktime`. Modern configurable function metadata is retained and historical
expectation differences stay visible. Guest callbacks/coercions in several native builtins,
`with`, identifier deletion, JSON and parts of Date/Array/Number remain gaps.
No compiler or VM resource allowance was increased. This language suite does
not establish new browser API support, Apple build success, physical-device
behavior, or worldwide distribution eligibility; those gates remain separate.
Raw evidence is in `artifacts/test262-es5/{baseline,date-accessors,node,batch1}`
with paired reports and saved Mantle driver hashes. Portable gates pass:
**459 Rust tests, 363 Node tests, five driver tests**, formatting, Clippy, the
WASM probe build and native diagnostic probe. All four Xcode macOS/iOS
Debug/Release builds and the command-line macOS build pass, preserving the three
pre-existing user project/scheme edits. macOS passes **195 fixture checks** and
**15 live HTML5test checks in each configuration**. The paired physical iPhone
passes **108 fixture + 15 live checklist checks in each configuration**, with no
simulator used; the verified Release app is restored afterward. These are app
checks, while the full Test262 corpus runs on the development Mac.

The real checklist remains **12/588**. Its maximum JS job takes **1,612,704 µs
Debug / 317,115 µs Release on Mac**, and **1,455,320 µs Debug / 253,949 µs Release
on iPhone**, within the unchanged two-second limit. The Mac maximum job charges
8,822,160 units, below ten million. Release bundle logical bytes are **9,636,986
CLI / 12,125,593 Xcode Mac / 11,975,840 iPhone**, all below 64 MiB. Manual touch,
text-input parity, browser-wide compatibility and worldwide distribution gates
are not inferred from these automated checks.

Fresh 2× offscreen measurements pass all eight existing targets: median first
GPU submission **239.25 ms** versus the previous **233.59 ms**; range
**216.65–1,401.35 ms**, retaining the first-launch outlier. Blank/counter settled
physical footprints are **35.09 / 40.66 MiB** versus **34.97 / 40.33 MiB**;
30-second idle CPU is **0.083% / 0.063%** of one core. Neither VM frames nor GPU
submissions advance at idle. The measurement does not assert presentation timing
or iPhone power behavior. Evidence is `artifacts/test262-es5/measure/summary.json`.
The reproducible source patch and clean-index reapplication proof are
`artifacts/test262-es5/source.patch` and `source-reproduction.json`; native
outputs, the corpus checkout, device evidence and unrelated Xcode edits are
excluded.

## Current checkpoint: weight-stress profiling, checklist layout and iPhone scrolling

The main live HTML5test page completes at **12/588** on macOS and the physical
iPhone, with all eight categories, row expansion, the missing-feature filter,
scrolling, reload and navigation. Unsupported features retain the website's own
failed results. This is a prototype checklist result, not standards conformance.
No URL-specific branch or resource-limit increase was introduced.

The reported macOS **Debug** timeout was reproduced at `base.js:773:18`.
Sampling attributed about 64% of JavaScript time to garbage collection. Caching
immutable bytecode's exact owned-byte total and replacing temporary mark-set
membership with heap-local mark bits removes repeated tracing bookkeeping.
Mark storage is explicitly charged on allocation and after collection; roots,
collection policy and quotas remain intact. The first hash-set attempt still
exceeded two seconds and was replaced, rather than reported as a fix. Final
Debug passes **15/15** live checklist checks with a maximum job of **1,689,544 µs**
and **8,539,503 units**, within the unchanged 2-second/10-million-unit limits.
Release maxima are **318,562 µs on Mac / 249,845 µs on iPhone**. Accounted peak
heap is about **8.33 MB**, including roughly **62 KB** of retained mark metadata,
under the existing 16 MiB profile. New statistics expose GC CPU, visited entries
and mark bytes separately. Evidence includes
`artifacts/checklist-fixes-macos-debug-marked-html5test` and
`artifacts/checklist-final-macos-html5test`.

Block/conditional function declarations now implement block-entry lexical
initialization and the supported sloppy-script Annex B outer-binding behavior.
Strict scripts/modules retain lexical scope, with eligibility, hoisting, abrupt
exit, eval and collection regressions. **48 new Node cases** cover semantics and
early errors. The unchanged live `reporting.js` compiles through the bounded
untrusted frontend into **73 functions / 7,005 instructions**; its SHA-256 is
`0eaf695ea5ab0cc62dbe816ed55197469f3c4b0af058e73357338caa6cdd4ff7`.
**The comparison page remains blocked by `CSS cascade complexity limit exceeded`**
after generating content. Its original declaration error is resolved. The
diagnostic harness now distinguishes an unfinished document from failure to
submit any GPU frame, and preserves the status and activity state at timeout.
Evidence: `artifacts/block-functions-audit`,
`artifacts/checklist-final-reporting-profile.json`, and
`artifacts/checklist-final-macos-compare/readiness-timeout.json`. Compare services
remain outside the main checklist acceptance milestone; no CSS quota was raised.

CSS now supports atomic `inline-block` wrapping, shrink-to-fit widths, boundary
whitespace, alignment and independent inner layout, plus Taffy's float/clear
algorithm. The logo and navigation are horizontal in inspected GPU captures.
Flex children retain blockified dimensions/margins; hit-test IDs and geometry
remain document-owned. Twelve engine regressions and a new `inline-layout`
fixture cover these paths. Full inline fragmentation, accurate font baselines
and line-by-line text exclusion around floats remain explicitly diagnosed gaps.
Older typography/calculation fixtures now specify their intended block links,
labels and inputs instead of relying on the previous all-block fallback.

The iPhone's Metal surface is a fixed viewport sibling beneath the transparent
native scroller, eliminating the old drawable's scroll/counter-scroll jump.
A common-mode display link coalesces offsets and stays alive throughout dragging
and deceleration; clean ticks do no GPU or VM work. Final callbacks drain the
last offset and stop it. Device tests verify fixed geometry, inset handling,
coalescing, link reuse at sparse offsets, and idle shutdown. The user separately
confirmed both the original jitter and subsequent momentum stutter are resolved.
The page text responder also uses a nonpainting layer; forced display and the
actual page hierarchy allocate no native text painter/backing content.

The physical device reports **120 Hz maximum**, and the shipped plist enables
high-refresh display links. The FPS overlay counts successful page GPU
submissions in a rolling second; isolated tests return 60, 90, 120 and 240 for
those rates. It is not a measurement of physical presentation. The user's Safari
TestUFO screenshot independently reports 120 FPS / 120 Hz. Mantle's original
60 FPS reading was accurate: sampled Rust submissions and meter notifications
match exactly, with zero page VM frames during the animation.

The bottleneck was narrowed to Metal drawable availability. A controlled
physical Release comparison on the same “Weight moves. Layout rests.” viewport
records **60.00 submissions/s / 60.01 callbacks/s with two drawables**, versus
**99.97 submissions/s / 119.97 callbacks/s with three**. Mean `nextDrawable()`
wall time falls from **9.91 ms to 0.61 ms**, and whole-render wall time from
**15.57 ms to 3.32 ms**. All **106 A/B checks pass**, including exact submission
accounting, drawable acquisitions, stable viewport/count, no VM advancement and
restoration of the original setting. Low Power Mode is off and thermal state
nominal for both samples. The user also observed the counter rise to about 100.
Evidence: `artifacts/ios-drawable-ab-release/self-test.json`.

The renderer now requests **surface frame latency 2 on iOS**, which the pinned
Metal backend maps to **three reusable drawables**; desktop remains at latency 1.
The production three-drawable configuration passes **102 Debug physical checks**,
including reported frame latency 2 and an actual count of 3 before/after sampling.
That Debug run measures 107.89 callbacks/s and 95.21 submissions/s. The Release
production run was awaiting its report when the user made the iPhone unavailable;
it was stopped, and its physical result is pending. The controlled Release A/B
results above remain separate evidence. During that comparison the effect clock
was still 100 Hz, explaining 63 unchanged skips across 378 three-drawable
callbacks and the roughly 100 FPS counter; there is no artificial counter cap.
This measured viewport adds an estimated **11,842,200 bytes (11.29 MiB)** of
BGRA8 drawable pixel storage versus two, excluding alignment/metadata. This is
system-managed presentation memory, separately reported from renderer-owned
textures/buffers and installed application bytes. Exact presentation latency,
physical displayed-frame pacing and sustained power/footprint remain unmeasured;
three drawables permit more overlap and can increase queued-frame latency.
The optional `--drawable-ab` runner reproduces the comparison and rejects stale
ordinary reports; default diagnostics sample the production configuration.

At the user's subsequent request, the random weight fixture and Apple animation
clock now target **240 states per second (1/240 s, about 4.17 ms)**. Eleven seeded
weight stops still interpolate across unchanged reference geometry. Each actual
paint samples the current state; missed states are skipped without a backlog,
extra page-VM jobs or a change to resource limits. The iPhone remains paced by
its display link; 240 logical states/s does not promise 240 presented frames/s.
GPU boundary captures, bounded replay and engine tests pass at the new interval.
The Mac's 120-state fixture replay measures preparation/submission median
**2.29 ms**, p95 **5.41 ms**, maximum **5.51 ms**; this deterministic replay does
not establish 240 FPS presentation. GPU captures at 1×/2× preserve geometry,
change at tick boundaries and respect cache limits.
The iPhone subsequently became available. A warmed Release baseline records
**119.98 successful GPU submissions/s** on the actual randomized paragraph,
and the user independently reports 120 FPS. Calculation plus its JSON/native
bridge costs only **0.085 ms/frame**; outline eviction costs **1.797 ms** of a
**3.818 ms** preparation/submission call. A separate reproducible engine example,
`weight_sampling`, evaluates the unchanged fixture at 25 fixed sample points:
three Release runs average **0.092–0.096 ms/frame**, with identical result checksum
`511e670fc4310209`. These measurements do not support rewriting the VM to fix
this workload. The user's earlier roughly 50 FPS configuration was not captured
and its cause is not established.

Outline eviction now updates a bounded doubly linked dictionary rather than
filtering/scanning the entire cache for every miss. Hits move existing entries;
current-frame entries stay pinned. Link payload is bounded by the same 4,096
entries, at most **320 KiB on arm64**, and reported separately. Rust maintains
an exact owned-outline byte total across replacement, failed uploads, removal
and reconstruction instead of scanning retained resources on every upload.
The 4 MiB geometry limit, exact weights, curve tolerance, calculation semantics
and all execution limits remain unchanged. Tests cover recency, pinned exhaustion,
repeated access without metadata growth, reset, accounting failures and recovery.

The first optimized physical Release run passes **107/107 checks**, still at
**119.96 submissions/s**, with eviction reduced to **0.103 ms/frame** and total
preparation/submission **3.446 ms**. Final runs with the corrected diagnostic
setup pass **108/108 in both Debug and Release**. Random-stress submissions are
**119.98/s in Debug and 119.63/s in Release**; final Release eviction is
**0.106 ms/frame** and total render wall time **4.352 ms**, including **0.798 ms**
waiting for a drawable. Retain both windows rather than treating the shorter
one as a universal whole-frame speedup. The warmup observes at least 120 real
submissions before a three-second sample. Thermal states differed between
windows (fair before, nominal after); other stages vary, so this is not a
controlled power or sustained-presentation benchmark. Debug also reaches
**119.98 submissions/s**, at **6.398 ms/frame**, but its first completed run
failed six scroll assertions; the final Debug run is **6.420 ms/frame** with
all assertions passing after the setup correction described below. All animation samples leave the
page-frame count unchanged; programmable CSS still runs its own typed VM.

On Mac, the identical real-CSS 3× replay uses 120 warmup and 240 measured frames.
Median preparation/submission falls **4.414→2.708 ms**, p95 **5.044→3.885 ms**;
eviction mean falls **2.090→0.115 ms**. The candidate has a **22.262 ms** outlier,
retained in its report. Five deterministic before/after GPU PNGs, covering
1×/2×/3× and tick boundaries, are byte-identical. These are offscreen timings,
not an assertion of displayed FPS. New stage counters separate calculation,
visibility, font/path creation, flattening, preflight, eviction and upload.
Evidence: `artifacts/weight-baseline-{ios,mac}`, `artifacts/weight-vm-before.json`,
`artifacts/weight-cache-ios-release-final`, `artifacts/weight-cache-mac-fixtures`
and `artifacts/weight-cache-pixel-comparison.json`.

The first Debug launch hit a CoreDevice connection error. Its retry completed
all 107 checks, with six scroll assertions failing despite correct recorded
viewport/submission/link movement. All share a no-native-frame-call assertion,
but the old diagnostics cannot isolate the failing condition. Inspection found
that test readiness ignored queued pumps and a render returning pending layout.
The harness now requires successful rendering with no queued pump, and a bounded
60 ms stable setup window for the static scroll fixture before taking the
unchanging frame baseline. Each scroll assertion reports all scheduling state;
production scrolling is unchanged. The revised harness adds one setup check.
Intervening attempts lost the CoreDevice connection (`Failed to allocate RSD
device`) or could not launch while the phone was locked. After the user
reconnected and unlocked it, **both configurations pass all 108 checks**, with
no native frame changes inside any scroll assertion. The original failure's
exact conjunct cannot be reconstructed, so it remains preserved as an initial
failure, not retrospectively declared a pass. Final reports and captures are
`artifacts/weight-cache-ios-{debug,release}-unlocked`; original failures remain
in `artifacts/weight-cache-ios-debug*`. The final Release build is installed.

The earlier component work is included: ordinary classes/inheritance/super,
Object entries/values/assign, UTF-16 padding/replacement helpers, and live
JavaScript-created inline stylesheets. The `components` fixture builds cards
from an initially empty body, and its button adds/restyles content. Eight audited
constant parser getters avoid redundant guards while retaining all numeric
quotas and 470 guarded entry points. **openDAW still does not run**: its unchanged
bundle now parses, then rejects unsupported rest-parameter functions at bytes
54,746..55,158 before executing instructions. Imports, async/Promises, collections,
fetch and other browser APIs remain further work. See
[JAVASCRIPT.md](JAVASCRIPT.md) and
[JAVASCRIPT_GENERATED_CONTENT.md](JAVASCRIPT_GENERATED_CONTENT.md).

Final portable verification passes **430 Rust tests**, formatting, warnings-denied
workspace Clippy, **313 Node tests**, WASM build/target Clippy and the native
diagnostic probe. Command-line and serial Xcode macOS/iOS **Debug and Release**
builds pass. Mac passes **195 fixture checks** and **15 live checklist checks**;
the current physical Debug/Release fixture runs each pass **108 checks**.
No simulator was started. Reports use `artifacts/weight-cache-*`; baseline
profiling uses `artifacts/weight-baseline-*`. Earlier live iPhone HTML5test passes
**15 Release checks**; that browser-runtime result remains separate from the
renderer performance work. Physical IME/VoiceOver, precise displayed-frame
pacing, page-WASM/WALA and worldwide iOS distribution remain separate gates.
The three pre-existing user Xcode edits are preserved.

Pinned and live Release headless corpus runners also complete at **12/588**,
with successful dependencies and eight categories. Maximum jobs are
**299,265 / 311,497 µs**, respectively, and peak accounted heap is **8,332,230
bytes**. Reports, scenes and dependency hashes remain in
`artifacts/js-html5test/{pinned,live}`; these runners do not establish GPU output.

Full uncompressed bundles are **9,602,106 bytes (9.16 MiB)** for CLI Mac,
**12,086,985 bytes (11.53 MiB)** for Xcode Mac Release and **11,920,816 bytes
(11.37 MiB)** for final iPhone Release, all below **64 MiB**. The fresh
2× offscreen run passes all eight existing targets. Median launch-to-first-
submission is **233.59 ms**, versus 215.92 ms at the preceding checkpoint;
range **218.95–1,019.09 ms**, including the retained first-launch outlier.
Settled blank/counter footprints are **34.97 / 40.33 MiB**, with 30-second idle
CPU **0.071% / 0.066%** of one core. VM frames stay **1→1 / 3→3**, GPU submissions
**2→2 / 3→3**. GPU resource bytes remain separately reported. Evidence:
`artifacts/weight-cache-package-sizes.json` and
`artifacts/weight-cache-offscreen-measurements/summary.json`. These offscreen Mac
measurements do not establish sustained iPhone power, footprint or presentation.

The earlier cumulative source patch and clean-index reapplication proof remain at
`artifacts/javascript-foundation-source.patch` and
`artifacts/javascript-foundation-reproduction.json`, excluding the three user
Xcode edits. Native builds, captures, device identifiers and engine checkouts
remain outside Git. This optimization's incremental source patch and clean-index
reapplication proof are `artifacts/weight-cache-source.patch` and
`artifacts/weight-cache-reproduction.json`, based on `7a5d3f5` and excluding user
Xcode edits. The broader JavaScript-generated website work is ongoing.

## JavaScript-generated content: first module checkpoint (earlier)

An initially empty document now becomes readable content through an external
JavaScript module compiled into the existing Rustscript VM. The new
`generated-content` fixture creates a heading, three cards and a button; activating
the native nonpainting button runs its retained module closure and adds a fourth
card. Inspected 1× and 2× GPU readbacks show the generated page and updated count.
No website-specific runtime or layout branches were added.

The frontend now supports `let`/`const`, temporal dead zones, block and loop
scopes, per-iteration closures, and arrows with lexical `this`/`arguments`.
Dependency-free inline/external modules use strict, isolated environments, run
after parser-blocking classics and before DOMContentLoaded, and evaluate each
external URL once per document. Apple HTTP loaders enforce JavaScript module
MIME types and same-origin URLs/redirects; `nomodule` fallbacks remain inert.
Imports, exports, import maps, async module graphs and top-level await are explicit
blockers. Full function reflection and DOM conformance are not claimed.

General document additions include bounded `querySelector`/`querySelectorAll`,
`matches`/`closest`, static node lists, live `classList`, element traversal and
variadic insertion/replacement. Bulk insertion scans each old parent once and
splices once; class-token arguments and selector work remain bounded. Failed
global declaration preflight leaves no partial bindings; unsupported
`using`/`await using` declarations fail explicitly. A valid script response that
cannot fit source/native quotas now terminates the realm, preserves statistics
and reveals static HTML. Stale/unknown/duplicate responses cannot destroy the
current realm. VM and compiler limits were not raised.

Portable verification passes **375 Rust tests**, formatting, warnings-denied
workspace Clippy, **163 Node tests**, WASM build/target Clippy and the native
diagnostic probe. The command-line app and Xcode macOS/iOS **Debug and Release
builds pass**, serially with one compiler job and existing caches. Evidence:
`artifacts/generated-verification.json` and its logs. All three pre-existing
user Xcode project/scheme edits are unchanged.

macOS passes **179 fixture checks** and **15 live HTML5test checks** through
offscreen Metal. The unchanged live scripts finish at **11/588** with required
dependencies, all eight categories, row expansion, filtering, reload/navigation
and GPU captures. The upstream module probe tests isolated variables, not
import/export graphs. Its unchanged 106-byte `assets/modules.js` is now included
in the hashed corpus at the same pinned upstream revision. Evidence:
`artifacts/generated-runtime-verification.json` and
`artifacts/generated-macos-{fixtures,html5test,opendaw}`.

The pinned and live Release corpus runners also finish at **11/588**, with eight
categories, successful required dependencies and no remaining callbacks/timers.
The headless runner now delivers module resources through the same native script
response bridge and counts module-fetch failures as dependency failures. Both
runs peak at **8,539,505 units/job** and **8,265,364 bytes** of accounted VM heap;
maximum job CPU is **374.29 ms pinned / 350.48 ms live**. Reports and dependency
hashes are in `artifacts/js-html5test/{pinned,live}`; the earlier 7-point reports
are preserved in `artifacts/before-generated-html5test`. The final portable suite
passes again after this corpus/runner update. Existing synchronous-operation,
compiler-time and heap-accounting limitations remain as described below.

**openDAW remains blocked.** The unchanged live landing bundle now reaches the
bounded module frontend and reports **JavaScript parser work limit exceeded**
before any instructions execute. The page remains empty; process exit zero only
means the diagnostic/capture harness completed. Classes, async/Promise support,
collections, DOM prototype reflection, fetch, adopted stylesheets and transition
events also remain dependencies. The audited source hashes and staged work are
in [JAVASCRIPT_GENERATED_CONTENT.md](JAVASCRIPT_GENERATED_CONTENT.md). The next
step is measuring parser work before optimizing its guards; no quota was raised
to admit this bundle.

The new iOS module/DOM fixture checks compile but **physical iPhone execution
remains pending while the user is AFK**. No simulator was started. Offscreen Mac
checks establish GPU readback and programmatic actions, not visible presentation
or physical gestures. Browser-runtime, page-WASM/WALA and worldwide-distribution
gates remain separate.

Full uncompressed bundles are **9,274,233 bytes (8.84 MiB)** for the CLI Mac app,
**11,740,488 bytes (11.20 MiB)** for Xcode Mac Release and **11,510,619 bytes
(10.98 MiB)** for iPhone Release, all below **64 MiB**. The fresh 2× offscreen
baseline passes all eight existing targets: ten-process median launch to first
GPU submission is **198.61 ms** (range **192.21–272.24 ms**), versus the prior
205.02 ms median. Settled blank/counter footprints are **35.08/40.72 MiB**;
30-second idle CPU is **0.046%/0.042%** of one core. VM frames stay **1→1 / 3→3**,
and GPU submissions **2→2 / 3→3**. GPU allocations are recorded separately.
Evidence: `artifacts/generated-package-sizes.json` and
`artifacts/generated-macos-offscreen-measurements/summary.json`. Visible-window
performance and physical-device measurements remain pending.

The cumulative reproducible source patch and clean-index reapplication proof
are refreshed at `artifacts/javascript-foundation-source.patch` and
`artifacts/javascript-foundation-reproduction.json`. They exclude the three
unchanged user Xcode edits. Native artifacts, recordings and identifiers remain
outside Git. The generated fixture is a completed checkpoint; running the full
openDAW landing page remains ongoing work.

## Script blockers and cosmetic diagnostics (earlier milestone)

The macOS and iOS status bars now prioritize GPU failures, failed runtime jobs,
unsupported module/import-map blockers, then ordinary diagnostics. The engine
retains a separate bounded `script_blocker` alongside its ordinary warning list,
so later stylesheet warnings and the 100-warning cap cannot hide the missing
module runtime. Navigation clears the blocker; cached GPU redraws preserve it
without advancing the VM. Existing static content and supported scripts continue.

Script resource discovery and execution now share one type classifier. JSON-LD,
JSON and other non-JavaScript data blocks remain inert without downloads or
failed-script warnings. Classic JavaScript MIME aliases use the existing bounded
frontend. Unsupported speculation rules remain an ordinary prefetch warning.
Empty module/import-map/speculation placeholders produce no blocker or warning.
The full diagnostics remain available; vendor scrollbar selectors are still
ignored without invalidating the rest of the stylesheet.

This fixes the misleading openDAW status message, not its blank page. The audited
landing page has an empty body and depends on an ES module to create its content.
Module execution, additional document APIs and fetch remain future work; there
is no openDAW-specific runtime or layout branch.

Verification passes **328 Rust tests**, formatting, warnings-denied workspace
Clippy, **121 Node tests**, the WASM build/target Clippy and native diagnostic
probe. Seven engine regressions and three native tests cover script classification,
warning saturation, static content, runtime errors and navigation. The CLI macOS
build and Xcode macOS/iOS **Debug and Release builds pass**, serially with one
compiler job. Evidence: `artifacts/diagnostics-verification.json` and its logs.

macOS passes **172 fixture checks** and **15 live HTML5test checks** through
offscreen Metal; HTML5test remains **7/588**. GPU readback confirms static fixture
content remains visible. The fixture checks status priority, cached redraw and
navigation reset. The live openDAW retry reports **"JavaScript modules are not
supported; module scripts were not executed"**, with the scrollbar warning
retained in diagnostics and the module-generated body still absent. Evidence:
`artifacts/diagnostics-runtime-verification.json` and
`artifacts/diagnostics-macos-{fixtures,html5test,opendaw}`.

The five new iOS fixture checks compile but **physical iPhone execution remains
pending while the user is AFK**. No simulator was started. This run does not
establish visible macOS presentation or physical input; the previous locked-session
blocker remains separate. Current bundles are **9,118,648 bytes (8.70 MiB)** for
macOS and **11,315,986 bytes (10.79 MiB)** for iPhone Release, both below **64 MiB**.
The prior startup/idle baseline is retained; it was not remeasured for this
diagnostic-only change. The cumulative source patch and clean-index reapplication
proof are refreshed at `artifacts/javascript-foundation-source.patch` and
`artifacts/javascript-foundation-reproduction.json`, excluding the existing user
Xcode edits. Browser-runtime and worldwide-distribution gates remain separate.

## Modern text-like inputs

Implemented `search`, `tel`, `url` and `email` alongside text and checkboxes.
The document owns sanitized current values separately from default-value
attributes, including clean/dirty value state and type changes. Email/URL
type mismatch, required values, multiple email lists and custom validation
messages are available through live JavaScript validity wrappers. Telephone
values have no imposed universal format. Read-only and disabled states are
enforced by the native responders and Rust event boundary; disabled fieldsets
honor their first-legend exception. Placeholders are painted through wgpu.

Input values are capped at 8,192 UTF-8 bytes; custom validity messages at 4,096.
Both count toward retained document memory. Existing VM/resource limits remain
unchanged. Password/date/number/range/color/file controls, form submission,
pattern/length constraints, JavaScript selection APIs and synchronous invalid
event dispatch remain unsupported. `checkValidity` and `reportValidity` remain
absent; unsupported pattern/length validation fails explicitly. This is partial
constraint validation, not a complete HTML forms implementation. Behavior follows
the [HTML input states](https://html.spec.whatwg.org/multipage/input.html).

The unchanged pinned and live HTML5test scripts now both complete at **7/588**,
with all eight categories and required dependencies loaded. The previous **0/588**
did not mean text/checkbox detection failed: upstream assigns no points to those
baseline element checks. Captured previous reports are preserved in
`artifacts/before-inputs-html5test`; current reports remain in
`artifacts/js-html5test/{pinned,live}/report.json`. Actual email/URL validation
checks also pass, although upstream assigns no additional points to them.

Portable verification passes **318 Rust tests**, formatting, warnings-denied
workspace Clippy, **121 Node tests**, the WASM build/target Clippy and native
diagnostic probe. Twelve engine regressions and six native JavaScript tests cover
the input model and unchanged upstream checks; an additional native event test
covers editability and sanitized Rustscript event values.
Evidence: `artifacts/inputs-portable.log` and `artifacts/inputs-verification.json`.

The final CLI macOS build and Xcode macOS/iOS **Debug and Release builds pass**,
serially with one compiler job and existing caches. The final signed iOS builds
include the reviewed hardware-key action and accessibility clipping corrections.
Evidence: `artifacts/inputs-apple-builds.json` and
`artifacts/inputs-ios-final-builds.json`.

macOS passes **168 fixture checks** and **15 live checklist checks** through
offscreen Metal, including real translated input callbacks, validity changes,
read-only/disabled state, sanitized undo after a type change, and 1×/2× GPU
captures. The new input fixture and score capture were inspected. Visible
presentation was attempted but no surface frame arrived; its explicit failure
is retained in `artifacts/inputs-macos-visible-fixtures/self-test.json`.
Offscreen evidence is in `artifacts/inputs-macos-offscreen-{fixtures,html5test}`;
it does not establish visible presentation or physical input gestures.

New iPhone nonpainting `UITextInput` responders provide type-specific keyboard
traits and GPU text/selection/marked text/caret, composition, clipboard, undo and
horizontal scrolling. **27 responder checks and nine fixture checks are added
but have not run on the phone.** Physical iPhone verification is **pending**:
the user is AFK and explicitly said iOS cannot be tested now. No simulator was
started. Real software keyboard, IME, VoiceOver and touch behavior remain to be
verified; selection handles/loupe and traversal across all page controls remain
limitations. A signed build alone does not validate mobile input.

At this input milestone, bundles were **9,099,224 bytes (8.68 MiB)** on macOS and **11,309,686 bytes
(10.79 MiB)** for iPhone Release, both below the **64 MiB target**. The updated
unchanged-checklist run peaks at 8,538,519 units/job and 8,134,871 bytes accounted
VM heap; maximum job active CPU is 380.53 ms pinned / 396.74 ms live in Release.
The existing synchronous-operation/yield and accounting limitations remain; no
runtime limits were raised for these inputs.

The fresh 2× offscreen baseline passes all eight existing targets: median
launch-to-submission **205.02 ms** across ten processes (range 200.02–1,161.60 ms),
versus 228.45 ms in the preceding offscreen run. After settled 30-second idle
samples, blank/counter footprint is **34.94/40.20 MiB**, and CPU is
**0.047%/0.071%** of one core. VM frames remain 1→1 / 3→3 and GPU submissions
2→2 / 3→3. These are valid offscreen samples, not visible-window performance
measurements; GPU texture/buffer counters are recorded separately in
`artifacts/inputs-macos-offscreen-measurements/summary.json`.

The cumulative reproducible source patch is refreshed at
`artifacts/javascript-foundation-source.patch`, with its hash, base revision and
clean temporary-index reapplication proof in
`artifacts/javascript-foundation-reproduction.json`. The input milestone contained 72 source files;
the three existing user Xcode project/scheme edits remain intact and excluded.
Builds, recordings and device identifiers remain outside Git. The earlier
browser-runtime/resource, physical-device and worldwide-distribution gates remain
separate from this input milestone.

## JavaScript translation and HTML5test continuation

Oxc 0.153.0 lowers classic JavaScript into verified compatibility instructions in
**the existing Rustscript VM**. Authored Rustscript retains its strict type system
and original limits. `tools/prepare-js-parser.py` reconstructs the patched parser
and allocator from hash-verified crate archives. Independent reconstruction
matched all 99 source files; patch SHA-256 is
`34a596711d058ce8c78da174925beea24b6108981e77b066049833f88426c43e`.
The MIT HTML5test corpus is pinned unchanged at
`4b6f655486fd909c5d70e785656b3f142249ed20`, with license and hashes retained.
See [JAVASCRIPT.md](JAVASCRIPT.md) for supported semantics and bounds.

### Actual checklist results

The initial pinned corpus and live HTTPS runs completed through translated
JavaScript, including the real WhichBrowser dependency. They produced **0/588**,
all eight categories, 5,643 DOM nodes and 3,093 display items, with no pending
requests, callbacks or timers and a waiting runtime. Required CSS and script
requests succeed; dependency hashes and original diagnostics remain in
`artifacts/before-inputs-html5test/{pinned,live}/report.json`. A low score is not a failed
translation, and there is no minimum-score acceptance threshold.

The zero score was investigated: JSON and most scored browser APIs are absent.
Unchanged upstream calculator scripts give the same results as Node for three
synthetic controls: no passing flags → 0/588, JSON alone → 2/588, and all 451
scored keys → 588/588. Those controls verify score calculation only; they are
not browser feature claims. Unsupported APIs remain absent rather than receiving
site-specific stubs or allowances.

The Mac build including finally passes **156 native fixture checks** and all
**15 live HTML5test checks**, including actual category sections, row expansion
and collapse, checkbox state, missing rows, fresh-realm reload/navigation and
1×/2× GPU readback. Scrolling does not advance VM frames. Since this run has no
supported result rows, actual hiding of a supported row is checked separately
with the translated JavaScript fixture. The generic positioned-containing-block
fix keeps category score badges in their headers; captures were inspected.
Evidence: `artifacts/js-macos-final-fixtures/self-test.json` and
`artifacts/js-macos-final-html5test/self-test.json`. These are native
programmatic actions, not physical mouse/finger gesture validation.

### Release calibration and limits

The original 200,000-unit profile exhausted its budget during upstream result
processing; the failed run remains preserved. Calibration then removed repeated
DOM arena scans, reduced unnecessary UTF-16 copies, metered linear substring
search, indexed CSS candidates, and amortized native retained-memory reconciliation.
No authored Rustscript limits or CSS matching cap changed.

The single global JavaScript profile is **10,000,000 units/job, 2 seconds active
CPU/job and 16 MiB accounted VM heap**. The absolute configurable heap ceiling
remains 32 MiB. There are no URL-specific budgets or automatic expansion. The
final Release calibration's maximum job uses **8,526,738 units**, with
**8,135,259 bytes** maximum peak VM heap across the two runs. Pinned/live
maximum-job CPU was 353.90/379.25 ms; total VM CPU is retained in the report. Native retained upper bound was
538,231 bytes,
DOM text/attributes 66,971 bytes, and CSS work 1,336,878 units under its unchanged
2,000,000 cap. Evidence: `artifacts/js-final-calibration-summary.json`.
Active thread CPU excludes native descheduling; native yields preserve job budgets.

**Resource-bound acceptance is incomplete.** Yield checks occur between VM
instructions. A synchronous regex, DOM operation or dynamic compilation can
exceed 4 ms before returning; these operations still need resumable continuations.
Regex scratch is separately capped but outside reported VM heap, and some builtin
results are checked after allocation. Initial classic-script compilation CPU is
not included in VM execution totals. These remain blockers to claiming the full
arbitrary-live-script resource contract, even though this checklist completes.

### Google encoding and finally continuation

The user's Google failure was reproduced: HTTP declares ISO-8859-1 and the body
contains Icelandic `ð` as byte F0, despite a conflicting UTF-8 meta declaration.
The shared native decoder now observes BOM, HTTP charset, early meta and fallback
precedence using pinned encoding_rs 0.8.35. Legacy encoding labels follow Encoding
Standard aliases; decoded UTF-8 is bounded to 2 MiB. Malformed sequences and NUL
become replacement characters. Bundled fixtures default to UTF-8; unlabeled network
HTML defaults to Windows-1252. Ten Rust/FFI regressions and three Apple harness
checks cover precedence, Icelandic text, BOMs, malformed data and expansion limits.
External script and stylesheet decoding remain a separate limitation.

On script admission/execution failure, the native host now preserves parsed static
HTML, cancels the failed realm and its callbacks, reveals the remaining document,
and retains the explicit runtime error. Static CSS/PNG loading continues. The
live Google GPU capture renders the page instead of the UTF-8 error screen.
Its next observed blocker was `try/finally` at the original script source location.
Finally translation now covers normal/throw/return/break/continue completions,
nested cleanup and eval completion values. Pending values survive GC; terminal
resource exhaustion and cancellation bypass guest cleanup. All 11 captured
Google inline scripts now compile, with per-script hashes recorded in
`artifacts/google-finally-compilation.json`; 87 JavaScript differential and
explicit-error tests pass. The native retry executes script code and retains visible HTML, then fails in
Google's exception-reporting helper. An isolated diagnostic identifies a generic
global binding bug: Object.defineProperty(globalThis, name, ...) creates a property
that bare identifier lookup cannot find. Global object-backed name resolution is now corrected, with 29 additional
Node differential cases for descriptors, accessors, inheritance, deletion and
lexical shadowing. The isolated diagnostic now reaches missing `Uint8Array`
support at script 1 line 67:1113. The final live run still reports a masking
TypeError in Google's exception handler at line 76:11; static HTML remains
visible. Google search/form compatibility is not established. Diagnostic
source changes were used only in the isolated audit, never the live acceptance run.

### Final verification and separate gates

**299 Rust tests**, formatting, workspace/all-target Clippy with warnings denied,
**121 Node tests**, the WASM diagnostic build and native probe pass. The probe
runs in standalone wasmi and does not prove the separate page-WASM native bridge.
The command-line macOS build and **macOS/iOS Xcode Debug and Release builds** pass,
using existing caches and one compiler job. Evidence:
`artifacts/js-final-portable.log`, `artifacts/js-macos-cli-build.log`,
`artifacts/js-macos-xcode-{debug,release}.log` and
`artifacts/js-ios-final-{debug,release}/build.log`.

The final Mac app passes **156 native fixture checks** and **15 live HTML5test
checks**. Both final iPhone configurations pass **35/35 native fixture checks**
and **15/15 live HTML5test checks** on the physical iPhone 15 Pro Max, iOS 27.0,
Apple A17 Pro. GPU score/category captures were inspected. The result is 0/588
with all eight categories, expansion, filtering, reload and navigation checked.
Final device maximum-job CPU was 1,764.18 ms in Debug and 319.33 ms in Release,
with the same 8,526,738-unit peak job and about 8.14 MB peak accounted VM heap.
The signed Release app was relaunched normally at HTML5test after the checks.

The first final Debug launch was blocked because the phone locked. The failed
attempt remains in `artifacts/js-ios-final-debug/runner.json`; after the user
unlocked it, fresh matching run IDs passed. Final device evidence is under
`artifacts/js-ios-final-{debug,release}-unlocked/` and the corresponding
`-unlocked-html5test/` directories. Programmatic native dispatch is verified;
physical finger gestures remain unverified. The site's own console message
`BLOCKED: interaction.editing is on the blacklist for this browser!` is retained;
it is not a VM termination. No simulator was started.

### Size, startup and idle behavior

The final Mac bundle is **9,045,367 bytes / 8.63 MiB** and the signed iPhone
Release bundle is **11,082,189 bytes / 10.57 MiB**. Both pass the **64 MiB** target.
The previous visible Mac baseline was 6.54 MiB with a 266.06 ms median startup.
The completed visible run before the final measurement-only change had a
ten-process median of **395.62 ms**, below the 500 ms
median target but slower than that baseline. Samples range from 365.31 to
1,170.72 ms; the separate counter idle run had a 2,187.9 ms launch. These slow
outliers remain in the reports rather than being excluded. Measurements include
the dynamic loader and end at GPU submission, not physical presentation.
OS caches were not cleared, and this is not a controlled causal attribution.

After all builds finished, separate 30-second idle runs with the FPS overlay
disabled measured blank footprint **31.53 → 26.56 MiB** and counter footprint
**38.83 → 33.88 MiB**. Idle CPU was **0.108% / 0.058%** of one core. VM frame calls
stayed 1/3 and GPU submissions stayed 1/3 throughout the respective samples.
The prior visible baseline was blank 31.31 → 26.53 MiB, counter 39.06 → 34.06 MiB,
and idle CPU 0.054% / 0.043%. All eight established size/startup/blank/counter
memory/idle targets pass. Evidence:
`artifacts/js-macos-before-idle-settlement/summary.json`.

An extra HTML5test measurement exposed an instrumentation problem: the old
sampler started while script resources were still arriving. That invalid mixed
loading/idle sample is retained in `artifacts/js-html5test-unsettled-sample/`.
Positive-duration measurements now wait for empty resource work, a nonrunnable VM,
zero JS timers/callbacks and stable frame counts for 0.5 seconds, with a 30-second
settlement deadline. Timeout produces explicitly invalid evidence. Work resuming
during a sample is retained in the counters rather than discarded.

The final visible retry could not obtain any GPU frame, consistent with a locked,
sleeping or occluded Mac display. Those failed attempts remain in
`artifacts/js-macos-final-visible-unavailable/` and
`artifacts/js-html5test-final-visible-unavailable/`; they do not replace the
successful earlier visible UI checks. A post-fix visible measurement remains
pending display availability.

The final **offscreen 2× HTML5test** sample settled after 2.10 seconds, then used
**0.073% CPU** across 30 seconds with VM frames **382 → 382** and GPU submissions
**11 → 11**. Footprint was **112.80 → 67.44 MiB**: the starting sample exceeds the
96 MiB demo comparison target, even though the later footprint is below it.
This offscreen workload does not establish visible-window memory/performance.
GPU-owned texture bytes were **13,491,777**, buffers **33,344**; the offscreen
render target is included. Compare that separately from VM heap and process
footprint. Evidence: `artifacts/js-final-html5test-offscreen-idle/metrics.json`.
The visible HTML5test self-test used 109.92 MiB, including captures and repeated
navigation, and is not an idle sample. Sustained phone footprint/idle/energy is
still unmeasured.

The final offscreen blank/counter baseline also passes all eight targets, with a
**228.45 ms** ten-process median (previous offscreen baseline: 196.12 ms; range
203.93–1,235.35 ms). Blank footprint is **35.84 → 34.86 MiB**, counter footprint
**40.55 → 40.02 MiB**, and idle CPU **0.052% / 0.042%**. VM calls remain 1/3 and
GPU submissions remain 2/3 over the respective 30-second intervals. Both native
samples report valid settlement and no activity during sampling. Evidence:
`artifacts/js-final-macos-offscreen-measurements/summary.json`. Offscreen and
visible numbers are separate measurements, not interchangeable performance claims.

### Remaining blockers and reproducibility

Strict 4 ms builtin/DOM/compiler yielding and complete preallocation accounting
remain incomplete, as described above. Google is still blocked by unsupported
typed arrays; the displayed exception can mask the original error. Full event
cancellation/dispatch semantics, mobile text editing, resumable HTML parsing and
`document.write`, modern JavaScript, non-PNG images, broader browser APIs,
physical gestures and VoiceOver are not established by these checks. Browser
runtime, Apple builds, physical device execution, WALA/page-WASM native imports
and worldwide iOS distribution remain separate gates. Worldwide shipping is
unresolved despite successful developer-device builds.

Source changes are preserved in `artifacts/javascript-foundation-source.patch`,
with base commit, SHA-256, excluded user files and clean-index reapplication
evidence in `artifacts/javascript-foundation-reproduction.json`. The parser
patch, pinned MIT corpus/license/hashes and source remain in the working
repository. Native artifacts, fetched bodies, device identifiers and signing data
remain ignored. The user's three Xcode project/scheme edits are preserved and
excluded from the source patch.

## Unified Apple targets and physical iPhone verification

The repository-root `Mantle.xcworkspace` opens one Xcode project with **Mantle**
(macOS) and **Mantle-iOS** (iPhone) schemes. Both use the same pinned Rust engine,
Rustscript VM, C bridge and wgpu renderer. `apple/Shared` now owns scene decoding,
bounded resource loading, CoreText shaping, variation caches and GPU helpers.
AppKit and UIKit retain their respective native chrome and scrolling services.
The old macOS header/script paths forward to the shared implementation.

The iPhone shell uses scene lifecycle, a viewport-sized CAMetalLayer, bounded
HTTPS/fixture loading, touch action routing, nonpainting accessibility elements,
spatial weight effects and a saved bottom-center FPS setting. CADisplayLink follows
the display's refresh opportunities while the pure effect clock advances in
10 ms steps. Scroll and animation painting do not advance the page VM; inactive
scenes stop painting and native timers. Mobile page inputs are rendered but
editing explicitly remains pending; the native address field is editable.

### iPhone Metal limit correction

The first interactive iPhone attempt failed before drawing: the default wgpu
limits requested 16 inter-stage shader variables, while the pinned Metal backend
reports 15 on iOS. The painter now requests its actual three shader locations
using the lower baseline limits, preserving the 8192-pixel texture requirement.
Adapter limits are checked before device creation and deficiencies remain explicit
errors. A regression test accepts the reported 15-variable adapter and rejects
insufficient varying or texture capacity. Existing Metal readback tests pass.

The corrected signed Debug build ran **27/27 checks on the physical iPhone 15
Pro Max / Apple A17 Pro GPU**. GPU statistics confirm 15 available / 3 requested
variables. Checks cover multilingual shaping/readback, button dispatch, link
navigation, scrolling without VM frames, scrolled relative coordinates,
viewport-sized nonblank 1×/2×/3× captures, spatial weights, the 100 Hz pixel
boundary, inactive-controller suspension and FPS observation without GPU/VM work.
Counter and weight-stress GPU captures were visually inspected. Evidence:
`artifacts/ios-device-debug-checks/{runner,self-test}.json` and its PNG captures.
The first Debug startup field was invalid because Swift initialized its timestamp
lazily; it is excluded from measurements and initialization now occurs explicitly
at app-delegate entry.

The user reported iOS 27.2; the connected device reports **iOS 27.0 build 24A435**.
The installed SDK is iOS 27.0 and minimum deployment target is iOS 17. Results
apply to the device version actually reported, not an untested 27.2 installation.

### Signed Release result before the startup correction

The signed iPhone Release build also passes **27/27 physical-device checks**.
Its bundle contains **8,503,656 bytes / 8.11 MiB**, below the 64 MiB size target.
One self-test launch took **447.18 ms from app-delegate entry to first GPU
submission**. This excludes the dynamic loader and is a single sample, so it
is not directly comparable to the Mac's ten-process launch measurement or a
physical presentation latency. Sustained phone FPS, footprint and idle CPU remain
unmeasured. The user independently reports that the phone feels faster; this is
qualitative feedback, not a controlled benchmark. Evidence:
`artifacts/ios-device-release-checks/{runner,self-test}.json` and PNGs.
The signed Release app is installed and has been relaunched normally on the phone.

### Host resource policy and remaining gates

Simulator compilation/first boot was interrupted at the user's request after
host resource pressure; there is **no completed simulator runtime result**.
Do not restart it automatically. The 8 GiB Mac now defaults to serial native
builds and one Cargo/Swift compiler job. Prefer the paired physical iPhone whenever
available; preserve unavailable checks as pending. The device runner validates a
fresh run UUID, copies only captures listed by that run, and never starts a
simulator as fallback. See [IOS.md](IOS.md) for setup and reproduction.

Physical finger gestures, VoiceOver behavior, rotation, keyboard/IME editing,
sustained phone performance/energy and iPad remain separate pending checks.
The newly reproduced pre-execution Rustscript timeout is addressed below. General
website/JavaScript compatibility, browser-exposed WebGPU, WALA/page-WASM native
imports and worldwide iOS distribution gates remain unresolved.

### Startup timeout correction

The user subsequently captured `execution wall time limit exceeded at 0..0`
on the phone's counter page. Investigation located the pre-quantum deadline
check: non-geometry scripts started their clock when installed, before Swift's
asynchronous first frame. Native startup or an inactive/zero-sized view could
consume the full 250 ms without executing a guest instruction. Geometry-reading
scripts already deferred VM construction; this now applies to every page script.
The VM is created immediately before its first valid frame executes it. The
250 ms limit, instruction fuel and protections against runnable loops are
unchanged. A regression delays the first frame by 300 ms, rejects a zero-sized
frame, preserves a queued click, and verifies subsequent clicks still work.
This addresses the reproduced startup cause; it does not suppress genuine
execution-budget failures. The iPhone harness now also records the initial
runtime state before navigating through its test fixtures.

### Final source verification and blockers

After the startup correction, **180 Rust tests** pass (one opt-in benchmark stays
ignored), along with formatting, Clippy with warnings denied, all **4 Node tests**,
the WASM build and native diagnostic probe. Both **macOS and signed iOS Xcode
Debug/Release builds** pass, as does the command-line Mac build. The latest Mac
offscreen run passes **147 checks**. After unlocking, the latest visible-window
rerun also passes **147/147 checks**, including native surface submissions:
`artifacts/ios-macos-reconnected-visible/self-test.json`. The earlier failed
locked/occluded run remains retained in
`artifacts/ios-macos-final-regression/self-test.json`.

After reconnecting/unlocking the iPhone, the latest signed Release build installed
and passed **28/28 physical-device checks**. The fresh run UUID matches the runner
report; `initial_document_runtime_no_error` passes before fixture navigation,
the Rustscript counter action works, and the final status is empty. This closes
the startup-correction device rerun blocker for the tested launch. Evidence:
`artifacts/ios-device-reconnected-checks/{runner,self-test}.json` and four copied
GPU PNGs. The A17 Pro still reports 15 available / 3 requested inter-stage variables.
App-delegate entry to first submission was **433.35 ms**, a single sample excluding
the loader. The final signed bundle is **8,503,528 bytes / 8.11 MiB**. It was
relaunched normally after the checks and remains installed on the phone.

The earlier failed connection attempt (CoreDevice error 4016) is preserved in
`artifacts/ios-device-final-checks/runner.json`. The user's supplied landscape
screenshot establishes visible page/chrome output on the preceding build;
physical gesture quality, rotation transitions, mobile text editing and sustained
performance remain unverified. No simulator was started.

The latest Mac offscreen measurement uses ten launches and separate 30-second
blank/counter idle samples after builds finished. Its **6,861,360-byte / 6.54 MiB**
bundle and **196.12 ms** median launch-to-submission pass the existing size/startup
targets (preceding baseline: 6.54 MiB and 216.6 ms). Blank footprint is
42.22 → 35.22 MiB; counter footprint is 50.00 → 40.72 MiB. Idle CPU is
0.033% / 0.035% of one core, with unchanged VM calls (1 / 3) and GPU submissions
(2 / 3). All eight recorded targets pass. Evidence:
`artifacts/ios-port-macos-final-offscreen-measurements/summary.json`.
After unlocking, the final visible Mac measurement also passes **all eight targets**:
**266.06 ms** median launch-to-first-submission across ten fresh processes;
blank footprint 31.31 → 26.53 MiB;
counter footprint 39.06 → 34.06 MiB;
and blank/counter idle CPU 0.054% / 0.043% of one core.
GPU submissions and VM calls remain unchanged during both 30-second idle samples.
Evidence: `artifacts/ios-port-macos-reconnected-visible-measurements/summary.json`.
The preceding visible port run measured 233.80 ms. These local samples are not a
controlled phone-versus-Mac benchmark.

Reproducible source changes are saved in `artifacts/unified-apple-source.patch`,
based on commit `d1f0084dec14b522c182ff2030f3b924860e59d9`, with hashes and patch
reapplication results in `artifacts/unified-apple-reproduction.json`. Personal
Xcode signing settings and the user's Mac scheme edits remain local. Native
builds, device identifiers, provisioning and captures remain outside Git.

## Preceding milestone: spatial variable text, relative geometry and 100 Hz stress

Spatial `font-weight: calc({ ... })` now evaluates pure Rustscript at stable
CoreText cluster positions. It varies real `wght` outlines without changing
reference advances, line breaks, caret or IME geometry. Numeric uniform weights
and explicit variation settings participate in normal shaping. Static fallback
fonts retain their reference face, and color emoji retain their atlas. Vector
outlines are filled by wgpu with nonzero winding and subpixel coverage; this is
not an MSDF implementation. See [SPATIAL_TEXT.md](SPATIAL_TEXT.md).

The core exposes normalized `vrel`/`drel`/`erel` records, pixel bounds, typed
relative lengths, optional named viewport/element references and native/page
query APIs. Layout evaluates admitted lengths against a frozen reference pass.
The feedback rejector handles cycles and implicit coupling conservatively:
self/ancestor/document-dependent sizing and unproven sibling relationships are
rejected with diagnostics, preserving the preceding valid declaration.

The eleven-stop weight fixture now changes every **10 ms / 100 Hz** using a
seeded pure random helper. Live animation requests up to 100 paint opportunities
per second, skips missed states, and pauses for inactive, hidden or clipped text.
Display cadence is measured separately from the requested state frequency.
Animation and scrolling reuse layout without advancing the document VM.

The reported stale-layout chrome error was reproduced as a repaint racing a
pending document layout. Repaint now waits for that layout and clears recoverable
messages after a successful frame. Captures reject a pending frame instead of
returning old pixels. Initial query-capable scripts establish geometry before
starting their VM deadline; failed stylesheet rollback also schedules fresh
layout. The previously reported interactive document VM timeout remains
**deferred**, with its limits unchanged.

### Optimization and bounds

Default, selected and fallback fonts preload shared variation-axis metadata.
The font/axis caches each retain at most 256 entries. Pure calculations share
immutable verified code, while invocation state and budgets remain separate.
Repeated weights reuse exact outlines; the LRU pins the current frame and caps
packed GPU geometry, including its acceleration indices, at 4 MiB. CPU source
copies are counted separately. Raster glyph textures and retained shaping keep
their 16 MiB / 4 MiB caps. Shader edge bands reduce scans, and identical animation
commands can skip a GPU submission without suppressing exposure/resource redraws.

The isolated 26-glyph replay previously measured 92.65 / 87.51 ms median CPU
preparation/submission at 1× / 2×. The final 120-frame, 100 Hz-clock replay measures
**2.00 / 2.07 ms**, with p95 **6.21 / 5.64 ms**. Readback/GPU wait is separate:
3.74 / 6.32 ms median. All 45 focused checks pass, including 10 ms boundaries,
unchanged within-tick pixels, reference/caret stability, no axis enumeration
during GPU frames, and actual eviction at the full 4 MiB cap. These are local
microbenchmarks, not whole-browser presentation-rate guarantees. Evidence:
`artifacts/text-cache-bench-100hz.json`, with the earlier comparison in
`artifacts/gradient-bench-before.json`.

### FPS setting

Mantle → Settings… (`⌘,`) includes **Show FPS counter**, off by default and
persisted in native preferences. Its noninteractive label stays in the bottom
center of the window footer; diagnostics retain the remaining left-hand width.
A bounded rolling-second meter counts successful GPU page submissions, excluding
VM pumps, timer ticks and unchanged-frame skips. The label refreshes at 4 Hz only
when enabled and falls to zero while idle. It does not request page layout or
redraw. This is submitted FPS, not a physical display presentation measurement.

### Current measurements

The final release bundle is **6,860,639 bytes / 6.54 MiB**, below the
64 MiB target (preceding milestone: 6.19 MiB). All eight recorded resource,
startup and idle criteria pass in both measurement scopes. Each run uses ten
fresh processes and separate 30-second blank/counter idle samples, after builds
and tests have completed. The FPS overlay is disabled with a process-local
preference override, which leaves the user's saved setting intact.

| Measurement | Visible window, 1× | Offscreen Metal, 2× | Target |
| --- | --- | --- | --- |
| Median launch → first GPU submission | 246.4 ms | 216.6 ms | ≤500 ms |
| Blank footprint, before → after idle | 31.63 → 26.89 MiB | 44.49 → 35.24 MiB | ≤64 MiB |
| Counter footprint, before → after idle | 38.77 → 34.24 MiB | 46.08 → 39.25 MiB | ≤96 MiB |
| Blank / counter idle CPU, one core | 0.192% / 0.171% | 0.157% / 0.199% | <0.5% |
| Blank / counter submissions during idle | 1 → 1 / 3 → 3 | 2 → 2 / 3 → 3 | Unchanged |

VM frame calls remain 1 → 1 for blank and 3 → 3 for counter in both scopes.
The earlier visible idle submission miss is absent in this run; no sole cause
is assigned. Counter-owned textures are 1,048,577 bytes visibly or 13,491,777
bytes including the offscreen target. Buffers are 66,112 bytes. Driver/swapchain
allocations are excluded from these counters, not from applicable process
footprint, and unified-memory counts must not be added as independent allocations.

The preceding medians were 471.4 ms visible / 207.3 ms offscreen. This is a local
sample rather than a controlled regression study: current launch ranges are
235.6–1634.2 ms and 190.7–1111.7 ms respectively, with OS caches not
flushed. Submission timestamps do not establish physical presentation latency.
Reports: `artifacts/spatial-visible-measurements/summary.json`
(`2026-10-06T18:09:42.539Z`) and
`artifacts/spatial-offscreen-measurements/summary.json`
(`2026-10-06T18:11:15.718Z`).

A supplementary 10-second **FPS-enabled offscreen** idle sample confirms the
preference is enabled, GPU submissions stay 3 → 3, VM calls stay
3 → 3, and CPU is 0.158% of one core. It is a shorter
functional idle check, not a replacement for the 30-second baseline. Report:
`artifacts/spatial-fps-enabled-offscreen/metrics.json`. A late additional visible
FPS-enabled attempt could not obtain a first surface frame before its watchdog
(occlusion/locked-session availability); that failed attempt is retained in
`artifacts/spatial-fps-enabled-idle/self-test.json`. Earlier visible checks above
passed. Sustained timed live stress throughput remains unmeasured in this late
attempt. The earlier UI snapshot displayed 60 submitted FPS, while the effect
clock requests 100 states per second and skips missed states.

### Verification and reproduction

- **178 Rust tests and four Node tests pass**, including 15 real Metal tests
  for vector fill, bounds, clipping/order, banded-edge equivalence, reconstruction
  and unchanged-frame submission. One opt-in timing benchmark remains ignored
  by the ordinary suite and was run separately. Workspace formatting, Clippy
  with warnings denied, WASM release build/WASM Clippy and the standalone native
  probe pass. The standalone probe remains separate from the page runtime.
- **147 integrated checks pass** in the command-line release app both visibly
  and offscreen, and in the Xcode Debug app offscreen. Visible surface submission
  and native window actions are verified. These cover spatial text, 1×/2× GPU
  captures, 10 ms randomization, cache eviction, Unicode/combining/ligature/emoji
  geometry, input/caret after scrolling, resize, pending-layout capture rejection,
  feedback errors and FPS setting isolation. The native FPS panel and toggle were
  also exercised through UI automation; the footer counter was visually centered.
  Physical keyboard/IME/VoiceOver conformance remains pending.
- Command-line release and **Xcode Debug/Release builds pass**; strict ad-hoc
  signature verification of the command-line bundle passes. The Xcode builds used
  the local signing configuration. Unrelated Xcode project/signing edits appeared
  during the work and are preserved outside this source patch and commit.
- Pinned dependencies and existing build directories were reused. Debug/test Rust
  debug information and incremental compilation were disabled to conserve disk.
  Reports are `artifacts/spatial-portable-checks.json`,
  `spatial-visible/self-test.json`, `spatial-offscreen/self-test.json`,
  `spatial-xcode-debug-ui/self-test.json` and `spatial-fps-ui-checks.json`.

The reproducible source patch is `artifacts/spatial-text-relative.patch`, based
on `bf3acae76639f97005273b8578252a3562f2688d`. Applying it to a clean archived base
and comparing the resulting source bytes is checked separately. Source commit,
patch, binary and report hashes are recorded in `artifacts/spatial-evidence.json`.
No upstream dependency patch was required. Build products and recordings remain
ignored by Git.

MSDF/gradient-image color fills, full font substitution variation semantics,
general website compatibility, browser-exposed WebGPU, JavaScript translation,
physical iOS validation and worldwide distribution eligibility remain separate.


## CSS essentials and programmable calc: preceding milestone

The user's corrected priority is the **highest-use 2%**, a focused essentials
pass rather than a numerical CSS compatibility claim. Added inherited
`text-align`, `direction`, installed `font-family` fallback, `line-height`, and
`em`/`rem`/viewport lengths. Native measurement and GPU glyph placement share
computed typography, including wrapped alignment, RTL start/end and zero-height
line boxes. Controls use their actual content boxes for alignment, wrapping,
selection/caret and IME geometry. Text overflowing a fixed-height box retains
its measured extent while ancestor clipping remains authoritative.
See [CSS_SUPPORT.md](CSS_SUPPORT.md) for exact value subsets and gaps.

At the user's subsequent request, **`calc(...)` itself now accepts Rustscript
blocks** with functions, conditionals, loops, arrays/records and recursion.
`calc({ ...; return css.px(value); })` is a Mantle extension. Ordinary arithmetic
also compiles to Rustscript; no JavaScript adapter or second execution
interpreter was introduced. Length results retain pixel and percentage terms
until Taffy's public layout adapter supplies the actual percentage basis.
No upstream dependency patch was needed. CSS tokenization preserves nested
function bodies, priority markers and Rustscript line comments.

The evaluator has only pure unit/arithmetic hosts, fresh invocation state,
20,000 instructions, 32 frames, 128 KiB accounted heap and a 50 ms wall guard.
Its document-owned compiled cache is capped at 64 entries / 512 KiB, including
recursive metadata allocation accounting and compile failures. Each layout
permits 64 distinct source/context attempts, including failed attempts; repeated
values share results. Failures produce diagnostics and preserve the preceding
valid declaration; a late percentage-resolution coordinate overflow fails
layout explicitly. Scroll/exposure/caret redraws reuse the scene. Scene calc
statistics are separate from document VM calls and GPU submissions.
See [CSS_CALC.md](CSS_CALC.md) for syntax, helpers, budgets and limitations.

### Verified results

- **145 Rust tests and four Node tests pass.** Workspace formatting and Clippy
  with warnings denied, WASM release build/WASM Clippy, and the standalone
  native probe pass. The standalone probe remains separate from page runtime
  evidence. Report: `artifacts/css-calc-portable-checks.json`.
- The command-line release app passes **95 integrated checks in a visible
  window**, with `nativeSurfaceSubmissionVerified:true` and
  `nativeWindowActionsVerified:true`. The Xcode Debug app passes the same 95
  checks offscreen. Reports: `css-calc-visible/self-test.json` and
  `css-calc-xcode-debug-ui/self-test.json` under `artifacts/`.
- Checks include CoreText geometry, real GPU typography pixels at 1×/2×,
  aligned input geometry, cache identity, recursive/loop results, containing-box
  percentages, resize recalculation, and repaint without calculation/VM work.
  GPU captures of both acceptance fixtures were inspected. The recursion and
  loop bars each measure 168px; both percentage bars measure 368px inside a
  400px container. CSS fixtures report no diagnostics.
- Command-line release and **Xcode Debug/Release builds pass**; strict ad-hoc
  signature verification passes. Dependencies and the existing build directory
  were reused with the pinned toolchain. Debug/test debug information and
  incremental compilation were disabled for these checks to conserve disk.
- Earlier `css-visible/` was blocked by occlusion/locking; the final visible
  run above passed. These programmatic checks and GPU readbacks still do not
  establish physical keyboard/IME/VoiceOver conformance.

### Measurements and reproduction

Final release binary SHA-256:
`d8ecd88588272e789ee6b5943cf143143147c590b0a59f2f68b581e4fd69173a065`.
The bundle contains **6,494,385 bytes / 6.19 MiB**, versus 6,298,322 bytes / 6.01 MiB
at the preceding renderer milestone. Measurements ran after builds/tests ended,
using ten fresh launches and separate 30-second blank/counter idle samples.

| Measurement | Visible window, 1× | Offscreen Metal, 2× | Target |
| --- | --- | --- | --- |
| Median process launch → first GPU submission | 471.4 ms | 207.3 ms | ≤500 ms |
| Blank footprint, before → after idle | 33.97 → 29.33 MiB | 41.70 → 34.66 MiB | ≤64 MiB |
| Counter footprint, before → after idle | 38.06 → 33.45 MiB | 48.39 → 39.86 MiB | ≤96 MiB |
| Blank / counter idle CPU, one-core percentage | 0.244% / 0.221% | 0.102% / 0.080% | <0.5% |
| Blank / counter GPU submissions across idle | 2 → 3 / 3 → 4 | 2 → 2 / 3 → 3 | Unchanged; **visible miss** |

The visible run recorded one additional GPU submission in each idle sample;
its cause is not attributed by the current instrumentation. VM calls stayed
1 → 1 (blank) and 3 → 3 (counter) in both scopes. Investigating that visible
invalidation remains follow-up work; the miss is not hidden by offscreen passes.
All other targets pass, including the 64 MiB installed-size target.

The comparable preceding offscreen median was 192.5 ms; this run is 207.3 ms.
This is a development-host sample, not a controlled performance regression
study. Visible samples range 351.3–1552.6 ms; offscreen samples range
195.0–1286.6 ms. The startup target is a median; these are submission timestamps,
not physical presentation times. OS caches were not flushed.

Owned counter textures are 1,048,577 bytes in the visible path, or 13,491,777
bytes including the 2× offscreen target; buffers are 65,552 bytes. Blank buffers
are 272 bytes. Driver/swapchain allocations remain excluded from owned-resource
counts and included as applicable in process footprint. These counts must not
be summed as independent physical allocations on unified memory.

Reports: `artifacts/css-calc-visible-measurements/summary.json`
(`2026-10-06T16:28:37.116Z`) and
`artifacts/css-calc-offscreen-measurements/summary.json`
(`2026-10-06T16:30:28.697Z`). Use `MANTLE_MEASURE_DIR` when rerunning the
measurement script to preserve previous reports. The combined source patch is
`artifacts/css-essentials-calc.patch`, against commit `8d8d923`; its application
to an archived base checkout is checked separately. Build/report/patch hashes
and the final source commit are recorded in `artifacts/css-calc-evidence.json`.

The previously reported interactive document Rustscript timeout remains
**deferred**. Its VM limits were not changed. Full CSS math/inline/font matching,
MSDF and gradient/image-filled text, general website compatibility, browser
WebGPU, JavaScript translation and physical iOS/worldwide distribution gates
remain separate work. The live Example Domain check now accepts `text-align`
and relative lengths but still reports its font shorthand, `color-scheme`,
`light-dark()` and JavaScript as unsupported.

## wgpu core renderer: preceding milestone

The current application paints all page content through **wgpu 29.0.4 / Metal**:
boxes, rounded borders, images, glyphs, buttons, links, input text, selection,
marked-text underlines, focus outlines and caret. Browser chrome and scrolling
remain AppKit. CoreText supplies measurement/shaping/system fallback and
rasterizes only atlas misses; native page controls are nonpainting responders.
No browser-facing WebGPU API or JavaScript support is established by this port.

`mantle-renderer` enables only `std`, `parking_lot`, `metal`, and `wgsl` on the
pinned wgpu dependency. A trusted C API owns surface/device resources separately
from the document VM. The Metal layer is viewport-sized, and scroll/caret/expose
redraws do not call `mantle_frame`. Hidden windows suspend painting. Surface
recovery and one device reconstruction retain resource ownership explicitly;
persistent failure is reported without a CoreGraphics page fallback.

The raster cache is demand-driven: 16 MiB glyph-texture budget and 4 MiB charged
shaping cache, with current-frame pinning, eviction, navigation/scale reset and
actual fallback-font identity in keys. Coverage pages start at 1024², color
pages at 256² and grow for larger glyphs. CPU atlas storage and Rust's retained
upload copies are additional allocations, reported separately. Renderer limits
are 64 MiB source textures, 65,536 commands and 16M viewport pixels; owned GPU
counts exclude driver/swapchain allocations. PNG tiling preserves pixel-based
admission for images wider/taller than an 8192-pixel texture. RGBA filtering
interpolates premultiplied linear colors, including emoji opacity; PNG upload
orientation was checked against the registration-stripe fixture.

GPU text inputs implement native input-method queries, UTF-16/composed-character
editing, selection and caret geometry, marked-text commit/cancel, private-test
clipboard operations, bounded undo/redo, keyboard traversal and accessibility
values/actions. They never use an on-screen NSTextField or NSTextView painter.
This is not full IME, VoiceOver or physical-user conformance.

### Verification on the Apple M2 host

- **100 Rust tests and 4 Node tests pass**, including eight actual Metal readback
  tests for order, clipping, rounded borders, RGBA/R8 filtering and alpha, scroll
  transforms, resource bounds, device reconstruction and C ownership. Workspace
  formatting, Clippy with warnings denied, the WASM release build/WASM Clippy
  and native diagnostic probe pass. Final portable report:
  `artifacts/wgpu-portable-checks.json`, timestamp `2026-10-06T15:31:25.893Z`.
- The command-line release app and Xcode Debug app each pass **58 integrated
  offscreen checks**, including 26 text-editing/IME-geometry checks, GPU captures
  at 1×/2×, four real-upload cache checks, skinny-image tiling and existing
  interaction/navigation/policy cases. Test failures now return a nonzero exit.
- Xcode **Debug and Release build successfully**. The command-line release
  bundle passes strict ad-hoc signature verification. Swift links Metal and
  QuartzCore; dependency defaults do not pull in other GPU backends. Debug/test
  checks used `CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
  CARGO_INCREMENTAL=0` to conserve disk; the pinned toolchain was unchanged.
- GPU-readback counter/form/scroll/image and dedicated GPU-fixture captures were
  inspected for upright Unicode text, emoji, control text and PNG orientation.
  These PNGs contain the page viewport, not a screenshot of the window chrome.
- **At this earlier milestone, visible verification was blocked by the locked Mac.** The actual
  window run reached no GPU submission and exited via its 20-second watchdog.
  `artifacts/wgpu-window-attempt/self-test.json` records a failed availability
  check, `nativeSurfaceSubmissionVerified:false` and
  `nativeWindowActionsVerified:false`. Offscreen passes do not replace it.
  Real mouse/keyboard/IME/VoiceOver behavior and display-scale transitions still
  need manual desktop checks; physical-device/iOS gates remain separate. The
  later visible verification results are recorded in the CSS section above.

### Current measurements

The user raised the installed application target to **64 MiB** during this
milestone. Blank/demo footprint (64/96 MiB), median startup (500 ms), and idle CPU
(<0.5% of one core) targets are unchanged. The earlier 10 MiB target in the
historical baseline below is preserved as the criterion used at that time.

Final offscreen-only release run recorded `2026-10-06T15:36:00.384Z` after build/test
processes completed. This uses actual Metal rendering at 2200×1414 (2×), without
CAMetalLayer presentation. It is not a visible-window performance pass or proof
of improvement over the earlier CoreGraphics drawing-callback measurements.

| Measurement | Offscreen result | Target |
| --- | --- | --- |
| Installed logical bundle size | 6,298,322 bytes / 6.01 MiB | ≤64 MiB |
| Blank physical footprint, before → after 30s idle | 41.44 → 34.67 MiB | ≤64 MiB |
| Counter physical footprint, before → after 30s idle | 48.16 → 39.81 MiB | ≤96 MiB |
| Median of ten process launches → first GPU submission | 192.5 ms | ≤500 ms |
| Blank / counter idle CPU, one-core percentage | 0.103% / 0.057% | <0.5% |
| Blank / counter GPU submissions across idle | 2 → 2 / 3 → 3 | No idle redraw |

All numerical targets pass in this **offscreen** scope. Launch samples range
from 186.5 to 1297.7 ms; the maximum exceeds 500 ms, which is a median
target. Median launch to ready submission is 193.4 ms. VM calls remain 1 → 1 for
blank and 3 → 3 for counter. Owned textures are 11.87 / 12.87 MiB, including
the offscreen target; counter additionally retains a 1 MiB Swift coverage atlas,
a 1 MiB Rust source copy, 65,552 GPU buffer bytes and 67,260 charged shaping bytes.
These logical counts and process footprint overlap on unified memory and must
not be added as independent physical allocations. First submission is not GPU
completion or physical presentation. OS/Metal caches were not flushed; this was
a normal development host. Window/swapchain costs remain unmeasured.

Binary SHA-256: `07ec3de36209425ff7552cef6575ffe471b730563c10dcb8a2f9dd7c004014db`.
The earlier exploratory run overlapping build activity is preserved separately
in `wgpu-offscreen-measurements-during-build/`; the table uses the final run.

### Reproduction, evidence and remaining work

Source/lockfile/fixtures/Xcode/build and measurement scripts are tracked. The
reproducible change is also saved as `artifacts/wgpu-core-renderer.patch` against
`f6fcb4f`; hashes and evidence paths are in `artifacts/wgpu-evidence.json`.
Native builds and generated evidence remain ignored. Reports include
`wgpu-build.log`, `wgpu-portable.log`, `wgpu-xcode-debug.log`,
`wgpu-xcode-release.log`, `wgpu-offscreen-final/`, `wgpu-xcode-offscreen/`,
`wgpu-window-attempt/` and `wgpu-offscreen-measurements/`.

```sh
node scripts/build-mantle.mjs
MANTLE_REPORT_DIR="$PWD/artifacts/wgpu-offscreen" \
  artifacts/Mantle.app/Contents/MacOS/Mantle --offscreen-test
node scripts/measure-mantle.mjs --offscreen
# After unlocking the Mac, verify the actual surface and repeat measurements:
MANTLE_REPORT_DIR="$PWD/artifacts/wgpu-visible" \
  artifacts/Mantle.app/Contents/MacOS/Mantle --self-test
node scripts/measure-mantle.mjs
```

The screenshot's **Rustscript execution-wall-time timeout remains unresolved**,
as requested. Passing bounded immediate interactions does not disprove the
interactive idle/resume failure. No VM deadline/fuel changes were made here.

SDF/MSDF and gradient/image `background-clip:text` remain the next text milestone.
For MSDF, the chosen prewarm is available U+0000–U+07FF characters (one/two UTF-8
bytes), skipping missing/control characters and deduplicating glyph IDs.
Additional characters, fallback fonts and contextual shaping glyphs are built
on demand. This prewarm is not part of the current size-specific raster atlas.
The future JavaScript-to-Rustscript bridge and all original shipping gates remain
pending.

## Pre-wgpu implementation and measurements (commit f6fcb4f)

The user explicitly selected a new engine built around Rustscript, replacing
Servo as the active implementation path. The approved first milestone is a
small HTML/CSS subset on macOS, balanced for installed size, memory, startup
and idle CPU. Existing websites and JavaScript-to-Rustscript translation remain
future goals. The original page-WASM SDK, Servo pin and historical results below
are preserved separately. No WALA/authentication source or deployment changed.

Implemented `mantle-engine` with html5ever 0.40.1, cssparser 0.38.0 and Taffy
0.14.0 for DOM/CSS/block/flex layout and a display list; `mantle-native` owns the
page's typed Rustscript VM and bounded UI/event host. The Swift shell uses
AppKit, CoreText and CoreGraphics, native text fields and buttons, a root scroll
view, address/history/reload controls, HTTPS loading and bundled fixtures.
The bundle links no Servo, SpiderMonkey or JavaScript engine.

The page API exposes typed document lookup/mutation, event records, console
capture and timers. Document-mode VMs reclaim unreachable completed tasks,
exclude idle time from active budgets and cancel when navigation starts. Native
input and document state remain synchronized; old node IDs cannot reach a new
document. This is a working Rustscript page runtime, **not the historical WASM
page-runtime native-import proof**. Privileged diagnostic/tracking/video APIs
are absent from this page host.

Resource loading checks HTTPS and same-origin subresources, keeps normal TLS
validation, checks redirects before following them, and enforces byte, timeout,
PNG pixel and document budgets. Review fixes include early navigation
cancellation, finished-script event handling, rejected-input atomicity, focused
editor updates, aggregate image/network accounting, source NUL rejection,
shared bounded CSS declarations, cached/weighted class matching and template
content depth limits. CSS `!important` now uses token-aware parsing and separate
normal/important cascade tiers, with inline priority and shorthand/longhand
regressions. These controls do not provide process isolation or a
production browser sandbox.

### Current verification

Final portable run on the recorded macOS arm64 host with Rust 1.99.0 and Node
24.19.0: **92 Rust tests and 4 Node tests passed**, plus formatting, workspace
Clippy with warnings denied, WASM release build, WASM Clippy and native probe.
Report timestamp: `2026-10-06T14:42:35.170Z`. Rust counts: 16 existing portable,
17 compiler, 20 VM, 6 CLI, 22 engine and 11 native document tests. The native
counter test processes 2,100 interactions, and VM tests cover record completion,
idle budget suspension and task reclamation. The old WASM probe still reports
`browserPageRuntimeVerified:false`, result 42 and three native calls in wasmi.

The final command-line release app and the Xcode Debug app each passed **23
native fixture checks** in a displayed AppKit window. These include counter
button actions, link/history navigation, focused text editing and programmatic
clear, input limits, accessible input labels, scrolling, PNG decoding/display,
reload, pending-timer cancellation and stale-node rejection. Policy checks cover
cross-origin/HTTP rejection, bundle traversal, failed-read accounting, invalid
PNG and source NUL rejection. Captured counter/form/scroll/PNG images were
visually inspected, including CoreText glyph orientation and Unicode shaping.
These are automated AppKit actions, not physical user/device or full VoiceOver
and IME testing.

The native HTTPS loader rendered the text/title from `https://example.com/`
with default TLS validation. Its unsupported CSS/JavaScript was diagnosed; this
was a subset rendering check, not full visual or website compatibility. The
expired-certificate test at `https://expired.badssl.com/` produced the native TLS
failure page. No certificate override was used. Actual server-driven redirect
chains and comprehensive browser-origin isolation remain unverified; the
self-test's origin/redirect predicates do not substitute for those checks.

### Xcode project and reproducible build

`macos/Mantle.xcodeproj` has a shared **Mantle** scheme, Debug/Release
configurations, arm64 macOS 14 deployment target, native framework links,
generated Info.plist and local ad-hoc signing without a development team.
`macos/build-rust.sh` invokes the pinned Rust toolchain and reuses the workspace
Cargo output; its build phase also stages the bundled fixtures. The Swift
`@main` entry is shared with the command-line build. Xcode Debug and Release
both passed `xcodebuild`; no developer account or notarization was exercised.
The standalone build also passed with deliberately conflicting Cargo output
and toolchain environment overrides, which it now constrains to the pin and
linked archive location.

```sh
xcodebuild -project macos/Mantle.xcodeproj -scheme Mantle \
  -configuration Debug -derivedDataPath artifacts/xcode build
xcodebuild -project macos/Mantle.xcodeproj -scheme Mantle \
  -configuration Release -derivedDataPath artifacts/xcode build
node scripts/build-mantle.mjs
```

The supported subset, bounds and reproduction commands are in
[LIGHTWEIGHT_ENGINE.md](LIGHTWEIGHT_ENGINE.md).

### Measured release baseline

Final arm64 command-line release bundle, Apple M2 host, recorded
`2026-10-06T14:53:53.619Z`. All five resource/latency targets passed in this run.

| Measurement | Actual result | Target |
| --- | --- | --- |
| Installed app bundle, logical file bytes | 2,154,246 bytes / 2.05 MiB | ≤10 MiB |
| Blank physical footprint, before → after idle | 21.67 → 20.42 MiB | ≤64 MiB |
| Counter physical footprint, before → after idle | 35.74 → 31.24 MiB | ≤96 MiB |
| Median fresh-process launch → first document paint | 259.7 ms | ≤500 ms |
| Idle CPU, blank / counter, 30 seconds each | 0.114% / 0.144% of one core | <0.5% |

Ten fresh process launches ranged from 216.7 to
630.6 ms; the 500 ms target is a median, not a
worst-case guarantee. Median launch to the fully loaded document's paint was
302.2 ms. The parent timestamps immediately before
spawn; native paint timestamps include the dynamic loader and application
startup. OS caches were not cleared, and this was a normal development desktop,
not an isolated benchmark machine. First paint is the native drawing callback,
not a display-photon measurement.

Physical memory uses `TASK_VM_INFO.phys_footprint`, sampled before and after the
idle interval; these are neither RSS nor peak-memory measurements. The bundle
size includes fixtures and signing resources, excludes external debug symbols,
and relies on OS frameworks. Zero-duration startup samples do not measure idle
CPU. During the 30-second samples, native frame calls remained **1 → 1** for the
blank document and **3 → 3** for the waiting counter; there was no page polling
or continual redraw loop. GPU-renderer costs are absent from this baseline.

Final binary SHA-256:
`45310fc87a2ad58c2f5321bb801530e76366c06f0f293e304aee33ca54e2c084`.

Local evidence is ignored under `artifacts/`: `mantle-portable-final.log`,
`portable-checks.json`, `mantle-build-final.log`, `xcode-debug-build.log`,
`xcode-release-build.log`, `mantle-native-ui/`, `mantle-xcode-debug-ui/`,
`mantle-https/`, `mantle-tls-rejection/`, `mantle-measurements/` and the text-fill
standard-browser reference image. The earlier pre-`!important` measurement is
retained in `mantle-measurements-before-important/`. `mantle-evidence.json`
records final evidence hashes; `lightweight-engine.patch` preserves the source
patch against the preceding commit. Source, fixtures, the lockfile and build /
measurement scripts are tracked; native binaries and screenshots are not.

This historical baseline predates the wgpu port described above. Its measurements
exclude GPU-renderer costs. Distance-field text remains future work.

`fixtures/browser/text-fill/` is the requested acceptance fixture for
`background-clip: text`: gradient and local-PNG fills, solid controls, a
12/16/24/48/96 px corner/number ladder, Latin/Arabic/CJK shaping and a gradient
continuous across wrapped lines. It uses no JavaScript or remote assets.
Transparent fills are guarded by `@supports`, preserving readable solid fallback
in the current engine. The reference was visually checked in the Codex in-app
browser and captured as `artifacts/text-fill-browser-reference.jpg`. This is a
standard-browser reference, **not a Mantle GPU/text-fill pass**; native gradient,
image fill and clipping support remains pending.

### Remaining work and separate gates

Full inline formatting, nested scrolling, broad CSS, dynamic DOM creation,
JavaScript translation, web APIs, ordinary web application compatibility and
WALA remain unsupported. Native IME/assistive-technology/physical-device checks
need separate real user/hardware validation. The application currently runs in
one process; parser/layout work and trusted host calls are outside VM instruction
preemption. The new engine has not been built for iOS, run on a physical iPhone
or iPad, or established worldwide App Store eligibility. Those shipping gates
remain unresolved. No 10× JavaScript speedup is claimed.

## Standalone language milestone: historical baseline

The following language results precede document-mode integration. In particular,
total-created-task retention describes the CLI; the current document mode
reclaims unreachable completed tasks as described above.

The user approved expanding Rustscript into a strict TypeScript-like language
with a standalone compiler/CLI as its first milestone. That product decision
permits this language work independently of the blocked browser build. The
existing page-WASM ABI, capability broker, pinned Servo checkout, authentication
and WALA deployment are preserved. See [RUSTSCRIPT.md](RUSTSCRIPT.md) for the
supported syntax, concrete limits, host embedding contract and commands.

Implemented three dependency-free Rust crates (apart from their workspace
links): compiler, VM and CLI. Source is tokenized, parsed, name-resolved,
type-checked, lowered to typed register bytecode, and verified before execution.
Local types are inferred; parameters are annotated. Records are closed and
structural; arrays are homogeneous and fixed length. Functions, recursion,
lexical scopes, loops, mutations and async tasks execute in the CLI. The VM uses
explicit guest frames, cooperative scheduling and a tracing heap. It does not
invoke rustc or WASM at runtime.

The host boundary exposes typed scalar values and invocation-scoped completion
IDs. Diagnostics require `--allow-diagnostic`; this is test-harness authority,
not a browser permission grant. The standard host has bounded console capture
and timers. Fuel, heap, frame, register, task and wall-clock limits are enforced.
Compiler depth, token and structural-type metadata limits reject oversized
inputs. Completed tasks remain rooted until the invocation ends, so the task
limit counts total task creation. These controls do not establish a production
sandbox or a hard process-memory bound. Embedders must cancel an abandoned VM
and keep native host functions nonblocking.

### Actual validation

Final portable check runner, Rust 1.99.0 and Node 24.19.0 on the recorded macOS
arm64 host: **54 Rust tests and 4 Node tests passed**. Rust counts are 16 existing
portable tests, 16 compiler tests, 16 VM tests and 6 CLI integration tests.
Formatting, workspace Clippy with warnings denied, WASM release build, WASM
Clippy and the standalone native probe also passed. Final report timestamp:
`2026-10-06T13:05:05.352Z`.

Coverage includes source-order snapshots, record initializer order, lexical
shadowing/temporal dead zones, short-circuiting, type failures, forward and
recursive calls, async results, malformed bytecode, branch initialization,
source/depth/type-metadata limits, allocation/fuel/task/frame limits, timer
validation, scheduling fairness, cyclic heap tracing, suspended-task roots,
permission denial, cancellation and stale/cross-invocation completions. The
cyclic heap test constructs internal objects; recursive source types are not
part of this version.

Review caught and fixed unreachable-code fallthrough in generated bytecode and
failed host completions leaving an orphaned pending task. A separate execution
review compared 120 generated mutation-heavy numeric/array/record expressions
with Node; all outputs matched. This is a narrow semantic check, not general
JavaScript compatibility. The CLI examples exercise recursion, arrays, records,
concurrent timers and explicitly permitted diagnostics.

Local evidence is ignored under `artifacts/`: `rustscript-portable-final.log`,
`portable-checks.json`, benchmark JSON and execution-review reports. Checked-in
examples, paired benchmark sources, CLI tests and compiler/VM tests preserve the
reproduction path. Build products remain outside Git.

### Performance and remaining work

The release interpreter's first benchmark establishes a correctness/performance
baseline. It does **not** demonstrate a 10× execution-speed gain: the numeric,
record, array, allocation and diagnostic workloads execute substantially more
slowly than Node once warmed. Cold command-line runs are faster because launch
and source preparation costs differ. Neither measurement predicts browser
performance. The timer workload includes host timer scheduling.

Measurements use five warm-ups and twenty samples per workload, with checked
results, raw samples, median and spread. Warm Rustscript timing includes fresh
VM setup and bytecode verification; JavaScript timing covers repeated function
calls. Cold timing includes process launch, source loading/compilation and
output for both. The diagnostic JavaScript control is ordinary integer
arithmetic; it does not emulate or establish a native browser bridge.

Final release run on Apple M2 arm64, Node 24.19.0, recorded at
`2026-10-06T13:05:34.731Z`:

| Workload | Warm Rustscript / Node (ms) | Cold Rustscript / Node (ms) |
| --- | --- | --- |
| numeric | 5.933 / 0.065 | 7.995 / 27.447 |
| records | 7.297 / 0.019 | 9.395 / 27.286 |
| arrays | 3.677 / 0.026 | 5.794 / 28.680 |
| allocation | 1.626 / 0.011 | 3.672 / 27.372 |
| tasks | 15.343 / 13.171 | 17.532 / 42.331 |
| diagnostic | 1.885 / 0.010 | 3.904 / 26.878 |

Tested release binary SHA-256:
`ab09c4dc68d2a58caf4e1f14d746e777b984d6c4348e62781e81c5d877564f6f`.
Benchmark report SHA-256:
`897fa6239947cc7328497c1e51f20e4c4bf80905f487bd7ea02bfac35ab46376`.

At this earlier milestone, browser integration, DOM access, production sandboxing,
live-edit state migration and optimized compilation tiers remained future work.
The new subset document integration above now supplies its own DOM/UI host;
production sandboxing, migration and optimized tiers remain future work. The user also
selected a future JavaScript-to-Rustscript translation front end. It is not
implemented; translating JavaScript coercions, dynamic objects and async timing
will need explicit semantics and differential tests. Rustscript currently queues
async function bodies, whereas JavaScript begins running them synchronously up
to their first suspension.

## Historical Servo MacBook continuation: actual results

Mantle was cloned from main at `39669c9dabccfd3919562146a3df3559f456850e`
into an empty workspace, on branch `codex/macos-native-bridge`. AGENTS.md,
README.md, DESIGN.md, FEASIBILITY.md and MACBOOK_PLAN.md were read.

Machine: macOS 27.2 (`26B5091g`), arm64; Xcode 27.0 (`27A266a`), selected
developer directory `/Applications/Xcode.app/Contents/Developer`. Both pinned
Rust toolchains are installed: Mantle 1.99.0 and Servo 1.97.1. The default
remains stable 1.98.1. Checks used the bundled Node 24.19.0 rather than the
shell's Node 18.16.1. `uv` 0.12.23 is installed in ignored `artifacts/tools/`.

| Stage / check | Actual result |
| --- | --- |
| 1: macOS portable suite | **Passed**: original 16 Rust / 4 Node tests; 54 Rust / 4 Node tests at the standalone language milestone. Formatting, Clippy, WASM build and native probe passed |
| 1: pinned Servo source | **Passed**: clean sparse checkout at the exact pin, excluding `tests/wpt/`; full fetch was interrupted |
| 1: local Servo bootstrap/build | **Held for disk space**, not an observed compiler failure |
| 1: pinned CI engine / ordinary HTTPS | **Passed**: exact-revision upstream arm64 binary rendered example.com with valid certificate checking |
| 2: fixture in Servo | **Partial**: with explicit preferences, WebGPU clear, IndexedDB and worker passed; service worker failed; Rustscript unavailable |
| 2: WALA in Servo | **Partial / failed compatibility gate**: view-only UI and GPU diagnostics worked; storage/brush diagnostics failed; runtime errors; licensed editing/input/auth/collaboration pending |
| 3: core/compiler boundary | **Passed**: locked core tests and Clippy on 1.97.1, including reruns without the MSRV override |
| 3: engine-native imports / independent call-path proof | **Pending**: engine patch absent; unmodified CI binary has no Rustscript; native counters/debugger proof absent |
| 4: portable revocation regressions | **Passed**: pending activation cancellation, page-wide revocation, other-page isolation and epoch exhaustion |
| 4: real engine origin/lifecycle isolation | **Pending**: no browser regression run; core tests do not substitute for it |
| 5: iOS SDK header experiment | **Passed**: UIKit, Metal and BrowserEngineKit syntax-only probe with iOS 27.0 SDK, targeting arm64 iOS 17.4 |
| 5: iOS target routing | **Failed**: actual upstream `BuildTarget.from_triple("aarch64-apple-ios")` raises `Unknown build target aarch64-apple-ios`; native dependencies were not compiled |
| 5: iOS engine/JIT/process/signing/device execution | **Unproven**: native port remains unresolved; no signed engine or device run |
| 5: worldwide iOS shipping | **Blocked**: rechecked primary Apple routes do not establish the selected worldwide authorization |

### Implemented changes and verification

Only `rustscript-core` now declares MSRV 1.97.1. Workspace/SDK/guest and Servo
pins are unchanged; no native objects cross compiler versions.

The original Broker allowed an activation minted before `revoke(handle)` to
approve a new grant afterward. The regression reproduced this as
`Ok(Handle(4))` instead of `Err(ActivationRequired)`. Revoking a live handle now
invalidates pending activations for its page while preserving other grants.
New `Broker::revoke_page(PageToken)` cancels all page grants and pending
activations, including before the first approval. Backgrounding uses that path.
Epoch exhaustion destroys the page authority and tab association rather than
leaving an old activation reusable. Fresh trusted activation is still required
for subsequent approval.

Compiled-guest Node tests now check ABI mismatch calls `[1,0,0]`, missing
capability calls `[1,1,0]`, and exception propagation at each import without
later calls. These use JS mocks only to test guest control flow; their scope
does not include native authority or browser provenance.

Commands that passed:

```sh
cargo +1.97.1 test --locked -p rustscript-core --ignore-rust-version
cargo +1.97.1 clippy --locked -p rustscript-core --all-targets --ignore-rust-version -- -D warnings
# After changing only the core MSRV and fixing revocation:
cargo +1.97.1 test --locked -p rustscript-core
cargo +1.97.1 clippy --locked -p rustscript-core --all-targets -- -D warnings
node scripts/check.mjs # Node 24.19.0; workspace Rust 1.99.0
```

The final check runner includes the WASM build and standalone native probe.
The 1,006-byte guest returned 42 with exactly one successful ABI, capability
and addition call and consumed 1,533 fuel units. This remains **standalone
wasmi**, with `browserPageRuntimeVerified:false`. Guest SHA-256:
`30c62f17df4fed33efe25eada877c7111743e6982a2bc6bbdac52de5dd5de5df`.
The tested unmodified CI engine identity is recorded below. No engine patch exists yet.

The pinned mozjs 0.26.7 archive matched its Cargo.lock checksum
`3094c4ce633d65619a09165a480e3a14f70fc51347903422a5e10c0fcbf14dea`.
Its WASM example demonstrates `JS_DefineFunction` with a native callback.
This establishes a source-level registration candidate, not safe Servo caller
identity or lifecycle integration. A normal generated Navigator method requires
its receiver; the diagnostic imports must work as detached native references.
Owning/current realm alone must not authorize a borrowing document.
Servo's `incumbent_global()` calls SpiderMonkey's `GetScriptedCallerGlobal`
with an explicit settings-stack fallback; `maybe_entry_global()` offers a
separate entry identity. These are concrete inspection points for the next
engine experiment, but WASM and borrowed-reference behavior still needs runtime
verification. Private browsing state exists in the constellation; its transport
to the native binding and separate profile identity remain to be implemented.

The small iOS route experiment imported the unmodified pinned Python module
with its locked `toml` 0.9.2 and `packaging` 26.2 dependencies:

```sh
PYTHONPATH=vendor/servo/python artifacts/tools/bin/python -c \
  'from servo.platform.build_target import BuildTarget; BuildTarget.from_triple("aarch64-apple-ios")'
```

It exited 1 with the target error above. The same module's host control
returned `aarch64-apple-darwin` successfully. This is a target-factory experiment,
not an attempted full `mach` build or a native dependency/compiler failure.

Local evidence is ignored under `artifacts/`: `mac-baseline-final.txt`,
`portable-checks.json`, `portable-checks-final-console.log`,
`core-1.97-{test,clippy}-initial.log`, `core-1.97-{test,clippy}.log`,
`core-revoke-reproduction.log`, Servo fetch logs, SDK probe source/log and
Apple HTML snapshots. Toolchain installation logs include an initial duplicate
auto-install conflict and its successful repair; default selection was preserved.
WALA index, entry module, bindings and WASM were fetched and hashed separately
in `artifacts/evidence-manifest.json`; these observations do not identify its
source commit or guarantee an immutable deployment. WALA/authentication sources
and production deployment were not changed.
The iOS target error and successful host control are in
`artifacts/ios-build-route.log` and `ios-build-route-host-control.log`.

### Pinned CI browser runtime: actual stage 2 results

Local compilation remains held. Independently, the successful upstream
[Main push run 37446786061](https://github.com/servo/servo/actions/runs/37446786061)
for the exact pin supplied artifact `production-binary-macos-arm64`, ID
`11405566421`. Its ZIP SHA-256 matched the published artifact digest:
`0e4479af8186c7afc99002ac2b9714ddddd95fedf3c40886f8fe62c4fb4dea50`.
The arm64 `servoshell` reports `Servo 0.7.0-964981f4c`; binary SHA-256:
`8c602e2d61f77674b100cff313d5ca4a4914499c36499b040140b3a71e007ca0`.
This is an upstream CI binary, **not a locally compiled or patched engine**.

Headed WebDriver runs used a temporary profile, `--webdriver=7040`,
`--window-size=1100x800`, and `acceptInsecureCerts:false`. No certificate bypass
was enabled. The normal HTTPS page rendered and executed JavaScript. The
localhost fixture used HTTP loopback; it does not establish trusted HTTPS
Rustscript eligibility.

| Fixture check | Default preferences | Explicit preferences enabled |
| --- | --- | --- |
| WebGPU | Failed: navigator.gpu unavailable | Passed submission and visible mint clear |
| IndexedDB | Failed: indexedDB undefined | Passed round trip |
| Worker | Passed | Passed transferable buffer |
| Service worker | Unavailable | Failed: ready undefined; worker also reports self.clients undefined |
| Rustscript | Unavailable | Unavailable; browserPageRuntimeVerified:false |

The enabled run added only `--pref=dom_webgpu_enabled=true`,
`--pref=dom_indexeddb_enabled=true`, `--pref=dom_serviceworker_enabled=true`.
The pinned WebIDL comments out `ServiceWorkerContainer.ready` and
`ServiceWorkerGlobalScope.clients`, matching the fixture failures. WALA's
worker separately reports `caches.keys is not a function`. These observations
are reproducible blockers, not fixes or proof of complete service-worker support.

Default WALA loading stopped at its WebGPU guard. With preferences enabled,
its WASM editor booted, displayed the view-only licensing guard, and resized
from a 1100×748 to 1200×820 canvas. Screenshots were inspected. No sign-in,
license bypass, authenticated editing or collaboration was attempted.
`?diagnostics=1` completed with these actual reports:

- GPU paint conformance: **passed**, 36 cases, actual WebGPU readback against
  Rust CPU reference; maximum channel difference 1 with tolerance 2.
- Recovery storage: **failed**, `Recovery abort conformance failed`.
- Brush maker: **failed**, saved workspace invalid JSON (`expected value at line 1 column 1`).
- Media: PNG sequence, guide mix and cancellation **passed**; MP4 **skipped / unsupported**
  because VideoEncoder was unavailable. The reported media overall pass does
  not include successful MP4 export.

Logs also contain an initial module-evaluation error and Window-related WASM
panics (`eframe::web::now_sec` and `browser_io.rs:49`) during the subsequent
resize/navigation sequence. Their precise trigger/root cause is **not isolated**;
a changed canvas size does not prove stable redraw or safe document teardown.
The editor reported `GPU allocation validation pending`. Gate A compatibility
therefore remains unresolved despite the narrower GPU diagnostic pass.

The exercised WebDriver scripts are preserved as `scripts/servo-smoke.mjs`.
With the fixture server and the appropriate binary running, reproduce via:

```sh
node scripts/servo-smoke.mjs fixture default
node scripts/servo-smoke.mjs wala default
# Restart Servo with the three preferences and a separate temporary profile:
node scripts/servo-smoke.mjs fixture enabled
node scripts/servo-smoke.mjs wala enabled
node scripts/servo-smoke.mjs diagnostics enabled
```

Start the fixture with `node scripts/serve.mjs` after building the guest. Start
Servo with `--temporary-storage --config-dir=<disposable-directory>` and the
WebDriver/window flags above; append the three preferences for the enabled run.
Use Node 24 from the recorded runtime path. These scripts deliberately preserve
failed/unavailable report entries and screenshots; a completed script does not
mean all browser checks passed. JSON reports, screenshots, engine logs, retrieved
bundle hashes and CI provenance remain in ignored `artifacts/`.

### Concrete blockers and recovery

Disk space was initially 12 GiB, about 9 GiB after prerequisites and 7.5 GiB
after the CI runtime experiments. The user
selected freeing space before large engine builds, then confirmed they were
AFK and unable to do so. No existing user files were removed. Bootstrap,
macOS engine compilation and the second clean reproduction build are held.
Authentication, pen/touch and physical-device checks remain pending while AFK.

After storage is available, finish/expand the pinned checkout with
`git -C vendor/servo sparse-checkout disable`, then run
`node scripts/servo.mjs bootstrap` and `node scripts/servo.mjs build` using
the recorded Node and user-local uv paths. Inspect bootstrap's prerequisites;
privileged installs and Apple agreements still need human action.
Reproduce the CI ordinary-page and fixture results in the local build, then
minimize the WALA storage and Window failures before advancing Gate A. Implement
the detached native imports and engine-derived
caller/lifecycle authority; preserve a complete ordered patch in
`engine/patches/`, apply it to a second clean pinned checkout and rebuild.
No patch-application command was added before an actual engine patch exists.
See FEASIBILITY.md for the separate iOS assessment and source references.

## Implemented and exercised

- Rust WASM guest: exactly three `rustscript_v1` diagnostic imports, explicit ABI,
  capability and result failures, no generated JavaScript glue.
- Standalone native test bench: wasmi 2.0.0, no JavaScript or WASI, exact native
  call counters, import/type checks and bounded module/memory/table/fuel/stack limits.
- Native page authority: HTTPS origin normalization, separate profile/tab/page
  identity, top-level/foreground eligibility, one-use native activation, bounded
  ephemeral grants, revocation, replacement/close handling and buffer checks.
- Native callbacks use that authority. Their origin is artificial test-bench data;
  they do not prove browser identity extraction.
- Browser fixture, local server with optional TLS, and downloadable local evidence.
  Missing native imports fail visibly without a fallback.
- Pinned Servo checkout/build/run helper and portable check runner.

The Rust guest executed in the native test bench with result 42 and exactly one
native call per import. The test bench reports `browserPageRuntimeVerified:false`.
Portable test, formatting, native/WASM Clippy and WASM build results are recorded in
ignored artifacts by the check runner. Tests deliberately show that a JavaScript
mock can return 42 but cannot establish native browser evidence.

Earlier Windows portable run: 13 Rust tests and 3 Node tests passed; formatting and native/WASM
Clippy passed. The compiled guest was 1,006 bytes and consumed 1,533 fuel units in the
native bench. Browser fixture run in Chromium 154 on Windows passed WebGPU submission,
IndexedDB round trip, worker transfer and service-worker registration. The mint render
was visually present; physical display latency was not measured. Rustscript correctly
reported unavailable. These Chromium results are not Servo or Apple-device evidence.

## Not implemented or verified

| Required result | Status |
| --- | --- |
| Servo macOS browser build | Held for disk space on MacBook |
| WALA running in Servo | Partial view-only runtime; compatibility failures recorded above |
| Native imports inside Servo's page WASM runtime | Engine patch absent; Gate A unresolved |
| Engine-derived origin/profile identity | Pending realm integration; core tests alone insufficient |
| iOS/iPadOS engine port | Lightweight iPhone native execution/GPU checks pass above; full capability runtime and iPad remain pending |
| Worldwide iOS App Store eligibility | Blocked by current demonstrated route |
| ARKit, video/pose capture and WALA imports | Deferred until Gate A passes |
| Full browser shell, profiles UI, credentials and extensions | Deferred until Gate A passes |

No WALA source, authentication service or deployed bundle was changed for this
historical capability research. The lightweight Apple build/signing and iPhone
results are recorded above; device tracking, full Servo compatibility and App Store
acceptance remain unverified. See FEASIBILITY.md for actual source evidence.

## Next concrete MacBook task

After disk space is available, build the exact pin and minimize/retest the recorded
WALA failures. Then implement the minimal three-import native engine binding with realm
identity and independently recorded call counters. Use the SDK and core authority;
do not pass page-provided origin strings or install JavaScript forwarding closures.

Stop and report a failed gate before extending the product. A regional entitlement,
simulator, separate WASM interpreter or working WebKit message bridge does not
satisfy the selected worldwide page-runtime requirement.
