# JavaScript compatibility prototype

JavaScript is parsed by Oxc 0.153.0 and lowered into verified compatibility
instructions in `rustscript-vm`. Dynamic JavaScript values, lexical environments,
prototypes and UTF-16 strings have their own lane inside that VM. Authored typed
Rustscript retains its compiler, verifier and existing limits. This does not
establish general browser compatibility or the separate page-WASM native-call gate.

The first fixture is `mantle://fixture/javascript/index.html`: classic JavaScript
updates document text and handles a native button; a checkbox exercises the CSS
missing-feature filter. Page painting continues through wgpu and CoreText.

## Conformance target

The target is **ECMAScript 2025 (ECMA-262, 16th edition)**. The pinned modern
Test262 preparation, scope audit and per-case runner are in
[tools/test262-es2025](../tools/test262-es2025/README.md). Unmarked tests have
separate sloppy and strict variants, each in a fresh realm; harness files execute
as separate scripts before the unchanged test source. Raw tests suppress harness
injection and source rewriting, including raw module tests. Only strict script
variants receive the upstream-prescribed initial strict directive.

The runner's ordinary `$262` object exposes the actual realm global, the VM's
real buffer-detach operation and a host-created `IsHTMLDDA` object. These host
capabilities are installed only in test realms; they are not page APIs.
`IsHTMLDDA` has ordinary object identity, properties and garbage-collector roots,
and is callable but not constructible. Its Annex B behavior is false Boolean
conversion, observable `typeof` equal to `"undefined"`, and loose equality with
null or undefined without primitive conversion. Strict equality, object checks,
argument defaults and internal nullish checks retain their ordinary semantics.
Internal callability is independent of observable `typeof`. Calls with no
arguments or an empty first string return null; other calls return undefined
without coercing the argument. This Test262 host contract does not implement
DOM `document.all` or HTMLAllCollection. Remaining `$262` operations terminate
explicitly as unsupported even when caught. Modern async tests use the original
completion-print protocol and drain the VM microtask checkpoint. Module tests
load, link and evaluate real module graphs from the files the runner delivers
with the case. `$262.agent` starts real agents on their own threads, described
in SHARED_MEMORY.md. `$262.createRealm` and `$262.evalScript` use real realms of
the test agent, described under Realms below. The GC host capability remains a
blocker.
Unsupported translation/resource failures cannot satisfy negative expectations.
The native live fixture uses the same modern runner and all 80,410 primary
variants from the pinned compressed package. Archived ES5 results remain
separate historical evidence. Both workflows use the same production compiler
and VM limits. See STATUS.md for measured results and remaining blockers.

The connected buffer, DataView, typed-array and shared-memory implementation
contract is in [BINARY_DATA.md](BINARY_DATA.md), including storage ownership,
portable addressability, resource limits and the remaining implementation sequence.
The ten Number and two BigInt typed-array constructors share these buffers and
implement integer-indexed properties, constructor overloads, reflection and
resize/detach behavior. They also implement iteration, `from`/`of`, species
construction, callbacks, search, mutation, numeric sorting and copy-by-change;
STATUS.md records platform-specific verification and remaining failures. The
connected BigInt primitive and binary implementation is described below;
STATUS.md records its verification. Shared memory remains separate work.
The compact-interpreter priority, measurement plan and optional future execution
tiers are described in [EXECUTION_TIERS.md](EXECUTION_TIERS.md).

WeakMap and WeakSet use identity-only keys and a reusable indexed arena. Objects
and nonregistered Symbols are eligible; registered `Symbol.for` identities are
rejected for insertion. Queries with primitive or registered-Symbol keys return
false/undefined without conversion. Native host-object keys remain explicitly
unsupported until their host lifetime has a weak-ownership contract.

WeakRef and FinalizationRegistry accept the same targets. The collector never
traces an object target or unregister token: after marking it clears a WeakRef
whose target is unreachable and moves the held value of each dead registry cell
to that registry's ready queue, without allocating. A target returned by `deref`
or passed to `new WeakRef` is a root until the running job and its microtasks
finish (KeptObjects). When a job ends, one cleanup job is queued per registry
with ready values and calls its callback once per held value; a full job queue
defers this to a later job end instead of failing. Symbol targets keep their
Symbol alive, so they are never reported dead, and an unreachable registry
never runs cleanup. `cleanupSome` is not part of ES2025 and is absent.

Proxy and `Proxy.revocable` implement the thirteen internal methods of ECMA-262
§10.5 as verified bytecode helpers, so traps, their argument lists and the target
invariant checks keep ordinary yielding, exception and quota behavior. A missing
trap forwards to the target, which may itself be a Proxy. Property reads and
writes, `in`, `delete`, `instanceof`, `for-in`, calls, `new`, class heritage and
fields, object spread and rest, every `Reflect` method, the `Object` reflection
and integrity functions, `Object.assign`, `Object.prototype` queries,
`Array.isArray`, species and concat-spreadable checks, generic Array methods and
both JSON functions run the traps, including for a Proxy on a prototype chain or
as the receiver of an ordinary set. A realm that never creates a Proxy only pays
one counter comparison at these points. Remaining synchronous native builtins
that would need a trap report an explicit unsupported operation rather than
treating the Proxy as an empty object. Native host objects cannot be a target or
handler. A Proxy's internal methods run in the caller's realm, so their
TypeErrors are the caller's.

The collector treats a WeakMap value as reachable only if both the map and key
are reachable. Its incidence index handles chains across maps without repeated
whole-heap scans, including Symbol keys retained by properties, suspended frames
and queued callbacks. Weak keys retain no Symbol descriptions. Weak storage
pre-admits its GC index/event queues; lookup and arena-scan work is charged to an
active job without resetting its budget. Post-cancellation collection executes no
guest code and records work separately from the ended job's budget. Constructors
use ordinary yielding iterator and adder calls, including specified IteratorClose
ordering. Post-ES2025 upsert methods remain separate work. STATUS.md distinguishes this implementation from its verification.

Verified JavaScript string constants share immutable UTF-16 slices with runtime
values, including NUL and lone surrogates. Repeated instruction execution retains
the backing instead of copying it. There is one program image and no constant
interning table. Admission conservatively charges the slice, Arc header and
alignment per operand/program; other vector capacities and existing per-value
heap charges remain unchanged. Those accounted bytes are not physical footprint.

The trusted frame bridge reports `native_work_active` independently of page VM
state. A diagnostic worker may be doing CPU work while the page VM is waiting;
the flag is true only while that worker is running, unpaused and uncancelled.
macOS holds one `ProcessInfo` user-initiated activity allowing idle system sleep
for that lifetime, including while its window is behind another window. Pausing,
completion, cancellation, navigation and destruction release it. Error frames
continue to report actual work, and the shell polls until it observes termination;
an invalid bridge response releases the token. This changes OS scheduling
eligibility, not VM resource limits. iOS retains its existing lifecycle pause rules.
An unpainted terminal worker revision keeps the frame state waiting with a wake
scheduled even after `native_work_active` becomes false, so both shells paint the
final result before becoming idle.

The web-compatibility built-ins now include UTF-16 `escape`/`unescape`,
`Date.prototype.toUTCString` and its identical `toGMTString` alias, and bounded
`RegExp.prototype.compile`. String/regexp argument coercion can yield through
normal VM frames. `Date.prototype` is now an ordinary object, matching the modern
edition; Date methods requiring a Date value reject it. This intentionally differs
from the archived ES5 prototype behavior. Remaining regexp
matching/constructor protocols are separate parity gaps.

All thirteen Annex B String HTML wrappers (`anchor`, `big`, `blink`, `bold`,
`fixed`, `fontcolor`, `fontsize`, `italics`, `link`, `small`, `strike`, `sub`,
`sup`) share bounded CreateHTML processing. Intrinsic receiver conversion runs
before attribute conversion, can yield, and preserves UTF-16; only attribute
double quotes become `&quot;`. These legacy methods return strings, without
parsing HTML or sanitizing content.

RegExp instances initially own only `lastIndex`, a writable, nonenumerable,
nonconfigurable data property. The ordinary `RegExp.prototype` supplies ten
configurable, nonenumerable accessors: `source`, `flags`, `global`, `ignoreCase`,
`multiline`, `dotAll`, `hasIndices`, `unicode`, `unicodeSets` and `sticky`. Slot
getters read the real matcher without cloning it or reading public overrides.
They reject unbranded receivers; the exact intrinsic prototype instead produces
`(?:)` for `source` and `undefined` for the individual flags. Source presentation
escapes slashes and line terminators while preserving UTF-16 and leaving the
matcher's original pattern unchanged. Empty source displays `(?:)`.

The generic `flags` getter requires an object and performs ordinary property
reads in the order `hasIndices`, `global`, `ignoreCase`, `multiline`, `dotAll`,
`unicode`, `unicodeSets`, `sticky`, applying ToBoolean to each result. Generic
`toString` reads and intrinsically converts `source` before reading and converting
`flags`. These operations observe inherited and overridden getters, reentry and
throws, and can yield through normal VM frames; intermediate values remain GC
roots. Native objects use their normal property-read contract for these generic
operations, while native objects without matcher slots fail branded getters.
Neither operation calls the mutable global `String` constructor.

Annex B `compile` copies a RegExp argument's internal pattern and flags without
consulting its public properties. Reinitialization changes matcher slots without
replacing guest-defined shadows or changing own-property order. A successful
matcher replacement precedes the strict reset of `lastIndex`, so a readonly
`lastIndex` throws after the replacement; rejected syntax or unsupported matcher
admission leaves the slots unchanged. The existing global resource limits still
apply. Presentation scans and buffer growth are charged, including overlapping
UTF-16 output buffers; source escaping and native concatenation remain atomic
operations and do not establish universal four-millisecond preemption.

