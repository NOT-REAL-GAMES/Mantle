# Rustscript language prototype

Rustscript is a strict TypeScript-like language implemented in Rust. Source is
compiled on load into internal typed register bytecode and interpreted by a
Rust VM. The same compiler and interpreter now support both the standalone CLI
and a document-owned runtime in Mantle's small HTML/CSS engine. The native
document host connects script execution to that engine's DOM and input events;
there is no JavaScript forwarding layer. This integration expands the original
Rustscript capability SDK and preserves its separate WASM diagnostic ABI. It
does not establish the previously proposed Servo page-WASM native bridge or
Apple tracking/recording capabilities.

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

A tracing heap holds strings, arrays and records. Suspended frames and retained
task results participate in its roots. Execution uses an instruction quantum
and fuel/deadline budgets, with limits for frames, tasks, registers and heap
allocations. All frame registers remain roots until their frame returns; there
is no register liveness optimization yet.

The standalone `Vm::new`/`run` mode retains completed tasks and their results
for the invocation. Its task limit counts all tasks created, including completed
ones and host timer tasks. The CLI waits for outstanding tasks even when the
top-level entry has returned, and any task failure aborts the invocation. This
accounting has not changed for the browser milestone.

The `Vm::new_document` mode supports a document that remains open and waits for
input. Active tasks remain rooted, while completed tasks can be reclaimed once
they are unreachable from active frames, reachable heap values and retained
task results. Reused task slots receive new generation identities. The task
limit bounds retained task slots rather than all tasks ever created. Host
completion identities are also scoped to one VM invocation, so reused slots
cannot make an old completion valid again.

The controls are prototype resource limits, not a certified security sandbox
or a hard process-memory limit; compiler metadata and host allocations also
consume memory. The current browser embedding runs in the native application's
process. Stronger process isolation and additional native capability authority
remain separate work.

The standalone host surface consists of `console.log(number)`,
`console.write(string)`, `sleep(number)` and `diagnostic.probeAdd(number, number)`.
Console methods print one line. The sleep duration is milliseconds. Diagnostic
calls require the CLI's explicit `--allow-diagnostic` setting and use the
existing diagnostic operation's signed 32-bit wrapping addition semantics.
This permission belongs to the standalone test harness and proves no browser
origin, activation, user consent or native page-call provenance.

Hosts register typed functions and retain their own trusted context. Guests
cannot create that context. The host value boundary supports numbers, booleans,
strings, `void` and closed records with exact, canonically sorted field names
and declared field types. Record shapes and values are validated before import;
record/string allocations are charged to the guest heap. Guest heap references,
arrays and task handles do not cross this boundary. Asynchronous host work is
associated with native completion identities; cancellation must invalidate
pending delivery. The runtime has no ambient guest filesystem, network,
arbitrary FFI or process API.
The convenience `run` API performs failure cleanup. Embedders using `Vm::step`
retain lifecycle responsibility: call `cancel(host)` on shutdown. A failing
external `complete` call marks the invocation failed; the next `step` performs
cancellation, or the embedder can cancel immediately. Dropping a VM cannot
cancel work held by an independently owned host. Host implementations are
trusted Rust code and must return promptly; instruction/deadline checks cannot
preempt a blocking host function.

Default compiler limits are 1 MiB source, 100,000 tokens, nesting depth 64, 1,024 record
properties, 128-byte identifiers, 4,096 nodes per inferred type and 100,000 type
metadata nodes per program. Standalone execution defaults to 10 million instructions,
1,024 instructions per scheduling quantum, 256 live frames, 100,000 live register
slots, 1,024 total tasks, 16 MiB accounted heap and a 30-second wall deadline.
Console capture is independently bounded to 1 MiB including line overhead.
Run `rustscript --help` for CLI resource overrides; structural compiler guards
remain in effect even when source limits are raised.

## Document scripts and UI operations

