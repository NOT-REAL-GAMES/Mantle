# JavaScript-generated page content

Audit date: 2026-10-07. This is a dependency inventory and staged implementation
roadmap for Mantle's document-owned JavaScript compatibility lane. It is not a
claim that openDAW works. The target here is the public openDAW landing page;
the DAW studio, audio engine, workers and project storage are separate targets.
Actual completed verification belongs in STATUS.md.

## Current increment and target

The first checkpoint introduced a bounded module path, modern bindings, and
general DOM selectors/content mutation. Subsequent work added ordinary classes,
component-oriented object/string helpers, live inline stylesheet reconciliation,
and measured parser-guard optimization. The Symbol/key/coercion foundation now
also supplies opaque Symbols, typed property keys, yielding primitive conversion
and observable toStringTag behavior; it does not complete the bundle's remaining
dependencies. The first
acceptance target is an initially empty fixture body filled by its unchanged
external module, then updated by an actual user event. Source compilation and
execution must continue through the Rustscript frontend/VM, and page pixels
through wgpu. No page-specific rewriting, native-call JavaScript adapter, false
capability responses, or disabled resource limits are permitted.

A dependency-free module is a useful first slice because this audited landing
bundle has no import/export declarations, dynamic imports, or import.meta.
Its module still requires strict semantics, isolated top-level bindings,
undefined top-level this, proper document readiness/order, cancellation, and
HTTP module MIME validation. The engine now links and evaluates module graphs,
but the document loader does not fetch them: static imports, top-level await and
import maps remain explicit unsupported cases in a document until it does.
The initial Apple loader accepts modules only from the document origin,
including redirects. Classic-script policy is separate. Module CORS support
must not be inferred from classic cross-origin loading.

Getting this fixture to work is substantially smaller than executing the whole
openDAW bundle. The remaining dependencies below are target work, not APIs that
may be exposed as successful stubs.

## Audited sources

Bounded read-only HTTP GETs on 2026-10-07 returned HTTP 200 and exactly matched the
cached assets under `artifacts/opendaw-audit`. No downloaded JavaScript was run.

| Asset | Bytes | SHA-256 |
| --- | ---: | --- |
| `https://www.opendaw.org/` | 3,693 | `0ee69491afd1798c4eb362328b8e7c982d2eaadd71143bb712ca5ab5a9549c6c` |
| `/assets/index-Bionr4mS.js` | 234,521 | `ff962e7245242b949e7f050a4fc1d08c03e08ed76e2310240d5996c80741b014` |
| `/assets/index-ZxQANzN5.css` | 937 | `5739da0c586be4d7ea26e58b708a3b27a42ce4a778f4fc545ea4f9e7f5369c9f` |

The HTML body is empty. JSON-LD in the head is inert metadata. All visible page
content depends on the external module. The bundle contains other routes and
shared utility code as well as the landing route; source presence alone does
not prove a runtime dependency. Context offsets below are zero-based UTF-8 byte
offsets in this exact entry.js hash, so they can be located without executing it.

## Dependency order on the landing path