The matcher admits all eight flags, `d`, `g`, `i`, `m`, `s`, `u`, `v` and `y`,
and the flag accessors report the real matcher state. Without `u` or `v` a
pattern follows the Annex B grammar (legacy octal, identity and control escapes,
quantifiable lookaheads, literal braces); with either flag it follows the strict
grammar and matches by code point. A `lastIndex` inside a surrogate pair matches
the whole character and reports the requested index. The matcher implements
lookahead and lookbehind, numbered and named backreferences, named groups with
the ES2025 rule that a name may repeat only across alternatives, modifiers
`(?ims-ims:...)`, Unicode property escapes for General_Category, Script,
Script_Extensions and the ECMA-262 binary properties, and `v`-mode class set
notation: nested classes, intersection `&&`, subtraction `--`, `\q{...}` string
literals and the seven properties of strings. Case-insensitive matching uses
simple case folding under `u` and `v` and one-unit uppercase mapping otherwise;
character sets are closed over case orbits when the pattern is compiled. `exec`
results always carry `groups`, and under `d` an `indices` array with its own
`groups`. Replacement templates and callbacks receive named groups (`$<name>`
and a trailing groups object).

`RegExp.prototype` carries the `Symbol.match`, `Symbol.matchAll`,
`Symbol.replace`, `Symbol.search` and `Symbol.split` methods, `RegExp` has the
`Symbol.species` getter, and `String.prototype.match`, `matchAll`, `search`,
`replace`, `replaceAll` and `split` look the hook up on an object argument and
call it. The methods are generic: they read `flags`, `exec`, `lastIndex`,
`constructor` and the match result's `index`, `length`, captures and `groups`
as ordinary properties, call a guest `exec` through RegExpExec, build the
`split` and `matchAll` matcher through SpeciesConstructor, and write
`lastIndex` with a strict Set, so a read-only `lastIndex` throws a TypeError.
`matchAll` returns a RegExp String Iterator. `startsWith`, `endsWith` and
`includes` classify their argument with IsRegExp. All of these steps run in
resumable VM frames. A RegExp with no own properties besides a numeric,
writable `lastIndex`, matched while `RegExp.prototype` and `RegExp[Symbol.species]`
still hold their original methods, takes the native matcher path directly,
because no guest code could observe the difference.

A pattern compiles once into a backtracking program. Parsing admits 256 capture
groups, 256 terms and groups or class sets nested 256 deep, with a source
bound of 16,384 code units, raised from 4,096 for generated Unicode identifier
patterns, and a bound of 65,536 program instructions. The earlier admission
bounds were 32 capture groups, 128 terms and nesting depth 32; six variants of
the pinned Test262 corpus need 200 groups, 205 terms and 200 nested groups, so
the bounds rose for every page as well as for tests. Parsing and compiling
recurse once per level of nesting. A pattern nested no deeper than 32 is built
on the stack of the thread that runs the script, as before; a deeper one is
built on a thread with an 8 MiB stack of its own, because 255 nested groups
measured 247 KiB of stack in a release build and 1.7 MiB in a debug build
against 47 and 375 KiB at 31, and a page's script may run on a thread with 1 MiB.
Where no thread can be started, nesting past 32 is refused as it was.
Lookarounds one inside another stay bounded at 32: the matcher runs each
lookaround body as a nested call on the script's own stack. Matching uses an
explicit choice stack limited to 8,192 live states, raised from 4,096 for the
`RGI_Emoji` property of strings (7,878 states on its longest sequences), and an
undo trail limited to 65,536 entries; a quantified single-character atom occupies one state however many
times it repeats. Every instruction and consumed character charges matcher fuel,
capped at ten million units per execution, and exceeding any bound is a resource
failure rather than a wrong answer. Invalid regular expression literals are
early errors: the semantic compile phase validates each literal, so a script
containing one never runs, while resource-bound and unsupported-pattern
rejections remain lowering diagnostics.

Unicode data comes from `crates/rustscript-vm/src/js/unicode_tables.rs`, which
`tools/unicode/generate.py` builds from the official Unicode 16.0.0 data files.
The VM crate keeps zero dependencies; see `tools/unicode/README.md`.
The RegExp property suite has predeclared
edition-16 assertions for `unicodeSets` and eight-property flags observation,
which Node 18 lacks. It preserves the guest programs and records the reference
outcome; `MANTLE_JS_REFERENCE_NODE` selects an alternative reference executable
without excluding cases or changing their fixed normative assertions.
Node 24.19.0 agrees with 16 of the 20 fixed assertions but reads `sticky` before
`unicodeSets` in the other four. Frozen edition 16, section 22.2.6.4, requires
`unicodeSets` first. The selected upstream getter-order test omits an observable
`unicodeSets` getter, so local side-effect checks cover this distinction. A
separate limitation guard retains the intrinsic-subclass declaration's current
runtime TypeError; passing that guard is not a conformance pass.

Modules follow ES2025 section 16.2. The compiler records each module's
requests (specifier plus import attributes, in source order), import entries
and local, indirect and star export entries, and reports duplicate exports,
unresolvable local exports and the other module early errors as syntax errors.
A host supplies two hooks: `resolve_module` maps a specifier and its referrer
to a URL, and `load_module` returns the compiled module or the text of a JSON
module for that URL. `JsRuntime::prepare_module` loads the whole graph in
request order and links it without running guest code; missing and ambiguous
names are SyntaxErrors there. `evaluate_module` then queues evaluation. Import
bindings are live aliases of the exporting module's binding, read through the
same temporal dead zone, and assigning to one throws a TypeError. Function
declarations are instantiated at link time, so cycles can call them before
their module body runs. A module namespace is an exotic object: sorted string
keys, `Symbol.toStringTag`, non-extensible, null prototype, writable but
unassignable data properties, and a ReferenceError for a binding still in its
dead zone. It is built on the Proxy machinery with internal traps, so every
generic operation observes it through the ordinary internal methods.

Evaluation implements InnerModuleEvaluation, cycle roots, the
`[[AsyncEvaluationOrder]]` bookkeeping, AsyncModuleExecutionFulfilled and
Rejected, and GatherAvailableAncestors as bytecode helpers over native record
operations, so top-level await suspends only the awaiting module and its
dependents, siblings run in the specified order, and an evaluation error is
cached and rethrown to every later importer. Dynamic `import()` converts its
specifier and options inside the promise, validates `with` attributes, and
settles through the same load, link and evaluate path; its referrer is the
module or script that is running, which for code compiled from a string is the
nearest enclosing script or module rather than the lexical one. JSON modules
(`with { type: "json" }`) parse once and expose a single `default` export.
An import attribute key other than `type` is a SyntaxError when the graph
loads. Phase imports (`import defer`, `import source`) are not supported.
Namespace keys that are array indices keep ordinary property order.

Shared memory follows ES2025 sections 25.2 and 25.4. `Atomics` is a global of
every realm and also works on nonshared integer typed arrays.
`SharedArrayBuffer` exists only in a realm the embedding joined to an agent
cluster with `JsRuntime::enable_shared_memory`; page realms are not joined.
Fixed and growable shared buffers back every typed array and `DataView`
operation. `Atomics.wait`, `notify` and `waitAsync` work across agents on real
threads, and a waiting agent stays cancellable. Storage, accounting, waiting
and the Test262 agents are described in [SHARED_MEMORY.md](SHARED_MEMORY.md).
Browser Workers are not implemented.

Realms. One runtime is one agent and can hold several realms (ES2025 section
9.3). A runtime starts with one. An embedding may hand guest code the
capability to make more with `JsRuntime::create_realm_creator`; the callable it
returns creates a realm and returns that realm's script evaluator, which
`JsRuntime::create_script_evaluator` also gives for the running realm. Neither
is installed as a global, pages get no such capability, and `ShadowRealm` does
not exist. Each realm has its own global object and intrinsics. The heap, the
job queues, the Symbol registry, shared memory and every limit belong to the
agent, so objects cross realms by identity and no realm has an allowance of
its own. A realm's intrinsics take about half a mebibyte of the heap allowance
and are roots for as long as the runtime lives; one agent holds at most 16
realms.

A function, builtin or bound function runs in the realm that created it:
sloppy `this` becomes that realm's global, the objects it creates have that
realm's prototypes, and the errors it throws are that realm's. Only the
running realm's intrinsics are live in the runtime; the others are parked and
exchanged when a call, a return, a resumed generator or a job crosses a realm
boundary, so a single-realm runtime pays one comparison per call and per
instruction. The fallback prototype of a constructor comes from the realm of
`new.target`, found through bound functions and proxies. `new` checks
constructability in the caller's realm, a derived constructor's result is
checked after its realm is left, and another realm's `eval` is an indirect
eval in that realm. The embedding always sees the first realm between runs.
The module map belongs to the agent, not to each realm, so importing modules
from a realm other than the first is not a supported arrangement.

## Reproduce

Before direct Cargo commands on a fresh checkout:

```sh
python3 tools/prepare-js-parser.py
cargo test --workspace
cargo build -p rustscript-js --example eval
node --test tests/*.test.mjs
cargo run -p mantle-native --example html5test
cargo run -p mantle-native --example html5test -- --live
```

The Apple build scripts and portable check runner prepare the parser automatically.
The preparation script verifies the pinned crate archive hashes and applies the
checked-in source patch to ignored `vendor/oxc-parser` and `vendor/oxc-allocator`.
No local engine checkout or compiled binary belongs in Git. One-job builds reuse
`target` and `artifacts/xcode`.

The command-line HTML5test runner uses the same trusted C bridge and document VM,
but an approximate text measurer. Its scene and resource results **do not verify
GPU painting or physical-device interaction**. Reports and downloaded dependency
bodies are written under ignored `artifacts/js-html5test/{pinned,live}`. The pinned
MIT corpus, license and hashes live in `tests/corpus/html5test`; scripts remain
unchanged from commit `4b6f655486fd909c5d70e785656b3f142249ed20`.

## Implemented foundation

