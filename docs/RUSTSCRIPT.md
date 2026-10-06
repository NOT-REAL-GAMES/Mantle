# Rustscript language prototype

Rustscript is a strict TypeScript-like language implemented in Rust. Source is
compiled on load into internal typed register bytecode and interpreted by a
standalone VM. This expands the original Rustscript capability SDK; it does not
replace the existing WASM diagnostic ABI or establish browser integration.

## Language boundary

The initial language supports lexical `let`/`const` declarations, annotated
function parameters, inferred local types, functions, conditionals, loops,
records, arrays and asynchronous tasks. Its types are `number` (f64), `boolean`,
`string`, `void`, homogeneous arrays, closed structural records and `Task<T>`.
Record properties must be declared by their shape. Arrays and record fields can
be mutated; a `const` binding prevents rebinding, not mutation of its object.
There are no implicit conversions or uninitialized local variables.

Arithmetic operators operate on numbers; `+` does not concatenate strings.
Equality compares same-typed numbers, booleans or strings. Array length is fixed
at creation and invalid/fractional indices fail at runtime. `for` and `while`
are supported; `break` and `continue` are deferred. Identifiers are ASCII;
strings can contain UTF-8 text. Function values and captured outer variables
are not supported. Semicolons are required between statements except before a
closing brace or end of input; automatic semicolon insertion is not implemented.

```typescript
async function twice(value: number): Task<number> {
    await sleep(1);
    return value * 2;
}
const first = twice(10);
const second = twice(11);
console.log(await first + await second); // 42
```

The compiler retains source locations for parser, type and runtime diagnostics.
Forward and recursive function calls require explicit return annotations;
earlier function definitions can supply inferred return types. Empty arrays
need a contextual type. Async functions return `Task<T>` and `await` extracts T.
The top-level entry can await tasks. An async call schedules work cooperatively;
it does not create an OS thread.

Full TypeScript compatibility is not promised. Classes, prototypes, generics,
closures, arbitrary unions, `any`, exceptions, package imports and JavaScript
interoperability are outside this first milestone. Unsupported constructs fail
compilation. The compiler and VM are separate so additional front ends can
reuse the typed execution model without widening the language implicitly.

## Runtime and host boundary

Function frames and task state live in VM-owned storage. Guest recursion does
not recursively call the Rust interpreter. Typed bytecode is verified before
execution, including control flow, register initialization, argument and return
types. There is no stable serialized bytecode format in this version.

A tracing heap holds strings, arrays and records. Suspended frames and task
results participate in its roots. Execution uses an instruction quantum plus
an overall fuel budget, with limits for frames, tasks and heap allocations.
Completed tasks and their results remain rooted for the invocation; the task
limit counts all tasks created, including completed ones and host timer tasks.
All frame registers remain roots until their frame returns. These conservative
choices are explicit prototype limits, not task/heap liveness optimizations.
The CLI waits for outstanding tasks even when the top-level entry has returned;
any task failure aborts the invocation.
These are prototype resource controls, not a certified security sandbox or a
hard process-memory limit; compiler metadata and host allocations also consume
memory. Production browser integration requires separate process and authority
work.

The initial host surface consists of `console.log(number)`,
`console.write(string)`, `sleep(number)` and `diagnostic.probeAdd(number, number)`.
Console methods print one line. The sleep duration is milliseconds. Diagnostic
calls require the CLI's explicit `--allow-diagnostic` setting and use the
existing diagnostic operation's signed 32-bit wrapping addition semantics.
This permission belongs to the standalone test harness and proves no browser
origin, activation, user consent or native page-call provenance.

Hosts register typed functions and retain their own trusted context. Guests
cannot create that context. Asynchronous host work is associated with native
completion identities; cancellation must invalidate pending delivery. The
runtime has no ambient guest filesystem, network, arbitrary FFI or process API.
The convenience `run` API performs failure cleanup. Embedders using `Vm::step`
retain lifecycle responsibility: call `cancel(host)` on shutdown. A failing
external `complete` call marks the invocation failed; the next `step` performs
cancellation, or the embedder can cancel immediately. Dropping a VM cannot
cancel work held by an independently owned host. Host implementations are
trusted Rust code and must return promptly; instruction/deadline checks cannot
preempt a blocking host function.

Default limits are 1 MiB source, 100,000 tokens, nesting depth 64, 1,024 record
properties, 128-byte identifiers, 4,096 nodes per inferred type and 100,000 type
metadata nodes per program. Execution defaults to 10 million instructions,
1,024 instructions per scheduling quantum, 256 live frames, 100,000 live register
slots, 1,024 total tasks, 16 MiB accounted heap and a 30-second wall deadline.
Console capture is independently bounded to 1 MiB including line overhead.
Run `rustscript --help` for CLI resource overrides; structural compiler guards
remain in effect even when source limits are raised.

## Running and measuring

Use the workspace's Rust 1.99.0 toolchain. Engine Rust 1.97.1 and the portable
capability core's compatibility boundary remain separate. Commands:

```sh
cargo run --locked -p rustscript-cli -- check examples/rustscript/basics.rts
cargo run --locked -p rustscript-cli -- run examples/rustscript/basics.rts
cargo run --locked --release -p rustscript-cli -- bench
```

The benchmark comparison requires Node 22 or later; set `RUSTSCRIPT_NODE` to the
Node executable if the default shell has an older version. It measures equivalent
programs and checks their output before reporting timing. Five warm-ups and
twenty measured samples report median and spread. Cold process/source-to-result
and warm compiled-program execution are separate measurements. Numeric loops,
record access, arrays, allocation and task scheduling are distinct workloads;
the diagnostic host comparison is reported separately.

The interpreter is an initial correctness baseline. A 10× gain is an aspiration
for identified workloads, not a universal language claim or an acceptance
threshold. Measure before adding specialized instructions or a WASM/native
compilation tier. Results depend on the machine, runtime versions, workload and
whether compilation/process startup is included. See STATUS.md for actual runs.

## Future JavaScript translation front end

The user has selected JavaScript-to-Rustscript translation as a future direction.
A translator can emit checked Rustscript or target the compiler's typed lowering
boundary once that interface is stabilized. It should first support a clearly
specified subset with equivalent behavior. Type inference alone cannot erase
JavaScript coercions, mutable object shapes, prototype behavior or dynamic calls.
Rustscript async function bodies start when the scheduler runs their task;
JavaScript async functions execute synchronously until their first suspension.
A translator must explicitly preserve or reject programs relying on that timing,
not just replace the return annotation. The current VM/host lifecycle also
requires explicit cancellation by an embedding owner when abandoning a VM.
Unsupported or ambiguous behavior should receive actionable diagnostics, rather
than being silently reinterpreted. Differential tests against JavaScript will
be part of that milestone. No translator or JavaScript compatibility layer is
implemented by this prototype.
