# Mantle lightweight engine prototype

The user selected a new Rustscript-first engine in October 2026. This replaces
Servo as the active implementation path. The current browser accepts a small, explicit HTML/CSS/Rustscript subset plus
an experimental JavaScript frontend targeting the same VM. General website and
WALA compatibility remain unproven. [JAVASCRIPT.md](JAVASCRIPT.md) records the
JavaScript semantics, bounds and HTML5test acceptance work.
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
# Real Metal readback and programmatic actions without window presentation:
MANTLE_REPORT_DIR="$PWD/artifacts/mantle-offscreen" \
  artifacts/Mantle.app/Contents/MacOS/Mantle --offscreen-test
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
| `mantle-renderer` | Ordered wgpu/Metal page painter, texture uploads, recovery, capture and resource statistics |
| `macos/` | Window/history, HTTPS loading, CoreText measurement/shaping/glyph rasterization, GPU command assembly, nonpainting controls and accessibility |

html5ever 0.40.1, cssparser 0.38.0 and Taffy 0.14.0 are pinned. Taffy enables only
its tree, block, flex and content-size support. These are reusable parser/layout
libraries; the application does not link Servo, SpiderMonkey or a JavaScript
runtime. The renderer pins wgpu 29.0.4 with default features disabled and only
`std`, `parking_lot`, `metal` and `wgsl` enabled. The prototype uses one process
and the AppKit main thread. Process
isolation, hardened sandboxing and parallel layout are future work.

All calls for one C handle are serialized on that thread. The header describes
ownership: UTF-8 inputs live for the call; returned JSON strings must be freed
with `mantle_string_free`; native text callbacks cannot reenter the handle.
The C API is a trusted embedding API, never guest-callable arbitrary FFI.

`macos/MantleRenderer.h` defines a separate opaque renderer handle and commands
for ordered quads with geometry, clip, colors, border/radius and texture UVs.
The ABI creates/destroys renderers, uploads/removes textures, submits frames and
returns statistics, error strings and RGBA readbacks. Upload bytes are copied
during the call; returned strings and captures have matching free functions.
Swift owns the `CAMetalLayer` and destroys the renderer before releasing it.
These entry points are serialized on the main thread and are not page APIs.

## Supported document subset

HTML parsing uses html5ever recovery and recognizes containers, headings,
paragraphs, spans, links, PNG images, buttons, labels, checkboxes and text-like
inputs (`text`, `search`, `tel`, `url`, `email`). Values are document-owned,
sanitized by type and separate from default-value attributes. Email and URL
type mismatch, required/empty values, multiple email lists and custom validation
messages are implemented. Telephone strings intentionally have no universal
format constraint. Read-only and disabled states are enforced at the native
event boundary, including disabled fieldsets and their first-legend exception.
`validity` currently exposes `valueMissing`, `typeMismatch`, `customError` and
`valid`; `willValidate`, `validationMessage` and `setCustomValidity` are available.
Pattern/length constraints, form submission, synchronous `invalid` dispatch,
`checkValidity`/`reportValidity` and JavaScript selection APIs remain unsupported.
Unsupported pattern/length constraints produce explicit diagnostics/errors.
Text uses system fonts and CoreText Unicode shaping. Inputs are nonpainting
`NSView` responders implementing `NSTextInputClient`, with UTF-16 selection,
grapheme-safe editing, composition, clipboard operations, bounded undo and
horizontal scrolling. CoreText geometry drives both GPU text/selection/caret
and hit testing/IME candidate placement. Buttons and links also use nonpainting
responders. Controls retain identity across redraws, and accessible labels use `aria-label`, associated
`label`, text or placeholder. This is an accessibility foundation, not a full
accessibility conformance result.

A typed Rustscript document accepts one external
`<script type="application/rustscript" src="app.rts">`. The separate JavaScript
realm supports ordered inline/external classic scripts and dynamically inserted
classic scripts. Authored HTML event-handler attributes and parser-inserted
async/defer scripts remain explicit unsupported cases. Unknown HTML elements get a
generic block fallback with diagnostics. Password and other unsupported input
types are omitted rather than exposed as ordinary text fields. Their IDL `type`
falls back to `text`, and does not claim support for specialized controls.

