# iPhone prototype

Open the repository-root `Mantle.xcworkspace`. It uses one Xcode project and two
schemes: **Mantle** for macOS and **Mantle-iOS** for iPhone. Both targets share the
Rust engine, Rustscript VM, native C bridge and `wgpu` renderer. Sources in
`apple/Shared` provide scene decoding, resource loading, CoreText shaping, font
variation/outline caches and GPU submission. Native shells remain in `macos` and
`ios`; this port does not fork the browser engine.

The iOS deployment target is **iOS 17 or later, arm64**. Simulator builds currently
require an Apple Silicon Mac. Intel simulators are outside this prototype.

**Use the physical iPhone whenever it is available.** The development Mac has
8 GiB of RAM; simulator testing was stopped at the user's request. Do not start a
simulator automatically or substitute one when the phone is unavailable. Keep
build concurrency at one job and report unavailable physical checks as pending.

## Build setup

Install Xcode and its iOS platform support, then run these commands from the
repository root using the pinned Rust toolchain:

```sh
rustup toolchain install 1.99.0 --profile minimal
rustup target add --toolchain 1.99.0 aarch64-apple-ios
open Mantle.xcworkspace
```

Select **Mantle-iOS**, then the connected iPhone as the run destination. Xcode's `apple/build-rust.sh` phase builds the appropriate
native archive and copies the browser fixtures. Device and simulator artifacts
remain separate under `target/aarch64-apple-ios` and
`target/aarch64-apple-ios-sim`; dependencies and `Cargo.lock` remain shared. Debug
and Release use their respective Cargo profiles. The shared build phase defaults
to one Cargo job. Generated builds stay out of Git.

For a physical phone, sign into your Apple Account in Xcode Settings. Select the
**Mantle-iOS** target's **Signing & Capabilities**, enable automatic signing and
choose your development team. Connect and unlock the phone, accept its trust
prompt, and let Xcode finish pairing/preparing it. Select that phone and press
Run. See Apple's [device and simulator setup](https://developer.apple.com/documentation/xcode/running-your-app-on-simulated-or-physical-devices).

