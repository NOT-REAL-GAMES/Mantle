# Mantle implementation status

Date: 2026-10-06. Current continuation: macOS arm64. The earlier Windows
baseline is retained below; it does not establish Servo or Apple runtime support.

## MacBook continuation: actual results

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
| 1: macOS portable suite | **Passed**: 16 Rust tests, 4 Node tests, formatting, native/WASM Clippy, WASM release build and native probe |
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
| iOS/iPadOS engine port | Unproven; SDK header probe passed, engine/device tests pending |
| Worldwide iOS App Store eligibility | Blocked by current demonstrated route |
| ARKit, video/pose capture and WALA imports | Deferred until Gate A passes |
| Full browser shell, profiles UI, credentials and extensions | Deferred until Gate A passes |

No WALA source, authentication service or deployed bundle was changed for this
prototype. No Apple signing, local engine build, device tracking, full Servo compatibility
or App Store acceptance is claimed. See FEASIBILITY.md for actual source evidence.

## Next concrete MacBook task

After disk space is available, build the exact pin and minimize/retest the recorded
WALA failures. Then implement the minimal three-import native engine binding with realm
identity and independently recorded call counters. Use the SDK and core authority;
do not pass page-provided origin strings or install JavaScript forwarding closures.

Stop and report a failed gate before extending the product. A regional entitlement,
simulator, separate WASM interpreter or working WebKit message bridge does not
satisfy the selected worldwide page-runtime requirement.
