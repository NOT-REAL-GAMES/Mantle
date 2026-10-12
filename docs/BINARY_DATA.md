# ES2025 binary data

This is the implementation contract for nonshared binary data in the JavaScript
lane of Rustscript. [STATUS.md](STATUS.md) records verified support and remaining
failures. It does not change authored Rustscript's type system, expose file or
device access, or establish browser API compatibility.

The authority is ECMA-262, 16th edition: `ToIndex`, ArrayBuffer, DataView, numeric
byte conversion and the integer-indexed object algorithms. The ES2025 Test262
corpus and its original helper contracts stay pinned by
[the conformance workflow](../tools/test262-es2025/README.md).

## Storage and execution

An ArrayBuffer owns one allocation. Views retain the buffer's identity, offset
and either a fixed length or an automatic length; views do not copy its bytes.
Garbage collection follows the view-to-buffer reference. Detached state is
distinct from an attached buffer whose length is zero.

Resizable buffers retain their maximum length after detachment, so `resizable`
can remain true while `byteLength` and `maxByteLength` return zero. Fixed views
can become out of bounds after shrinking and become usable again after growth.
Length-tracking views derive their current length from the buffer. DataView's
length and offset accessors throw for detached or out-of-bounds views, while its
`buffer` accessor retains the original object identity.

The portable backing-store domain is **0 through 2,147,483,647 bytes**. It uses
the signed byte-index range of Rust's `Vec` on the supported wasm32 target on
all platforms. A block outside that domain fails allocation feasibility with
`RangeError`, at the specified point in the algorithm. This is separate from
`ToIndex`, which validates logical indices through `2^53−1` without clamping.

Within that domain, a declared maximum records a bound; it does not reserve or
commit that many bytes. Committed storage and temporary replacement/copy storage
must fit the existing VM resource profile. Fuel, active-time and accounted-heap
exhaustion remain fatal resource outcomes. The backend limit must never turn
exhaustion of the smaller production quota into a catchable `RangeError`.

Allocation capacity is admitted before allocation and counted once per owner.
Zero initialization and copying run in bounded chunks through ordinary VM
continuations. No borrowed byte slice may survive a guest callback, resize,
detach, allocation safepoint or yield. Replacement storage is private until its
initialization and copying succeed; failed or cancelled preparation must not
detach the source or publish partially initialized data.

Conversions and constructor/species lookups use normal resumable guest calls.
Bounds checks use current storage at the algorithm's specified witness points.
For example, a DataView setter converts the index and value before checking
whether conversion callbacks detached or resized its buffer.

DataView loads and stores are unaligned and use explicit endianness, defaulting
to big endian. Integer stores truncate and wrap rather than saturate. Float16
rounds directly from binary64 using ties to even; it must not round through
binary32. Signed zero and infinities are preserved, and NaN representations stay
within the specification's permitted choices.

## Number typed-array foundation

The ten Number families share the same nonshared buffers: Int8Array, Uint8Array,
Uint8ClampedArray, Int16Array, Uint16Array, Int32Array, Uint32Array, Float16Array,
Float32Array and Float64Array. Their elements are binary storage, not ordinary
per-element properties. A view traces its buffer identity and retains an offset,
element kind and fixed or tracking length. Native byte order is consistent
across views; DataView still takes an explicit endianness argument.

Construction distinguishes primitive lengths, existing buffers, typed views,
iterables and array-like objects. Typed-view input bypasses overridden public
length/iterator/constructor properties. Same-kind copies preserve raw bits;
cross-kind copies convert numeric values. Iterable input is exhausted into a
bounded private list before value conversion. Array-like input obtains its
length once, then reads and converts each element in order. Storage initialization
and copies yield in bounded chunks; unpublished storage and private lists are
released on abrupt completion or cancellation.

Canonical numeric property names use the integer-indexed internal methods.
Invalid numeric names suppress prototype lookup and cannot create expandos;
noncanonical names remain ordinary properties. Valid virtual descriptors report
writable/enumerable/configurable true, but deletion and attempts to make them
nonconfigurable fail. Same-receiver writes convert their value before checking
current bounds; different-receiver invalid writes succeed without conversion or
property creation. Definition checks validity and descriptor flags before value
conversion, then rechecks bounds after callbacks.

