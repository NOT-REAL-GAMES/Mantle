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

Start with `mantle://fixture/counter/index.html`, then try `scroll`, `spatial` and
`weight-stress` in place of `counter`. Page text inputs are displayed, but mobile
text editing, software-keyboard/IME integration, selection and clipboard parity
remain pending. The address field is native browser chrome and can be edited.

This is a feasibility prototype. Simulator checks, signed device launch,
physical interaction/performance and worldwide App Store distribution are
separate gates; development signing does not establish distribution eligibility.