Supported CSS includes tag/class/id/universal and descendant selectors, selector
lists, child/sibling combinators, `:checked`, specificity and source order,
`!important`, style attributes, block/flex/none and basic table display,
width/height and minimum/maximum dimensions, margin/padding, solid background
and text colors, uniform solid borders/radii, font size/weight/family, inherited
text alignment/direction/line-height, box sizing, flex
direction/wrapping/grow/shrink/basis/alignment and gaps. Lengths accept the
implemented `px`, `em`, `rem`, `vw`, `vh`, `vmin`, `vmax`, percentage, zero and
`auto` forms; colors accept short/long hex
and a small named-color set. Embedded and external styles retain DOM source
order even when external files arrive later. Important declarations override
normal declarations, including normal inline styles; inline important styles
win within the important tier. Case-insensitive and comment-separated priority
markers are supported. Unsupported declarations and
at-rules produce diagnostics; external fonts and CSS `url()` are not loaded.
See [CSS_SUPPORT.md](CSS_SUPPORT.md) for exact values and remaining gaps.
Styled native measurement and GPU painting share the same font-family,
alignment, writing direction and resolved line-height. The legacy four-argument
measurement entry point remains available to portable embedders.

`calc()` supports ordinary scalar/length arithmetic and a Mantle-specific
`calc({ ...; return value; })` Rustscript form. Its isolated pure evaluator has
separate budgets and cannot access the document VM or native capabilities.
Computed lengths preserve their percentage coefficient until layout supplies
the containing-box basis. See [CSS_CALC.md](CSS_CALC.md) for helpers, caching,
failure behavior and the distinction from full CSS math conformance.

Root vertical scrolling uses NSScrollView. `overflow:hidden` clips GPU content
and responder hit regions; nested `auto`/`scroll` is clipped with a diagnostic,
not an independent scrolling container. Basic tables, relative/absolute positioning,
visibility, width media queries and document-owned DOM mutation are implemented.
Full inline formatting, grid, full table formatting, fixed/sticky positioning,
generated content, other pseudo-classes and form submission remain unsupported.
Mixed inline content currently uses separate flow boxes with a diagnostic.
Images use explicit HTML/CSS dimensions, admitted PNG intrinsic dimensions when
provided, or a 320×180 fallback before metadata arrives. Page controls use the document's colors and fonts with
GPU focus/selection indicators; browser chrome keeps native AppKit appearance.

## Document scripting and lifecycle

The typed page API is documented in [RUSTSCRIPT.md](RUSTSCRIPT.md). It exposes
`ui.find`, `ui.setText`, `ui.setClass`, `ui.getValue`, `ui.setValue`,
`ui.nextEvent`, `text.number`, `text.concat`, console capture and bounded sleep.
Events are closed records containing `kind`, `target`, `value` and `key`.
There is no page host for diagnostic permissions, camera, tracking, recording,
files, network requests, process execution or arbitrary native calls.

A loaded document owns its VM and host. Element IDs include a generation and
are rejected after navigation or removal. Navigation start immediately cancels
the VM, clears page responders, cancels the outstanding network task/timer and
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

GPU drawing has separate invalidation: scrolling, exposure, texture uploads,
focus changes and caret blinking redraw the cached scene without calling
`mantle_frame`. Caret timers run only for a focused, visible insertion point in
the active window. Navigation cancels control timers, removes image textures
and clears glyph/shaping caches. Page VM construction is deferred until the first valid native frame, so native
loading or view activation cannot consume a script deadline before execution.
The 250 ms execution deadline and fuel limits remain unchanged.

## Resource policy and bounds

Only HTTPS and the bundled `mantle://fixture/` origin are navigable. HTTPS uses
URLSession's default certificate verification. Styles, scripts and images must
share the document's scheme, host and effective port. Redirect destinations are
checked before following them, with at most five redirects. Top-level HTTPS
navigation may change origin. Bundle paths are constrained to the fixture root,
including decoded traversal and symlink checks. There is no file URL loading.

