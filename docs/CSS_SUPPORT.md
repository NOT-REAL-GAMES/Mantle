# CSS essentials in Mantle

Mantle implements a bounded HTML/CSS subset. The current priority is a small set
of frequently useful properties that make ordinary documents readable. The
user's “highest 2%” request sets that priority; it is not a measured compatibility
percentage or a promise that any fixed fraction of websites will render correctly.

The [2022 HTTP Archive CSS chapter](https://almanac.httparchive.org/en/2022/css#properties-changed-in-queries)
provides historical context: `text-align` appeared inside media queries on 71%
of sampled pages, alongside frequently adjusted layout and font properties.
That specific measurement is not an overall property ranking. This pass closes
the visible alignment gap and adds the font, line-height, and relative-length
behavior needed to use those basics together. It does not implement media queries.

## Text and dimensions

| Property or feature | Implemented subset | Limitations |
| --- | --- | --- |
| `text-align` | Inherited `left`, `right`, `center`, `start`, `end`, `justify` | Applies within each current text box. Full mixed inline formatting and `text-align-last` are absent. Justification leaves the final line at the start. |
| `direction` | Inherited `ltr`, `rtl`; determines logical start/end and paragraph direction | Horizontal text only; no vertical writing modes or `unicode-bidi` controls. |
| `font-family` | First installed family from an ordered list; `system-ui`, `sans-serif`, `serif`, `monospace`, and installed font names, with platform glyph fallback | No `@font-face`, downloaded fonts, bundled font library, or per-character fallback through the author's remaining family list. Other generic families currently fall through to system fallback. Quoted generic names lose their quoted distinction: `"serif"` is treated as generic `serif`, not a literal installed family name. |
| `font-size` | `px`, `%`, `em`, `rem`, `vw`, `vh`, `vmin`, `vmax`, and supported `calc()` results within the engine's size bounds | No keyword scale, `clamp()`, `ch`, or `ex`. |
| `font-weight` | `normal`/400, `bold`/700, finite numeric1–1000 and scalar calculations; spatial weight calculations | Real variable `wght` where present; nearest installed face for uniform static weights. Spatial effects preserve reference metrics and static fallback faces. |
| `font-variation-settings` | `normal` or up to16 four-character axis tags and finite values | Resolved font axes clamp to supported ranges; no downloaded fonts. |
| `line-height` | Inherited `normal`, nonnegative unitless multiplier, supported lengths, `%` | Unitless values scale with each child's font; lengths and percentages compute to an inherited length. No full inline line-box model. |
| Text inheritance keywords | `inherit`, `initial`, `unset` for the six font/alignment/direction/line-height properties above | These keywords are not generally implemented for all CSS properties; `revert` and cascade layers are absent. |
| Width/height, min/max dimensions | Existing length/percentage/auto forms plus `em`, `rem`, `vw`, `vh`, `vmin`, `vmax`, and supported `calc()` results | No intrinsic sizing keywords or general CSS math-function coverage. |
| Margins and padding | One-to-four-value shorthand and physical longhands; supported relative lengths and percentages; auto margins | Negative margins are accepted; negative padding is rejected. No logical margin/padding properties. |

[CSS_CALC.md](CSS_CALC.md) describes the arithmetic subset and Mantle's
`calc({ ... })` Rustscript extension. Calculations can return lengths for the
existing length properties or scalars for selected numeric properties. A
bounded pure VM handles loops and recursion; this does not imply support for
every standard CSS math function or access to the document script's host APIs.

Font-relative sizes follow the relevant font context: `em` in `font-size` uses
the parent's font size; other `em` lengths use the element's computed font size.
`rem` uses the root font size. Viewport lengths use the layout viewport and are
recomputed after resize. Length resolution and font selection feed both
measurement and GPU painting, so alignment must not merely shift a screenshot.
The specifications guiding these behaviors are
[CSS Text](https://www.w3.org/TR/css-text-3/#text-align-property),
[CSS Values and Units](https://www.w3.org/TR/css-values-4/#font-relative-lengths),
[CSS Fonts](https://www.w3.org/TR/css-fonts-4/#font-family-prop), and
[CSS line-height](https://www.w3.org/TR/CSS2/visudet.html#line-height).

## Existing building blocks

| Feature | Implemented subset |
| --- | --- |
| Cascade | Embedded/external/inline author styles; source order, specificity, and `!important`; inherited text properties |
| Selectors | Type, class, ID, universal, compounds, descendants, comma-separated lists |
| Display | `block`, `flex`, `none`; generic block fallback for unsupported element layouts |
| Box sizing | `content-box`, `border-box` |
| Flex | Row/column and reverse directions; nowrap/wrap; grow/shrink/basis; one/two-value gap; basic cross/main-axis alignment |
| Colors | `color`, solid `background`/`background-color`, `border-color`; three/four/six/eight-digit hex; black, white, red, green, blue, gray/grey, transparent |
| Borders | Uniform `border: <length> solid <color>`, width/color, single uniform radius |
| Overflow | Root vertical scrolling; hidden content clipping; nested auto/scroll clips and reports its limitation |

This table describes value subsets, not complete CSS conformance. Unsupported
declarations and at-rules produce bounded diagnostics. Stylesheets do not load
CSS images or fonts. The parser and cascade retain the resource limits in
[LIGHTWEIGHT_ENGINE.md](LIGHTWEIGHT_ENGINE.md).

## Explicit gaps and verification

Full inline layout, grid, table layout, positioning, floats, pseudo-classes and
pseudo-elements, custom properties/`var()`, media/feature queries, general CSS-wide
keyword support, shadows, transforms, transitions, animations, text decoration, and
general whitespace/text-overflow controls remain outside this pass. Background
images, gradients, and background-clipped text remain future GPU work. Ordinary
websites can still render substantially differently even when every property
name in one rule looks familiar.

Mantle's `css.time()` font effect is separate from standard CSS animations.
[SPATIAL_TEXT.md](SPATIAL_TEXT.md) specifies spatial text, relative coordinates
and lengths, and the conservative feedback-loop rejector.

Open `mantle://fixture/css-essentials/index.html` for the static acceptance page.
It has no script: centered and right-aligned text, wrapped justification, RTL
start/end, monospace/serif/fallback families, five line-height forms, fluid
dimensions, asymmetrically padded buttons, and a right-aligned input can be
checked without the deferred Rustscript timeout. Resize and
scroll to inspect both parts. IDs identify samples for native assertions.

Portable checks validate parsing, cascade, inheritance, unit resolution, and
display-list data. Native checks must separately verify CoreText line geometry
and GPU pixels at 1×/2× scales, plus input selection/caret geometry. A visible
window or a screenshot alone does not establish all of those checks. Actual
results and remaining blockers belong in [STATUS.md](STATUS.md).
