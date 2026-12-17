//! ECMAScript modules: loading through the host, linking, live bindings,
//! module namespace objects, evaluation with top-level await, dynamic
//! `import()`, `import.meta` and JSON modules (ECMA-262 2025 §16.2).
use rustscript_js::{
    CompileLimits, SourceTrust, compile, compile_eval_context_measured, compile_function_profiled,
    compile_module,
};
use rustscript_vm::js::{
    JsDynamicFunction, JsError, JsEvalContext, JsException, JsHost, JsLimits, JsModuleSource,
    JsProgram, JsRunResult, JsRuntime, JsValue,
};

/// A host whose modules are in-memory files named `fixture:<name>`.
struct Files(Vec<(&'static str, &'static str)>);
impl JsHost for Files {
    fn call(&mut self, name: &str, _: &JsValue, _: &[JsValue]) -> Result<JsValue, JsException> {
        Err(JsException::type_error(format!("no host function {name}")))
    }
    fn compile_eval_context(
        &mut self,
        source: &[u16],
        url: &str,
        context: &JsEvalContext,
    ) -> Result<JsProgram, JsException> {
        let source = String::from_utf16_lossy(source);
        compile_eval_context_measured(url, &source, SourceTrust::UntrustedDocument, context)
            .0
            .map_err(|error| JsException::syntax_error(error.to_string()))
    }
    fn compile_function(
        &mut self,
        parameters: &[std::sync::Arc<[u16]>],
        body: &[u16],
        url: &str,
    ) -> Result<JsDynamicFunction, JsException> {
        compile_function_profiled(
            url,
            parameters,
            body,
            SourceTrust::UntrustedDocument,
            CompileLimits::default(),
        )
        .0
        .map_err(|error| JsException::syntax_error(error.to_string()))
    }
    fn resolve_module(
        &mut self,
        _referrer: &str,
        specifier: &[u16],
    ) -> Result<String, JsException> {
        String::from_utf16_lossy(specifier)
            .strip_prefix("./")
            .map(|name| format!("fixture:{name}"))
            .ok_or_else(|| JsException::type_error("bare specifier"))
    }
    fn load_module(&mut self, url: &str, kind: &[u16]) -> Result<JsModuleSource, JsException> {
        let name = url.strip_prefix("fixture:").unwrap_or(url);
        let Some((_, source)) = self.0.iter().find(|(known, _)| *known == name) else {
            return Err(JsException::type_error(format!("{url} does not exist")));
        };
        if kind.is_empty() {
            compile_module(url, source, SourceTrust::UntrustedDocument)
                .map(JsModuleSource::Program)
                .map_err(|error| JsException::syntax_error(error.to_string()))
        } else if String::from_utf16_lossy(kind) == "json" {
            Ok(JsModuleSource::Json(source.encode_utf16().collect()))
        } else {
            Err(JsException::type_error("unsupported module type"))
        }
    }
}

fn drain(vm: &mut JsRuntime, host: &mut Files) -> Result<(), JsError> {
    loop {
        match vm.run(host)? {
            JsRunResult::Idle => return Ok(()),
            JsRunResult::Yielded => {}
        }
    }
}
/// Prepares and evaluates the first file as the root module.
fn evaluate(files: &[(&'static str, &'static str)]) -> (JsRuntime, Result<(), JsError>) {
    let mut host = Files(files.to_vec());
    let mut vm = JsRuntime::new(JsLimits::default());
    let (name, source) = files[0];
    let program = compile_module(
        &format!("fixture:{name}"),
        source,
        SourceTrust::UntrustedDocument,
    )
    .unwrap_or_else(|error| panic!("{error}"));
    let result = match vm.prepare_module(program, &mut host) {
        Ok(module) => vm
            .evaluate_module(module)
            .and_then(|()| drain(&mut vm, &mut host)),
        Err(error) => Err(error),
    };
    (vm, result)
}
fn passes(files: &[(&'static str, &'static str)]) {
    let (vm, result) = evaluate(files);
    if let Err(error) = result {
        panic!("{}", vm.describe_error(&error));
    }
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert_eq!(vm.unsupported_operations(), 0);
}
/// The intrinsic error type a module graph fails with, and whether any
/// module body ran before it did.
fn fails(files: &[(&'static str, &'static str)]) -> (String, bool) {
    let (vm, result) = evaluate(files);
    let Err(JsError::Exception { value, .. }) = result else {
        panic!("expected an exception, got {result:?}");
    };
    (
        vm.inspect_exception(&value)
            .intrinsic_error_type
            .unwrap_or_default(),
        vm.get_global("ran") != JsValue::Undefined,
    )
}

