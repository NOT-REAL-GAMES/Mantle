# Mantle on Linux

## Lightweight browser

`mantle-browser` builds the `mantle` binary: an extremely lightweight Linux
browser written in Rust with no browser engine and no JavaScript engine. Its
only dependencies are the workspace crates `mantlescript` and
`rustscript-core` (plus `rustscript-core`'s pinned `url` crate).

```sh
cargo build --release --locked -p mantle-browser
./target/release/mantle examples/mantlescript-demo.html
./target/release/mantle --dump-dom examples/mantlescript-demo.html
./target/release/mantle --dump-emulation examples/mantlescript-demo.html
./target/release/mantle --click '#go' examples/mantlescript-demo.html
./target/release/mantle            # interactive mode
```

Inputs can be local HTML files, `file://` URLs or plain `http://` URLs.
HTTPS is not supported because no TLS stack is linked; the browser says so
rather than fetching insecurely.

Interactive commands: `open URL|FILE`, `links`, `go N`, `dom`, `emulation`,
`render`, `click SELECTOR`, `help`, `quit`. A bare URL or path also loads.

Every page `<script>` is emulated by Mantlescript (see MANTLESCRIPT.md).
JavaScript is never executed.

### Rustscript authority

The browser asks `rustscript-core` to register each document. The broker only
accepts HTTPS origins, so `file://` and `http://` pages get no native
authority and `navigator.rustscript` calls are denied and reported. Because
HTTPS loading is unavailable in this build, a successful native diagnostic
call through the browser has not been demonstrated; the allowed path is
covered by a `mantlescript` unit test that builds an HTTPS page token directly.
`--approve-diagnostic` is the native approval flag and has no effect on
non-HTTPS pages.

## Servo engine helper on Linux

`scripts/servo.mjs` accepts `bootstrap`, `build` and `run` on Linux as well as
macOS. Linux checks for `uv` and Rustup instead of `xcodebuild`, forwards extra
mach options (`--release`, `--headless`), and reports the `servoshell` binary
path (`vendor/servo/target/{debug,release}/servoshell`, honouring
`CARGO_TARGET_DIR`). Unsupported host platforms fail with a clear message.

```sh
node scripts/servo.mjs checkout
node scripts/servo.mjs bootstrap
node scripts/servo.mjs build
node scripts/servo.mjs run http://127.0.0.1:8178/
```

Mantle pins Rust 1.99.0; the pinned Servo revision uses its own Rust 1.97.1.
Keep both pins. Note that Servo embeds SpiderMonkey, a JavaScript engine; the
lightweight `mantle` browser does not use Servo.

## Verification status

See STATUS.md. Servo has not been bootstrapped, built or run on Linux in this
work.