The frontend supports the audited classic-script constructs: function/var
hoisting, closures, constructors, `this`, arrays, object properties and accessors,
loops, switch, exceptions and finally cleanup, regular-expression literals,
direct eval and Function construction. Supported dynamic compilation follows the same bounded frontend.
Untagged template literals preserve cooked escapes and UTF-16 code units. Each
substitution is converted immediately with a string hint through resumable VM
frames, independently of the mutable global `String` function. A tagged template
evaluates its tag as a call target, so a member tag keeps its receiver, and
passes one frozen strings array with a frozen `raw` array per site and realm;
an invalid escape has an undefined cooked value. `String.raw` reads `raw` and
converts each element through the same resumable frames. String additions
`at`, `isWellFormed`, `toWellFormed`, `toLocaleLowerCase`, `toLocaleUpperCase`
and `localeCompare` convert the receiver and arguments in VM frames; case
conversion uses the full Unicode mappings including Final_Sigma, and without
locale data `localeCompare` orders the canonical decompositions (NFD) by code
point, so canonically equivalent strings compare equal. `String.prototype.normalize`
implements NFC, NFD, NFKC and NFKD from the generated Unicode 16 tables and
throws a RangeError for any other form. `RegExp.escape` accepts only strings. Failures created inside shared builtin helpers
identify the nearest authored callsite; guest-thrown exceptions retain their
guest source location through yields and `finally` cleanup. Internal provenance
is recorded privately rather than inferred from script URLs.
It also lowers `let`/`const` with temporal dead zones, block scopes, immutable
bindings and per-iteration closure state. Arrow functions capture lexical `this`
and `arguments`, have no constructor/prototype, and retain their captured state
across VM yields and collection. Global lexical declarations do not create
properties on `window`.
Block function declarations are initialized on block entry. Strict scripts and
modules keep those functions lexical; supported sloppy scripts implement Annex B
outer bindings for ordinary functions, including conditional declarations, declaration-time assignment,
and lexical/parameter/global eligibility checks. The live reporting script's
function used before its declaration now compiles unchanged. Differential tests
cover these scope differences instead of treating every nested declaration as a
function-wide hoist. Block generator declarations remain lexical in sloppy code.
Ordinary non-strict functions expose undefined-valued own `caller` and
`arguments` placeholders, preserving earlier read behavior while shadowing the
new inherited restricted accessors. Live caller/argument-list reflection remains
unsupported; these properties do not expose call stacks or argument lists. Strict functions, methods, arrows, generators, bound functions
and built-ins inherit the standard restricted accessors.
Ordinary class declarations and expressions support constructors, prototype and
static methods/accessors, computed names, inheritance, lexical `super`, and
`new.target`. Derived constructors keep their initialization state in traced VM
contexts, including arrows retained across yields and garbage collection. Public
and private instance/static fields, private methods/accessors, private-in checks
and static blocks use the same VM. All computed element names are collected
before static initialization; private methods are installed before fields. Base
instance fields initialize before parameter defaults, and derived fields initialize
after successful `super()` binding before the expression resumes. Public fields
create own data properties; private slots are separate from ordinary properties,
prototype inheritance and extensibility. A failed initializer preserves earlier
side effects and stops later fields.

Private names receive fresh identities on each class evaluation and are retained
by closures, generators and direct eval. Field and static initialization uses
ordinary bounded VM continuations, preserving resource termination and cancellation.
Direct eval receives the caller's actual private-name, `super`, `new.target` and
initializer grammar context through the trusted compiler callback; original
source bytes and positions are retained. Indirect eval and Function constructors
do not inherit that context. Native host values without a private-storage or
own-property-definition contract remain explicit unsupported boundaries. Function,
Array, ArrayBuffer, DataView, typed arrays, Object, primitive wrappers,
Date, RegExp and native Error constructor subclassing is supported. Symbol,
BigInt and abstract TypedArray are valid superclasses, although their own
construction throws.
Remaining intrinsic and native-function subclassing is unsupported.
Superclass prototype accessors execute through yielding property reads before
computed element names. Synchronous method parameters
share default, rest and destructuring initialization with ordinary functions.
Class name inference covers
declarations and variable initializers; assignment/property inference is incomplete.
Computed object/class method names retain Symbol descriptions, including accessor
prefixes, without converting the Symbol key into a string property. Anonymous
field initializers receive their field's String, Symbol or private name before
initializing any nested anonymous class's static fields.

Two class-order controls use the pinned specification instead of Node18/24:
a computed static `prototype` field runs its initializer before property creation
throws, and superclass prototype access precedes computed element names. Both
references reject or reorder too early in these cases. Node18 also disagrees on
the inferred name of a Symbol-keyed field function; Node24 agrees there. These
reference differences are explicit and do not weaken Mantle's expected result.

Synchronous functions, arrows and methods support default/rest parameters and
nested array/object binding patterns. Declarations, catch clauses, loop heads and
destructuring assignments use the same pattern lowering. Parameter bindings start
uninitialized and initialize left to right; defaults run only for `undefined`.
Functions with parameter expressions separate their parameter and body variable
environments, preserving closures, direct eval and body hoisting. Non-simple
parameter lists use unmapped arguments; function length counts parameters before
the first top-level default or rest parameter. Rest arrays use intrinsic own data
properties and copy at most 256 arguments per native slice.

Synchronous generator declarations, expressions and object/class methods use the
same parameter and declaration initialization. Calling a generator initializes
parameters and body bindings before returning its suspended object; the body
starts on the first `next`, whose argument is ignored. `yield` receives subsequent
sent values, while `throw` and `return` enter the existing exception/finally
machinery. Cleanup may itself yield before the pending completion finishes.
Suspended frames retain lexical bindings, arguments, iterators and captured
references through collection. Reentrant resume throws, and completed generators
remain completed. Generator functions are nonconstructible; their per-function
prototype remains writable, nonenumerable and nonconfigurable, including methods.

`yield*` caches the delegate's `next` and looks up `throw`/`return` when those
completions arrive. It passes an explicit `undefined` to the first `next`, forwards
an unfinished delegate result object without reading its `value`, and preserves
the distinct missing-throw closing and return-completion rules. This uses traced
VM continuations, including suspension inside class heritage/computed-name
expressions and destructuring defaults, rather than recursive guest execution.

The intrinsic GeneratorFunction constructor is reachable through generator
function prototypes. It converts parameter arguments before the body and compiles
in the global environment. Ordinary Function and GeneratorFunction share the
bounded worker and three grammar-admission passes: parameters, body, then their
combined expression. Each selects its own body grammar; the wrapper is never
executed. Raw unpaired UTF-16 Function-constructor source remains explicitly
unsupported, while source escape sequences that produce lone surrogates are
supported.

`eval` source may contain raw unpaired surrogates. The parser takes UTF-8, so
`with_dynamic_source` carries each one through the frontend as one private-use
code point (U+FD800 to U+FDFFF) and every place where source characters become
a value turns it back into its code unit: string and template literals, cooked
and raw, property keys, regular-expression patterns and the text
`Function.prototype.toString` returns. Anywhere else the stand-in is no
identifier character, white space or punctuator, so the source is a SyntaxError
as the surrogate itself would be, including in a RegExp group name. The encoding
is used only when it is reversible: source that also contains one of those
code points, or an escape sequence that could spell one, is reported as
unsupported. A diagnostic column after a stand-in on the same line counts it as
two code units.

Array patterns consume iterators lazily. Elisions omit the value read, rest
exhausts the iterator, and ordinary early or abrupt completion closes it according
to the original completion. Fatal resource termination and cancellation bypass
guest cleanup but release retained argument storage. Object patterns perform live
property reads; rest shares the object-spread key snapshot and descriptor checks,
excluding prepared string/Symbol keys before reading copied values. Assignment
patterns capture identifier environments and raw property references before
getter/default effects, delaying property-key conversion until assignment.

Object-literal methods and accessors retain their defining home object for `super`
and are nonconstructible. Ordinary function-valued properties retain constructor
behavior. Named function-expression self bindings are immutable: sloppy writes
are ignored, strict writes throw, and lexical constants still throw in either mode.

Symbols have opaque identities and optional UTF-16 descriptions. The foundation
includes `Symbol`, `Symbol.for`/`keyFor`, wrappers, the description getter and
branded conversion methods, plus all thirteen well-known ES2025 Symbols. Registry
storage is bounded and retained for its agent lifetime; fresh runtimes start
separate agents. The realms of one agent share its well-known Symbols and its
registry.
String and Symbol property keys remain distinct through descriptors, accessors,
array/string exotic rules, class/super access and native DOM expandos. Own-key
order is integer indices, other strings, then Symbols. `Reflect.ownKeys` and
`Object.getOwnPropertySymbols` expose Symbols; string enumeration omits them.
Assign and descriptor processing include Symbol keys, while JSON.stringify omits
Symbol keys and handles Symbol values according to their position and replacer.

Computed references cache intrinsic `ToPropertyKey` conversions at their specified
evaluation points. `Symbol.toPrimitive` getters/calls run through resumable VM
frames, preserving hints, exceptions and returned Symbol identities. Implicit
numeric/string conversions reject Symbol primitives; explicit `String(symbol)`
produces its descriptive string. Date conversion and Object.prototype.toString
use observable `Symbol.toPrimitive` and `Symbol.toStringTag` properties. Existing
Math methods now use yielding numeric conversion with exact consumed arities;
min/max convert every argument before checking NaN, and random ignores arguments.
All ES2025 Math functions are present. `hypot` converts every argument first and
lets an infinity win over NaN; `round` rounds ties toward positive infinity and
keeps negative zero; min/max order -0 below +0; `pow` and `**` share
Number::exponentiate, where a NaN exponent or a unit base with an infinite
exponent yields NaN.

`Number.prototype.toFixed`, `toExponential` and `toPrecision` round the exact
decimal expansion of the binary64 value, so only an exactly representable tie
rounds up. Non-decimal `toString` accepts every finite value: the integer part
is exact and the fraction has the fewest digits that identify the value. The
receiver is checked first; a digit-count or radix argument with a user-defined
conversion is then converted in a VM frame.