#[test]
fn imports_are_live_read_only_views_of_the_exporting_bindings() {
    passes(&[
        (
            "main.js",
            r#"
            import def, { count, bump, C, renamed as other, default as again } from './a.js';
            import * as ns from './a.js';
            var ok = count === 1 && ns.count === 1;
            bump();
            ok = ok && count === 2 && ns.count === 2 && other === 'r';
            var threw = false;
            try { count = 9; } catch (error) { threw = error instanceof TypeError; }
            ok = ok && threw && count === 2;
            ok = ok && def === again && def.name === 'default' && def() === 'd' &&
                C.name === 'C' && new C().tag === 'c' && typeof bump === 'function';
            globalThis.result = ok && this === undefined;
            "#,
        ),
        (
            "a.js",
            r#"
            export let count = 1;
            export function bump() { count++; }
            export class C { tag = 'c'; }
            let hidden = 'r';
            export { hidden as renamed };
            export default function () { return 'd'; }
            "#,
        ),
    ]);
}

#[test]
fn default_exports_bind_names_and_infer_the_name_default() {
    passes(&[
        (
            "main.js",
            r#"
            import a from './expr.js';
            import b from './class.js';
            import c, { named } from './named.js';
            import d from './arrow.js';
            import e from './gen.js';
            globalThis.result = a === 42 && b.name === 'default' && new b().x === 1 &&
                c === named && c.name === 'named' && d.name === 'default' && d() === 3 &&
                e.name === 'default' && e().next().value === 7;
            "#,
        ),
        ("expr.js", "export default 6 * 7;"),
        ("class.js", "export default class { x = 1; }"),
        (
            "named.js",
            "export default function named() {} export { named };",
        ),
        ("arrow.js", "export default (() => 3);"),
        ("gen.js", "export default function* () { yield 7; }"),
    ]);
}

#[test]
fn cycles_link_before_evaluation_and_keep_the_temporal_dead_zone() {
    passes(&[
        (
            "main.js",
            r#"
            import { early, order } from './b.js';
            import * as self from './main.js';
            export let late = 'late';
            export function hoisted() { return 'hoisted'; }
            globalThis.result = early === 'hoisted|ReferenceError|ReferenceError|true' &&
                order.join() === 'b' && self.late === 'late';
            "#,
        ),
        (
            "b.js",
            r#"
            import { hoisted, late } from './main.js';
            import * as main from './main.js';
            export var order = ['b'];
            function kind(read) { try { read(); return 'value'; } catch (error) { return error.constructor.name; } }
            export var early = [hoisted(), kind(() => late), kind(() => main.late), 'late' in main].join('|');
            "#,
        ),
    ]);
}

#[test]
fn modules_evaluate_once_in_dependency_order() {
    passes(&[
        (
            "main.js",
            r#"
            import './a.js';
            import './b.js';
            import './a.js';
            globalThis.log.push('main');
            globalThis.result = globalThis.log.join() === 'c,a,b,main';
            "#,
        ),
        ("a.js", "import './c.js'; globalThis.log.push('a');"),
        (
            "b.js",
            "import './c.js'; import './a.js'; globalThis.log.push('b');",
        ),
        ("c.js", "globalThis.log = ['c'];"),
    ]);
}

