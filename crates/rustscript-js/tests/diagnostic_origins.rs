use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{
    JsEmptyHost, JsError, JsLimits, JsLocation, JsRunResult, JsRuntime, JsValue,
};

fn install(vm: &mut JsRuntime, url: &str, source: &str) {
    vm.install(compile(url, source, SourceTrust::TrustedFixture).unwrap())
        .unwrap();
}

fn failure(vm: &mut JsRuntime) -> JsError {
    loop {
        match vm.run(&mut JsEmptyHost) {
            Err(error) => return error,
            Ok(JsRunResult::Yielded) => {}
            Ok(JsRunResult::Idle) => panic!("expected an uncaught failure"),
        }
    }
}

fn origin(error: &JsError, url: &str, line: u32, column: u32) {
    let JsError::Exception {
        source_url,
        location,
        ..
    } = error
    else {
        panic!("expected guest exception, got {error:?}")
    };
    assert_eq!(source_url, url);
    assert_eq!(*location, JsLocation { line, column });
}

#[test]
fn failed_template_coercion_points_to_its_authored_substitution() {
    let mut vm = JsRuntime::new(JsLimits::default());
    install(
        &mut vm,
        "fixture:template-origin.js",
        "var value={toString:function(){return {};},valueOf:function(){return {};}};\nvar result=`${value}`;",
    );
    let error = failure(&mut vm);
    origin(&error, "fixture:template-origin.js", 2, 15);
    assert!(vm.describe_error(&error).contains("TypeError"));
}

#[test]
fn authored_getter_throw_keeps_its_origin_through_finally() {
    let mut vm = JsRuntime::new(JsLimits::default());
    install(
        &mut vm,
        "fixture:getter-origin.js",
        "var finalized=false;\nvar value={get toString(){\n  throw 'getter marker';\n}};\ntry { `${value}`; } finally {\n  for(var i=0;i<3000;i++){}\n  finalized=true;\n}",
    );
    let error = failure(&mut vm);
    origin(&error, "fixture:getter-origin.js", 3, 3);
    assert!(
        matches!(error, JsError::Exception { value, .. } if value == JsValue::string("getter marker"))
    );
    assert_eq!(vm.get_global("finalized"), JsValue::Boolean(true));
    assert!(vm.stats().yields > 0);
}

#[test]
fn nested_yielding_helpers_use_the_nearest_authored_callback() {
    let mut vm = JsRuntime::new(JsLimits::default());
    install(
        &mut vm,
        "fixture:nested-origin.js",
        "var value={toString:function(){for(var i=0;i<3000;i++){}return {};},valueOf:function(){return {};}};\n[1].map(function(){\n  return `${value}`;\n});",
    );
    let error = failure(&mut vm);
    origin(&error, "fixture:nested-origin.js", 3, 13);
    assert!(vm.describe_error(&error).contains("TypeError"));
    assert!(vm.stats().yields > 0);
}

#[test]
fn authored_builtin_url_cannot_forge_internal_helper_provenance() {
    let mut vm = JsRuntime::new(JsLimits::default());
    // Keep the forged source in a distinct program from its caller. Ignoring a
    // URL-shaped "helper" frame would incorrectly blame caller.js below.
    install(
        &mut vm,
        "rustscript:builtin",
        "var value={toString:function(){return {};},valueOf:function(){return {};}};\nfunction authoredCallback(){\n  return `${value}`;\n}",
    );
    while vm.run(&mut JsEmptyHost).unwrap() == JsRunResult::Yielded {}
    install(&mut vm, "fixture:caller.js", "[1].map(authoredCallback);");
    let error = failure(&mut vm);
    origin(&error, "rustscript:builtin", 3, 13);
}

#[test]
fn replacement_helper_failure_keeps_its_original_callsite_after_finally() {
    let mut vm = JsRuntime::new(JsLimits::default());
    install(
        &mut vm,
        "fixture:replace-origin.js",
        "var value={toString:function(){return {};},valueOf:function(){return {};}};\ntry {\n  'x'.replace('x',function(){return value;});\n} finally {\n  try { `${value}`; } catch(ignored) {}\n}",
    );
    let error = failure(&mut vm);
    origin(&error, "fixture:replace-origin.js", 3, 3);
    assert!(vm.describe_error(&error).contains("TypeError"));
}

#[test]
fn helper_resource_exhaustion_uses_authored_location_and_stays_uncatchable() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let nested = format!("{}0{}", "[".repeat(129), "]".repeat(129));
    install(
        &mut vm,
        "fixture:json-origin.js",
        &format!(
            "var caught=false,finalized=false,data='{nested}';\ntry {{\n  JSON.parse(data);\n}} catch(e) {{caught=true;}} finally {{finalized=true;}}"
        ),
    );
    let error = failure(&mut vm);
    assert!(
        matches!(error, JsError::Resource(message) if message == "JSON nesting exceeds depth limit at fixture:json-origin.js:3:3")
    );
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
    assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
}
