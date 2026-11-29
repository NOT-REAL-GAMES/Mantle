# Frozen ES2025 corpus workflow

This is the current live-fixture workflow; historical ES5 tools remain under `tools/test262`.
It prepares real source tests and execution plans. It does not establish ES2025
parity and does not select tests based on what Mantle currently implements.

The checked-in manifest pins Test262 commit
`6a73fa8f114611269ce4442e8f19a31239cb3827` (2025-06-09), the complete test and
harness trees, licensing, interpretation rules, feature catalog, and the exact
upstream Python metadata parser and its `monkeyYaml` dependency. The frozen
[ECMA-262 16th edition](https://262.ecma-international.org/16.0/) is separately
hashed. Upstream checkout, specification download, packages and reports remain
under ignored `vendor/` or `artifacts/` paths.

Run:

```sh
node tools/test262-es2025/prepare.mjs
node tools/test262-es2025/audit.mjs
node tools/test262-es2025/package.mjs
CARGO_BUILD_JOBS=1 cargo build --locked --release -p rustscript-js --example test262_modern
node tools/test262-es2025/run.mjs --limit 200 --output artifacts/test262-es2025/smoke
node --test tests/test262-es2025-package.test.mjs
```

Preparation never resets an existing checkout. A different revision or changed
source/specification requires an explicit pin review. Python 3 and Node 18+ are
required; Python comes from `MANTLE_TEST262_PYTHON` when set, otherwise `python3`.
No third-party YAML installation is needed. Both upstream parser files are
verified before import; Python bytecode caches are disabled.

`scope.json` separates language/built-ins/web Annex B from proposal, post-edition,
Intl402, staging and harness-test inventories. `regexp-duplicate-named-groups`
is included despite its stale proposal heading: edition 16 has the corresponding
`MightBothParticipate` semantics. Conversely, `Error.isError` is outside edition
16 despite the pin's standard-feature heading. Seven newer web-compatible
call-expression assignment-target tests also live in the post-edition inventory;
edition 16 has no such Annex B section and marks those targets invalid.

All scope decisions and reasons are emitted per file. Unknown metadata, features,
missing includes and unknown directories are audit errors. Missing `esid` anchors
are a separate review inventory, not automatic exclusions: many upstream links
use older names, grammar-production names, or `pending`. The policy is a reviewed
edition boundary, not a proof that upstream's tests exhaust the specification.
Staging tests remain visible but are not asserted to be normative edition-16
requirements. The pinned upstream exclusion list is empty and is recorded.

Execution plans follow the pinned `INTERPRETING.md`:

- Fresh realm for each variant; unmarked tests have sloppy and strict variants.
- Strict variants prepend exactly `"use strict";\n` at execution. Original files
  are preserved, including BOMs, comments, CRLF and directive prologues.
- `module` selects Module grammar. `raw` independently prohibits rewriting and
  harness injection; the two actual `[module, raw]` files are therefore raw
  Modules, not Scripts. `_FIXTURE` files and JSON/data resources are not cases.
  A module case is sent to the driver with its importable files as `resources`:
  every `_FIXTURE` file of its directory, plus sibling files that the test or
  those files name as `'./<file>'`, transitively. The driver resolves relative
  specifiers against the importing file's URL and loads only from that list, so
  a module never reads the file system. Loading and linking errors are the
  `resolution` phase; errors thrown while a module evaluates are `runtime`.
  A request with no `resources` member at all comes from a sender that cannot
  deliver files (the native package streams resources after the cases); an
  import in such a case is reported as unsupported, never as a failure.
- Nonraw harness order is `assert.js`, `sta.js`, `doneprintHandle.js` for async,
  then includes in source order, including duplicates. Harness files execute as
  separate global Scripts before the test Script/Module in the same realm.
- Negative phase and intrinsic error type must both match. Unsupported syntax,
  host APIs, resources and timeouts cannot satisfy a negative test.
- The runner's ordinary `$262` object exposes its actual `global`, a VM-owned
  `detachArrayBuffer` function operating on real buffer storage, and a real
  branded callable `IsHTMLDDA` object. The latter preserves Object identity while
  applying Annex B Boolean, `typeof` and loose-nullish-equality behavior. These
  trusted capabilities are installed only in test realms, not ordinary page
  realms; `IsHTMLDDA` does not supply DOM `document.all` or HTMLAllCollection.
- `$262.agent` starts each agent as a separate runtime on its own thread in
  the test agent's cluster. `CanBlockIsFalse` and `CanBlockIsTrue` set the test
  agent's [[CanBlock]], which is true without a flag. Every agent is joined
  before the verdict, and an agent that ended in an error fails a case that
  otherwise completed. Agents share the case's heap, fuel and active-time
  limits. Cases that include `atomicsHelper.js` get a host `setTimeout`, which
  that helper uses when present; no other case does.
- `$262.createRealm` makes a real realm in the test agent's runtime and returns
  that realm's own `$262`; `$262.evalScript` evaluates a Script in the realm of
  the `$262` it belongs to. Realms share the case's heap, fuel and active-time
  limits, and one agent holds at most 16. The harness files are not loaded
  into a created realm.
- Async requires actual completion notification; GC
  requirements remain visible even when execution is currently unsupported.
  Remaining `$262` host operations terminate as unsupported on access, including
  inside catch blocks. These cases are not removed from the denominator.

The async runner observes the unchanged `doneprintHandle.js` print protocol after
the test starts. Positive async success requires exactly one exact UTF-16
`Test262:AsyncTestComplete`, no `Test262:AsyncTestFailure:` prefix, and drained VM
jobs/microtasks. Uncaught exceptions, sticky unsupported operations and fatal
resource exhaustion still take precedence over an earlier completion marker.
An idle test agent keeps running only while a real event can still arrive: a
pending host timer, an `Atomics.waitAsync` timeout that has not expired, or a
live agent that could notify a waiting promise. Otherwise an empty queue without
notification is an explicit incomplete-test failure, not a fabricated timeout. Parse-negative
classification still precedes evaluation. Reports retain typed `asyncCompletion`
evidence under policy `test262-print-closed-queue-quiescence-v1`.

Unhandled promise rejections are distinct from thrown exceptions. The pinned
corpus intentionally leaves some rejections unhandled, including in async tests
that successfully notify completion. Policy `diagnostic-only-pinned-test262-v1`
therefore records the total and first eight getter-free rejection summaries
without changing the verdict. This applies uniformly, with no source/ID exceptions.
A handler attached during the same checkpoint clears its pending diagnostic.
It does not weaken failure notifications, missing/duplicate completion checks,
or actual runtime exceptions. Unavailable hosts remain explicit.

The package stores every selected original test source once with its metadata
and variant list. All pinned fixture/data resources are stored once as base64,
and the 43 shared harness sources occur once in the header. The body is SHA-256
hashed; publication uses a same-directory temporary file and atomic rename.
The exact upstream LICENSE accompanies it. Native builds bundle only the gzip
and license, removing the former generated ES5 package. The checked-in
`native-package.json` pins the complete uncompressed header/body identity.
Builds stream-verify a cached gzip, including its CRC, single-member framing,
license and size bounds, before reuse; they need no checkout or inflated copy
when that cache is present. A corrupt cache fails explicitly. On a cache miss,
the verified corpus generates the package. Other scopes remain preparation-only.

Default output is `artifacts/test262-es2025/package/`; `--output DIRECTORY` and
`--scope es2025|intl402|proposal|post-edition|staging|harness|all` are explicit.
Measurements report raw/gzip bytes and source bytes saved versus duplicating
sources per variant. The complete inventory and remaining scope-review links
are in `artifacts/test262-es2025/audit/`. No saved conformance outcomes are bundled.

The reusable APIs in `corpus.mjs` are `verifyCorpus`, `auditCorpus`,
`enumerateCases(audit, scope)` and `prepareCase(entry, variant, corpus)`.
`prepareCase` returns the modern runner request with untouched source and ordered
harness inputs; the runner is responsible for the one strict prefix and its
phase-aware evidence. Building the source package is separate from verifying
that a browser actually ran all selected variants.

The command-line runner has one process per variant and a parent wall deadline
of 60 seconds under the conformance profile and six under the production one;
`--timeout-ms` sets another, up to 60,000. `--filter SUBSTRING`, `--feature EXACT_TAG`, `--offset N` and `--limit N`
select explicitly labeled subsets; omit them for the entire primary inventory.
The feature selector matches an original metadata tag exactly, intersects with
the optional ID substring, then applies offset/limit in corpus order. For example,
`--feature object-spread` retains every matching variant, including those requiring
generators, async execution or unsupported host capabilities. Selection never
depends on the engine's implementation or prior outcomes. Duplicate options are
rejected. A selected subset
can finish without `fullRun` becoming true. Reports retain individual metadata,
source hashes, translation/runtime diagnostics, resource statistics and feature
counts. Crashes, protocol errors, timeouts and unimplemented capabilities remain
separate nonpasses.

`--profile conformance|production` chooses the VM limits of every case in the
run and is sent to the driver as the request's `limitProfile`. `conformance`,
the default, is `JsLimits::conformance`: 400 million units and 40 seconds of
active work per job, 128 MiB of heap and 131,072 programs. `production` is the
unchanged global profile of a page: 10 million units, 2 seconds, 16 MiB and 256
programs. A request without the member runs under the production profile, which
is what the native package sends. The choice belongs to the whole run; it never
depends on a test, its path or an earlier outcome. Every result records
`limitProfile`, and a conformance result records `withinProductionLimits`: whether
its largest job, its peak heap, its program count and the structural bounds below
stayed inside the production profile. The summary counts those passes as `passesWithinProductionLimits`, so one
conformance run reports both numbers. A driver that does not echo the requested
profile is a protocol error, not a result.

The conformance profile also widens six structural bounds that six files of the
corpus reach: for a RegExp built at run time, 256 capture groups, 256 terms and
nesting depth 256 (32, 128 and 32 in production) and 8,192 live matcher states
(4,096); for the compiler, 1,024 grammar calls of nesting, tree depth 256 and two
million grammar calls (512, 128 and one million). Every source is compiled under
the production bounds first and under the wider ones only when those refuse it,
and a case that needed any wider bound has `withinProductionLimits` false.

`--paths-file FILE` selects exact sources from a UTF-8 JSON array such as
`["test/built-ins/RegExp/prototype/source/name.js"]`. The regular, nonsymlink file
is limited to 1 MiB and 1–4,096 unique canonical `test/...js` paths. Every path
must exist in the audited primary inventory; unknown or out-of-scope paths fail
before other filters apply. The path list intersects with `--filter` and
`--feature`, then offset/limit apply. Original corpus order, all selected variants
and metadata are preserved. Reports add `selection.paths` only when this option
is supplied. Rebuild the Release driver after source changes before recording
new focused results.

`ModernTest262Runner` is a shared incremental Rust API used by the native live
fixture. Rust streams three passes over the same opened gzip: complete byte
authentication precedes JSON parsing, then source/metadata/resource validation
precedes execution; each record and the final EOF are verified again during the
execution pass. Neither the full inflated
package nor every source is retained. Diagnostic buffers, retained UI rows and
report bytes have separate explicit caps; these are not guest heap allowances.
The UI retains compact source paths, verdicts and bounded reasons, with full
evidence in the native report. Navigation cancels and backgrounding pauses the
worker. Full native self-tests have a separate two-hour suite deadline; the
six-second active-work per-case deadline and global VM profile remain unchanged.
The remaining host service (GC) is further work.

### Harness capability admission

The modern runner audits the prerequisites of the **actually supplied** pinned
harness helpers before executing any of them. This is a conservative full-helper
contract: an absent intrinsic used by a helper, including an optional branch that
would otherwise omit ES2025 coverage, produces an `unsupported` result. The case
remains in the selected count and denominator. Presence is only an admission
check, not proof that the intrinsic has correct semantics. The report records
`harnessCapabilityPolicy`, `harnessInclude`, and `missingCapability`; original
harness and test source remain unchanged.

This prevents `isConstructor.js` from interpreting a caught missing
`Reflect.construct` binding as a successful nonconstructor check. It also covers
constructor families intentionally skipped by `testTypedArray.js`,
`resizableArrayBufferUtils.js` and `typeCoercion.js`, and the core intrinsic
inventory whose lookup errors `wellKnownIntrinsicObjects.js` catches. The latter
requires the ES2025 core families; its optional Intl and proposal Temporal entries
do not expand the core scope. Buffer/agent, collection, Symbol, Intl and Temporal
helpers have explicit dependency checks where applicable. Helpers that merely
compare promise records, consume a provided iterator, or construct proxy handler
objects do not require Promise, iterator constructors or Proxy simply because of
their filenames. `temporalHelpers.js` requires `Temporal` only for a test that
declares the `Temporal` feature (policy v2): the file also defines generic
observers that three ES2025 `Iterator.from` tests include, and loading it reads
no Temporal intrinsic. A test that declares the feature is still `unsupported`
before any source runs.

The audit reviewed all 42 executable files and the nonexecutable `features.yml`
in the 43-file pinned harness tree. Other catch sites either rethrow, validate
exception identity, or deliberately test an authored callback; they are not
blanket proof of a missing dependency. RegExp unsupported-operation evidence and
dynamic compilation failures remain independently reported. This admission
contract does not certify all harness semantics or prevent every possible false
pass from an unrelated engine bug.

Test parsing still occurs first: genuine parse-negative cases can pass without
harness execution, and a syntactically valid parse-negative still fails. `raw`
variants suppress harness prerequisites along with the harness itself, even if
metadata lists includes. Prerequisites are inspected without invoking getters in
the fresh realm, before an earlier helper or the test could shadow or repair a
missing dependency. Policy changes are versioned in every result.
