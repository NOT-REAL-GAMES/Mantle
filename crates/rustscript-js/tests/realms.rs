//! Several realms in one agent (ECMA-262 2025 §9.3), reached through the
//! Test262 host's `$262.createRealm` and `$262.evalScript` and through the
//! embedding capabilities they are built from.
use rustscript_js::test262_modern::ModernTest262Runner;
use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{
    JsError, JsException, JsHost, JsLimits, JsProgram, JsRunResult, JsRuntime, JsValue,
};
use serde_json::{Value, json};

fn report(source: &str) -> Value {
    let input = json!({
        "url":"fixture:realms.js", "source":source, "variant":"raw",
        "metadata":{"flags":["raw"],"features":["cross-realm"]}, "harness":[]
    });
    let mut runner = ModernTest262Runner::start(input.to_string().as_bytes())
        .unwrap_or_else(|error| panic!("{error}"));
    for _ in 0..30_000 {
        if let Some(report) = runner.step() {
            assert!(runner.is_finished());
            return report;
        }
    }
    panic!("bounded realm case did not finish");
}
/// Runs `source` after a prelude that makes one other realm, `other`, with
/// its global `g`, and an `is(actual, expected, label)` assertion.
fn pass(source: &str) {
    let source = format!(
        "var other=$262.createRealm(), g=other.global;\n\
         function is(actual, expected, label) {{\n\
           if (actual !== expected) throw new Error(label + ': ' + String(actual));\n\
         }}\n{source}"
    );
    let report = report(&source);
    assert_eq!(report["verdict"]["category"], "pass", "{report}\n{source}");
}

#[test]
fn a_realm_has_its_own_global_and_intrinsics_in_the_same_heap() {
    pass(
        r#"is(g === globalThis, false, 'global');
        is(g.globalThis, g, 'globalThis');
        for (var name of ['Object', 'Function', 'Array', 'Error', 'TypeError', 'Promise', 'Map',
            'RegExp', 'Symbol', 'Proxy', 'Reflect', 'JSON', 'Math', 'Atomics', 'ArrayBuffer',
            'SharedArrayBuffer', 'Uint8Array', 'eval', 'parseInt']) {
          is(typeof g[name], typeof globalThis[name], 'typeof ' + name);
          is(g[name] === globalThis[name], false, 'identity of ' + name);
        }
        is(Object.getPrototypeOf(g.Object.prototype), null, 'root');
        is(Object.getPrototypeOf(g.Function.prototype), g.Object.prototype, 'function root');
        is(Object.getPrototypeOf(other), g.Object.prototype, 'host object');
        is(other.global, g, 'host global');
        is(g.$262, other, 'host binding');
        // Well-known symbols and the symbol registry belong to the agent.
        is(g.Symbol.iterator, Symbol.iterator, 'well-known symbol');
        is(g.Symbol.for('shared'), Symbol.for('shared'), 'registry');
        // Objects cross realms by identity: one heap.
        var object = {};
        g.shared = object;
        is(other.evalScript('shared'), object, 'identity across realms');
        is(new g.Array(1, 2, 3) instanceof Array, false, 'instanceof');
        is(Array.isArray(new g.Array()), true, 'isArray');
        is([] instanceof g.Array, false, 'reverse instanceof');"#,
    );
}