| Resource | Bound |
| --- | --- |
| Native HTML response | 1 MiB encoded network body; bounded BOM/HTTP/meta decoding to at most 2 MiB UTF-8 |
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
| GPU uploaded texture storage / texture count | 64 MiB / 4,096, excluding frame targets and capture buffers |
| GPU commands per frame | 65,536 |
| Frame dimensions / total pixels | 8,192 per side / 16,777,216 pixels |
| Glyph atlas GPU storage | 16 MiB total coverage and color pages |
| CPU atlas pixels / renderer-retained upload sources | Equal to atlas storage / up to 64 MiB, counted separately |
| Retained shaping data | 4 MiB accounted cache |
| Text-input undo history | 64 steps per control |

The native loader rejects embedded NUL in text resources rather than silently
truncating them at the trusted C-string boundary. Native UI/event text also
rejects NUL. The native loader enforces tighter limits than the engine where shown. Bounds
reject work; they do not guarantee a fixed peak process-memory value. Trusted
host calls, parsing, layout and OS frameworks cannot be preempted by VM fuel.
The current process has no production browser sandbox. Do not use this
prototype for untrusted browsing with sensitive credentials.

## Current renderer: wgpu, raster atlases and spatial outlines

`wgpu` with the Metal backend is the sole page painter. Rust processes ordered
solid/rounded-border, PNG, coverage-glyph and color-glyph quads, batching adjacent
compatible commands without reordering them. Shaders use sRGB conversion and
premultiplied blending. AppKit handles browser chrome and the scroll document's
geometry; its `CAMetalLayer` remains viewport-sized regardless of page height.
Scroll offset and backing scale are applied to GPU submission, while responder
and accessibility coordinates stay in AppKit points.

CoreText supplies wrapping, shaping, glyph positions and resolved fallback
fonts. Visible runs populate lazy coverage atlases for ordinary glyphs and
color atlases for emoji. Coverage pages start at 1024² and color pages at
256², growing only when a larger glyph requires it. Entries include resolved font, glyph, scale and
fractional-pixel phase. Scale changes reset raster/shaping caches; unused pages
can be evicted, while pages used by the current frame remain pinned. Exhaustion
is reported rather than silently drawing a different backend. The current
raster cache performs no character prewarm.

Spatial font weights preserve reference shaping and use cached variable-font
outlines filled by the GPU. Variation-axis metadata is preloaded for default,
selected and fallback fonts; the bounded outline cache retains exact weights
and evicts old intermediate states. Relative geometry queries, typed relative
lengths, feedback rejection and the 100 Hz randomized weight fixture are
specified in [SPATIAL_TEXT.md](SPATIAL_TEXT.md).

Glyph textures have a 16 MiB budget, with equally sized CPU atlas pixels.
The renderer additionally retains copied upload bytes for device reconstruction,
including glyph pages and PNG textures. This is separate CPU storage, not part
of the atlas's GPU-byte count. Redundant decoded PNG objects are released after
upload. Skinny PNGs are tiled with filtering gutters to preserve pixel-only
admission despite GPU texture side limits. Retained shaping geometry is charged against 4 MiB. Renderer statistics
separate owned textures, buffers, retained sources, command bytes and capture
transients; swapchain allocation is not included in owned texture statistics.
These budgets do not bound total process or driver memory.

Hidden/zero-sized surfaces suspend drawing. Lost/outdated surfaces are
reconfigured; device failure permits one reconstruction attempt with retained
texture sources. Persistent failures appear in browser chrome. There is no
CoreGraphics page-painting fallback.

`fixtures/browser/gpu/index.html` exercises raster text, clipping, rounded
borders, PNGs and editing. Native checks cover GPU readback at 1×/2×, cache
eviction, Unicode editing and programmatic composition/caret geometry. Page
captures come from GPU readback instead of AppKit screenshots. Offscreen checks
exercise Metal rendering and native models without establishing visible surface
presentation, real IME interaction or accessibility conformance. The current
locked-session blocker and actual verification results are in
[STATUS.md](STATUS.md).