Builtins whose leading arguments are converted with ToNumber before anything
else happens (the global `isNaN` and `isFinite`, `Date.UTC`,
`String.fromCharCode`, `String.fromCodePoint` and the four Number methods
above) convert them in specification order in a VM frame when an argument is an
object, so a guest `Symbol.toPrimitive`, `valueOf` or `toString` runs, also when
it is reached through an element of a nested array. The builtin then runs on the
resulting numbers. `String.fromCodePoint` rejects an invalid code point before
it converts the next argument. Assigning an object to an Array's `length`
converts it through the same resumable Set path as other receivers.
`Object.getOwnPropertyNames` of a String primitive reports the keys of its
wrapper, so the list ends with `length`.

Number statics include the immutable `EPSILON`, `MAX_SAFE_INTEGER` and
`MIN_SAFE_INTEGER` constants, and noncoercing `isFinite`, `isNaN`, `isInteger` and
`isSafeInteger` predicates. The safe-integer check accepts integral Number values
within ±9007199254740991, including both signed zeroes, and rejects nonnumbers
without inspecting conversion hooks. `Number.parseInt` and `Number.parseFloat`
initially reference the exact global parser function objects. Function-property
mutations are shared through either alias; replacing either binding does not
redirect the other binding. The methods have standard names, lengths,
descriptors and nonconstructibility.

The shared parser intrinsics perform yielding string-hint input conversion.
`parseInt` then converts its radix with a number hint and applies ToInt32, even
when the converted input has an empty or invalid numeric prefix. Earlier throws
prevent later conversion. `parseFloat` converts only its first argument and
consumes the longest admitted decimal prefix. Both paths preserve callback
ordering, reentry, exception provenance and live values across VM yields and GC;
neither calls the mutable global `String` or `Number` constructor.

Numeric scanning uses UTF-16 code units and the ECMAScript whitespace set:
U+FEFF is whitespace, while U+0085 and U+180E are not. Lone surrogates are not
lossily reinterpreted. The shared primitive-string ToNumber path consumes a
complete StringNumericLiteral after trimming, including unsigned binary, octal
and hexadecimal forms; this differs from the parsers' longest-prefix behavior.
Integer parsing uses fixed bounded exact accumulation and nearest-even binary64
rounding, preserving signed zero and overflow. Decimal conversion uses the pinned
Rust core parser after JavaScript grammar validation. For large nonpower-radix
integers and decimal inputs exceeding 20 significant digits, edition 16 permits
implementation choices; local exact-accumulation tests explicitly check Mantle's
chosen policy and retain reference observations without claiming a uniquely
required result.

The existing global fuel, heap and active-time limits also cover parser scans,
integer limb work and temporary decimal buffers. Observable coercion can yield;
native scans and numeric conversion remain instruction-atomic and do not
establish universal four-millisecond preemption. This increment does not
complete Number object coercion, Number.prototype formatting
or all other numeric APIs.

BigInt literals and values use a separate exact integer primitive. Values through
64 magnitude bits fit inline; larger values retain immutable shared limbs.
Potentially unbounded parsing, formatting, arithmetic, bitwise operations,
integer comparison and truncation use ordinary VM continuations, with at most
256 scalar or limb steps per worker call. Binary64 conversions and mixed
comparisons inspect a bounded portion of the integer. Frame-owned scratch remains
traced across yields and is released on completion, failure or cancellation.
The existing fuel, heap and active-time limits apply; this adds no JIT or
arithmetic dependency and makes no universal preemption or speed claim.

`BigInt(value)` uses number-hint primitive conversion and accepts finite integral
Numbers. Abstract ToBigInt, including BigInt binary stores, rejects Numbers.
`Number(bigint)` performs the explicit rounded conversion; implicit ToNumber and
mixed Number/BigInt arithmetic throw. Mixed equality and relational comparison
retain their distinct specified conversions. Updates preserve the operand's
numeric type, and property keys and ordinary string conversion use decimal
BigInt formatting through the shared yielding instructions. `asIntN`/`asUintN`
validate the width before converting the value. Prototype methods check the
BigInt brand before converting their radix; `toLocaleString` uses the ordinary
locale-free decimal fallback, without Intl support. BigInt has a constructor
internal method and can serve as `newTarget` or a superclass, but invoking its
own construction throws before value conversion.

Map and Set distinguish BigInt keys from Number keys and compare equal BigInt
values exactly. JSON serialization performs the specified primitive BigInt
`toJSON` lookup, then the replacer, and throws if a BigInt remains. Boxed BigInts
use their actual primitive value. BigInt64Array, BigUint64Array and DataView's
four BigInt accessors share the existing buffers and typed-array algorithms;
[BINARY_DATA.md](BINARY_DATA.md) describes their conversion and content-type
rules. STATUS.md records portable and native results and their scope;
installation alone does not establish conformance.

Generic String receiver, index/range, search-string and concatenation paths use
yielding conversion, including large BigInts. URI functions and Date.parse
normalize their input through the same ToString instruction. RegExp.exec checks
its matcher brand before input conversion; RegExp.test converts its input before
reading and invoking a live `exec` override. Object operands of `replace`,
`replaceAll` and `split` convert in specification order in VM frames.

The pinned Oxc parser's BigInt normalization is pre-admitted before separator
removal or nondecimal-to-decimal conversion. The versioned guard charges
operand-size work and temporary storage against the unchanged parser limits;
it preserves Oxc's normalized AST values. Existing synchronous builtin paths
remain explicit limitations where they cannot yet suspend for the required
conversion; shared ToString and ToPropertyKey instructions do not remove those
separate protocol boundaries.

Installed generic Array methods use ES2025 `LengthOfArrayLike`/`ToLength`:
negative and NaN lengths become zero, positive lengths truncate and clamp at
2^53−1, and indices do not wrap at 2^32. A large logical length is not a dense
allocation request. Search offsets and small suffix operations can therefore
access high indices without allocating the preceding range. Actual Array result
lengths retain their 2^32−1 limit, and growth beyond the safe-integer limit throws
before the specified mutations. Ordinary sparse callback scans recognize exact
safe-integer property names, rechecking the live object/prototype chain after
callbacks; uncertain or host-backed objects retain ordinary observable lookup.

The existing callback/search/sort/reduction helpers and the remaining installed
mutators, `slice`, `concat`, `join`, `toString`, `includes` and `apply` use resumable
VM frames for observable coercion and property access. `apply` reads an array-like
argument list without requesting an iterator. Omitted arguments come from the
private argument list, independently of indexed Array prototype properties.
Private temporary lists are traced and admitted as they grow; actual loops,
output strings and retained values consume the unchanged production budgets.
Resource termination remains uncatchable, and native final string assembly remains
an instruction-atomic operation.

`Array.of` constructs an admitted custom result with the argument count, defines
own data elements, then strictly sets length; a nonconstructor receiver selects
the intrinsic Array. `at`, `copyWithin`, `fill` and the four find methods use live
reads after length/index normalization. Find callbacks visit holes; copyWithin
uses HasProperty and strict Set/Delete in overlap order. An opaque native target
without exact presence semantics reports unsupported at the required Has step.

`toReversed`, `toSorted`, `toSpliced` and `with` create intrinsic arrays without
species lookup and materialize holes as own undefined elements. toSpliced skips
deleted indices; with skips its replaced index. Sorting collects values before
comparisons, preserves stability and completes left ToString before converting
the right operand. `flat` and `flatMap` use species, skip absent properties and
flatten actual arrays, ignoring Symbol.isConcatSpreadable. Their iterative,
GC-traced stack and sorting buffers have one frame owner through normal return,
exceptions, fatal termination and cancellation; no Rust recursion is used for
flattening. flatMap maps only the outer present elements.

Array.prototype.toLocaleString dynamically invokes each non-nullish element's
locale method and converts its result, preserving UTF-16 and callback order.
Object.prototype.toLocaleString invokes the receiver's current toString method
without boxing the receiver or coercing its result. Mantle implements the
ECMA-262 non-Intl algorithms: Array elements receive no locales/options arguments,
and separators are commas. This does not establish ECMA-402 localization or Date
locale formatting. Array.prototype[Symbol.unscopables] has the standard null
prototype and sixteen data flags; the reserved name `with` is excluded.
This does not complete all Array conformance: `Array.fromAsync` remains
unsupported. ArraySpeciesCreate does not consult another realm's `%Array%` for
its species and creates the running realm's default Array instead.

The `with` statement is implemented for non-strict code. `with (value) body`
converts the value with ToObject and enters an object Environment Record for the
body. The VM stores the binding object in an ordinary environment under a name
no identifier can spell, so declarative lookups pass through it unchanged. An
identifier that is lexically inside a `with` statement, including one in a
nested function or in direct eval code, is lowered to explicit instructions:
each enclosing binding object, nearest first, is asked HasProperty and then
consulted for `Symbol.unscopables`, and the reference is resolved before the
right operand of an assignment or a `var` initializer runs. Reads then perform
HasProperty and Get, writes perform HasProperty and Set, calls pass the binding
object as the receiver, and `delete` removes the property. Because these are
ordinary instructions, Proxy traps and accessors on the binding object run and
yield as they do for a written property access. Code outside a `with` statement
is lowered exactly as before and pays nothing. A host whose compiler does not
accept the lexical eval context reports direct eval inside `with` as unsupported
instead of resolving names without the binding object. A sloppy assignment whose
right operand calls `eval` also captures its identifier Reference first, so a
variable the eval declares cannot redirect the store. A strict assignment to an
identifier that is unresolvable when the assignment begins throws a
ReferenceError even when its right operand creates the global property: the
function's own declarations and operands that run no code are known to be safe,
and every other strict identifier assignment asks once before its right operand
runs. The Annex B `for (var name = initializer in object)` form evaluates the
initializer before the object expression in sloppy code.