| Entry.js context | Runtime requirement and consequence |
| --- | --- |
| 36, first function | Arrow functions appear immediately. Compilation currently cannot skip unsupported syntax merely because a function might remain unused. |
| 635–1,319, module-preload shim | `createElement('link')`, `relList.supports`, iterable `querySelectorAll` results, `MutationObserver.observe`, and child-list records. The page has no preload links initially, but it still constructs the observer unless real modulepreload support exists. Do not advertise modulepreload solely to bypass this code. |
| 1,736 onward, shared classes | Class expressions/declarations, static methods, accessors, computed method names, strict class semantics, and normal constructor/prototype behavior. Transpiled private fields use WeakMap/WeakSet rather than private-name syntax. |
| 3,999–4,048 | Symbol.toStringTag and WeakMap are evaluated during class setup. Set, Map and WeakSet also have unconditional initialization sites. |
| 13,150–14,800 | Top-level utility initializers allocate ArrayBuffer, DataView, Float32Array, Int32Array, Float64Array and BigInt64Array. BigInt literals are initialized here even though the numeric conversion helpers are not part of the page UI. |
| 26,863 and a duplicated utility section later | `console.debug`, requestAnimationFrame/cancelAnimationFrame and document visibility hooks start a recurring animation service. This is real scheduling work, not an inert feature probe. |
| 34,142, style helper; 21 call sites | Constructible CSSStyleSheet, replaceSync, real cssRules.length, adoptedStyleSheets mutation, String.replaceAll and padStart. Most component styles are installed at module initialization; the linked 937-byte stylesheet is only the global base. |
| 54,746–55,546, JSX helper | HTMLElement/SVGElement/Node identity tests, createElementNS, createTextNode, append, text mutation, classList, Object.entries/assign, and reflective property setters. Correct DOM prototypes/descriptors matter: the helper chooses between assigning an IDL property and setting an attribute. |
| 56,882–58,000, routing setup | Object.getOwnPropertyDescriptor/defineProperty, location fields, canonical-link query, history/popstate, Array.toSorted/find, Promise.resolve and async route installation. |
| 58,951, font loader | Promise.allSettled awaits an async FontFace operation. A genuine font-load rejection, including an absent FontFace constructor inside that async function, can be absorbed and leave system font fallback; do not fabricate a loaded font. The timing decorator also uses performance.now and console.debug. |
| 72,607, preloader | Real class changes, animation-frame callbacks, transitionend listeners, detached-subtree image queries, img.complete and load/error events. It replaces the loading overlay with the page only after both image completion and the fade transitions. |
| 96,962, landing factory | Builds the heading, introductory copy, feature/instrument/effect sections, links, images and call-to-action. This route does not start the DAW audio engine. |
| 103,653, header links | WeakRef.deref, a periodic cleanup timer, classList.toggle, preventDefault, history navigation and subscription callbacks. Correct click default-action handling is required to keep client-side navigation in the current realm. |
| 234,028–end, startup | Chooses locale through navigator.languages/language and possibly history.replaceState; awaits font loading, same-origin supporter JSON and cross-origin Discord JSON, then installs the body. Both JSON requests are wrapped into optional data if their returned promises reject. A missing fetch function instead aborts startup before the wrappers receive a promise. |

Some existing foundations can be reused: bounded text/element creation,
appendChild/insertBefore/removeChild, attributes, innerHTML/textContent, node
identity, events, timers, CoreText layout, images and GPU scene updates. Missing
APIs must be assessed against their implementation, not only their names. In
particular, DOM objects currently need fuller constructor/prototype reflection
before the JSX helper can reliably detect property setters.

## Language and builtin inventory

A parse-only TypeScript AST walk of the cached JavaScript reported no syntax
errors and counted the following. It did not evaluate the page or establish
that every function will execute.

| Construct | Count |
| --- | ---: |
| Function-like AST nodes, including methods/accessors | 1,588 |
| Arrow functions | 1,016 |
| Classes, expression and declaration forms combined | 100 |
| Generator functions / yield expressions | 20 / 18 |
| Async functions / await expressions | 21 / 19 |
| for-of loops | 46 |
| Default parameters / rest parameters | 45 / 38 |
| Object / array binding patterns | 52 / 18 |
| Template expressions / nullish expressions | 128 / 34 |
| Spread elements / object spread assignments | 16 / 6 |
| BigInt literals | 10 |

There are inherited classes with implicit derived constructors, computed
accessors and descriptor-based decorators already lowered into ordinary calls.
The bundle has no native optional-chain syntax: its build has already lowered
those chains into conditional expressions. Exponentiation is present and is
already represented by the existing VM operation.

At audit time the frontend allowed 1,024 functions. This bundle's 1,588
function-like nodes make that an additional likely compilation gate after syntax
support. Measure actual emitted function/instruction/register counts and owned
bytes before any policy change; source bytes alone are not sufficient evidence
that it fits. Keep the current limits for the small acceptance fixtures.

The initial unchanged-bundle measurement exhausted one million guarded calls.
Eight constant getters accounted for 566,844 of those calls. The generator now
checks their pristine body hashes and omits those redundant hooks, while retaining
470 guarded routines, lexer/arena bounds and every numeric quota. Opt-in profiles
retain all 478 stable site IDs plus a separate metering-policy identity, peak
depth, token-quota units, arena charges and worker CPU time on success or failure.
The token guard counts lexer requests, including lookahead, rather than distinct
source tokens. Normal and profiled compilation must preserve the same bytecode
and rejection behavior under the same policy. Current measured outcomes are in
STATUS.md; the original and optimized profiles must not be treated as identical
work units or a standalone runtime-speed comparison.

