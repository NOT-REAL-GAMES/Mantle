# Mantle lightweight engine prototype

The user selected a new Rustscript-first engine in October 2026. This replaces
Servo as the active implementation path. Existing websites and a future
JavaScript-to-Rustscript translator remain goals; the current browser accepts a
small, explicit HTML/CSS/Rustscript subset. It does not run JavaScript or WALA.
The earlier Servo and page-WASM work remains separate feasibility evidence.

## Build and run

An Apple Silicon Mac, macOS 14 or later, Xcode command-line tools, Node 22 or
later, and the repository's Rust 1.99.0 toolchain are required. There are no npm
dependencies. This build does not download or compile Servo.

```sh
node scripts/check.mjs
node scripts/build-mantle.mjs
open artifacts/Mantle.app
# Direct execution with a selected document:
artifacts/Mantle.app/Contents/MacOS/Mantle --url https://example.com
# Deterministic actions in the actual displayed AppKit window:
MANTLE_REPORT_DIR="$PWD/artifacts/mantle-self-test" \
  artifacts/Mantle.app/Contents/MacOS/Mantle --self-test
```

Alternatively, open `macos/Mantle.xcodeproj`, select the shared **Mantle** scheme
and run. Its build phase invokes the pinned Cargo toolchain, links the Rust
static library and bundles the same fixtures; no prior command-line app build
is required. Debug uses Rust's debug profile and Release uses its release
profile. The build phase prepends `~/.cargo/bin` to PATH and uses `rustup run`
with the version in `rust-toolchain.toml`.
Generated native products belong in Xcode DerivedData or ignored `artifacts/`.

```sh
xcodebuild -project macos/Mantle.xcodeproj -scheme Mantle \
  -configuration Debug -derivedDataPath artifacts/xcode build
```

The app is locally ad-hoc signed, not notarized or App Store signed. Builds,
reports and screenshots are ignored under `artifacts/`. Source, dependency lock,
fixtures, C header and build script are the reproducible implementation.

## Components

| Component | Responsibility |
| --- | --- |
| `mantle-engine` | html5ever tree builder, owned document, CSS cascade, Taffy block/flex layout, display list |
| `rustscript-compiler` | Bounded typed parsing and bytecode lowering, including typed host records |
| `rustscript-vm` | Stackless interpreter, tracing heap, resumable tasks and execution limits |
| `mantle-native` | Document-owned VM, UI/event host, cancellation and trusted C embedding boundary |
| `macos/MantleApp.swift` | Window, history/address bar, HTTPS resource loading, native controls, CoreText measurement/drawing and CoreGraphics painting |

html5ever 0.40.1, cssparser 0.38.0 and Taffy 0.14.0 are pinned. Taffy enables only
its tree, block, flex and content-size support. These are reusable parser/layout
libraries; the application does not link Servo, SpiderMonkey or a JavaScript
runtime. The prototype uses one process and the AppKit main thread. Process
isolation, hardened sandboxing and parallel layout are future work.

All calls for one C handle are serialized on that thread. The header describes
ownership: UTF-8 inputs live for the call; returned JSON strings must be freed
with `mantle_string_free`; native text callbacks cannot reenter the handle.
The C API is a trusted embedding API, never guest-callable arbitrary FFI.

## Supported document subset

HTML parsing uses html5ever recovery and recognizes containers, headings,
paragraphs, spans, links, PNG images, buttons, labels and `input type=text`.
Text uses system fonts and CoreText Unicode shaping. Inputs use NSTextField,
including its field editor, selection and composition handling. Controls retain
identity across redraws, and accessible labels use `aria-label`, associated
`label`, text or placeholder. This is an accessibility foundation, not a full
accessibility conformance result.

One external `<script type="application/rustscript" src="app.rts">` owns the
document script. Multiple scripts, inline scripts, JavaScript and HTML event
handler attributes are diagnosed and not executed. Unknown HTML elements get a
generic block fallback with diagnostics. Password and other unsupported input
types are omitted rather than exposed as ordinary text fields.