`Function.prototype.toString` returns the exact source text of a guest function.
A compiled program retains its source text together with one byte range per
function, and the text counts toward the program's accounted heap bytes. A
function or arrow reports its own text, a method or accessor reports its whole
definition without a leading `static`, a class constructor reports the class,
and a function made by a Function constructor reports the synthesized
`function anonymous(a,b\n) {\nbody\n}` text. Built-in functions, bound functions
and programs assembled without source text report `function () { [native code] }`.

Global declarations follow GlobalDeclarationInstantiation and
EvalDeclarationInstantiation: every function declared by a script or a sloppy
eval at global scope is admitted before any binding is created (a
non-configurable property must be writable, enumerable data), a rejected
declaration is a TypeError and leaves no earlier declaration behind, and an
admitted function redefines a configurable property as writable and enumerable
data. A new var name on a non-extensible global object is a TypeError. Eval
declarations may reuse the name of a simple catch parameter. `for-in` does not
visit a key that was deleted after the keys were collected, and sloppy `super`
property assignment ignores a rejected assignment where strict code throws.
Large ordinary-array setup and typed-array construction can still exhaust the
unchanged active-time budget; no bulk-operation speed guarantee is established.

Actual Array own-property lookup first probes a checked dense-slot hint and
requires exact current key equality; a miss performs the complete prior search.
The one inferred absence is an index at or past the Array's current length:
every own index is below the length, so such an index is absent without a
search, and an append costs the same whatever the Array's size. A `length`
assignment that does not shrink the Array inspects no element and is charged one
unit. The lookup bypasses no descriptor and adds no per-object cache.
`fill` keeps captured length and ordered argument coercions. A private native
operation writes at most 1,024 indices only after proving current Array length,
writable own data and, for holes, extensibility plus safe closest prototype
descriptors. Proofs inspect at most 32,768 properties and never survive a call.
Before each proof, the VM charges a metadata pass over key variants and lengths,
then admits the full parse pass using checked sums of per-property visits and
short-key UTF-16 lengths. Both passes are charged; Symbols and keys longer than
ten units reject without reading their contents. No callback, allocation or
collection separates these admissions from the proof. Uncertain/exotic/accessor
cases use ordinary strict Set for the next bounded range, preserving callbacks
and partial failures. Scan, payload and checked capacity costs remain admitted
before mutation. This bounded operation does not establish universal
four-millisecond preemption or increase production limits.

A native Array iterator step handles one actual Array element after rechecking
current length, key and data descriptor. Holes, accessors, generic and typed
receivers retain the yielding helper. Internal consumer fusion requires the
captured `next` to be the exact builtin; custom and bound methods still execute.
Fresh result objects/entry pairs, live mutation, completion, reentry, cancellation
and memory admission remain observable. Three local iterator probes explicitly
retain known Node discrepancies against edition-16 generator rules; a fourth
qualifies only Node18's shrinking-start fill bug. Every Mantle assertion still
requires the pinned positive result. See STATUS.md for measurements, the
recovered ten-constructor setup cases and remaining verification blockers;
these changes add no new ES2025 API.

`map`, `filter`, `slice`, `splice` and `concat` use resumable `ArraySpeciesCreate`.
They read the receiver's constructor and `Symbol.species` in specification order,
construct admitted guest/custom results with the prescribed length argument, and
create checked own output properties. `map` and `filter` do not force a final
length write on custom objects; `slice`, `splice` and `concat` do. A null constructor
throws, whereas null or undefined species selects the captured intrinsic Array.
The intrinsic species getter returns its receiver. Replacing global Array/Symbol
bindings cannot replace internal constructors or well-known keys.

`concat` consults `Symbol.isConcatSpreadable` per input, using truthiness without
coercion and falling back to the Array brand only when the hook is undefined.
Live length and indexed reads preserve holes, abrupt exits and safe-integer limits.
Array subclasses preserve `newTarget` and read its prototype before argument
validation. ArrayBuffer, DataView, typed arrays, Object, primitive wrappers,
Date, RegExp and native Error constructors also preserve `newTarget`, including
default derived constructors. Symbol, BigInt and abstract TypedArray can be
superclasses, but their own construction throws as specified. Native-function
superclasses and custom superclass prototype accessors remain explicit
limitations. Ordinary guest functions have readonly,
configurable name/length properties and writable, nonconfigurable prototypes.

`Function.prototype.bind` captures the target's internal prototype before any
metadata getter runs. It checks for an own `length`, reads it only when present,
and uses primitive Number values without coercing other types. Finite lengths
truncate, subtract the bound argument count and clamp to positive zero; positive
infinity stays infinite. The subsequent ordinary `name` read accepts strings
without conversion and prefixes `bound `, preserving UTF-16 and lone surrogates.
Both own properties are readonly, nonenumerable and configurable. Rebinding
observes the immediate target's current metadata and prototype; the result adds
no own `prototype`, `caller` or `arguments` properties.

Metadata getters run in resumable VM frames with original exception provenance.
Bound slots retain the target, receiver and arguments through collection; private
helper caches, descriptor capacity and temporary/retained name storage are charged.
Existing call and `newTarget` forwarding remain shared with the argument-list
implementation. Opaque `HostFunction` values lack the required own-descriptor and
prototype contract: binding them now reports explicit unsupported evidence before
native invocation, replacing the earlier metadata-free admission. Heap-backed VM
intrinsics remain bindable. Inherited restricted Function `caller`/`arguments`
accessors remain a separate missing capability.

Short global identifier lookups convert names into fixed stack storage instead
of repeatedly allocating property keys. Each read still checks the current own
descriptor after lexical lookup, with ordinary getter/prototype fallback; no
cached guest value or descriptor can survive a subsequent mutation.

Component helpers include `Object.entries`, `Object.values`, `Object.assign`,
`String.padStart`/`padEnd`, and `String.replaceAll`. Guest accessors, coercions and
replacement callbacks execute through resumable VM frames. Strings retain UTF-16
positions and lone surrogates. The ordinary legacy `__proto__` accessor uses the
same checked prototype mutation rules as `Object.setPrototypeOf`. `instanceof`
implements InstanceofOperator: a target whose `Symbol.hasInstance` is the
intrinsic `Function.prototype[Symbol.hasInstance]` and whose `prototype` is a
data property takes a direct prototype-chain walk, and every other target runs
its hook, bound-target unwrapping and `prototype` getter through resumable VM
frames. The Annex B `__defineGetter__`, `__defineSetter__`, `__lookupGetter__`
and `__lookupSetter__` methods convert their key in VM frames and then use the
ordinary property definition and prototype-chain lookup. The regex
match/matchAll/search/replace/split protocols and their species behavior are
described with the RegExp engine above. ArrayBuffer slicing and
typed-array map/filter/slice/subarray implement their own species construction.
Some older synchronous
builtins explicitly reject guest coercion hooks they cannot yet suspend
for. Custom regex execution in `replaceAll` and native-object prototype mutation
remain outside this subset. Exposing a well-known Symbol does not implement its
consuming protocol.

All thirteen ES2025 `Reflect` methods have implementations for the VM's supported
object types. Module namespace objects and native objects without exact
internal-method capabilities remain explicit limitations. Get and set perform
yielding property-key conversion and preserve an explicitly supplied receiver,
including undefined. They consult actual descriptors and exotic array, string,
mapped-arguments and typed-array properties. Set returns false for denied writes;
exceptions from guest setters propagate. Array-length shrinking preserves partial
deletions and the specified rollback on a nonconfigurable element. Super-property
access shares these receiver rules; a denied super write throws TypeError.

`Reflect.apply` validates callability before collecting an object-required,
array-like argument list; it ignores iterators and shares bounded list ownership
with Reflect construction. Descriptor definition normalizes inherited fields in
specification order. Reflect returns the actual internal Boolean rejection while
Object.defineProperty converts a rejection to TypeError; arbitrary exceptions
from descriptor fields or numeric conversion propagate unchanged. Array length
definitions convert the original value twice before reading the current length
descriptor, retaining partial shrink rollback and requested readonly state.
Typed-array definitions check validity and attributes before value conversion;
detachment during an admitted conversion completes without writing.

Descriptor queries and HasProperty preserve live mapped-arguments values and
virtual String/typed-array properties without invoking described accessors.
Prototype mutation shares one implementation with Object.setPrototypeOf,
including same-prototype success, cycle rejection and Object.prototype's immutable
prototype. Extensibility operations preserve resizable typed-array restrictions.

Construction validates target and newTarget before reading the array-like
argument list, then preserves observable prototype reads and constructor-specific
conversion order. Temporary argument storage remains frame-owned through yields,
exceptions and cancellation. Error messages retain UTF-16, and guest options use
the specified inherited cause presence check. Native options without exact
HasProperty support produce sticky unsupported evidence after message conversion.
Native-object descriptor operations and native data receivers likewise require
capabilities the current bridge does not provide. Date construction is supported;
`Date()` called as a function and `Date.prototype.toString`, `toDateString`
and `toTimeString` produce the ECMA-262 English local forms with a numeric
`GMT+hhmm` offset and no zone name; `Date.parse` accepts exactly that output.
Without locale data, `toLocaleString`, `toLocaleDateString` and
`toLocaleTimeString` return the same strings.

The Object statics also include `is`, `hasOwn`, `fromEntries`, and
`getOwnPropertyDescriptors`, with their standard names, arities and
nonconstructibility. `Object.is` uses SameValue without coercion: NaN equals NaN,
signed zero remains distinct, and objects and Symbols retain identity.
`Object.hasOwn` first boxes its target, rejecting null and undefined before any
key conversion, then performs yielding `ToPropertyKey`. It checks the resulting
own descriptor without invoking a property getter or consulting a mutable
`hasOwnProperty` method.