#[test]
fn namespace_objects_are_sealed_sorted_views_with_exotic_internal_methods() {
    passes(&[
        (
            "main.js",
            r#"
            import * as ns from './a.js';
            import * as again from './a.js';
            var ok = ns === again && typeof ns === 'object' && Object.getPrototypeOf(ns) === null &&
                Reflect.ownKeys(ns).length === 4 && Object.keys(ns).join() === 'a,b,default' &&
                Reflect.ownKeys(ns)[3] === Symbol.toStringTag &&
                ns[Symbol.toStringTag] === 'Module' &&
                Object.prototype.toString.call(ns) === '[object Module]' &&
                !Object.isExtensible(ns) && Object.isSealed(ns) && !Object.isFrozen(ns) &&
                Reflect.preventExtensions(ns) && Reflect.setPrototypeOf(ns, null) &&
                !Reflect.setPrototypeOf(ns, {});
            var d = Object.getOwnPropertyDescriptor(ns, 'a');
            ok = ok && d.value === 1 && d.writable && d.enumerable && !d.configurable &&
                Object.getOwnPropertyDescriptor(ns, 'missing') === undefined;
            var tag = Object.getOwnPropertyDescriptor(ns, Symbol.toStringTag);
            ok = ok && tag.value === 'Module' && !tag.writable && !tag.enumerable && !tag.configurable;
            ok = ok && !Reflect.set(ns, 'a', 1) && !Reflect.set(ns, 'missing', 1) &&
                Reflect.defineProperty(ns, 'a', {}) &&
                Reflect.defineProperty(ns, 'a', { value: 1, writable: true, enumerable: true, configurable: false }) &&
                !Reflect.defineProperty(ns, 'a', { value: 2 }) &&
                !Reflect.defineProperty(ns, 'a', { writable: false }) &&
                !Reflect.defineProperty(ns, 'a', { get() {} }) &&
                !Reflect.defineProperty(ns, 'missing', { value: 1 }) &&
                Reflect.defineProperty(ns, Symbol.toStringTag, { value: 'Module' }) &&
                !Reflect.defineProperty(ns, Symbol.toStringTag, { value: 'x' }) &&
                !Reflect.deleteProperty(ns, 'a') && Reflect.deleteProperty(ns, 'missing') &&
                !Reflect.deleteProperty(ns, Symbol.toStringTag) &&
                Reflect.has(ns, 'b') && !Reflect.has(ns, 'missing') && ns.missing === undefined &&
                ns.default === 'd';
            var threw = [];
            for (var action of [() => { ns.a = 2; }, () => { delete ns.a; }, () => Object.freeze(ns)]) {
                try { action(); threw.push('no'); } catch (error) { threw.push(error.constructor.name); }
            }
            var seen = [];
            for (var name in ns) seen.push(name);
            globalThis.result = ok && threw.join() === 'TypeError,TypeError,TypeError' &&
                seen.join() === 'a,b,default' && ns.a === 1;
            "#,
        ),
        (
            "a.js",
            "export var b = 2; export var a = 1; export default 'd';",
        ),
    ]);
}

#[test]
fn star_exports_skip_default_and_ambiguous_names_and_reexports_resolve_through() {
    passes(&[
        (
            "main.js",
            r#"
            import * as ns from './star.js';
            import { x as viaIndirect, inner } from './star.js';
            import { x as direct } from './one.js';
            globalThis.result = Object.keys(ns).join() === 'inner,only1,only2,same,x' &&
                viaIndirect === direct && ns.same === 's' && inner.only1 === 1 &&
                Object.keys(inner).join() === 'clash,default,only1,same,x' && !('default' in ns) &&
                !('clash' in ns);
            "#,
        ),
        (
            "star.js",
            "export * from './one.js'; export * from './two.js'; export * as inner from './one.js';",
        ),
        (
            "one.js",
            "export var x = 1, only1 = 1, clash = 1; export default 0; export { same } from './shared.js';",
        ),
        (
            "two.js",
            "export var only2 = 2, clash = 2; export { same } from './shared.js';",
        ),
        ("shared.js", "export var same = 's';"),
    ]);
}

#[test]
fn unresolvable_imports_fail_at_link_time_before_any_module_runs() {
    let missing = [
        (
            "main.js",
            "import { nope } from './a.js'; globalThis.ran = 1;",
        ),
        ("a.js", "globalThis.ran = 1; export var x;"),
    ];
    assert_eq!(fails(&missing), ("SyntaxError".into(), false));
    let ambiguous = [
        (
            "main.js",
            "import { clash } from './star.js'; globalThis.ran = 1;",
        ),
        (
            "star.js",
            "export * from './one.js'; export * from './two.js';",
        ),
        ("one.js", "export var clash = 1;"),
        ("two.js", "export var clash = 2;"),
    ];
    assert_eq!(fails(&ambiguous), ("SyntaxError".into(), false));
    let circular = [
        ("main.js", "export { a } from './b.js'; globalThis.ran = 1;"),
        ("b.js", "export { a } from './main.js';"),
    ];
    assert_eq!(fails(&circular), ("SyntaxError".into(), false));
    let absent = [("main.js", "import './gone.js'; globalThis.ran = 1;")];
    assert_eq!(fails(&absent), ("TypeError".into(), false));
    let malformed = [
        ("main.js", "import './bad.js'; globalThis.ran = 1;"),
        ("bad.js", "var = ;"),
    ];
    assert_eq!(fails(&malformed), ("SyntaxError".into(), false));
    let attribute = [
        (
            "main.js",
            "import './a.js' with { mode: 'x' }; globalThis.ran = 1;",
        ),
        ("a.js", ""),
    ];
    assert_eq!(fails(&attribute), ("SyntaxError".into(), false));
}