Supported CSS includes tag/class/id/universal and descendant selectors, selector
lists, specificity and source order, `!important`, style attributes, block/flex/none display,
width/height and minimum/maximum dimensions, margin/padding, solid background
and text colors, uniform solid borders/radii, font size/weight, box sizing,
flex direction/wrapping/grow/shrink/basis/alignment and gaps. Lengths accept the
implemented `px`, percentage, zero and `auto` forms; colors accept short/long hex
and a small named-color set. Embedded and external styles retain DOM source
order even when external files arrive later. Important declarations override
normal declarations, including normal inline styles; inline important styles
win within the important tier. Case-insensitive and comment-separated priority
markers are supported. Unsupported declarations and
at-rules produce diagnostics; external fonts and CSS `url()` are not loaded.

Root vertical scrolling uses NSScrollView. `overflow:hidden` clips painted
content and native controls; nested `auto`/`scroll` is clipped with a diagnostic,
not an independent scrolling container. Full inline formatting, grid, tables,
positioning, generated content, responsive media rules, pseudo-classes, form
submission, dynamic DOM creation and web platform APIs are not implemented.
Mixed inline content currently uses separate flow boxes with a diagnostic.
Images use explicit HTML/CSS dimensions or a 320×180 default, not decoded
intrinsic-size reflow. Native controls use system appearance.

## Document scripting and lifecycle

The typed page API is documented in [RUSTSCRIPT.md](RUSTSCRIPT.md). It exposes
`ui.find`, `ui.setText`, `ui.setClass`, `ui.getValue`, `ui.setValue`,
`ui.nextEvent`, `text.number`, `text.concat`, console capture and bounded sleep.
Events are closed records containing `kind`, `target`, `value` and `key`.
There is no page host for diagnostic permissions, camera, tracking, recording,
files, network requests, process execution or arbitrary native calls.

A loaded document owns its VM and host. Element IDs include a generation and
are rejected after navigation or removal. Navigation start immediately cancels
the VM, clears native controls, cancels the outstanding network task/timer and
invalidates asynchronous callbacks before the replacement document is fetched.
Reload/back/forward load fresh documents. Input updates both the native control
and the document model; admission failures preserve the last accepted value.

A frame performs at most eight scheduling quanta, then returns to AppKit.
Runnable tasks request another main-queue turn. Sleeping tasks use a one-shot
native timer. `ui.nextEvent` suspends until input; no polling timer is used while
idle. Layout is regenerated only when the document or viewport changes.
Completed task slots/results are reclaimed when unreachable in document mode.
Execution fuel/deadlines reset only when an external completion wakes a
quiescent VM; other runnable work cannot use events to evade those limits.

## Resource policy and bounds

Only HTTPS and the bundled `mantle://fixture/` origin are navigable. HTTPS uses
URLSession's default certificate verification. Styles, scripts and images must
share the document's scheme, host and effective port. Redirect destinations are
checked before following them, with at most five redirects. Top-level HTTPS
navigation may change origin. Bundle paths are constrained to the fixture root,
including decoded traversal and symlink checks. There is no file URL loading.

| Resource | Bound |
| --- | --- |
| Native HTML response | 1 MiB, UTF-8 |
| Standalone engine HTML / retained DOM text and attributes | 2 MiB |
| Document nodes / depth / external resources | 10,000 / 128 / 256 |
| CSS total, including inline styles | 256 KiB |
| CSS rules / declarations per rule | 1,024 / 128 |
| CSS declaration name / value bytes | 128 / 1,024 |
| CSS byte-weighted matching/cascade budget per layout | 2,000,000 |
| Native script or stylesheet response | 256 KiB each |
| PNG encoded bytes | 1 MiB each |
| PNG pixels | 4 million each, 8 million total unique cached images |
| Bytes received per navigation, including failed resources | 8 MiB |
| Request / resource timeout | 20 / 30 seconds |
| Guest event queue / text / key | 64 / 8,192 bytes / 64 bytes |
| VM activation fuel / quantum / frame-turn quanta | 200,000 / 1,024 / 8 |
| VM live frames / tasks / registers / accounted heap | 128 / 128 / 20,000 / 8 MiB |
| Active VM deadline / timer duration | 250 ms / 30 seconds |