Object reflection, integrity levels, spread, and generic Array species writes
must use these same virtual properties. A nonempty fixed view can prevent
extensions but cannot seal or freeze its indexed properties. Both fixed and
tracking views over a resizable nonshared buffer reject PreventExtensions.
Public length and buffer shadows never replace internal slots.

The local frontend and Node cases share
`tests/fixtures/js-typed-array-foundation.json`. Three normative controls preserve
known Node 18.16.1/24.19.0 disagreements: invalid different-receiver writes invoke
conversion in those engines, and their `Object.isSealed` shortcut ignores the
virtual descriptors' configurable flag. The fixture retains edition-16
§§10.4.5.6 and 7.3.16 expectations, with separately recorded reference outcomes.
All other available reference cases are ordinary differentials. Node18's absent
Float16/resizable APIs are observed explicitly; Mantle still must meet each
specification assertion. The upstream corpus and its helper lists are unchanged.

## Number typed-array algorithms

Number typed arrays implement `from`/`of`, keys/values/entries, the callback and search
methods, string conversion, mutation, species-aware copies, and copy-by-change
methods for all ten Number families. These use the existing VM and backing
storage. No secondary interpreter or dependency is introduced. Verification
results and any remaining algorithm failures belong in STATUS.md; this contract
does not assert complete typed-array conformance.

Typed-array iterators share the Array iterator prototype but read internal view
length and validate current bounds on every `next`. Borrowed Array iterators
follow that same rule for typed targets. Abrupt completion permanently completes
the iterator. Static `from` exhausts iterable input before construction, mapping
and conversion, while array-like input reads length before construction and then
reads/maps/converts one element at a time.

Each method retains its own observable ordering. `map` creates its species result
before callbacks; `filter` collects selected values before species construction.
`subarray` passes two or three constructor arguments as specified, preserving
automatic length. `toReversed`, `toSorted` and `with` use the actual element
family's intrinsic constructor, bypassing public constructor/species shadows.

`set` snapshots overlapping typed sources. In contrast, same-kind `slice` with
an aliased species result copies bytes forward, and `copyWithin` uses directional
copying with the original count and current byte limit. Same-kind byte-copy
operations preserve NaN payload bits. Numeric sorting is stable, orders negative
zero before positive zero and NaNs last, and snapshots values before calling a
comparator. Comparator exceptions prevent sort writeback.

Guest callbacks, coercions and constructors run in normal VM frames. Private
method scratch holds filter values, merge-sort storage, alias snapshots and
UTF-16 output. It is traced, admitted against the existing heap budget and
released when its owning frame returns, throws, exhausts a quota or is cancelled.
`toLocaleString` dynamically calls each element's Number method. Number's branded
method uses the non-ECMA-402 decimal fallback permitted by §21.1.3.4; this does not
establish Intl or locale-sensitive formatting support.

The separate `tests/fixtures/js-typed-array-algorithms.json` contains positive
controls alongside negative cases, so absent methods cannot pass accidentally.
Four controls retain pinned edition-16 behavior where Node 24.19.0 differs:
iterator completion after detach/OOB, backwards `copyWithin` after shrinking a
tracking view, and `subarray`'s exact species argument count. Exact reference
observations are retained; Mantle must satisfy the specification assertions.
Shared memory, Proxy and foreign-realm dependencies remain separate work.

## BigInt primitive and binary storage

The connected BigInt implementation adds an exact integer primitive, its operators
and conversions, BigInt64Array, BigUint64Array and DataView's `getBigInt64`,
`getBigUint64`, `setBigInt64` and `setBigUint64`. STATUS.md records the completed
checks and remaining limitations separately from this implementation contract.
This uses the existing VM, buffer ownership and resource limits, without a new
execution tier or arithmetic dependency.