Development installation also requires **Settings → Privacy & Security →
Developer Mode** on the phone. Enable it, restart and confirm when prompted. If
the option is absent, complete Xcode pairing first. See Apple's
[Developer Mode instructions](https://developer.apple.com/documentation/xcode/enabling-developer-mode-on-a-device).

The intended test phone is the user's **iPhone 15 Pro Max** (reported as iOS 27.2).
The connected device currently reports **iOS 27.0, build 24A435**, and the Mac has
the **iOS 27.0 SDK**. The deployment target, SDK and
phone OS are separate versions; confirm that Xcode recognizes the phone as a
supported run destination. Do not infer device compatibility from a simulator
build. Actual build, simulator and physical-phone results belong in
[STATUS.md](STATUS.md).

## Reproduce physical iPhone checks

With the phone connected, unlocked and ready in Xcode:

```sh
xcrun devicectl list devices
node scripts/check-ios.mjs --device YOUR-IPHONE-UDID-OR-COREDEVICE-UUID
```

The runner builds **Mantle-iOS Debug** in `artifacts/xcode` with one Xcode,
Swift and Cargo build job. It uses the project's local automatic signing team
and allows Xcode to update provisioning, installs only Mantle, and launches
`--self-test` on the selected phone. It does not change the signing team or
start a simulator. Configure signing in Xcode first; build/signing, installation
and device-availability errors remain visible in the logs.

Use `--configuration Release` for Release or `--skip-build` to reuse the selected
configuration's existing signed app. Reports default to
`artifacts/ios-device-checks`; override this with `--output PATH`.

A report matching the new run's UUID must arrive within 120 seconds. The app
receives `--self-test-run-id UUID`; the runner checks its `runID` field instead
of depending on host/device clock synchronization or accepting an old report.
Only GPU PNG captures listed as successfully written in that report are copied,
along with the JSON report and bounded command logs. Copies are limited to
32 MiB per artifact and 128 MiB total. `runner.json` records the result and the
artifacts copied this run; failures return a nonzero exit code. Older PNGs in the
output directory may remain, so use that manifest when reviewing results.
Mantle stays installed for inspection.

For the optional drawable-pool comparison, run:

```sh
node scripts/check-ios.mjs --device YOUR-IPHONE-UDID-OR-COREDEVICE-UUID --configuration Release --drawable-ab --output artifacts/ios-drawable-ab
```

This diagnostic samples the same visible animated spatial paragraph for three
seconds with two drawables and then three, warming up for 300 ms before each.
It restores the original count afterward and leaves production buffering and
refresh-rate hints unchanged. The report includes callback intervals, drawable
acquisition time, GPU submissions, counter agreement, and an approximate extra
BGRA8 drawable payload (width × height × 4 bytes), separate from owned-resource
statistics. The effect clock is 240 Hz; each display callback samples the current
state without queuing missed updates. These timings do not measure physical
presentation. `--drawable-ab` and `--html5test` are mutually exclusive because
they exercise separate fixtures. The optional comparison has a 45-second app
harness deadline; the runner retains its 120-second report timeout.

These tests establish native self-test execution and GPU readback on the selected
phone. Physical touch, keyboard/IME parity, visible presentation and sustained
performance still require separate checks. Passing a device self-test does not
mean those checks passed.

## Optional simulator checks

Simulator testing is currently suspended on this 8 GiB Mac. If the user later
requests it explicitly, install the Rust `aarch64-apple-ios-sim` target and select
an already installed, already booted iPhone simulator:

```sh
node scripts/check-ios.mjs --simulator YOUR-SIMULATOR-UUID
```

This path uses the same run-ID validation and writes to
`artifacts/ios-simulator-checks` by default. The runner accepts exactly one of
`--device` and `--simulator`; it never creates, boots, downloads or deletes a
simulator. Simulator results remain separate from physical-phone validation.

## First milestone

The initial port covers bundled fixtures, HTTPS navigation, button/link taps,
native touch scrolling, GPU page painting and spatial variable-font effects.
The gear-shaped Settings button toggles a saved FPS counter at the bottom center;
it counts GPU submissions, which may differ from displayed frames.

The viewport-sized Metal surface is fixed beneath the transparent native scroll
view. Only responder/accessibility geometry moves with the full-height document;
GPU commands receive the current scroll offset. A common-mode display link
coalesces updates and remains alive throughout dragging and deceleration. Clean
ticks do no painting or VM work, and the final offset is drained before the link
stops. Statistics distinguish link starts/stops, clean ticks and GPU submissions.
The screen's maximum refresh rate is requested as a preference, not a guaranteed
presentation rate. Zero submissions after scrolling stops is expected.
The iOS Metal surface uses three reusable drawables (wgpu frame latency 2),
allowing rendering to overlap presentation. The physical two-versus-three
comparison removed a 60 FPS drawable-acquisition bottleneck; the spatial effect
clock now runs at 240 Hz, with each display callback sampling the current state.
This adds one viewport-sized drawable to presentation memory, not to the installed app or glyph cache.

The physical fixture self-test includes a bounded three-second sample on the
animated spatial paragraph and the randomized weight-stress paragraph. It correlates display-link callbacks and target
periods, renderer submission counters, meter notifications and visible FPS
labels, alongside render-path wall time and power/thermal state. Timing is
enabled only during this diagnostic; no refresh-rate policy is changed. These
measurements do not establish the panel's physical presentation rate. See
`ios_spatial_frame_cadence` in the self-test report and [STATUS.md](STATUS.md)
for actual measured results.

Start with `mantle://fixture/counter/index.html`, then try `scroll`, `spatial` and
`weight-stress` or `inputs` in place of `counter`. Text-like page inputs have a
nonpainting `UITextInput` responder; CoreText geometry and wgpu draw their text,
selection, composition and caret. Keyboard traits follow email, telephone, URL
and search types. This new editor still requires physical keyboard/IME,
selection and accessibility checks on the phone; build success alone does not
establish parity. The address field remains native browser chrome.

This is a feasibility prototype. Simulator checks, signed device launch,
physical interaction/performance and worldwide App Store distribution are
separate gates; development signing does not establish distribution eligibility.

## Live ES5 Test262 fixture

Open `mantle://fixture/test262/index.html` and tap **Run suite** to execute the
11,552 pinned primary ES5 cases on the phone. Counts and paged diagnostics come
from fresh live VM realms; no network or saved scores are required. Navigation
cancels, Stop preserves partial results, and backgrounding pauses worker slices.

The build requires the pinned corpus cache: run `node tools/test262/prepare.mjs`
once. For automated execution and GPU captures, use
`node scripts/check-ios.mjs --device YOUR-IPHONE-UDID-OR-COREDEVICE-UUID --configuration Release --test262`.
This mode has a separate 20-minute deadline and cannot be combined with
`--html5test` or `--drawable-ab`. It retrieves the raw case evidence as well as
the native UI report. Failing conformance cases remain visible results; they do
not imply the fixture itself failed to run.