The browser engine selects one external script declared as
`<script type="application/rustscript" src="app.rts"></script>`. Inline scripts
are unsupported; multiple eligible external scripts are diagnosed and none is
selected. Ordinary JavaScript scripts and `onclick`-style attributes are
diagnosed and do not execute. Resource loading and native document navigation
belong to the embedding, not to an ambient script networking API.

Each loaded document owns its DOM, registered host and VM. The browser host
provides the console methods and `sleep`, excludes `diagnostic.probeAdd`, and
adds these typed operations:

| Operation | Result and behavior |
| --- | --- |
| `ui.find(id: string)` | `number`: finds the exact HTML `id`; a missing element fails the script. |
| `ui.setText(node: number, value: string)` | `void`: replaces a content element's text and removes its children. |
| `ui.setClass(node: number, value: string)` | `void`: replaces the element's complete class attribute. |
| `ui.setValue(node: number, value: string)` | `void`: updates an `input type=text` value. |
| `ui.getValue(node: number)` | `string`: reads an `input type=text` value. |
| `ui.nextEvent()` | A task yielding the closed event record described below. |
| `text.number(value: number)` | `string`: formats a number using the host's numeric formatting. |
| `text.concat(left: string, right: string)` | `string`: concatenates two strings within the host's text limit. |

The inferred return type of `ui.nextEvent()` is
`Task<{ key: string; kind: string; target: number; value: string }>`. Event kinds
are `click`, `input`, `keydown` and `change`; the native embedding supplies the
key and value strings. Input/change delivery updates the text input's DOM value
before the script receives its event. Events go to the oldest pending waiter,
or enter a bounded FIFO queue. Delivery is a document input interface, not proof
of the user activation or consent needed for future privileged native services.

```typescript
const output = ui.find("count");
const button = ui.find("increment");
let count = 0;
while (true) {
    const event = await ui.nextEvent();
    if (event.kind == "click" && event.target == button) {
        count = count + 1;
        ui.setText(output, text.number(count));
    }
}
```

Node handles are generation-scoped safe integers representable exactly by
`number`. Every node operation checks that the target belongs to the owning
document and remains attached. Replacing a parent's text invalidates handles
to its removed descendants. Navigation cancels the old VM, pending timers and
event waiters before installing the replacement document; foreign or stale
nodes and late completions are rejected. Mutations mark layout dirty, and the
native frame callback rebuilds the display list using platform text measurement.
The embedding's C ABI is a trusted native interface, not guest-accessible FFI.

The application runs at most eight 1,024-instruction quanta per native frame
callback. A document can remain idle awaiting input or a timer without consuming
its wall deadline. A native completion that wakes a fully quiescent document
starts a fresh execution budget; an `await` that leaves runnable work does not
reset it. A continuously runnable loop therefore reaches the fuel or deadline
limit. The current document budget is 200,000 instructions and 250 milliseconds
per active period, 128 frames, 128 retained task slots, 20,000 live register slots
and 8 MiB accounted heap. Native scheduling delays while runnable count toward
the wall deadline; this is not a CPU-time budget.

The document host accepts at most 64 queued events and 64 pending event waiters.
UI mutation arguments, event values and concatenated strings are limited to
8,192 UTF-8 bytes; class attributes have a tighter 4,096-byte limit and event
keys are limited to 64 bytes. Native UI/event strings reject NUL so values cannot
be silently truncated at the trusted embedding boundary. `sleep` accepts finite durations from 0 through
30,000 milliseconds. Runtime failures stop script work and cancel outstanding
operations while leaving the document available for native navigation and text
editing. The counter and form examples in `fixtures/browser` exercise these
interfaces. Rendering and browser limitations are documented in
[LIGHTWEIGHT_ENGINE.md](LIGHTWEIGHT_ENGINE.md).

## Running and measuring

Use the workspace's Rust 1.99.0 toolchain for the compiler, VM, current document
engine and native embedding. The historical Servo checkout's upstream toolchain
and the portable capability core's compatibility boundary remain separate.
Commands:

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