`Object.getOwnPropertyDescriptors` snapshots all own keys, including
nonenumerable and Symbol keys, then reads each current own descriptor. It returns
fresh ordinary descriptor objects, preserving getter/setter identity without
calling those accessors. Data descriptors retain live mapped Arguments values;
string boxes expose their UTF-16 index and length descriptors. Both the outer
result and descriptor fields use own data definitions, bypassing inherited
setters and treating copied `__proto__` keys as data.

`Object.fromEntries` creates an ordinary result and uses the shared synchronous
iterator machinery. Each entry must be an object; it need not be an Array or
iterable. Normal reads of entry properties `0` and `1` occur in that order before
the key undergoes yielding `ToPropertyKey`. Definitions create writable,
enumerable, configurable own data properties; later duplicate keys replace the
value without changing key order. Iterator acquisition and stepping failures do
not close the iterator. Invalid entries, entry-property failures and key
conversion failures close it, preserving the original throw over close errors.
Getters, coercions and cleanup can yield while retaining source locations and GC
roots. Fatal resource exhaustion and cancellation bypass guest cleanup.

The native host interface has ordinary property reads but does not yet supply
the own-descriptor contract required by `hasOwn` and
`getOwnPropertyDescriptors`; those native targets are explicitly unsupported.
Native entry objects can still participate in `fromEntries` through normal reads
of `0` and `1`. Existing `assign`, `entries` and `values` are unchanged by these
additions; this does not establish complete native enumeration or descriptor
semantics.

Synchronous `for...of` uses the shared iterator protocol: observable
`Symbol.iterator` lookup, a cached `next` method, and ordered `done`/`value`
access. Assignment targets and simple var/let/const bindings are supported;
lexical heads preserve TDZ and fresh per-iteration bindings. Body/assignment
exits close the iterator with the specified throw precedence; stepping errors,
normal exhaustion and same-loop continue do not. Getters, conversions and
cleanup may yield without resetting the job budget or losing source locations.
Array `keys`/`values`/`entries` and its aliased default iterator read live lengths
using ToLength. Branded state rejects reentrant next and completes after uncaught
getter errors, following ES2025's generator-backed algorithms. String iteration
combines surrogate pairs and preserves lone surrogates. Mapped and unmapped
Arguments objects have their own nonenumerable iterator method, retaining the
canonical Array values function even after guest replacement or deletion.
Strict Arguments objects have a nonenumerable, nonconfigurable `callee` accessor
whose getter and setter share the realm's `%ThrowTypeError%`. Enumeration skips
it; ordinary reads and writes still throw.
A call creates its Arguments object only when the function's source text holds
the word `arguments`, the word `eval` or a `\u` escape, in the function itself
or in anything nested in it. No other code can reach the object, so leaving it
out is not observable. The test is textual: a string or a comment that holds one
of the words keeps the object. A builtin helper that the VM assembles gets one
only when its instructions name `arguments`.
Private records and suspended state are traced and charged.

Strong `Map` and `Set` collections share an indexed arena with two AVL indexes:
one for SameValueZero key lookup, one for insertion order. Lookup is logarithmic
without guest key coercion; NaN and signed zero follow keyed-collection rules.
Deletion releases owning key/value payloads immediately. Arena slots are reused,
and retained capacity is charged to the heap. Live iterators track monotonic
insertion identities, so deletion, reinsertion and `clear` preserve traversal
semantics without retaining a growing list of deleted entries. Exhausted
iterators release their collection root and cannot resume after later insertion.
WeakMap and WeakSet are described above with the collector.

Collection constructors preserve `newTarget`, capture the mutable adder before
acquiring an input iterator, and retain the specified IteratorClose boundaries.
`forEach` observes live mutations and invokes callbacks through ordinary yielding
VM frames. `Map.groupBy` groups by key identity, bypassing public `set` and custom
constructor receivers. `Object.groupBy` shares that helper, converts each
callback result with ToPropertyKey inside the iterator-closing region and
returns a null-prototype object. Set `union`, `intersection`, `difference`,
`symmetricDifference`, `isSubsetOf`, `isSupersetOf` and `isDisjointFrom` accept
set-like objects with observable `size`, `has` and `keys` access. Snapshot and
live-membership ordering remain distinct for each algorithm. Results use the
intrinsic Set prototype, without species lookup.

The abstract `Iterator` constructor supports derived classes. `Iterator.from`
captures `next`, preserves iterators already inheriting the intrinsic prototype,
and otherwise creates a wrapper that forwards no arguments and preserves raw
method results. Lazy `map`, `filter`, `take`, `drop` and `flatMap` helpers retain
small branded states rather than materializing input sequences. The consumers
`reduce`, `toArray`, `forEach`, `some`, `every` and `find` share the captured
iterator protocol. Skipping with `drop` does not read skipped value getters;
early completion, callback failures and nested flattening preserve their
different close/error precedence. Reentrant calls enforce helper execution
state, including the completed state of an unstarted helper during `return`.

All observable operations use verified bytecode helpers. Active helper ownership
is traced across native yields and abandoned on fatal termination or cancellation,
releasing outer/inner records and callback payloads without executing guest
cleanup. The production fuel, active-time and heap profiles remain unchanged.
The local collections/iterator fixture runs in both Rust and Node checks; select
Node24+ with `MANTLE_COLLECTIONS_ITERATORS_REFERENCE_NODE` for a modern reference.
Node18 observations of APIs it predates are recorded explicitly, while Mantle
must execute every case. STATUS.md records actual verification and remaining gaps.

The callback methods `map`, `forEach`, `filter`, `every` and `some` skip empty
ranges on ordinary sparse objects using bounded scans of current own/prototype
properties. They reconsider candidates after every getter or callback; host
objects and oversized scans retain observable per-index checks. Scan work is
charged proportionally. Fresh literal arrays append new indices without repeated
searches through already-created elements.

`Array.from` supports iterable and array-like inputs, optional mapping, and
ordinary, bound and class constructors. It captures the iterator method before
construction, applies ToLength to array-like inputs, defines own data elements,
and uses strict assignment for the final length. Mapper and element-definition
failures close unfinished iterators; acquisition, stepping and final-length
failures retain their distinct cleanup rules. Guest callbacks can yield and
collect without losing the result or original thrown value. Native constructor
capability metadata and data definitions on native objects remain explicit
unsupported paths.

Array literal spread (`[...items]`) consumes the same iterator protocol, in
source order, with sparse elisions preserved. Calls, construction and explicit
`super()` calls also accept spread arguments. The callee and receiver, or super
constructor, are captured before argument evaluation; each spread is exhausted
before the next argument runs. Callability and constructibility are checked
after argument effects. Argument-list spread does not close iterators when
acquisition or stepping fails, and later arguments are skipped. Invocation uses
the captured function without consulting mutable `call`, `apply`, `Array` or
`push` helpers.

Strict code has proper tail calls. The VM recognises one at run time: a call
instruction whose result the next instruction returns, in a strict function that
is no generator and not async, when no catch and no pending finally is open in its
frame. A finally that is already running does not count, because the return
overrides the completion it holds. The running frame is then finished before the
callee starts, so the callee returns to that frame's caller and recursion through
tail calls is bounded by fuel and active time, not by the limit of 128 call
frames. The compiler supports this by returning from each branch of a conditional,
logical or comma operand that ends in a call. Calls through `obj.f()`, spread
arguments, tagged templates and an identifier that only spells `eval` take part;
`new`, `super()`, optional calls and a real direct eval do not. The frame is kept,
and the call is an ordinary one, when the callee is not an ordinary function
running in a frame of its own (a builtin, a bound function, a Proxy, a class
constructor, a generator or async function), and when the return has more to do
than pass the value on: a constructor's result check, a `typeof` applied to a
global getter's result, or native state the frame still owns. Sloppy functions
never make tail calls.

`eval(...items)` preserves direct eval's caller environment, `this` and inherited
strictness; all arguments are evaluated even though eval consumes only the first.
Shadowed eval remains an ordinary call, while property and comma-expression eval
remain indirect. Bound calls retain their receiver and argument-prefix order;
construction and `super()` retain the appropriate `new.target`. Implicit derived
constructors forward their original internal argument list without acquiring an
Array or Arguments iterator. This differs observably from an authored
`super(...arguments)` call. Global Iterator and its helpers remain incomplete.
Number typed-array iteration uses internal view length and current bounds,
including when Array iterator methods are borrowed; abrupt completion closes
that iterator permanently.

Object literal spread (`{...source}`) evaluates each source once and finishes
copying it before evaluating the next literal property. It snapshots own keys in
integer-index, string, then Symbol order, and checks each key's current own
descriptor before copying. Deleted or currently nonenumerable properties are
skipped; later additions are outside that snapshot. Normal property reads use
the original source as the getter receiver, retain live mapped Arguments values,
and can yield or collect through ordinary VM frames. Copied properties become
writable, enumerable, configurable own data properties without invoking inherited
setters. Symbol keys retain their identities, and string sources expose UTF-16
code units, including lone surrogates. Null and undefined sources are empty.
A copied `__proto__` key is ordinary data. A colon-form `__proto__: value` entry
sets the new object's prototype when the value is an object or null and is
otherwise ignored; it defines no property and does not name an anonymous
function value. Native host objects and functions are explicitly unsupported
spread/rest sources until their own-property
descriptor interface is implemented.

JavaScript strings preserve UTF-16 code units, including lone surrogates. The
current UTF-8 DOM boundary rejects lone-surrogate keys/text explicitly instead of
silently replacing them. Native expando values can retain UTF-16 strings.
Global identifiers resolve through the global object, including properties created
with Object.defineProperty, inherited properties and accessor continuations. Local
and catch bindings retain precedence. Native diagnostic helpers inspect bindings
or global data properties without executing guest accessors; guest accessor
evaluation stays inside the VM.
Own global data reads and writable data assignments avoid redundant descriptor
lookups, while inspecting the current property on each access. Deletion,
descriptor replacement and inherited accessors therefore need no cached-slot
invalidation. Relative string/array indices truncate fractions before applying
negative offsets, so a start of `-0.5` denotes zero.