#[test]
fn an_evaluation_error_is_reported_once_and_remembered() {
    let files = [
        ("main.js", "import './throws.js'; globalThis.ran = 'main';"),
        (
            "throws.js",
            "globalThis.count = (globalThis.count || 0) + 1; throw new RangeError('boom');",
        ),
    ];
    let (vm, result) = evaluate(&files);
    let Err(JsError::Exception { value, .. }) = result else {
        panic!("expected the module's exception");
    };
    assert_eq!(
        vm.inspect_exception(&value).intrinsic_error_type.as_deref(),
        Some("RangeError")
    );
    assert_eq!(vm.get_global("ran"), JsValue::Undefined);
    assert_eq!(vm.get_global("count"), JsValue::Number(1.0));
    passes(&[
        (
            "main.js",
            r#"
            var errors = [];
            for (var i = 0; i < 2; i++) {
                try { await import('./throws.js'); } catch (error) { errors.push(error); }
            }
            try { await import('./parent.js'); } catch (error) { errors.push(error); }
            globalThis.result = errors.length === 3 && errors[0] === errors[1] &&
                errors[1] === errors[2] && errors[0] instanceof RangeError && globalThis.count === 1;
            "#,
        ),
        (
            "throws.js",
            "globalThis.count = (globalThis.count || 0) + 1; throw new RangeError('boom');",
        ),
        ("parent.js", "import './throws.js';"),
    ]);
}

#[test]
fn top_level_await_orders_dependents_after_their_async_dependencies() {
    passes(&[
        (
            "main.js",
            r#"
            import { value } from './slow.js';
            import './sync.js';
            import './sibling.js';
            globalThis.log.push('main:' + value);
            await null;
            globalThis.result = globalThis.log.join() ===
                'slow-start,sync,sibling-start,slow-end,sibling-end,main:ready';
            "#,
        ),
        (
            "slow.js",
            r#"
            globalThis.log = ['slow-start'];
            export let value = 'pending';
            await Promise.resolve();
            await Promise.resolve();
            value = 'ready';
            globalThis.log.push('slow-end');
            "#,
        ),
        ("sync.js", "globalThis.log.push('sync');"),
        (
            "sibling.js",
            r#"
            globalThis.log.push('sibling-start');
            for await (const step of [1, 2, 3, 4]) {}
            globalThis.log.push('sibling-end');
            "#,
        ),
    ]);
}

#[test]
fn a_rejected_async_dependency_rejects_every_module_waiting_on_it() {
    let files = [
        ("main.js", "import './middle.js'; globalThis.ran = 'main';"),
        (
            "middle.js",
            "import './async.js'; globalThis.ran = 'middle';",
        ),
        ("async.js", "await null; throw new EvalError('late');"),
    ];
    let (vm, result) = evaluate(&files);
    let Err(JsError::Exception { value, .. }) = result else {
        panic!("expected the async module's exception");
    };
    assert_eq!(
        vm.inspect_exception(&value).intrinsic_error_type.as_deref(),
        Some("EvalError")
    );
    assert_eq!(vm.get_global("ran"), JsValue::Undefined);
}