#[test]
fn a_function_runs_in_the_realm_that_created_it() {
    pass(
        r#"var make = other.evalScript('(function() { return [this, [], function() {}, new Error("x")]; })');
        var made = make();
        is(made[0], g, 'sloppy this is the callee realm global');
        is(Object.getPrototypeOf(made[1]), g.Array.prototype, 'literal');
        is(Object.getPrototypeOf(made[2]), g.Function.prototype, 'closure');
        is(made[3] instanceof g.Error, true, 'error');
        is(Object.getPrototypeOf(make.call(1)[0]), g.Number.prototype, 'boxed this');
        // A builtin of another realm creates and throws that realm's objects.
        is(Object.getPrototypeOf(g.Array.of(1)), g.Array.prototype, 'builtin result');
        is(Object.getPrototypeOf(g.Object.keys({})), g.Array.prototype, 'builtin array');
        var error;
        try { g.Array.prototype.forEach.call(null); } catch (caught) { error = caught; }
        is(error instanceof g.TypeError, true, 'builtin error realm');
        is(error instanceof TypeError, false, 'not the caller realm');
        // The caller's realm is back after the call returns or throws.
        is(Object.getPrototypeOf([]), Array.prototype, 'caller literal');
        try { null.x; } catch (caught) { error = caught; }
        is(error instanceof TypeError, true, 'caller error');
        // Suspended frames keep their realm.
        var generator = other.evalScript('(function*() { yield []; yield {}; })')();
        var first = generator.next();
        is(Object.getPrototypeOf(first), g.Object.prototype, 'iterator result');
        is(Object.getPrototypeOf(first.value), g.Array.prototype, 'first yield');
        is(Object.getPrototypeOf([]), Array.prototype, 'between resumptions');
        is(Object.getPrototypeOf(generator.next().value), g.Object.prototype, 'second yield');
        var promise = other.evalScript('(async function() { await 0; return []; })')();
        is(promise instanceof g.Promise, true, 'async function promise');
        promise.then(function(value) {
          is(Object.getPrototypeOf(value), g.Array.prototype, 'after await');
          is(Object.getPrototypeOf([]), Array.prototype, 'reaction in its own realm');
        });
        // Callbacks cross back and forth inside one builtin call.
        var mapped = g.Array.prototype.map.call([1, 2], function(value) { return [value]; });
        is(Object.getPrototypeOf(mapped), g.Array.prototype, 'default Array of the running realm');
        is(Object.getPrototypeOf(mapped[0]), Array.prototype, 'callback literal');"#,
    );
}

#[test]
fn fallback_prototypes_come_from_the_realm_of_the_constructor() {
    pass(
        r#"var cases = [
          ['Object', []], ['Array', []], ['Array', [3]], ['Array', [1, 2]], ['Function', []],
          ['Boolean', []], ['Number', []], ['String', []], ['Date', []], ['RegExp', []],
          ['Error', []], ['TypeError', []], ['RangeError', []], ['AggregateError', [[]]],
          ['Map', []], ['Set', []], ['WeakMap', []], ['WeakSet', []], ['WeakRef', [{}]],
          ['FinalizationRegistry', [function() {}]], ['Promise', [function() {}]],
          ['ArrayBuffer', [8]], ['SharedArrayBuffer', [8]], ['DataView', [new ArrayBuffer(8)]],
          ['Uint8Array', []], ['Uint8Array', [4]], ['Float64Array', [[1, 2]]],
          ['BigInt64Array', [new ArrayBuffer(8)]], ['Iterator', []]
        ];
        for (var entry of cases) {
          var name = entry[0];
          var target = new g.Function();
          target.prototype = null;
          var made = Reflect.construct(globalThis[name], entry[1], target);
          is(Object.getPrototypeOf(made), g[name].prototype, name + ' fallback');
          // An object prototype is used as it is, whichever realm it is from.
          var own = {};
          target.prototype = own;
          made = Reflect.construct(globalThis[name], entry[1], target);
          is(Object.getPrototypeOf(made), own, name + ' own prototype');
        }
        // Ordinary functions, through bound functions and proxies.
        var plain = new g.Function();
        plain.prototype = 1;
        is(Object.getPrototypeOf(new plain()), g.Object.prototype, 'function');
        var bound = Function.prototype.bind.call(plain);
        is(Object.getPrototypeOf(Reflect.construct(function() {}, [], bound)), g.Object.prototype,
          'bound target realm');
        var proxy = new Proxy(plain, {});
        is(Object.getPrototypeOf(Reflect.construct(function() {}, [], proxy)), g.Object.prototype,
          'proxy target realm');
        var GeneratorFunction = Object.getPrototypeOf(function*() {}).constructor;
        var OtherGenerator = Object.getPrototypeOf(other.evalScript('(function*() {})'));
        var generator = Reflect.construct(GeneratorFunction, [], plain);
        is(Object.getPrototypeOf(generator), OtherGenerator, 'GeneratorFunction fallback');"#,
    );
}