DOM wrappers preserve node identity, detached nodes, attributes, tree mutation,
contextual HTML fragments, live collections, styles, events and current layout
queries. The document owns classic-script source ordering, callbacks, timers and
cancellation. Only classic-script fetching permits bounded cross-origin HTTPS;
other resources retain their separate origin checks. The network identity is
`Mantle/0.1`. Unsupported browser APIs remain absent.

Dependency-free inline and external module scripts use the same bounded parser
with the module grammar, strict execution and a private top-level environment.
They run after parser-blocking classic scripts and document parsing, before
DOMContentLoaded. External module URLs are fetched/evaluated once per document;
module callbacks retain their environment. `nomodule` classics are skipped.
Apple loaders require JavaScript HTTP MIME types and same-origin module URLs,
including redirects. The engine links and evaluates module graphs, but the
document loader does not fetch them yet: a document module with a static
import, or one that uses top-level await, is refused before any of it runs.
Dynamic `import()` in a document rejects with a TypeError. Export declarations
in a dependency-free module are accepted. Import maps and parser-inserted
async scripts remain explicit blockers.

`querySelector`/`querySelectorAll`, `matches` and `closest` share bounded selector
matching; querySelectorAll returns a static snapshot with stable node identity.
Common tree mutation methods, element-child traversal and reflected `classList`
support script-created content. Unsupported selector syntax produces an explicit
error. These query additions do not expand the separate CSS stylesheet grammar.
The `generated-content` fixture starts with an empty HTML body and builds its
content and event handlers from an external module. The broader unchanged
openDAW target and remaining dependencies are tracked in
[JAVASCRIPT_GENERATED_CONTENT.md](JAVASCRIPT_GENERATED_CONTENT.md).
The `components` fixture adds class-built cards and a JavaScript-created
stylesheet; its button adds content and changes the existing cards' colors.
Connected inline style elements are reconciled after text, attribute and tree
changes, in current document order. Detached sheets remain inactive, and unchanged
source lists reuse their parsed rules. CSS bytes/rules retain the existing bounds.
Constructible/adopted stylesheets and dynamically fetched stylesheet links remain
separate work. Existing external stylesheet responses identify their owner by
URL; a failed first request among duplicate URLs can misassign a later response
and still needs request/node identity in the stylesheet completion bridge.

Basic table layout, positive column spans, child/sibling selectors, `:checked`,
visibility and width media queries support the checklist's ordinary cascade.
Atomic inline-block formatting and float/clear support now provide horizontal
logo, navigation and column layout. The precise remaining inline and float
limitations are documented in [CSS_SUPPORT.md](CSS_SUPPORT.md).
Native checkbox controls provide nonpainting action/accessibility services while
wgpu draws their pixels.

Text, search, telephone, URL and email inputs share document-owned, sanitized live
values, separate default values, and reflected placeholder/boolean attributes.
Input validity wrappers retain identity and read current required, URL/email and
custom-error state. Disabled and read-only inputs are barred from validation.
`setCustomValidity` stores a bounded message. This is a partial constraint API:
pattern/length constraints fail explicitly; numeric/date constraints and selection
IDL remain absent. `checkValidity` and `reportValidity` remain absent until invalid
events can run synchronously. Unsupported input types reflect the text fallback;
this does not claim their native controls or specialized validation are implemented.

Ordinary async functions, arrows and methods now use the existing VM's frames.
Their intrinsic Promise is created before parameter initialization; ordinary
initialization/body exceptions reject it, while fatal resources still terminate
execution. The body executes eagerly until `await` suspends it. Await preserves
lexical/private environments, transparent computed-class-name helpers, receivers,
arguments, and pending catch/finally completions. Resumption is a microtask;
suspension retains no native call stack. Dynamic AsyncFunction uses the same
bounded three-pass frontend and global environment as other dynamic constructors.
Async functions are nonconstructible.

Async generator declarations, expressions, object methods and public/private class
methods share that stackless machinery. Their parameters initialize synchronously before
the generator is returned; an initial `next` starts the body. Intrinsic
Promise capabilities queue `next`, `return` and `throw` requests in FIFO order.
Suspended frames retain lexical environments and pending cleanup. Ordinary
`yield` awaits its value; async `yield*` awaits the delegate's result object and
preserves its value, as specified in edition 16. Return expressions await before
entering `finally`. Dynamic AsyncGeneratorFunction uses the same bounded
three-pass compiler and global environment as the other function constructors.

`for await` prefers `Symbol.asyncIterator` and otherwise wraps the synchronous
iterator. The wrapper awaits synchronous values. An unfinished value rejection
closes that synchronous iterator; an abrupt `done` or `value` getter rejects
before that closing path. Async loop cleanup awaits `return`, preserves a pending
body exception over cleanup errors, and runs for abrupt binding/body completion.
Acquisition/stepping failures do not enter the body's close handler. Queue and
frame storage remains accounted and traced; cancellation releases actual backing
buffers and prevents stale await reactions from restoring cancelled execution.
These implementation paths require the separate verification results in STATUS.md;
they do not establish complete async-iteration conformance.

Promise supports constructor/executor resolution, thenable assimilation,
`then`, `catch`, `finally`, `resolve`, `reject`, `all`, `allSettled`, `any`, `race`,
`withResolvers` and `try`. Observable getters, constructor/species operations,
iterator callbacks and reactions execute through verified, yieldable helpers.
Resolving pairs share an AlreadyResolved cell; combinator element callbacks
retain their required per-element guards and original input order. AggregateError
supports callable/new construction, newTarget prototypes, message, cause and
errors iteration. Error prototype objects are ordinary objects without ErrorData;
constructed instances retain the error slot. These implemented paths are not a
claim that all Promise/async or ES2025 cases pass; measured results are in STATUS.md.

Promise reactions and thenables use the existing microtask checkpoint and job
budget; a native yield or await does not reset that budget. GC traces pending
reactions, capabilities, queued jobs and suspended frame owners. Cancellation
releases actual paused-frame and combinator buffers without running guest cleanup.
Private-name scopes use sorted identity tables with metered comparisons and
binary lookup; spelling storage remains in the shared private-name entries.

Test262 positive async success requires exactly one original success notification,
no failure notification, and drained VM jobs/microtasks. Closed-queue quiescence
without notification is an explicit incomplete-test failure, not an elapsed
timeout. Unhandled rejection state is recorded as bounded diagnostics, not a
thrown exception or automatic failure: upstream includes intentional unhandled
rejections in both ordinary and async tests. The native document host likewise
reports bounded nonfatal rejection diagnostics; this does not implement the
browser `unhandledrejection` event. Test realms retain the first eight diagnostics
and total count; document diagnostics share the existing 64-entry bound. The
diagnostic drain does not clone arbitrary rejected payloads or alter guest budgets.

The shared local Promise/async controls run through the modern case runner and
the eval driver. Set `MANTLE_PROMISE_REFERENCE_NODE` to Node24+ for every modern
reference API, including `Promise.try` and `withResolvers`. This variable affects
only the new suite; the established portable reference remains Node18. Older
references explicitly report missing reference APIs while still checking Mantle's
fixed normative result. Original Test262 and harness sources remain unchanged.

The shared async-iteration controls likewise execute in the modern runner and
the eval driver. `MANTLE_ASYNC_ITERATION_REFERENCE_NODE` selects their reference
independently. Fixture metadata records observed Node18 differences in rejected
synchronous-value cleanup and delegated async values. It also records exact
Node24.19.0 behavior for a failing synchronous `done` getter, and Node18.16.1 /
Node24.19.0 behavior when a yielded result's inherited `then` getter reenters the
generator. The pinned edition-16 algorithms determine Mantle's expected result;
recorded reference differences do not skip or weaken its assertions.

## Bounds and limitations

Parser preparation instruments 470 grammar/helper entry points, lexer token
consumption and arena allocation attempts. Limits include 1 MiB source, 1,024
grammar calls of nesting, 200,000 tokens, two million grammar calls and 32 MiB
arena allocation attempts. A separately checked AST limits depth to 256 and node
count to 200,000 before semantic analysis/lowering. Compilation uses a bounded
16 MiB worker stack. Nesting, tree depth and grammar calls were 512, 128 and
one million with an 8 MiB stack until two files of the pinned Test262 corpus
needed more: 32 function expressions nested as call operands reach 965 grammar
calls of nesting and tree depth 161, and BigInt literals of several hundred
digits cost 1,352,215 grammar calls. The stack doubled with the depth bounds,
and a caller that passes deeper bounds to `compile_with_limits` gets a stack
scaled to them. The deepest program each of eight nesting shapes admits
measured the same stack to install and run at the deeper bounds as at the
earlier ones, because the interpreter does not recurse over program nesting. This is a prototype guard, not a security audit.
Eight audited constant getters omit redundant guards; their pristine body hashes
are checked when generating the patch. The opt-in compilation profiler retains
all 478 stable site IDs, marks those eight as unmetered, and identifies the site
table and metering policy separately. Numeric quotas are unchanged. Profiled CPU
time includes instrumentation overhead; it is not an ordinary-path speedup claim.

The VM yields after at most 1,024 instructions or 4 ms between instruction
boundaries. A job retains its budget across yields and its microtask checkpoint.
Apple and Linux64 use active thread CPU time, excluding native waits and OS
descheduling. Dynamic compiler workers report their CPU time back to the same
job budget, including compilation failures. Other targets use elapsed slices. Expensive
builtins must charge proportionally. Calibration and actual peaks are recorded
in STATUS.md. The global compatibility profile is 10 million units per job,
2 seconds of active work per job and 16 MiB retained VM heap, with no URL-specific
overrides, and at most 256 compiled programs in one runtime. Page realms always
run under it.