#[test]
fn dynamic_import_resolves_to_the_namespace_and_rejects_every_abrupt_step() {
    passes(&[
        (
            "main.js",
            r#"
            import * as statically from './a.js';
            var order = [];
            var promise = import('./a.js');
            promise.then(() => order.push('import'));
            Promise.resolve().then(() => order.push('tick1')).then(() => order.push('tick2'))
                .then(() => order.push('tick3'));
            var ns = await promise;
            var kinds = [];
            for (var make of [
                () => import('./gone.js'),
                () => import({ toString() { throw new RangeError('s'); } }),
                () => import('./a.js', 1),
                () => import('./a.js', { with: 1 }),
                () => import('./a.js', { with: { type: 1 } }),
                () => import('./a.js', { with: { other: 'x' } }),
                () => import('./a.js', { get with() { throw new EvalError('w'); } }),
                () => import(Symbol()),
            ]) {
                var made = make();
                kinds.push(made instanceof Promise ? await made.then(() => 'ok', error => error.constructor.name) : 'sync');
            }
            var thenable = await import('./thenable.js');
            var options = await import('./a.js', { with: {} });
            globalThis.result = ns === statically && ns.x === 1 && order.join() === 'tick1,tick2,import,tick3' &&
                kinds.join() === 'TypeError,RangeError,TypeError,TypeError,TypeError,SyntaxError,EvalError,TypeError' &&
                thenable === 'unwrapped' && options === ns && typeof import.meta === 'object';
            "#,
        ),
        ("a.js", "export var x = 1;"),
        (
            "thenable.js",
            "export function then(resolve) { resolve('unwrapped'); }",
        ),
    ]);
}

#[test]
fn scripts_and_eval_import_relative_to_the_running_script() {
    let mut host = Files(vec![
        ("a.js", "export var x = 5; export default import.meta;"),
        ("b.js", "export default import.meta;"),
    ]);
    let mut vm = JsRuntime::new(JsLimits::default());
    let program = compile(
        "fixture:script.js",
        r#"
        var result = false;
        Promise.all([import('./a.js'), eval("import('./a.js')"), new Function("return import('./b.js')")()])
            .then(function (all) {
                var meta = all[0].default;
                result = all[0] === all[1] && all[0].x === 5 && Object.getPrototypeOf(meta) === null &&
                    Object.isExtensible(meta) && meta !== all[2].default && typeof all[2].default === 'object';
            });
        "#,
        SourceTrust::UntrustedDocument,
    )
    .unwrap();
    vm.install(program).unwrap();
    if let Err(error) = drain(&mut vm, &mut host) {
        panic!("{}", vm.describe_error(&error));
    }
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert_eq!(vm.unsupported_operations(), 0);
}

#[test]
fn json_modules_export_the_parsed_value_as_default_only() {
    passes(&[
        (
            "main.js",
            r#"
            import data from './data.json' with { type: 'json' };
            import * as ns from './data.json' with { type: 'json' };
            var dynamic = await import('./data.json', { with: { type: 'json' } });
            globalThis.result = data.list[1] === 2 && data.nested.ok === true && ns.default === data &&
                Object.keys(ns).join() === 'default' && dynamic === ns && Object.isExtensible(data);
            "#,
        ),
        (
            "data.json",
            r#"{ "list": [1, 2], "nested": { "ok": true } }"#,
        ),
    ]);
    let invalid = [
        (
            "main.js",
            "import data from './bad.json' with { type: 'json' }; globalThis.ran = 1;",
        ),
        ("bad.json", "{ nope }"),
    ];
    assert_eq!(fails(&invalid), ("SyntaxError".into(), false));
    let named = [
        (
            "main.js",
            "import { list } from './data.json' with { type: 'json' }; globalThis.ran = 1;",
        ),
        ("data.json", r#"{ "list": [] }"#),
    ];
    assert_eq!(fails(&named), ("SyntaxError".into(), false));
}

#[test]
fn install_module_runs_the_whole_graph_as_one_job() {
    let mut host = Files(vec![("dep.js", "export var value = 'dep';")]);
    let mut vm = JsRuntime::new(JsLimits::default());
    let program = compile_module(
        "fixture:main.js",
        "import { value } from './dep.js'; globalThis.result = value === 'dep';",
        SourceTrust::UntrustedDocument,
    )
    .unwrap();
    vm.install_module(program).unwrap();
    drain(&mut vm, &mut host).unwrap();
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));

    let mut vm = JsRuntime::new(JsLimits::default());
    let program = compile_module(
        "fixture:main.js",
        "import './missing.js'; globalThis.result = true;",
        SourceTrust::UntrustedDocument,
    )
    .unwrap();
    vm.install_module(program).unwrap();
    assert!(matches!(
        drain(&mut vm, &mut host),
        Err(JsError::Exception { .. })
    ));
    assert_eq!(vm.get_global("result"), JsValue::Undefined);
}