#[test]
fn errors_come_from_the_realm_the_specification_names() {
    pass(
        r#"function thrown(action) {
          try { action(); } catch (error) { return error; }
          throw new Error('no error');
        }
        // [[Call]] of a class constructor: the callee's realm.
        var C = other.evalScript('(class {})');
        is(thrown(function() { C(); }) instanceof g.TypeError, true, 'class call');
        // A derived constructor's result is checked after its context is gone.
        var D = g.eval('0, class extends Object { constructor() { return null; } }');
        is(thrown(function() { new D(); }) instanceof TypeError, true, 'derived result');
        var E = g.eval('0, class extends Object { constructor() {} }');
        is(thrown(function() { new E(); }) instanceof ReferenceError, true, 'unbound this');
        // `new` checks IsConstructor in the caller's realm.
        var parse = g.parseInt;
        is(thrown(function() { new parse(0); }) instanceof TypeError, true, 'not a constructor');
        // A proxy's internal methods run in the caller's realm.
        var proxy = new g.Proxy(function() {}, { apply: 1 });
        is(thrown(function() { proxy(); }) instanceof TypeError, true, 'proxy trap');
        var pair = g.Proxy.revocable(function() {}, {});
        pair.revoke();
        is(thrown(function() { pair.proxy(); }) instanceof TypeError, true, 'revoked proxy');
        // A script's early error is the SyntaxError of the realm it was for.
        is(thrown(function() { other.evalScript('var;'); }) instanceof g.SyntaxError, true,
          'syntax error realm');"#,
    );
}

#[test]
fn eval_script_evaluates_a_script_in_its_realm() {
    pass(
        r#"is($262.evalScript('var first = 1; let second = 2; first + second'), 3, 'completion');
        is(first, 1, 'var is a global property');
        is(globalThis.hasOwnProperty('second'), false, 'let is not a property');
        is($262.evalScript('second'), 2, 'lexical binding is seen by later scripts');
        function thrown(action) {
          try { action(); } catch (error) { return error; }
          throw new Error('no error');
        }
        is(thrown(function() { $262.evalScript('var second;'); }) instanceof SyntaxError, true,
          'redeclaration');
        is(thrown(function() { $262.evalScript('let first;'); }) instanceof SyntaxError, true,
          'lexical collision with var');
        is(thrown(function() { $262.evalScript('let ok = 1; let ok;'); }) instanceof SyntaxError,
          true, 'early error');
        is(typeof ok, 'undefined', 'a rejected script declares nothing');
        // Another realm's script sees only that realm.
        other.evalScript('var first = "theirs"; function named() { return first; }');
        is(first, 1, 'own global is untouched');
        is(g.first, 'theirs', 'their global');
        is(g.named(), 'theirs', 'their function');
        is(typeof named, 'undefined', 'no leak');
        // Another realm's eval is an indirect eval in that realm.
        (function() {
          var eval = g.eval;
          var local = 'local';
          eval('var local = "theirs";');
          is(local, 'local', 'not a direct eval');
        })();
        is(g.local, 'theirs', 'indirect eval global');
        // Realms nest.
        var inner = other.createRealm();
        is(inner.global === g || inner.global === globalThis, false, 'a third realm');
        is(Object.getPrototypeOf(inner), inner.global.Object.prototype, 'its host object');
        is(inner.evalScript('[]') instanceof inner.global.Array, true, 'its script');"#,
    );
}

#[test]
fn species_and_brands_across_realms() {
    pass(
        r#"var calls = 0;
        var descriptor = { get: function() { calls++; } };
        Object.defineProperty(Array, Symbol.species, descriptor);
        Object.defineProperty(g.Array, Symbol.species, descriptor);
        var array = [1, 2, 3];
        array.constructor = g.Array;
        for (var result of [array.concat(), array.map(String), array.filter(Boolean),
            array.slice(), array.splice(0)]) {
          is(Object.getPrototypeOf(result), Array.prototype, 'default Array of this realm');
        }
        is(calls, 0, 'another realm Array is not asked for its species');
        // Brand checks do not depend on the realm.
        is(g.Map.prototype.get.call(new Map([[1, 2]]), 1), 2, 'Map brand');
        is(g.RegExp.prototype.test.call(/a/, 'a'), true, 'RegExp brand');
        is(g.Object.prototype.toString.call(new Date(0)), '[object Date]', 'toString tag');
        is(JSON.stringify(new g.Array(1, 2)), '[1,2]', 'JSON');
        is(g.Promise.resolve(1) instanceof g.Promise, true, 'promise');
        var seen = [];
        g.Promise.resolve(1).then(function(value) { seen.push(value); });
        Promise.resolve(2).then(function(value) {
          seen.push(value);
          is(seen.join(), '1,2', 'one job queue');
        });"#,
    );
}

