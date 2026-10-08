# Bounded interpreter measurements

These five small workloads isolate a few interpreter paths. They are not a
browser workload, a conformance suite, or a general performance score. Source
and arithmetic expectations were fixed before the compact string-constant
candidate, against baseline `6234741c9b9541b6995bcc88c699fff69c095cee`.

Build and execute serially with the pinned toolchain and the existing caches:

```sh
MACOSX_DEPLOYMENT_TARGET=14.0 cargo build --release -j 1 -p rustscript-js --example runtime_profile
target/release/examples/runtime_profile --manifest benchmarks/interpreter/manifest.json
```

`--workload utf16-constants` selects one exact manifest name; `--iterations 15`
sets the number of repeated jobs, from 1 through 32. Without these options the
driver runs all five workloads with 15 repeated jobs each. Preserve separate
baseline and candidate executables and record their SHA-256 hashes, the source
revision/patch, target, toolchain and build flags before comparing them. Run
them serially on the same machine; use the checkpoint's predeclared ordering
and retain every sample, failure, and checksum mismatch. No speedup is assumed.

The driver uses a fresh realm per workload, compiles and installs its original
source once, and runs its top-level Script once. The Script defines
`benchmark()` and initializes `result` by calling it. It then queues identical
zero-argument calls to the global `benchmark` in the same realm. Every cold and
repeated job must return the frozen finite numeric or boolean checksum. The
workloads retain no evolving cross-call state. Their checksums are independently
derived arithmetic controls recorded in `manifest.json`; they were not learned
from a candidate implementation. A reference engine with `DataView` Float16
support is required to execute all five unchanged sources (the checkpoint uses
Node 24; Node 18 lacks those methods).

| Workload | What it exercises | Expected checksum |
| --- | --- | ---: |
| `utf16-constants` | Repeated 192/164-unit constants, surrogate pair, lone surrogate and indexed UTF-16 reads | 114160256 |
| `object-string-churn` | Short strings, object allocation and own-property copying | 153408 |
| `sparse-transforms` | Hole-preserving map, filter and reduction over sparse arrays | 561408 |
| `dataview-numbers` | Signed/unsigned integers, Float16/32/64, endian changes and negative zero | 1186048 |
| `numeric-control` | Integer arithmetic and loop dispatch without per-iteration object creation | 4073321 |

The only output is one JSON report. Failure exits nonzero and retains the
failing sample's evidence. The report includes:

- Separate compiler, realm initialization and installation wall times.
- Static function/instruction/register counts, string-constant logical UTF-16
  units and inline instruction size. These are not allocator footprint estimates.
- A cold job and each repeated job's wall nanoseconds, active microseconds,
  executed instructions, charged work units, category charges, yields, completed
  jobs and collection/time/visited-entry deltas from the existing `JsStats`.
- Current owned-heap estimates before/after each job and the realm's **cumulative**
  peak accounted bytes. The peak cannot be reset through the public API, includes
  attempted admissions, and is not a per-job peak or operating-system footprint.
  Current owned bytes may include garbage awaiting a normal collection; this
  driver does not force collection. GC active time is part of total active time.
- Whether the VM uses a thread CPU clock, the unchanged runtime limits, source
  bytes/fingerprint, and the SHA-256 stated by the frozen manifest. The driver
  verifies FNV-1a64 and byte length itself; FNV is only a mismatch detector, not
  cryptographic authentication. External evidence must verify the SHA-256 hashes.

The manifest and each source read are capped at 1 MiB. At most 16 manifest
workloads and 32 repeated jobs per workload are admitted. Sources must be single
filenames beside the manifest. Compilation uses the usual trusted-fixture
compiler limits and every execution uses `JsLimits::default()` unchanged. Host
services and dynamic compilation have no implementation in this driver;
unsupported-operation evidence fails the measurement even if guest code catches
the error. A job must finish exactly one queued job. Resource failures stay
failures, with no retries, altered limits or result substitution.

Timing reads occur around phases/jobs, never around individual instructions.
The normal VM's existing clock, work accounting and GC remain active. Compiler
time, installation time, warm execution, instruction counts, and memory estimates
must be compared separately. This driver does not measure physical device
presentation, browser scheduling, native host work, or a JIT.