## Next text milestone: distance fields and filled text

Evaluate MSDF for scalable outline glyphs, retaining a color-texture path for
emoji. The planned prewarm covers available U+0000–U+07FF characters (one- or
two-byte UTF-8), skips control characters and missing mappings, and deduplicates
glyphs. Additional characters, fallback fonts and shaping-produced glyphs remain
on demand within a bounded cache. This prewarm and distance-field generation
are not implemented in the raster renderer.

Small-size legibility, antialiasing, complex scripts, selection, caret rendering,
clipping and Retina scale changes remain visual acceptance criteria. Compare
installed size, CPU/GPU memory, startup and idle CPU against the recorded
baseline; the port does not itself establish a performance improvement or alter
the JavaScript frontend and typed Rustscript page host.

The canonical acceptance document is `fixtures/browser/text-fill/index.html`.
It compares gradient and PNG fills against solid text, tests 12–96 px sizes and
sharp corners, includes Latin/Arabic/CJK shaping, and exercises one gradient
continuous across a wrapped text box. It uses standard `background-clip: text`
CSS behind `@supports` and keeps a readable solid fallback. The current native
painter does not pass the filled-text cases. Inspect them in a standard browser
as the reference, then compare actual GPU output at multiple backing scales.
Do not turn that reference capture into a native pass.

Primary references: [wgpu backends](https://github.com/gfx-rs/wgpu#supported-platforms)
and [MSDF generation](https://github.com/Chlumsky/msdfgen). The current renderer
does not pass the gradient/image-filled text milestone.

## Measurement and remaining gates

Targets balance installed bytes, memory, launch latency and idle CPU. They are
acceptance hypotheses, not measured claims: ≤64 MiB installed arm64 bundle,
≤64 MiB blank physical footprint, ≤96 MiB demo footprint, ≤500 ms median fresh
process launch to first paint, and <0.5% of one CPU core over 30 seconds idle.
Actual runs, scope and any failed targets are in [STATUS.md](STATUS.md).

After building the release bundle, `node scripts/measure-mantle.mjs` records ten
fresh counter launches and separate 30-second blank/counter idle samples under
ignored `artifacts/wgpu-measurements/`. It measures parent-process launch to
the first GPU submission timestamp, including loader time; this is not a
physical display-presentation timestamp and the runner does not flush OS
caches. Physical footprint uses `TASK_VM_INFO.phys_footprint`, not RSS or peak
allocation. Idle CPU counts user and system CPU as a percentage of one core.
`--startup-only` and `--metrics` are native measurement modes; set
`MANTLE_METRICS_SECONDS` to control the latter's idle sample (default 30).
`MANTLE_REPORT_DIR` selects the ignored output directory.

Current visible-window reports use `artifacts/wgpu-measurements/`;
`artifacts/mantle-measurements/` preserves the earlier renderer baseline.
`node scripts/measure-mantle.mjs --offscreen` runs Metal at 2× without window
presentation and saves `artifacts/wgpu-offscreen-measurements/`. Offscreen
measurements are labeled separately and do not verify surface performance.
Reports record VM frame calls, GPU submissions and resource statistics before
and after idle. Startup samples with zero idle duration are not CPU-idle tests.

The JavaScript translation frontend uses pinned, bounded Oxc parsing and a
verified dynamic instruction lane in the same VM. Differential tests compare
supported semantics with Node. Unsupported behavior remains explicit; translation
alone does not supply absent browser APIs or third-party services. Consult
[JAVASCRIPT.md](JAVASCRIPT.md) and STATUS.md before making compatibility claims.

The old page-WASM native-import proof, WALA compatibility and real browser
permission isolation remain unproven. This native Rustscript page VM is a new
execution path and supplies none of those results automatically. iOS builds,
physical devices, ARKit/video and worldwide distribution require separate
validation; no iOS shipping gate was cleared by this macOS prototype.
