# Programmable CSS calculations

Mantle uses the Rustscript compiler and VM to evaluate CSS calculations. Ordinary
`calc()` arithmetic remains available, and Mantle's `calc({ ... })` extension
adds functions, conditionals, loops, arrays, records, and recursion. These
language features support general computation; each actual evaluation still
has finite instruction, memory, stack, and time budgets.

[Spatial text and relative geometry](SPATIAL_TEXT.md) extends this contract with
`vrel`/`drel`/`erel`, typed relative lengths, a feedback-loop rejector, and pure
clock/seeded-random inputs for font effects. Compiled bytecode is verified once
and shared across fresh bounded invocations; guest state is never shared.

The block form is a Mantle extension, not standard CSS. Standard arithmetic is
guided by [CSS Values and Units Level 4](https://www.w3.org/TR/css-values-4/#calc-func),
but this prototype does not implement the complete CSS math specification.
The extension uses the language described in [RUSTSCRIPT.md](RUSTSCRIPT.md),
with a separate, pure host that cannot mutate or inspect the document.

## Authoring values

An ordinary calculation can combine a containing-block percentage with a fixed
or font-relative length:

```css
.container { width: 400px; }
.child { width: calc(100% - 2rem); }
```

With a 16px root font, the child's width is 368px. The percentage uses the
container's content width, not the viewport width. Percentages remain unresolved
until layout supplies the property's percentage basis.

A block executes Rustscript and returns its CSS value:

```css
.recursive {
  width: calc({
    function fib(n: number): number {
      if (n < 2) { return n; }
      return fib(n - 1) + fib(n - 2);
    }
    return css.px(fib(8) * 8);
  });
}

.fluid {
  width: calc({ return css.sub(css.vw(50), css.rem(1)); });
}

.readable {
  line-height: calc({ return 3 / 2; });
}
```

The recursive example produces 168px. The fluid example recomputes when the
viewport or root-font context changes. The line-height example returns a
unitless 1.5 multiplier, which retains unitless inheritance behavior.

| Helper | Result |
| --- | --- |
| `css.px(n)` | A pixel length |
| `css.em(n)`, `css.rem(n)` | A length using the current property's font context or the root font |
| `css.vw(n)`, `css.vh(n)` | A length using `n` percent of the layout viewport's width or height |
| `css.vmin(n)`, `css.vmax(n)` | A length using `n` percent of the smaller or larger viewport dimension |
| `css.percent(n)` | An unresolved percentage of the property's eventual percentage basis |
| `css.add(a, b)`, `css.sub(a, b)` | Addition/subtraction of two lengths, preserving any percentage term |
| `css.scale(length, n)`, `css.mul(length, n)` | Multiply both terms of a length by a number |
| `css.div(length, n)` | Divide both terms of a length by a nonzero number |
| `css.inch(n)`, `css.cm(n)`, `css.mm(n)`, `css.q(n)`, `css.pt(n)`, `css.pc(n)` | Absolute CSS lengths using the 96px-per-inch conversion |
| `css.divide(a, b)` | Divide two numbers, rejecting a zero denominator |

Length results contain a pixel term and a percentage term. This affine form
keeps a calculation such as `100% - 2rem` dependent on the actual containing
block without letting scripts read layout or cause recursive layout queries.
Scalar results remain numbers; the destination property checks the result type
and its own supported range. A number is not implicitly converted to pixels.
The record shape is `{ percent: number; px: number }`: `css.percent(100)`
returns a percentage coefficient of 1, so a resolved value is
`px + percent × basis`.

Ordinary arithmetic accepts numbers, percentages, `px`, `em`, `rem`, `vw`,
`vh`, `vmin`, `vmax`, and the absolute units `in`, `cm`, `mm`, `q`, `pt`, `pc`.
It supports grouping, nested `calc()`, addition/subtraction of matching value
kinds, multiplication by a scalar, and division by a nonzero scalar. It does
not support dimension cancellation such as length divided by length. Inside a
block, inches use `css.inch()` because `in` is a Rustscript reserved word.
Rustscript `//` and `/* ... */` comments are supported inside calculation
blocks. Line comments are masked before CSS tokenization, preserving source
byte offsets and line breaks; delimiters in comments cannot become CSS rules.

## Execution boundary

Calculation programs have no access to `ui`, console output, sleep, timers,
network, files, native capabilities, persistent state, or the document script's
VM. Their only external context is the layout viewport and the relevant font
sizes. A calculation cannot measure a DOM element, fetch a resource, or wait for
an event. Each evaluation uses fresh guest state.

Ordinary arithmetic is lowered to typed Rustscript bytecode as well. Compiled
programs are cached separately from context-dependent evaluation results.
Repeated values can share work within one layout; a changed viewport/font
context gets a new evaluation. Pixel/percentage composition is resolved by the
layout engine using the property's own percentage basis.

| Resource | Bound |
| --- | --- |
| Authored CSS declaration value, including `calc(...)` | 1,024 UTF-8 bytes |
| Evaluator source input | 8 KiB; the CSS declaration limit remains stricter for authored values |
| Generated compiler source after arithmetic lowering | 64 KiB |
| Compiler tokens / functions / nesting | 4,096 / 32 / 32 |
| Compiler registers / instructions | 4,096 / 8,192 |
| Runtime instructions per evaluation | 20,000 |
| Runtime frames / register slots / task slots | 32 / 4,096 / 1 |
| Accounted guest heap / wall-time guard | 128 KiB / 50 ms |
| Compiled program cache, including failed compilations | 64 entries / 512 KiB |
| Distinct source/context evaluation attempts per layout, including failures | 64; repeated uses share the result |

Async functions and `await` are rejected in calculations. Scene calculation
statistics report evaluations, reused results, and errors; they do not count
document VM frames or prove visible GPU presentation.

Parsing, compilation, runtime, computed-type/range, and budget failures reject the
calculation declaration and produce a bounded diagnostic. The prior valid
cascaded declaration remains usable. Failed calculations cannot alter other
elements or leave suspended work behind. These limits are prototype resource
controls, not proof of process isolation or a production security sandbox.
Each calculation diagnostic is truncated to 512 characters, with at most 100
distinct diagnostic messages retained. If a deferred percentage only exceeds
the finite 100,000px limit once the containing-block basis is known, layout
fails with an explicit error; this later failure cannot restore an earlier
cascaded declaration.

## Scope and verification

The supported destinations are the engine's existing lengths and selected
scalar properties: `line-height`, `font-weight`, `flex-grow`, and `flex-shrink`.
Property-specific restrictions still apply. Calculation support does not add
grid, positioning, custom properties/`var()`, media queries, external fonts, or
other missing CSS features. Nonfinite results, unsupported units, and invalid
dimension combinations are rejected. Full CSS typed arithmetic, advanced math
functions, and standard special numeric values are not a conformance claim.

Open `mantle://fixture/calc/index.html` to compare recursive and loop-generated
168px bars, ordinary and programmable 368px bars inside a 400px container,
viewport-dependent sizing, and scalar line-height. It has no JavaScript or
document script, and contains only successful calculations. Failure and resource
exhaustion cases belong in engine tests rather than the visual fixture.

Portable tests must check arithmetic precedence, result types, function/loop
execution, deferred percentage resolution, viewport/font changes, cache bounds,
and hostile/nonterminating programs. Native verification checks the resulting
geometry and GPU pixels, independently of the deferred document Rustscript
timeout. Actual results are recorded in [STATUS.md](STATUS.md).
