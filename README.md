# Mantle

A lightweight browser project built around **Rustscript**: a strict,
TypeScript-like language compiled to typed bytecode and executed by a stackless
Rust VM.

The current macOS prototype has its own bounded HTML/CSS document engine,
block/flex layout, native text input and document-owned scripting. It supports
an explicit subset of the web platform. General website compatibility, the
JavaScript-to-Rustscript translation bridge and iOS support are future work.

Public repository: [NOT-REAL-GAMES/Mantle](https://github.com/NOT-REAL-GAMES/Mantle).
See [implementation status](docs/STATUS.md) for verified results and limitations.

## Open in Xcode

On an Apple Silicon Mac with Xcode and Rustup installed:

```sh
open macos/Mantle.xcodeproj
```

Select the **Mantle** scheme and run. The project builds the pinned Rust engine,
links the native application and bundles the fixtures automatically. Debug and
Release configurations use their corresponding Cargo profiles. Local builds
use ad-hoc signing and do not require a development team.

The deployment target is macOS 14. Builds have been verified on the host recorded
in STATUS.md; other macOS versions and Intel Macs have not been tested.

## Build from the command line

Install Rustup and Node.js 22 or later. The checked-in toolchain pins Rust 1.99.0.
There are no npm dependencies.

```sh
node scripts/build-mantle.mjs
open artifacts/Mantle.app
```

The window provides an address bar, back/forward/reload, root scrolling, buttons
and native text fields. It accepts HTTPS and bundled fixture URLs. The default
counter page runs Rustscript directly in its document VM; the form demonstrates
input events, Unicode text and document mutation.

```sh
artifacts/Mantle.app/Contents/MacOS/Mantle --url https://example.com/
```

The HTML/CSS subset, resource limits and native embedding contract are documented
in [LIGHTWEIGHT_ENGINE.md](docs/LIGHTWEIGHT_ENGINE.md). This is a feasibility
prototype, not a general-purpose or security-hardened browser.

## Rendering direction

The next renderer is planned around `wgpu` for all page painting, with an
SDF-family glyph cache and MSDF under consideration for preserving sharp corners.
HTML/CSS layout and Rustscript execution stay on the CPU. Platform integration
continues to provide windowing, text shaping, input methods and accessibility.

The current measured prototype uses CoreGraphics/CoreText and native AppKit
controls; the GPU migration has not been implemented yet. Gradient-filled and
image-filled text using `background-clip: text` are the planned text-rendering
acceptance cases. They are not supported by the current painter. The new backend
will be compared against the recorded size, memory, startup and idle CPU baseline.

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
and benchmark methodology. JavaScript translation remains a separate future
front end with explicit compatibility rules and differential tests. A universal
10× speedup over JavaScript has not been demonstrated.

## Verify and measure

```sh
node scripts/check.mjs
MANTLE_REPORT_DIR="$PWD/artifacts/mantle-native-ui" \
  artifacts/Mantle.app/Contents/MacOS/Mantle --self-test
node scripts/measure-mantle.mjs
```

The portable runner checks Rust tests, formatting, Clippy, Node tests and the
preserved standalone WASM/native diagnostic probe. The native self-test records
AppKit actions and screenshots in the displayed window; inspect its JSON results.
The measurement runner records ten fresh launches plus separate 30-second blank
and counter idle samples. Builds, recordings, screenshots and local reports stay
outside Git under ignored `target/` and `artifacts/` directories.

The standalone WASM probe is separate research; it does not establish native
calls from a browser page's WASM runtime. Camera, tracking, video recording,
physical-device support and worldwide iOS distribution remain unverified gates.

## Repository contents

- `crates/mantle-engine`: HTML/CSS document, cascade, block/flex layout and display list.
- `crates/mantle-native`: document-owned Rustscript UI/event host and trusted C boundary.
- `crates/rustscript-compiler`: bounded parsing, type checking and bytecode compilation.
- `crates/rustscript-vm`: verified bytecode, tracing heap, cooperative tasks and limits.
- `crates/rustscript-cli`: language checking, execution and benchmark entry point.
- `macos/`: Xcode project, platform shell and native bridge header.
- `fixtures/browser/`: interaction, input, scrolling, image and renderer acceptance fixtures.
- `crates/rustscript-sdk`, `rustscript-core`, `bridge-probe`, `native-probe`: preserved capability-policy and WASM diagnostic research.
- `docs/`: current design, language/runtime contracts, measured results and historical evidence.

Start with [AGENTS.md](AGENTS.md) and [DESIGN.md](docs/DESIGN.md) before changing
the architecture. Keep measured results separate from plans and unsupported gates.

## License

MIT. Dependencies retain their respective licenses.
