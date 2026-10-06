# Mantle implementation status

Date: 2026-10-06. Current continuation: shared macOS/iPhone arm64 prototype. The earlier Windows
baseline is retained below; it does not establish Servo or Apple runtime support.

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
