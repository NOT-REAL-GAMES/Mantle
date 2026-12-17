# Shared-memory implementation contract

ES2025 `SharedArrayBuffer` (section 25.2) and `Atomics` (section 25.4) are
implemented on top of the storage foundation described first. Test262 results
and build evidence live in STATUS.md.

## Fixed-length storage foundation

`rustscript_vm::js::shared_memory` is a trusted Rust API on targets with native
64-bit atomics. It installs nothing in a realm by itself.
The backing allocation is an immutable-length vector of aligned `AtomicU64`
cells. All accesses use these cells, including ordinary byte copies. There are
no overlapping atomic types, plain-byte aliases or unsafe casts. Bytes within a
cell use a fixed little-endian encoding; numeric operations take an explicit
byte order. Aligned 1/2/4/8-byte elements fit one cell and cannot tear.

Masked compare-and-swap preserves neighboring bytes for smaller elements.
Each call attempts at most eight exchanges and reports completion or retry,
plus work used. The embedding must admit the work bound first and retain the
converted operands across retries. Full-cell operations use native atomics.
All operations currently use sequential consistency. Raw reads cover at most
4 KiB; raw writes advance by at most one cell and report the committed prefix.
Unaligned operations spanning cells are not whole-range snapshots.

Construction reserves a bounded, fallible payload allocation after admission,
then zeroes at most 4 KiB per step. A partially initialized builder cannot become
a shared block. Its admission is refunded on cancellation or final destruction,
after storage is freed. The same account owns the allocation once when handles
are shared; local wrappers, Arc control blocks, threads and message records need
their own admission. This is not a claim that every standard-library allocation
can recover from out-of-memory failure.

Existing nonshared ArrayBuffer/DataView/typed-array accesses now use copied
scalars, bounded chunks and ordered byte operations. No storage borrow escapes
to guest code. Scalar and raw-copy paths remain separate: shared integration
must still distinguish typed-array no-tear requirements from DataView accesses,
and preserve byte-copy overlap order, resizable-buffer revalidation and raw NaN
payloads. The facade itself does not expose shared memory.

## Agent clusters and shared buffers

`rustscript_vm::js::shared_cluster` holds what agents share. A `JsSharedCluster`
is one admission account, one waiter list and a small table of exported blocks.
The embedding creates it with a byte allowance and joins realms to it with
`JsRuntime::enable_shared_memory(cluster, owner, can_block)`.

A shared buffer is a list of 4 KiB pages of the storage foundation. Pages never
move. A growable buffer allocates and zeroes one page per step and publishes the
new length only after the pages exist, so a large `maxByteLength` allocates
nothing up front and a reader never sees unzeroed bytes. Lengths only grow.
Every page is charged to the cluster's account, once, however many agents hold
the buffer.

The owner's heap limit is the cluster's allowance. The owner publishes its
local heap to the account, so an allocation by any agent is admitted against the
owner's local heap and the cluster's shared bytes together. An embedding that
starts another agent reserves that agent's local heap from the same account
with `try_reserve`, so a cluster never receives a fresh allowance per agent.

`Atomics` is installed in every realm, as ES2025 requires, and works on
nonshared integer typed arrays. `SharedArrayBuffer` exists only in a realm the
embedding joined to a cluster. Browser page realms are not joined, which matches
a page that is not cross-origin isolated. `SharedArrayBuffer` and `ArrayBuffer`
are distinct brands: neither answers the other's methods, and a shared buffer is
never detached.

## Atomics

The observable algorithms (argument validation and conversion order, species
lookup for `slice`, the wait and notify protocols) are verified bytecode
helpers over one private intrinsic, like Proxy and the RegExp protocols. The
intrinsic's native operations run no guest code.

Read-modify-write operations use the foundation's native atomics for whole
cells and bounded masked compare-and-swap for smaller elements. `isLockFree`
answers true for 1, 2, 4 and 8, which is what the backend provides.

`Atomics.wait` compares the element and enters the waiter list under the list's
lock, the same lock `Atomics.notify` takes, so no notification falls between
the comparison and the registration. Waiters wake oldest first, keyed by block
identity and absolute byte offset. A parked agent blocks for at most 20 ms per
`run` call and then ends its slice, so the embedding can always cancel it;
`JsRuntime::cancel` removes its waiter. An agent whose [[CanBlock]] is false
throws a TypeError from `Atomics.wait` and can still use `Atomics.waitAsync`.

`Atomics.waitAsync` promises are settled by the agent that owns them, as jobs,
at the start of a `run` call and before a run reports idle. `next_wait_deadline`
and `pending_async_waits` tell the embedding whether an idle agent still has a
wait that a timeout or another agent can finish. Timeouts are real elapsed
time; nothing reports a timeout that did not happen.

## Test262 agents

The Test262 runner implements `$262.agent` in
`crates/rustscript-js/src/test262_agents.rs`. Each started agent is a separate
runtime on its own native thread, joined to the test agent's cluster. Only
shared block handles and bounded copied values (a Number or BigInt with a
broadcast, report strings) cross threads. Starting an agent and delivering a
broadcast are acknowledged, with a five-second bound. At most eight agents run
per case.

Each agent reserves a 2 MiB local heap from the cluster's allowance. The fuel
and CPU time agents use are charged to the test agent's running job, so the
case's ordinary fuel and active-time limits cover the whole cluster. Time spent
blocked in a wait or a sleep is not active time.

Every agent is stopped and joined before the case reports. An agent that ended
in an error fails a case that otherwise completed, in the category of its
error (runtime, resource or unsupported). The report's `agents` member records
how many agents started and how many failed.

`atomicsHelper.js` replaces a missing `setTimeout` with a promise loop that
polls `Date.now()`, which would spend the whole active-time allowance waiting.
Cases that include that helper therefore get a host `setTimeout`, as the helper
allows. No other case does.

## Limits of this work

Browser Workers, cross-origin isolation and `postMessage` of shared buffers are
not implemented; only the Test262 runner starts agents today. An embedding
that does must give each agent its own thread and runtime, reserve its heap
from the cluster and charge its work, as the runner does.

The pinned edition-16 corpus and original scripts stay unchanged. Native
concurrency tests establish storage properties; they do not establish browser
Workers, iPhone operation or worldwide distribution eligibility.
