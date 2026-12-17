# Mantle

A lightweight browser project built around **Rustscript**: a strict,
TypeScript-like language compiled to typed bytecode and executed by a stackless
Rust VM.

The macOS and iPhone prototypes share a bounded HTML/CSS document engine,
block/flex/basic table layout, `wgpu` page rendering and
document-owned scripting. It supports
an explicit subset of the web platform. General website compatibility and
full mobile input parity remain future work. An experimental JavaScript frontend now
compiles classic scripts and dependency-free modules into verified compatibility bytecode in the same Rustscript
VM; its supported semantics and HTML5test acceptance status are recorded in
[JavaScript compatibility](docs/JAVASCRIPT.md).

Public repository: [NOT-REAL-GAMES/Mantle](https://github.com/NOT-REAL-GAMES/Mantle).
See [implementation status](docs/STATUS.md) for verified results and limitations.

## Linux

```sh
python3 tools/prepare-js-parser.py
cargo build --release --locked -p mantle-linux
./target/release/mantle                                   # Vulkan window (Wayland/X11)
./target/release/mantle --headless mantle://fixture/javascript/index.html
./target/release/mantle --click "Add one" mantle://fixture/counter/index.html
```

The Linux host (`crates/mantle-linux`) drives the same Rust core as the Apple
apps: pure-Rust HTTPS, Linux text metrics, a Vulkan `wgpu` surface and a headless
runner. JavaScript still runs only as Rustscript compatibility bytecode. See
[Linux](docs/LINUX.md) for packages, controls and limits.

## Open in Xcode

On an Apple Silicon Mac with Xcode and Rustup installed:

```sh
open Mantle.xcworkspace
```

Select **Mantle** for macOS or **Mantle-iOS** for iPhone. One project builds the pinned Rust engine,
links the native application and bundles the fixtures automatically. Debug and
Release configurations use their corresponding Cargo profiles. Local builds
use ad-hoc signing on macOS; a physical iPhone needs a development team.

For iPhone setup, install the pinned Rust iOS target and select the paired physical
device. Native builds run serially on the 8 GiB development Mac; do not start a
simulator unless explicitly requested. See [iPhone build and device setup](docs/IOS.md). Shared Apple code
lives in `apple/Shared`; AppKit and UIKit shells use the same Rust engine.

The deployment targets are macOS 14 and iOS 17. Builds have been verified on the host recorded
in STATUS.md; other macOS versions and Intel Macs have not been tested.

## Build from the command line

Install Rustup and Node.js 22 or later. The checked-in toolchain pins Rust 1.99.0.
There are no npm dependencies.

```sh
node scripts/build-mantle.mjs
open artifacts/Mantle.app
```

The window provides an address bar, back/forward/reload, root scrolling, buttons
and editable text. It accepts HTTPS and bundled fixture URLs. The default
counter page runs Rustscript directly in its document VM; the form demonstrates
input events, Unicode text and document mutation.

`mantle://fixture/test262/index.html` runs all 80,410 pinned Test262 ES2025 variants
live in fresh Rustscript VM realms. Choose **Run suite** to see progress and
pass, fail, unsupported, resource, timeout and runner-error counts. Stop keeps
partial results; navigating away cancels execution. Filter non-passes and page
through individual diagnostics. The counter fixture links to this page.

The app bundles the unchanged test sources and license as a 7.5 MiB gzip package.
Prepare once with `node tools/test262-es2025/prepare.mjs`; normal builds reuse
the cache after verifying its complete pinned content. Rust validates and streams
the package without materializing a 105 MiB inflated file. See
[the Test262 runner guide](tools/test262-es2025/README.md) for evidence and limits.

The current conformance target is **ECMAScript 2025**. The [ES2025 workflow](tools/test262-es2025/README.md)
pins modern Test262, audits edition scope, and runs strict/sloppy variants with
separate harness scripts. Async/module/host limitations are reported explicitly;
ES2025 parity is not established.
The archived [ES5 workflow](tools/test262/README.md) remains reproducible separately.

`mantle://fixture/generated-content/index.html` starts with an empty body. An
external JavaScript module creates the content and adds cards through a button
callback. Promises and ordinary async functions execute in the Rustscript VM.
Module imports and general website compatibility remain work in progress.

`mantle://fixture/components/index.html` builds cards through JavaScript classes
and a live stylesheet. Its button adds another card and changes their colors.

`mantle://fixture/inline-layout/index.html` exercises inline-block wrapping,
floated navigation, clearing, and a translated JavaScript button callback.

```sh
artifacts/Mantle.app/Contents/MacOS/Mantle --url https://example.com/
```

The [CSS essentials](docs/CSS_SUPPORT.md) include text alignment, font-family
fallback, line height and font/viewport-relative lengths. Open
`mantle://fixture/css-essentials/index.html` to inspect them. Resource limits and
the native embedding contract are documented in
[LIGHTWEIGHT_ENGINE.md](docs/LIGHTWEIGHT_ENGINE.md). This is a feasibility
prototype, not a general-purpose or security-hardened browser.

Mantle also extends `calc(...)` with pure Rustscript blocks: functions, loops,
branching and recursion can return a CSS length or number. Ordinary calculations
such as `calc(100% - 2rem)` retain their containing-box percentage basis.
See [programmable calculations](docs/CSS_CALC.md) and
`mantle://fixture/calc/index.html` for syntax, execution limits and examples.

[Spatial text](docs/SPATIAL_TEXT.md) adds numeric variable-font weights,
`vrel`/`drel`/`erel` coordinate queries and typed relative lengths, with explicit
layout feedback-loop rejection. Open `mantle://fixture/spatial/index.html` for
thin-to-bold text, a clock-driven weight effect and editable variable text.
`mantle://fixture/weight-stress/index.html` randomizes eleven weight stops every
1/240 second (240 Hz) using a reproducible seed.

## Rendering

All page pixels go through **wgpu 29.0.4 with the Metal backend**: boxes, borders,
PNGs, text, buttons, input selection, composition underlines and caret. The GPU
surface is viewport-sized. Layout and Rustscript stay on the CPU; AppKit provides
Mac window chrome, scrolling, event routing, input methods and accessibility.
UIKit provides iPhone chrome, touch scrolling, accessibility and nonpainting
page text responders. Text, search, telephone, URL and email inputs share
document-owned values and GPU painting. Email/URL validity, required fields,
multiple email addresses, read-only and disabled states are supported within the
document subset. New iPhone editing work still awaits physical-device validation.

CoreText shapes text using system fonts. Stable glyphs use bounded coverage/color
atlases; spatial weights use on-demand font outlines filled by the GPU.
On macOS, page controls are nonpainting responders, including a
custom `NSTextInputClient`; they do not put native control pixels above the GPU
surface. Drawing responds to invalidation, and caret blinking does not advance
the VM. Renderer failures are reported in the browser chrome.

SDF/MSDF text and gradient/image fills using `background-clip: text` remain the
next milestone. The current raster cache fills on demand; it does not prewarm
characters. The proposed MSDF cache will prewarm available printable characters
in U+0000–U+07FF, deduplicate glyphs, and fill additional shaped glyphs on demand.
The `text-fill` fixture supplies the future filled-text acceptance cases.
The installed application target is **64 MiB**.

Open **Mantle → Settings…** (`⌘,`) to enable **Show FPS counter**. The saved
setting shows a counter at the bottom center of the window. On iPhone, use the
gear-shaped Settings button. It measures submitted
GPU page frames over the last second, falls to zero on idle pages, and does not
request page redraws. It does not measure physical display presentation.

See [STATUS.md](docs/STATUS.md) for measurements and separate offscreen GPU,
visible-window and physical-interaction results.

## Rustscript

Rustscript supports typed functions, lexical variables, records, arrays,
conditionals, loops and cooperative async tasks. The browser host exposes typed
document operations and events. It has no guest filesystem, arbitrary FFI or
ambient networking API.

```sh
cargo run --locked -p rustscript-cli -- check examples/rustscript/basics.rts
cargo run --locked -p rustscript-cli -- run examples/rustscript/basics.rts
cargo run --locked --release -p rustscript-cli -- bench
```

See [RUSTSCRIPT.md](docs/RUSTSCRIPT.md) for syntax, host APIs, execution limits
and benchmark methodology. The experimental [JavaScript frontend](docs/JAVASCRIPT.md)
uses the same VM with explicit compatibility rules and differential tests. A universal
10× speedup over JavaScript has not been demonstrated.

## Verify and measure

```sh
node scripts/check.mjs
MANTLE_REPORT_DIR="$PWD/artifacts/mantle-native-ui" \
  artifacts/Mantle.app/Contents/MacOS/Mantle --self-test
node scripts/measure-mantle.mjs
# GPU verification without presenting a native window:
MANTLE_REPORT_DIR="$PWD/artifacts/mantle-offscreen" \
  artifacts/Mantle.app/Contents/MacOS/Mantle --offscreen-test
node scripts/measure-mantle.mjs --offscreen
```

The portable runner checks Rust tests, formatting, Clippy, Node tests and the
preserved standalone WASM/native diagnostic probe. The native self-test exercises
programmatic AppKit actions and captures page pixels through GPU readback;
inspect its JSON results. The `gpu` fixture covers raster text, clipping, borders,
images and editable text. Offscreen mode uses real Metal at 2× by default, but
does not verify `CAMetalLayer` presentation, visible-window performance or human
keyboard/IME interactions. Visible surface submissions and programmatic window
actions now pass on the development host. The startup Rustscript timeout caused by native work before the first VM frame
is corrected without raising execution limits; see STATUS.md for its regression
and device results. Genuine execution-budget failures remain visible.

The measurement runner records ten fresh launches plus separate 30-second blank
and counter idle samples, with VM frame counts and GPU resource/submission
statistics. Builds, captures and local reports stay outside Git under ignored
`target/` and `artifacts/` directories.

The standalone WASM probe is separate research; it does not establish native
calls from a browser page's WASM runtime. Camera, tracking, video recording,
physical-device support and worldwide iOS distribution remain unverified gates.

## Repository contents

- `crates/mantle-engine`: HTML/CSS document, cascade, block/flex layout and display list.
- `crates/mantle-css-calc`: bounded, pure Rustscript evaluation of CSS arithmetic and programmable calculations.
- `crates/mantle-native`: document-owned Rustscript UI/event host and trusted C boundary.
- `crates/mantle-renderer`: ordered `wgpu` page rendering (Metal on Apple, Vulkan on Linux), bounded GPU resources and trusted native renderer ABI.
- `crates/mantle-linux`: Linux host and `mantle` binary — HTTPS fetching, text metrics, Vulkan window shell and headless runner.
- `crates/rustscript-compiler`: bounded parsing, type checking and bytecode compilation.
- `crates/rustscript-vm`: verified bytecode, tracing heap, cooperative tasks and limits.
- `crates/rustscript-cli`: language checking, execution and benchmark entry point.
- `Mantle.xcworkspace`: shared Mac/iPhone Xcode entry point.
- `apple/Shared/`: CoreText, GPU helpers, bounded loader and canonical C bridge headers.
- `apple/build-rust.sh`: pinned platform-specific Rust build phase.
- `macos/`: AppKit shell and the single Xcode project.
- `ios/`: UIKit scene lifecycle, native chrome, touch scrolling and GPU canvas.
- `fixtures/browser/`: interaction, input, scrolling, image and renderer acceptance fixtures.
- `crates/rustscript-sdk`, `rustscript-core`, `bridge-probe`, `native-probe`: preserved capability-policy and WASM diagnostic research.
- `docs/`: current design, language/runtime contracts, measured results and historical evidence.

Start with [AGENTS.md](AGENTS.md) and [DESIGN.md](docs/DESIGN.md) before changing
the architecture. Keep measured results separate from plans and unsupported gates.

## License

MIT. Dependencies retain their respective licenses.
