# Shared-memory implementation contract

The ES2025 Atomics work starts with storage, then connects that storage to the
existing JavaScript VM. This document separates the implemented foundation from
the remaining integration. Test262 results and build evidence live in STATUS.md.

## Fixed-length storage foundation

`rustscript_vm::js::shared_memory` is a trusted Rust API on targets with native
64-bit atomics. It does not install `SharedArrayBuffer` or `Atomics` in a realm.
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

## Remaining integration

1. Connect fixed and growable shared buffers to VM objects, DataView and every
   typed-array operation, with distinct brands, identities and aggregate memory
   accounting. Growable storage needs stable atomic pages and bounded publication
   after zeroing; a large maximum length must not allocate the whole maximum.
2. Add the ES2025 nonblocking Atomics methods, including correct Number/BigInt
   conversions, metadata, ordinary-ArrayBuffer support and resumable contention.
   `isLockFree` must describe the actual backend.
3. Implement wait/notify/waitAsync with queues keyed by block identity and
   absolute byte offset, atomic registration, exact notification counts and
   owner-thread promise delivery. Browser main agents cannot block. Parked
   execution must remain cancelable without running another job on that agent.
4. Add real Test262 agents with separate runtimes on bounded native threads.
   Only shared handles and bounded copied messages cross threads. Start,
   broadcast, reports and termination need acknowledgements and cancellation;
   every child must be joined before a case finishes.

Agent clusters must share fuel, active-work and heap admission instead of
receiving a fresh global allowance per child. Account shared bytes once and
local heaps separately. Background pause, navigation, Stop and resource failure
must wake and terminate waits, sleeps and pending compilations. Guest timeouts
and a diagnostic watchdog are different mechanisms; never fake a guest timeout
to finish a case. A future external-event completion policy must retain pending
waits and agents when the current local job queue becomes empty.

The pinned edition-16 corpus and original scripts stay unchanged. The complete
Atomics/shared-buffer selection and binary regression controls are selected by
source, not observed outcomes. Native concurrency tests establish storage
properties; they do not establish JavaScript semantics, browser Workers,
cross-origin isolation, iPhone operation or worldwide distribution eligibility.