Values through 64 magnitude bits fit inline; larger primitive values retain
immutable shared limbs. Arithmetic, parsing and formatting advance through
metered VM continuations with frame-owned scratch. Retained limbs and temporary
capacities are included in the existing heap accounting. Primitive BigInt has
no negative zero. Signed division truncates toward zero, and remainder retains
the dividend's sign. Explicit `BigInt(number)` requires an integral finite
Number; `Number(bigint)` rounds to binary64. These explicit conversions do not
permit mixed Number/BigInt arithmetic or implicit Number conversion.

Binary stores perform ToBigInt, so they accept eligible string, Boolean and
object conversions but reject Number values. They retain the low 64 bits in
two's-complement form; reads produce exact signed or unsigned BigInt values.
DataView keeps its explicit endianness, unaligned access and required ordering
of receiver validation, index conversion, value conversion and current-buffer
checks. Lengths, offsets and indices still use the Number-based ToIndex rules.

Both BigInt typed families share integer-indexed properties, reflection,
resizable views, detachment, iterators and the existing typed-array methods.
Typed-source construction and `set` reject a Number/BigInt content-type mismatch
at their specified validation points. Species results must have the required
content type; changing signedness within the BigInt families is permitted.
Default sorting compares exact BigInt values without a Number intermediary;
custom comparator results still undergo ToNumber. Overlapping `set` preserves
the source snapshot, and same-kind byte-copy paths preserve the stored bytes.

Local positive controls cover primitive arithmetic and conversion as well as
binary storage. Historical expected-TypeError passes remain qualified as
historical evidence; they cannot be retroactively treated as proof that an
absent BigInt method had been implemented.

## Connected implementation sequence

1. Nonshared ArrayBuffer construction, metadata, species-aware slicing,
   resizing, transfer, detachment and `isView`; DataView construction, accessors
   and all Number-valued getters/setters, including Float16. Test262's trusted
   detach function must invoke the same real detach operation.
2. All ten Number typed-array constructors, including Float16Array, with shared
   backing bytes and proper integer-indexed internal methods. Constructor
   overloads, canonical numeric keys, virtual descriptors, receiver-dependent
   writes and reflection are part of this foundation.
3. Typed-array algorithms with their actual species, iteration, conversion and
   resize rules. Generic Array implementations are reusable only where those
   rules agree; typed arrays must not become ordinary property-per-element
   Arrays.
4. A genuine BigInt primitive and its operators/coercions connected to
   BigInt64Array, BigUint64Array and DataView's BigInt methods. This implementation
   connects that stage; STATUS.md records its verification. Number substitutes
   are not acceptable.
5. SharedArrayBuffer, agents and Atomics with a real shared-memory model and host
   scheduling. Single-thread ordinary loads cannot establish this capability.

Proxy, foreign realms, missing constructor reflection, syntax and harness
dependencies remain explicit nonpasses until their corresponding mechanisms
exist. The generic typed-array helpers must retain all required constructor
families; reducing their lists would silently reduce the tested semantics.

## Evidence

The first storage/view selection includes the complete unchanged ArrayBuffer and
DataView directories, plus constructor, reflection and Array/species controls.
The connected nonshared selection includes the complete TypedArray and
TypedArrayConstructors directories as those foundations land. Full native
results remain necessary because shared object operations affect other families.

Raw Test262 passes do not, by themselves, establish complete API support. In the
first focused run, 24 DataView variants pass because calling an absent BigInt
method produces the expected TypeError. Those outcomes remain in the unchanged
report, with their source identities recorded in the checkpoint audit; they are
not evidence of BigInt support. Keep execution verdicts and capability
qualifications separate. Do not add test-ID branches or change feature admission
after observing outcomes. Metadata tags alone cannot prove that every dependency
or assertion exercised a supported operation.

The later pre-BigInt baseline at `90e6efc` contains 30 such DataView passes,
recorded by exact source and variant in the BigInt checkpoint's prior-pass
inventory. These counts describe different preserved baselines; neither is a
new BigInt candidate result.

Tests must cover aliasing and collection, detached and out-of-bounds states,
callbacks that resize or detach, allocation failure before commit, cancellation,
zero filling, exact numeric conversions, endianness and native yields. Maintain
separate evidence for portable execution, Apple builds, browser runtime,
physical-device behavior and shipping eligibility. No simulator is required.