Remaining runtime additions extend beyond syntax: Promise/microtasks and async
suspension; iterators, generators and iterator closing; Set/Map and weak
collections; BigInt and typed-array backing stores; and missing Array methods
such as from/at/find/toSorted/flatMap. Symbols and Symbol property keys,
Object.entries/assign, and String.padStart/replaceAll now have implementation
paths. Symbol support includes reflection, descriptors, native expandos,
ToPrimitive and toStringTag; existing Math methods use yielding numeric
conversion with the specified consumed arguments. These foundations do not prove
unchanged-bundle initialization or ES2025 conformance.

The regex match/matchAll/search/replace/split protocols now run custom hooks
(see [JAVASCRIPT.md](JAVASCRIPT.md)). Some synchronous builtins still explicitly
reject coercion hooks they cannot yet suspend for and report sticky unsupported
evidence.
Exposing well-known Symbols does not provide iterator/async-iterator execution.
Existing descriptor, ordinary array/string, Date and Math code can be reused
where its semantics match. Weak references must integrate with GC, not simply
retain otherwise unreachable objects forever. The audited source dependencies
and offsets above remain historical observations of the unchanged bundle.

## Separate implementation slices and acceptance

1. **Generated content through an external module.** Start with a dependency-free
   module that appends a heading, list and button into an empty body. Verify
   strict/isolation semantics, lexical bindings, arrows, selection by ID/class,
   event-driven text mutation, document readiness, URL provenance, reload and
   navigation cancellation. Reject imports/exports/top-level await explicitly.
   Check same-origin redirects and reject HTTP HTML/plain-text module responses.
2. **General component construction.** Add the expressions/bindings, rest/spread,
   destructuring and class/prototype features needed by a small independent JSX
   helper. Exercise detached trees, mixed node/text append, classList, compound
   attribute selectors, invalid selectors, live state and DOM setter reflection.
   A fixture should generate real readable content without native text painters.
3. **Async work and ownership.** Add promises/microtasks and async/await with
   bounded queued jobs, continuation roots, rejection handling and generation
   cancellation. Implement actual fetch response handling and JSON parsing,
   with byte/time/CORS limits and honest rejection. Test delayed success,
   rejection, duplicate completion and navigation before completion. No real
   newsletter, registration or administrator requests are needed for acceptance.
4. **Bundle initialization primitives.** Build on the Symbol/key foundation;
   implement its remaining consuming protocols, collections, typed buffers/BigInt
   and missing builtin methods with independent semantic and resource tests.
   Implement or explicitly gate generator execution. Measure
   the unchanged bundle's compilation and initialization limits before widening
   coverage claims; do not replace it with an edited/transpiled test copy.
5. **Styles and visible completion.** Implement constructible/adopted stylesheets
   with actual cascade ownership, then the transition/animation behavior needed
   to release a generic loading overlay. Test transitionend timing/cancellation,
   detached image load/error completion and first visible content. Unsupported
   image formats can honestly emit errors; that path must still settle. The
   upstream page uses WebP/SVG and opacity-zero keyframes, so DOM text existence
   alone does not prove usable visible output.
6. **Unchanged landing-page acceptance.** Capture both pinned-source and live
   hashes, then prove the preloader disappears; the title/intro, feature list and
   footer are visible and scrollable; locale/header navigation changes content;
   and failed optional network/font/image resources settle without inventing
   support. Record source/runtime/CSS/resource failures separately. Keep visual
   parity, studio operation and third-party embedded media as separate claims.

A persistent recurring RAF loop and weak-reference cleanup interval are part of
the site's code. Their activity must remain visible in VM/GPU/CPU statistics;
do not report an idle sample that excludes these jobs. Continue to verify
resource accounting, stale callbacks and bounded failure on hostile fixtures.

## Scope boundaries

Compression streams, binary serialization, pointer gestures, selection/ranges,
news pagination, newsletter submission, registration/admin pages, embedded
iframes, audio/video and the DAW itself occur elsewhere in the bundle or linked
sites. They are not prerequisites to claim a generated-content fixture passed.
Some may become prerequisites for broader route or interaction coverage later.
No form submission, account action or remote write was performed during this
audit. Public bundle credentials are not needed for this work and are not copied
into this inventory or fixtures.

Relevant standards: [HTML scripts](https://html.spec.whatwg.org/multipage/scripting.html),
[JavaScript MIME types](https://mimesniff.spec.whatwg.org/#javascript-mime-type),
[DOM](https://dom.spec.whatwg.org/), [CSSOM](https://drafts.csswg.org/cssom/), and
[ECMAScript](https://tc39.es/ecma262/). These describe the target semantics; their
existence does not imply that Mantle currently implements them.
