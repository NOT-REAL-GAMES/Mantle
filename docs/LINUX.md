# Mantle on Linux

`crates/mantle-linux` is the Linux host for the shared Mantle core. It builds a
single binary, `mantle`, with a Vulkan window shell (Wayland or X11) and a
headless runner. It plays the role the Swift shells play on Apple platforms
(`apple/`, `macos/`, `ios/`); everything else is the same Rust core:

| Layer | Crate | Linux host responsibility |
| --- | --- | --- |
| HTML, CSS, selectors, layout | `mantle-engine`, `mantle-css-calc` | none — shared |
| Rustscript programs | `rustscript-compiler`, `rustscript-vm` | none — shared |
| JavaScript | `rustscript-js` (audited Oxc parser fork) | none — scripts are lowered to Rustscript compatibility bytecode and run on `rustscript-vm`; no JavaScript engine is embedded |
| Document runtime ABI | `mantle-native` | drives `mantle_open` / `mantle_frame_styled` / `mantle_event` / resource responses, exactly like `DocumentBridge.swift` + `MantleApp.swift` |
| Painting | `mantle-renderer` (wgpu) | Vulkan backend; window surface via `mantle_renderer_create_window`, offscreen via `mantle_renderer_create(NULL)` |
| Fetching | `mantle-linux/src/net.rs` | pure-Rust HTTPS (ureq + rustls/ring, Mozilla roots) |
| Text metrics and glyphs | `mantle-linux/src/text.rs` | fontdb discovery + fontdue rasterization; deterministic fallback metrics without fonts |
| Window, input, chrome | `mantle-linux/src/window.rs` | winit; address bar, back/forward (128 entries), reload, scrolling, pointer and keyboard input |

## Security policy (same as the Apple hosts)

- Navigation: `https://` URLs and bundled `mantle://fixture/` pages only. Bare hosts become `https://`.
- Subresources: same origin (scheme, host, port), except classic `<script src>`, which may load from any HTTPS origin. Module scripts require a JavaScript MIME type.
- Redirects: followed manually, at most 5, HTTPS only, each hop re-checked against the policy.
- Budgets: 1 MiB documents, 256 KiB code resources, 1 MiB images, 8 MiB per navigation, 256 resources, PNG only with 4M pixels per image and 8M per document.
- Fixtures: `mantle://fixture/` maps to `fixtures/browser/`; traversal, encoded separators and paths resolving outside the root are rejected.

## Build

Packages (Debian/Ubuntu names; the binary links only libc/libm/libgcc at build
time and loads Vulkan, Wayland, X11 and xkbcommon at run time):

```sh
sudo apt install build-essential python3 git \
  libvulkan1 mesa-vulkan-drivers \
  libwayland-client0 libxkbcommon0 libxkbcommon-x11-0 libx11-6 libxcursor1 libxrandr2 libxi6 \
  fonts-dejavu-core
# Fedora: vulkan-loader mesa-vulkan-drivers libxkbcommon-x11 libXcursor libXrandr libXi dejavu-sans-fonts
# Arch:   vulkan-icd-loader vulkan-radeon|vulkan-intel|nvidia-utils libxkbcommon-x11 libxcursor libxrandr libxi ttf-dejavu
```

Rust comes from `rust-toolchain.toml` (1.99.0). Then:

```sh
python3 tools/prepare-js-parser.py          # audited Oxc parser forks into ignored vendor/
cargo build --release --locked -p mantle-linux
./target/release/mantle                      # opens mantle://fixture/counter/index.html
```

`mantle` finds fixtures through `--fixtures DIR`, `MANTLE_FIXTURES`, a
`fixtures/` directory next to the binary, or the repository's
`fixtures/browser`.

## Window mode

```sh
./target/release/mantle https://example.com/
./target/release/mantle mantle://fixture/javascript/index.html
```

- **Ctrl+L** or click the address bar, type, **Enter** to go; **Esc** cancels.
- **Alt+Left / Alt+Right**, mouse back/forward buttons, or the ← → buttons for history; **F5**, **Ctrl+R** or ↻ to reload.
- Wheel, **PageUp/PageDown/Space/Home/End/arrows** scroll.
- Click buttons, links and checkboxes; click an input and type (Backspace, Enter sends `keydown` + `change`). **Tab / Shift+Tab** move focus, **Enter/Space** activate.
- **Ctrl+Q** quits. `MANTLE_TRACE=1` prints frame-pump state to stderr.

Network fetches run on worker threads; fixtures, script, layout and painting
stay on the window thread, as mantle-native requires.

## Headless mode

No display server is needed. A GPU is only needed for `--screenshot`
(any Vulkan driver, including Mesa's software lavapipe).

```sh
mantle --headless mantle://fixture/counter/index.html
mantle --click "Add one" --click "Add one" mantle://fixture/counter/index.html
mantle --click "Add one" --dump-text mantle://fixture/javascript/index.html
mantle --input "Your name=Eugene" mantle://fixture/form/index.html
mantle --dump-scene mantle://fixture/calc/index.html > calc.json
mantle --dump-frame https://example.com/
mantle --screenshot counter.png --scale 2 mantle://fixture/counter/index.html
```

Actions (`--click`, `--input TARGET=VALUE`, `--key TARGET=KEY`,
`--navigate URL`, `--back`, `--forward`) run in order, each followed by a
settle (`--wait-ms`, default 3000). Targets match an action item's text, label
or placeholder (exact, then case-insensitive substring) or a node id as
`#123`. `--fallback-fonts` (or `MANTLE_FONTS=fallback`) forces deterministic
text metrics. The exit status is 1 when an action fails, the screenshot fails or
the page runtime ends in `error`.

## Troubleshooting

- **Wayland `importing the supplied dmabufs failed` / `Protocol error 7`:**
  the compositor rejected the Vulkan swapchain buffers. Run
  `./target/release/mantle --x11` to open the window through XWayland instead
  (needs `DISPLAY`). You can also choose the adapter with `WGPU_POWER_PREF`
  (`none`, `low`, `high`; the Linux default is `none`) or the backend with
  `WGPU_BACKEND` (default `vulkan`). Linux windows prefer opaque swapchain
  buffers when the surface supports them.

## Known limits

- Text: no complex shaping or bidi reordering (Arabic, Indic), no color emoji;
  CSS font variations and spatial text weighting are not applied. Glyph fallback
  uses installed Noto/DejaVu faces.
- Spatial effects (`mantle_spatial_*`) and the live Test262 diagnostic fixture
  are not wired into the Linux shell yet.
- Text selection, clipboard, IME composition and caret movement inside inputs
  are not implemented; typing edits at the end of the value.
- Vulkan is the only GPU backend; machines without a Vulkan driver can still use
  headless mode without `--screenshot`.