The native loader rejects embedded NUL in text resources rather than silently
truncating them at the trusted C-string boundary. Native UI/event text also
rejects NUL. The native loader enforces tighter limits than the engine where shown. Bounds
reject work; they do not guarantee a fixed peak process-memory value. Trusted
host calls, parsing, layout and OS frameworks cannot be preempted by VM fuel.
The current process has no production browser sandbox. Do not use this
prototype for untrusted browsing with sensitive credentials.

## Next renderer direction: wgpu and distance-field text

The user has proposed making `wgpu` the sole page-painting backend, with an
SDF-family text renderer. This is the next architectural direction; the current
verified application still paints through CoreGraphics/CoreText and native
AppKit controls. It does not yet link `wgpu` or generate distance-field atlases.
The existing display-list/document boundary is the starting point for that port.

The proposed pipeline keeps HTML/CSS layout and Rustscript on the CPU, then
submits page boxes, images, controls and glyphs through `wgpu`. Window creation,
IME integration and accessibility remain platform responsibilities. Core Text
can initially supply shaped glyph IDs, positions and system-font fallback;
shaped runs would feed a bounded glyph cache and GPU drawing pipeline.

Evaluate MSDF for scalable outline glyphs because multiple channels improve
corner reconstruction over a single distance field. Generate/cache glyphs on
demand, cap atlas memory and evict unused pages. Color glyphs such as emoji need
a color-texture path; all final page painting can still go through `wgpu`.
Small-size legibility, antialiasing, complex scripts, selection, caret rendering,
clipping and Retina scale changes need visual acceptance tests. Preserve
invalidation-driven drawing and compare installed bytes, CPU/GPU memory,
startup and idle CPU against the recorded native baseline before claiming an
improvement. This renderer work does not change the future JavaScript translator
or the typed Rustscript page host.

The canonical acceptance document is `fixtures/browser/text-fill/index.html`.
It compares gradient and PNG fills against solid text, tests 12–96 px sizes and
sharp corners, includes Latin/Arabic/CJK shaping, and exercises one gradient
continuous across a wrapped text box. It uses standard `background-clip: text`
CSS behind `@supports` and keeps a readable solid fallback. The current native
painter does not pass the filled-text cases. Inspect them in a standard browser
as the reference, then compare actual GPU output at multiple backing scales.
Do not turn that reference capture into a native pass.

Primary references: [wgpu backends](https://github.com/gfx-rs/wgpu#supported-platforms)
and [MSDF generation](https://github.com/Chlumsky/msdfgen). No GPU port or text-quality
result is claimed by the current measurements.

## Measurement and remaining gates

Targets balance installed bytes, memory, launch latency and idle CPU. They are
acceptance hypotheses, not measured claims: ≤10 MiB installed arm64 bundle,
≤64 MiB blank physical footprint, ≤96 MiB demo footprint, ≤500 ms median fresh
process launch to first paint, and <0.5% of one CPU core over 30 seconds idle.
Actual runs, scope and any failed targets are in [STATUS.md](STATUS.md).

After building the release bundle, `node scripts/measure-mantle.mjs` records ten
fresh counter launches and separate 30-second blank/counter idle samples under
ignored `artifacts/mantle-measurements/`. It measures parent-process launch to
native first-paint timestamps, including loader time; it does not flush OS
caches. Physical footprint uses `TASK_VM_INFO.phys_footprint`, not RSS or peak
allocation. Idle CPU counts user and system CPU as a percentage of one core.
`--startup-only` and `--metrics` are native measurement modes; set
`MANTLE_METRICS_SECONDS` to control the latter's idle sample (default 30).
`MANTLE_REPORT_DIR` selects the ignored output directory.

The JavaScript translation bridge remains a separate future front end. It must
preserve or explicitly reject dynamic JavaScript behavior and async timing;
translation alone will not supply DOM APIs, layout compatibility or third-party
packages. Start with differential tests for a declared JavaScript subset and
keep translated code within the same document host/lifecycle limits.

The old page-WASM native-import proof, WALA compatibility and real browser
permission isolation remain unproven. This native Rustscript page VM is a new
execution path and supplies none of those results automatically. iOS builds,
physical devices, ARKit/video and worldwide distribution require separate
validation; no iOS shipping gate was cleared by this macOS prototype.
