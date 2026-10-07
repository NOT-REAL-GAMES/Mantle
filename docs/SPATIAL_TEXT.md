# Spatial text and relative geometry

Mantle's programmable `calc({ ... })` can supply a **spatial font weight**.
This is a Mantle extension, not standard CSS syntax. Uniform numeric weights
1–1000 participate in measurement and shaping; `normal` is 400 and `bold` is 700.
`font-variation-settings` accepts up to 16 four-character axis tags with finite
values, such as `"wght" 650, "wdth" 90`. CoreText clamps supported axes to the
resolved font's range. Unsupported axes cannot make a static font variable.

```css
.flow {
  font-weight: 400;
  font-weight: calc({
    let x = erel().x;
    if (x < 0) { x = 0; }
    if (x > 1) { x = 1; }
    return 150 + 750 * x;
  });
}
```

The preceding ordinary weight supplies reference layout and shaping. CoreText
shapes complete text with actual resolved fonts, glyph IDs, positions, ligatures,
joining and grapheme clusters. Each visible cluster samples the effect at the
center of its reference advance and baseline; its glyphs share that weight.
The effect changes ink while reference advances, wrapping, selection, caret and
IME geometry stay fixed. It does not vary weight within an individual glyph.

Real OpenType variation can also change metrics and glyph substitutions; those
changes belong to uniformly shaped variable text and are not applied by this
fixed-reference spatial effect. See the [OpenType variation model](https://learn.microsoft.com/en-us/typography/opentype/spec/otvaroverview).
Spatial weight overrides the resolved run's `wght` while preserving other axes.
A fallback font without `wght` retains its reference face; text statistics
report these glyphs and fonts. Color emoji retain their color atlas.

## Coordinate queries and relative lengths

All spaces use top-left document coordinates in CSS pixels, independently of
backing scale. Query records contain `x`, `y`, `left`, `top`, `width`, `height`.
`x`/`y` are fractions: 0 at the leading edge and 1 at the trailing edge. Values
outside the reference remain unclamped. Bounds fields are CSS pixels. Missing,
stale or zero-sized references fail explicitly instead of returning NaN or
guessed geometry.

| Query inside a font calculation | Reference |
| --- | --- |
| `vrel()` | Current window's page viewport, including scroll origin |
| `vrel("name")` | Explicitly registered viewport in this document's trusted embedding |
| `drel()` | Document bounds: layout viewport width and scroll content height |
| `erel()` | Current element's finalized border box |
| `erel("card")` | First laid-out element with HTML ID `card`, without a `#` |

`vrel("current")` aliases the current viewport. Unknown names fail and never
grant access to another window or document. The macOS shell currently has one
viewport; the trusted embedding can register up to 16 document-local named
references. Empty/current names are reserved. Registration invalidates layout.
`drel` takes no identifier.

Typed length helpers take a **percentage** and an explicit `"x"` or `"y"` axis:

```css
.half-window { width: calc({ return css.vrel(50, "x"); }); }
.half-reference { width: calc({ return css.erel(50, "x", "reference"); }); }
```

`css.vrel(percent, axis, identifier?)`, `css.erel(percent, axis, identifier?)`
and `css.drel(percent, axis)` return typed CSS lengths like `css.px`, with the
same identifier defaults as the queries. Ambiguous suffixes such as `50erel`
are not implemented. Feedback restrictions below apply to layout uses.

Page Rustscript uses `ui.vrel(x, y, identifier?)`, `ui.drel(x, y)`, and
`ui.erel(node, x, y, identifier?)`. The node is an `ui.find` handle; x/y are a
document-space sample point. The first query-capable page frame establishes
layout before executing the script. A later mutation invalidates the snapshot
until the next layout; queries in that interval fail. The trusted C API exposes
the same queries, named viewport registration and batched weight sampling.
Queries never advance the page VM or recursively request layout.

## Feedback loop rejection

Relative layout lengths use a two-pass contract: lay out with preceding
nonrelative declarations, freeze reference geometry, then evaluate admitted
lengths and lay out once. A chain reads that frozen reference, not another
relative declaration's final result. There is no iterative fixed-point solver.

The rejector records dependencies, including computed identifiers, and checks
explicit cycles and implicit layout coupling. Rejection restores preceding
valid declarations and emits a diagnostic. Admission is conservative:

- Layout cannot use coordinate-record queries or the animation clock: its
  position or time could change its own inputs. Use typed length helpers.
- Document-relative layout dimensions are rejected because document bounds
  may include the element being sized.
- Self, ancestor/descendant and cyclic element references are rejected.
- Element-relative lengths require a demonstrably independent sibling with a
  definite size on the requested axis and no flex participation. Unproven
  dependencies are rejected even if a more complete solver could admit them.

Viewport dimensions are independent of document flow. Self-relative glyph
weight is also safe because it only reads finalized geometry and changes ink.
Dirty-snapshot rejection prevents mutation/query recursion. Execution budgets
independently stop nonterminating programs.

## Dynamic vectors and time

Stable text uses existing raster coverage/color atlases. Spatial or clock-driven
monochrome glyphs obtain real CoreText variable outlines. Curves are flattened
to a bounded fraction of a physical pixel, uploaded as line segments and filled
by the `wgpu` shader using nonzero winding and 4×4 subpixel edge coverage. Holes
and overlapping contours retain the font's fill rule. This is GPU vector fill,
not MSDF threshold thickening.

The shell preloads axis metadata for its default font families at startup.
Selected layout fonts and actual fallback runs preload their axis ranges and
defaults as they are discovered. A shared cache, keyed by installed font source
and face, reuses this metadata across sizes and weights. Axis metadata and
resolved-font caches each retain at most 256 entries. Preloading does not
generate glyphs, scan all installed fonts or enumerate variation combinations.
Text statistics expose cache sizes and actual axis enumeration counts.

`css.time()` supplies document active animation seconds to a weight effect:

```css
.pulse {
  font-weight: 400;
  font-weight: calc({
    let t = css.time() % 4;
    if (t > 2) { t = 4 - t; }
    return 200 + 300 * t;
  });
}
```

The effect clock selects states at 240 Hz. iOS painting follows display-link
callbacks at the available screen cadence; macOS requests at most 240 paint
opportunities per second. Both pause when the animated element is inactive,
occluded or offscreen. Animation/scrolling reuse the scene without advancing the page VM
or layout. Test captures can supply a deterministic clock. Standard CSS
keyframes and transitions are not implemented.
Identical animation commands may skip GPU submission; exposure and resource
changes still repaint. A repaint racing pending layout retains the last valid
image and schedules that layout, without turning the pending state into a
persistent renderer error.

Outlines use a bounded LRU cache; current-frame entries remain pinned until
submission. Repeated weights reuse exact outlines across frames, and old
intermediate weights are evicted. They never accumulate in the raster atlas.
Accesses and eviction update linked dictionary entries instead of scanning the
whole cache. Link metadata has one pair of keys per retained outline (at most
320 KiB on arm64); repeated hits do not accumulate access records. The renderer
also maintains the exact GPU-outline byte total across upload, replacement,
removal and device reconstruction. Neither optimization quantizes weights or
changes curve tolerance. Per-frame diagnostics separate calculation/bridge,
visibility preparation, font/path creation, flattening, preflight, eviction and
upload time. iPhone cadence probes aggregate these outside the normal UI path.
Limits include 4 MiB GPU geometry plus a separately counted retained source copy,
2,048 edges per glyph, 4,096 outlines and 4 MiB uploads per frame attempt.
Visible pixel/edge work is bounded. Raster glyph textures retain their 16 MiB cap
and shaping data its 4 MiB cap. Font effects allow 4,096 cluster samples per frame,
512 VM instructions per sample and a 40 ms aggregate compute guard. Retained
effect programs have a separate 512 KiB cap from the compilation cache. Exhaustion
is explicit; protective ceilings are not animation performance targets.

For a reproducible CPU-only measurement of the actual fixture's calculation
path, build `cargo build --release -p mantle-engine --example weight_sampling`
and run `target/release/examples/weight_sampling --frames 2400 --warmup 240`.
It samples 25 fixed positions at 240 Hz logical timestamps and reports exact
fixture, coordinate and result checksums with timing percentiles. Its portable
fixed layout excludes CoreText, native bridge and GPU costs; it is not an FPS
benchmark. Native stress checks separately replay 120 warmup plus 240 measured
frames at 1×/2×/3× and retain GPU boundary captures.

Open `mantle://fixture/spatial/index.html` for spatial and animated weights,
relative lengths, multilingual shaping and an editable control. Results are
reported in [STATUS.md](STATUS.md). Gradient/image-filled text, MSDF caching,
intra-glyph weight fields and the previously deferred document VM timeout remain
separate work.

## Randomized gradient stress test

`mantle://fixture/weight-stress/index.html` defines 11 stops at 0%, 10%, …, 100%.
Every 1/240 second (about 4.17 ms) it assigns each stop a new weight from 100 to 900, then linearly
interpolates neighboring stops at each shaped cluster's reference position.
These are weight stops, independent of future text color gradients.

`css.random(seed, tick, stop)` is a deterministic pure pseudorandom helper,
returning a number in [0, 1). Its three inputs are integers from 0 through
4,294,967,295. The fixture uses seed 7 and a tick computed by truncating
`css.time() * 240`. All glyphs therefore agree on a stop's value throughout the
same interval, with no mutable random generator or per-glyph flicker.
The fixture source contains the complete gradient expression. GPU readbacks
check stability within an interval and changed pixels at the next boundary.

The active clock selects the current 1/240-second state on demand. Slow frames skip
intermediate states; they do not queue a backlog or run the document VM. Timer
cadence is a requested ceiling, not a promise of 240 presented frames per second.
Display refresh, drawable availability and GPU work constrain live presentation.

The optional FPS counter is under Mantle → Settings… (`⌘,`). It reports successful
GPU page submissions in a rolling second, independently of the 240 Hz effect
clock, and refreshes its native footer label without invalidating the page.
The measurement runner temporarily disables it with a process-local preference
override, preserving the saved setting for normal launches.
