# Rustscript execution tiers

Assessment: 2026-10-08. The user selected a compact, compatible portable
interpreter as the implementation priority. Native tiers below are future
options, not an implemented JIT or a measured speedup. ES2025 parity remains
the active goal, with the 64 MiB installed-application target retained.

Use multiple execution tiers within the existing runtime. The interpreter remains
the semantic reference and the portable execution path. Add bounded adaptive
specialization to it, then evaluate native compilation for sufficiently hot
functions. Every tier shares values, object identities, GC, exception handling,
host calls, source locations and resource accounting.

## What the current evidence establishes

The completed `12ec0ed` HTML5test Release run recorded 385,115 microseconds of
total JS active work, including 139,378 microseconds in 241 garbage collections
visiting 1,238,563 entries. Debug recorded 2,256,228 microseconds total, including
1,218,013 microseconds of GC, and exceeded its per-job active-time budget.
Those are aggregate runtime counters, not a sampled breakdown of interpreter
dispatch versus property lookup, coercion, compilation or DOM work.

The JavaScript interpreter still clones rich instructions during dispatch,
looks up ordinary properties in vectors and clones descriptors, and uses maps
for environment bindings. String constants now share immutable UTF-16 backing
between admitted bytecode and runtime values, eliminating their repeated payload
copy and allocation. Other instruction operands remain optimization candidates;
their share of execution time is not established. A native compiler that calls
the same helpers would retain their costs.

The earlier 240 Hz weight-effect measurements concern the separate typed VM
lane: one physical iPhone recording attributed about 0.085 ms per frame to typed
VM/bridge work versus 1.797 ms to outline eviction. That recording does not
demonstrate that JavaScript JIT compilation would improve the effect. Test262
counts establish semantic outcomes; they are not throughput benchmarks.

## Recommended sequence

1. Add opt-in Release profiling that separates dispatch, property/environment
   lookup, allocation/GC, builtins and host work. Measure cold execution and
   repeated hot execution separately. Include HTML5test, ordinary object-heavy
   scripts and numeric/buffer workloads; keep renderer costs separate.
2. Improve the shared interpreter substrate: extend shared immutable operands
   beyond the implemented string constants where measurement supports it,
   interned property keys, stable local slots where permitted, object shapes,
   guarded property/call caches and accurate allocation debt. Preserve dynamic
   eval, accessor/prototype mutation and dictionary-object slow paths.
3. Add adaptive bytecode specialization where profiles justify it. For example,
   a repeatedly numeric add
   may use a guarded numeric instruction; changed operand types resume generic
   semantics at the original bytecode location. Fuse suitable instruction
   sequences only when exception order, work charges and yield points agree.
   Keep feedback in bounded runtime side tables rather than modifying the
   trusted meaning of serialized bytecode. This tier needs no executable-memory
   privilege and benefits every target.
4. A later native experiment could use a feature-gated tier on macOS with the
   same runtime ABI and
   bytecode locations. Start with hot numeric functions and real buffer accesses,
   including bounds/detach guards. Measure total compile-plus-run cost, warm
   throughput, code-cache bytes, installed size and deoptimization frequency.
   Expand to object-heavy functions only after their shared lookup machinery is
   effective. Do not enable native code by default on an unmeasured assumption.

The authored Rustscript and JavaScript compatibility lanes currently have
distinct instruction and value representations inside the VM crate. Preserve
that strict-language contract. Shared optimization infrastructure may serve both
where it pays off: static types reduce guard requirements, while translated
JavaScript needs guards and recovery when observed types or layouts change.
Adding tiers must not introduce a second JavaScript heap or semantic engine.

## Compiler choices

| Choice | Fit for Mantle |
| --- | --- |
| Adaptive interpreter | First implementation: portable, bounded memory, immediate startup, shared foundations for later compilation. |
| Small baseline/template JIT | Useful when dispatch is a measured bottleneck; quick compilation but limited elimination of boxed values, lookups and calls. |
| Cranelift-backed function compiler | Preferred optimizing-backend experiment: Rust implementation, ARM64 support and an embeddable general IR. Actual binary size, latency and embedding work must be measured. |
| Tracing JIT | Potentially strong for stable loops, but trace exits, exceptional control flow and polymorphic browser code add substantial initial complexity. Reconsider after profiles justify it. |
| Bundled LLVM or a second JS runtime | Adds machinery beyond the initial experiment; a second runtime would also split the semantic and ownership model. |

V8's [Sparkplug](https://v8.dev/blog/sparkplug) demonstrates a bytecode-to-machine-
code baseline tier with low compilation overhead; its
[Maglev discussion](https://v8.dev/blog/maglev) explains the higher performance
ceiling of specialization. WebKit documents how interpreter inline caches also
provide profiling for later [JavaScriptCore tiers](https://docs.webkit.org/Deep%20Dive/JSC/JavaScriptCore.html).
[Cranelift](https://cranelift.dev/) can generate ARM64 machine code directly from
an embedding language's IR; it does not require an intermediate WASM runtime.
None of those projects' benchmark results establish a Mantle speedup.

## Invariants and platform constraints

Native code needs explicit return/deoptimization points for exceptions, host
calls, allocation, cancellation and native yields. Live values must remain
visible to GC. Type/shape failures recover exact interpreter state, including
pending finally completions. Optimized execution retains logical work charges;
loop backedges, calls and long builtins cannot evade the existing budgets.
Compilation, feedback and code storage need bounded, accounted ownership, and
eviction cannot free executing code. Fuel or heap exhaustion remains fatal.

Apple documents the macOS executable-memory requirements in its
[Apple silicon JIT guide](https://developer.apple.com/documentation/apple-silicon/porting-just-in-time-compilers-to-apple-silicon).
Its alternative browser-engine programs provide JIT access to authorized apps
in the [EU](https://developer.apple.com/support/alternative-browser-engines/) and
[Japan](https://developer.apple.com/support/alternative-browser-engines-jp/), and
require functionality when JIT is unavailable. These regional routes do not
establish Mantle's worldwide iOS distribution gate. A development or debugger
configuration is not evidence of distribution eligibility.

Keep the interpreter fully functional and verify each accelerated tier against
it and the unchanged upstream corpus. A compiler backend alone does not supply
a sandbox, GC integration or ECMAScript semantics. Native code generation is an
optional acceleration path; compiling to WASM at runtime would not by itself
remove the need for an execution backend or its platform permissions.