#[derive(Default)]
struct Host;
impl JsHost for Host {
    fn call(&mut self, _: &str, _: &JsValue, _: &[JsValue]) -> Result<JsValue, JsException> {
        Err(JsException::type_error("unexpected host call"))
    }
    fn compile(&mut self, source: &[u16], url: &str) -> Result<JsProgram, JsException> {
        let source = String::from_utf16(source)
            .map_err(|_| JsException::syntax_error("source is not well-formed"))?;
        compile(url, &source, SourceTrust::UntrustedDocument)
            .map_err(|error| JsException::syntax_error(error.to_string()))
    }
}
fn embedding(source: &str) -> (JsRuntime, Result<(), JsError>) {
    let mut vm = JsRuntime::new(JsLimits::default());
    let create = vm.create_realm_creator().unwrap();
    vm.define_global("createRealm", create);
    let program = compile("fixture:realms.js", source, SourceTrust::TrustedFixture)
        .unwrap_or_else(|error| panic!("compile failed: {error:?}"));
    vm.install(program).unwrap();
    let result = loop {
        match vm.run(&mut Host) {
            Ok(JsRunResult::Idle) => break Ok(()),
            Ok(_) => {}
            Err(error) => break Err(error),
        }
    };
    (vm, result)
}

#[test]
fn realms_are_an_embedding_grant_and_the_embedding_sees_the_first_realm() {
    let mut plain = JsRuntime::new(JsLimits::default());
    assert_eq!(plain.realm_count(), 1);
    let program = compile(
        "fixture:plain.js",
        "var result = typeof createRealm + typeof $262 + typeof ShadowRealm;",
        SourceTrust::TrustedFixture,
    )
    .unwrap();
    plain.install(program).unwrap();
    while plain.run(&mut Host).unwrap() != JsRunResult::Idle {}
    assert_eq!(
        plain.get_global("result"),
        JsValue::string("undefinedundefinedundefined")
    );

    // The creator returns the new realm's script evaluator. The embedding's
    // own view stays the first realm, even when a job ended in another one.
    let (vm, result) = embedding(
        r#"var evaluate = createRealm();
        var theirs = evaluate('var marker = "theirs"; globalThis');
        var marker = 'ours';
        var result = theirs.marker + ':' + (theirs.Array !== Array);
        theirs.Promise.resolve().then(evaluate('(function() { globalThis.late = true; })'));"#,
    );
    result.unwrap();
    assert_eq!(vm.realm_count(), 2);
    assert_eq!(vm.get_global("result"), JsValue::string("theirs:true"));
    assert_eq!(vm.get_global("marker"), JsValue::string("ours"));
    assert_eq!(vm.get_global("late"), JsValue::Undefined);
    assert_eq!(vm.unsupported_operations(), 0);
}

#[test]
fn realms_share_the_limits_of_their_agent_and_survive_collection() {
    // Parked realms are roots: their intrinsics outlive collections that
    // run while another realm executes.
    let (vm, result) = embedding(
        r#"var realms = [];
        for (var i = 0; i < 6; i++) realms.push(createRealm());
        // Each realm's intrinsics take part of the heap allowance, so
        // collections already ran while the realms were made; a few more run
        // here while the first realm executes.
        for (var round = 0; round < 3; round++) {
          var garbage = [];
          for (var j = 0; j < 1000; j++) garbage.push({ index: j, text: 'x' + j });
        }
        var result = 0;
        for (var evaluate of realms) {
          var made = evaluate('[new Map([[1, 2]]), /a/g, new Uint8Array(2), function*() {}]');
          var theirs = evaluate('globalThis');
          if (made[0] instanceof theirs.Map && made[0].get(1) === 2 &&
              made[1] instanceof theirs.RegExp && made[2] instanceof theirs.Uint8Array &&
              evaluate('[1, 2, 3].map(function(v) { return v * 2; }).join()') === '2,4,6')
            result++;
        }"#,
    );
    result.unwrap();
    assert_eq!(vm.get_global("result"), JsValue::Number(6.0));
    assert_eq!(vm.realm_count(), 7);
    assert!(vm.stats().collections > 0);

    // One agent holds a bounded number of realms.
    let (vm, result) = embedding("for (var i = 0; i < 100; i++) createRealm();");
    let error = result.unwrap_err();
    assert!(matches!(&error, JsError::Resource(message) if message.contains("realm count")));
    assert_eq!(vm.realm_count(), 16);

    // Realms draw on one heap allowance and one fuel allowance.
    let (_, result) = embedding(
        r#"var evaluate = createRealm();
        evaluate('var keep = []; (function fill() { for (;;) keep.push(new Array(1000)); })')();"#,
    );
    assert!(matches!(result.unwrap_err(), JsError::Resource(_)));
}
