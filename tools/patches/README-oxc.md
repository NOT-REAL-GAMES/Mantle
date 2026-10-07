# Bounded Oxc compiler dependency

Mantle pins Oxc 0.153.0 (MIT, Rust 1.97+) for parsing and lexical/syntax analysis.
It executes resulting bytecode in Rustscript; Oxc is not a page execution engine.

Run `python3 tools/prepare-js-parser.py` before a fresh Cargo invocation. The
script reuses a checksum-verified Cargo registry archive where available,
otherwise downloads the identical crate archive. It applies
`oxc-0.153.0-bounds.patch` to ignored `vendor/oxc-parser` and
`vendor/oxc-allocator` checkouts without editing the registry cache.
`--write-patch` regenerates the patch deterministically from pristine archives
and `oxc-mantle-guard.rs`; use it only when reviewing changes to the guards.

The patch retains 478 stable grammar/helper site IDs and guards 470 routines, token consumption, and
the arena's common fast allocation-attempt path. A thread-local scoped budget
throws a distinct internal unwind payload before exceeding a limit. This does
not invoke the application's panic hook. The frontend catches that payload and
returns a Resource diagnostic. The scope restores any previous budget on exit.

Default compilation limits are 1 MiB of source, 512 simultaneous parser-routine
entries, 200,000 consumed tokens, 1,000,000 parser-routine calls, 32 MiB cumulative
charged arena allocation requests, AST depth 128 and 200,000 AST nodes.
The AST visitor enforces its limits before semantic analysis, which prevents
left-associated expressions from creating arbitrarily deep semantic traversal.
Lowering separately bounds generated functions, instructions, registers and
recursive traversal. Parsing runs on a dedicated worker with an 8 MiB stack.
The 512 bound counts metered parser functions, not syntactic delimiter nesting.
Eight checksum-audited constant getters are unmetered: cursor `cur_kind`, `at`,
`cur_start`, `cur_token`, `end_span`, `token_source`, and parser `builder` and
`allocator`. They read/copy fields, construct a span, or borrow an existing
slice/reference. Their dependencies are constant getters too; none advances a
token, allocates, scans, reparses, invokes a callback or recurses. Advancing,
`eat`/`expect`, grammar, cover-grammar and recursive PURE helpers remain guarded.
The baseline unchanged openDAW profile spent 566,844 of its exhausted 1,000,000
routine-entry units in these eight getters. Removing their guard hooks removes
real TLS/RefCell overhead; it does not increase any numeric quota.

`compile_measured` reports the worker's active CPU time, including rejected
source, so eval/Function work counts against the originating VM activation even
while the VM thread waits on a compiler worker. Unsupported clock targets use
elapsed time. Source locations use precomputed line starts and UTF-16 column
corrections, including CRLF and Unicode line separators.

Oxc's optional regular-expression parser is excluded by disabled default
features. Literal patterns are validated by the VM's separately bounded UTF-16
regex parser before a program is installed, then created through an intrinsic
instruction independent of the mutable global `RegExp` binding.

Arena accounting intentionally charges alignment and repeated allocation
attempts conservatively. It is not a physical-process-memory ceiling: chunk
capacity, source, source maps, semantic hash tables, compiled bytecode and the
worker stack have separate overhead. The ordinary pinned HTML5Test corpus fits
these limits without changing page VM fuel, deadlines or heap limits.

Adversarial tests exercise 5,000 nested parentheses, unary operations,
assignments, blocks, a PURE-annotated member chain, and a left-deep binary expression, plus tiny token and
arena limits and recovery after quota termination. These bounds reduce denial
of service risk; they do not establish a production browser sandbox. Keep the
patch and tests in the review when updating Oxc.

## Opt-in compiler profiles

`rustscript_js::compile_profiled` accepts the same limits plus an explicit script
or module grammar goal. Existing compilation and CPU-measurement APIs are
unchanged. Profiling never installs or runs a program. The generated guard site
table has a SHA-256 identity and a hard maximum of 1,024 slots; only a profiled
compilation allocates its fixed histogram. Rejected operations retain accepted
work counters and the rejection kind/site without counting the failed operation
as completed. Profiles are extracted after unwinding and before the TLS scope is
restored. Nested scopes and independent compiler workers retain separate data.

The compilation-only example emits one JSON record per local file:

```sh
cargo build -j 1 -p rustscript-js --release --example profile
./target/release/examples/profile --module artifacts/opendaw-audit/entry.js
./target/release/examples/profile --script tests/corpus/html5test/scripts/base.js tests/corpus/html5test/scripts/9/engine.js tests/corpus/html5test/scripts/9/data.js
```

Use the coordinated serial compiler slot on the development Mac. The driver
allows at most 32 files, reads at most the source limit plus one byte, accepts no
limit-raising arguments, and exits 1 if any compilation is rejected. Its labelled
FNV-1a source fingerprint is non-cryptographic; corpus audit manifests retain
SHA-256 identities. The site-table SHA-256 must match before comparing site IDs. A separate metering
policy SHA-256 identifies which sites are guarded and the audited pristine-body
hashes. The current policy is `oxc-0.153.0-constant-getters-v1`; comparisons with
the original all-guarded baseline must name that policy change. Exempt IDs stay
in the table and JSON with `guarded: false` and zero counts. Those zeros mean
unmetered, not unused. The generator rejects any changed exempt method body.

`token_quota_units` counts the existing `next_token` guard, including lookahead;
it is not a distinct-source-token count. First-token and special lexer paths
retain their existing accounting. Lexer offsets are observations, not precise
error spans. Arena bytes conservatively count allocation requests through all
compiler phases. Phase reports distinguish parser, AST checks, semantic analysis
and lowering and retain unfinished-phase diagnostics. Worker active CPU includes
rejected compilation, with the existing elapsed-time fallback identified by the
clock flag. CPU measurements with profiling enabled include instrumentation
cost; deterministic comparisons use counters, while performance comparisons
must also measure the ordinary compiler path.