An embedding may ask for more, up to the conformance profile
(`JsLimits::conformance`): 400 million units and 40 seconds of active work per
job, 128 MiB of retained VM heap and 131,072 compiled programs. `JsRuntime::new`
clamps every request to those values, which replace the former ceilings of 10
million units, 2 seconds and 32 MiB. The profile exists for conformance runs:
the pinned Test262 corpus has tests that build strings over every code point,
decode every four-byte UTF-8 sequence or compile a program for each of 65,536
characters in one job. Measured peaks over the complete corpus are 326 million
units, 18.9 seconds of active work, 81.2 MiB and 65,543 programs. Only the
Test262 runner requests it, when its sender names it; the native on-device
package and every page keep the compatibility profile. A larger budget changes
no accounting: charges, yields and the matcher's ten million units per execution
are the same under both.
The active-job and 4 ms conditions share one clock sample between VM instructions,
with a final active-time check when returning to the host. On 64-bit macOS and iOS,
a checked raw-uptime bound can skip a CPU-clock read only when elapsed uptime plus
a one-microsecond early-sampling margin is strictly below both deadlines. The
remaining job budget is recomputed at every boundary, including after external
compiler work. Near a deadline, on a clock anomaly, without a CPU mark, and on
platforms without a gate, the VM uses its existing precise CPU or elapsed-wall
fallback.
Every return still samples elapsed time. The gate changes neither limits nor
fallback accounting; suspension remains excluded when the CPU clock is used.
The Apple gate reads `mach_absolute_time` directly and caches the validated Mach
timebase. Checked integer products compare raw ticks against the current deadline
without converting an `Instant` or timespec at every instruction. Invalid scales,
backward ticks and arithmetic overflow force precise sampling. Both raw uptime
and Apple's thread CPU clock use the same timebase; clock-backend changes require
rechecking that premise.
On 64-bit Linux, reading the thread CPU clock is a system call, and one per
instruction was about half of the active time measured there. The gate skips the
read while the time elapsed since the slice's own mark, which is taken before
the CPU mark, is below the deadline less one part in 32 and one microsecond. A
thread cannot use more CPU time than the time that has elapsed, and the margin
covers any difference in rate between the two clocks, which do not share a
timebase. A deadline too small for the margin always samples.
Yields retain the job budget, including its microtasks.
Native invocation startup, regexes, native DOM
operations and compilation currently run synchronously within an instruction;
they can exceed one slice before control returns. Resumable expensive builtins
are still required for a strict 4 ms maximum. Regex scratch state is separately
capped, but is not included in the reported VM heap; some result allocations are
checked after construction. These resource guarantees remain prototype blockers
for arbitrary live code, even when a measured fixture completes within its job
budget. Shared immutable UTF-16 buffers avoid argument and regex-input copies;
heap accounting conservatively counts a shared payload for each live reference.
Substring searches use metered linear KMP with accounted temporary prefix storage,
and regex backreferences charge each compared UTF-16 unit.

Spread arguments accumulate in private, GC-traced lists. Backing growth and
combined bound-argument storage are admitted before allocation, with capacity and
retained payloads included in accounting. Invocation consumes each list once;
guest exceptions during argument evaluation release its storage without calling
iterator cleanup. Synchronous argument buffers retain their live/peak charge
during invocation and release it, including collection debt, at instruction
return. Constructor forwarding promotes only the matching retained buffer;
private-list transfers cannot release unrelated temporary storage. Ordinary
unbound calls bypass bound-chain setup. Bound chains are traversed iteratively
with a 128-link safety limit. Fresh Arguments and Array data properties are
populated linearly, and sparse arrays retain property storage only for present
elements. Direct Array
construction consumes its argument list without an intermediate optional-value
vector. The existing fixed array-literal instruction still creates such a
temporary before population; this is not a universal allocation-before-admission
guarantee. Native startup remains instruction-atomic, so one operation may exceed
4 ms; it uses the same production resource limits. URI decoding uses four stack
bytes per escaped UTF-8 sequence and preserves strict sequence validation.

Object spread uses a private, GC-traced key snapshot and continuation state.
Snapshot keys, target property growth and spare capacity are admitted and
accounted; long UTF-16 key comparisons charge proportional work. Return,
exception unwinding and cancellation release snapshot storage, including failures
during initial preparation. Guest getters can yield, but key collection/sorting
and individual native descriptor scans remain instruction-atomic and may exceed
one 4 ms slice. Ordinary property lookup is linear, so copying many properties
can still require quadratic aggregate scans. The production limits are unchanged.

The new Object statics use those same global limits. Descriptor enumeration owns
and releases a traced key snapshot through normal return, exception unwinding
and cancellation. Its shared own-data definition path also checks key storage
and target capacity before growth. `fromEntries` retains the current iterator,
entry, converted key and partial result across yielding operations. String
comparisons and native descriptor scans charge proportional work. Snapshot
preparation/sorting, individual scans and definitions remain instruction-atomic;
yielding guest callbacks do not imply a strict 4 ms bound for every native
operation. Linear property storage can still cause quadratic aggregate work.

Native DOM/source/callback accounting is separately bounded and reported.
DOM operations charge measured node visits and byte work. Bytecode, names and
constants count toward retained VM memory; allocation growth triggers collection.
Immutable installed bytecode retains a cached, capacity-sensitive byte total.
Collection marks entries during the existing heap lookup and resets those marks
while sweeping, avoiding a temporary membership table. Roots, collection policy
and heap limits are unchanged; retained mark metadata is charged on admission and
after collection. Statistics expose its bytes, cumulative GC CPU microseconds and
visited entries; that CPU remains part of each job's existing active-time budget.
Native PNG requests carry document generation, node and source revision. Changing
`src` cancels stale completions; supported bounded PNG data URLs share the decoder
and GPU upload path. Other image formats produce asynchronous error events.

Finally handlers preserve pending normal, return, throw and labeled loop-exit
completions. Cleanup can replace a pending completion through its own abrupt exit;
fatal resource exhaustion and explicit cancellation bypass guest cleanup.

The supported language is incomplete: explicit resource-management declarations
(`using`/`await using`) are explicit compilation errors. Nullish coalescing, logical assignment and
optional chains lower to ordinary strict comparisons and jumps: an optional link
on undefined or null leaves its whole chain, `(a?.b)()` keeps `a` as receiver,
`delete a?.b` yields true when short-circuited, and `eval?.()` is an indirect
eval. Assignment to an unparenthesized identifier names an anonymous function or
class. Other anonymous function name inference and restricted
function `caller`/`arguments` reflection remain incomplete. Two constructor/super
edge regressions use normative expectations corroborated by JavaScriptCore and
Test262 because the development Mac's Node 18.16.1 disagrees: a super-property
reference retains its base before RHS effects, and `finally { super(); }` can
initialize a derived constructor after `return;`. Two iterator-state checks use
ES2025's CreateArrayIterator/GeneratorStart/GeneratorValidate requirements:
reentrant next throws and an escaping length-getter error completes the iterator.
Seven spread checks also use fixed normative expectations: six direct-eval cases
and implicit derived-constructor argument forwarding. Node's observations remain
diagnostic evidence rather than the oracle for those cases; the remaining checks
in those regression suites compare directly against Node.
Two destructuring identifier-reference controls use edition-16
KeyedDestructuringAssignmentEvaluation and PutValue requirements: a getter cannot
resolve an originally unresolvable reference, and a default's direct eval cannot
retarget an already captured outer binding. Node 18.16.1 and 24.19.0 both disagree;
the local fixture records and checks their observations separately from Mantle's
normative expectations, without changing upstream Test262 sources.
Five `Object.fromEntries` checks likewise use explicit edition-16 expectations:
a throwing `next`, a primitive next result, throwing `done` or `value` getters,
and a noncallable `next` must not access the iterator's `return` property.
[AddEntriesFromIterable §24.1.1.2 step 2.a](https://262.ecma-international.org/16.0/#sec-add-entries-from-iterable)
propagates `IteratorStepValue` failures directly, before its close regions.
The recorded Node 18 reference instead accesses/calls `return` in these cases.
The five unchanged guest programs assert an empty return-access log and retain
Node observations as diagnostics; the other 117 Object-builtin cases remain
differentials. The original test source, SHA-256 and byte-identical 26,452-byte
case-definition proof are preserved under
`artifacts/test262-es2025/object-builtins/oracle-review/`; the initial five
discrepancies remain in `object-builtins/checks-compile-fix/node.log` under the
same evidence root. Throwing return methods alone would not prove no-close,
because IteratorClose preserves the original throw; the local side-effect logs
make that distinction observable. Unsupported
regular-expression syntax is also explicit. Strict eval has isolated bindings and inherits caller strictness; non-string and
shadowed eval calls retain their normal behavior.
Full ES2025 conformance is not claimed; historical ES5 parity is also incomplete. Invalid syntax, exhausted resources
and required dependency failures remain blockers rather than low browser scores.

The parser-blocking coordinator exposes a frontier over the html5ever-built tree;
it is not a resumable HTML tokenizer. Misnested/foster-parented markup and
`document.write` equivalence remain outside the current proof. Detached DOM nodes
remain in the bounded document arena until navigation. Listener callbacks currently run as separate VM jobs; full DOM event-dispatch
and default-action cancellation semantics remain incomplete. Mobile input parity,
physical gestures, VoiceOver, browser WebGPU, workers/storage, WALA and worldwide
iOS distribution are separate gates. Consult STATUS.md for current acceptance
failures; a partly calculated score is not a completed run.

The scene carries an optional `script_blocker` separately from its bounded warning
list. macOS and iOS prioritize GPU/runtime failures, then that blocker, then
ordinary runtime/document warnings. Thus a later unsupported scrollbar selector
cannot hide unsupported import-map metadata. Executable module failures go
through the runtime error channel with their source location. Non-JavaScript data blocks such as
JSON-LD are inert metadata: they are neither executed nor reported as failed
scripts. The script-diagnostics fixture retains coverage using an unsupported
import map now that dependency-free modules have an execution path.
