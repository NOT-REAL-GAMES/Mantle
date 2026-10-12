//! End-to-end positive control for the large setup in the unchanged copyWithin
//! detachment cases. Each mode has a fresh realm and the runner's normal limits;
//! combining all thirty large constructions into one job would change the task.
use rustscript_js::test262_modern::ModernTest262Runner;
use serde_json::{Value, json};

const SOURCE: &str = r#"
var constructors = [
  Float64Array, Float32Array, Float16Array, Int32Array, Int16Array,
  Int8Array, Uint32Array, Uint16Array, Uint8Array, Uint8ClampedArray
];
var constructed = 0, coerced = 0, detached = 0, completed = 0;
if (typeof $262.detachArrayBuffer !== 'function') throw new Error('missing real detach');
for (var i = 0; i < constructors.length; i++) {
  var C = constructors[i];
  var source = [];
  source.length = 10000;
  source.fill(7, 0);
  var view = new C(source);
  var buffer = view.buffer;
  if (!ArrayBuffer.isView(view) || view.length !== 10000 ||
      view[0] !== 7 || view[9999] !== 7 ||
      buffer.byteLength !== 10000 * C.BYTES_PER_ELEMENT || buffer.detached) {
    throw new Error('setup did not produce the actual typed array');
  }
  constructed++;
  // Capture the actual method before the end callback changes the prototype.
  // A missing method TypeError cannot satisfy the callback/count assertions.
  var method = view.copyWithin;
  if (typeof method !== 'function') throw new Error('missing copyWithin');
  var calls = 0;
  var index = {valueOf: function() {
    calls++;
    coerced++;
    if ($262.detachArrayBuffer(buffer) !== undefined) throw new Error('detach return');
    if (mode === 2) Object.setPrototypeOf(view, source);
    return mode === 0 ? 100 : mode === 1 ? 900 : 101;
  }};
  var caught = undefined;
  try {
    if (mode === 0) method.call(view, 0, index, 1000);
    else method.call(view, 0, 100, index);
  } catch (error) {
    caught = error;
  }
  if (calls !== 1 || caught === undefined ||
      Object.getPrototypeOf(caught) !== TypeError.prototype) {
    throw new Error('copyWithin did not coerce once and throw the intrinsic TypeError');
  }
  if (buffer.detached !== true || buffer.byteLength !== 0 ||
      !ArrayBuffer.isView(view) || view[0] !== undefined || view[100] !== undefined) {
    throw new Error('storage was not detached or invalid elements leaked prototype data');
  }
  if (mode === 2 && (Object.getPrototypeOf(view) !== source || source[100] !== 7)) {
    throw new Error('detachment callback did not install the populated prototype');
  }
  detached++;
  completed++;
}
if (constructors.length !== 10 || constructed !== 10 || coerced !== 10 ||
    detached !== 10 || completed !== 10) throw new Error('incomplete constructor loop');
print(mode + ':' + constructed + ':' + coerced + ':' + detached + ':' + completed);
"#;

fn run_mode(mode: u8) -> Value {
    let request = json!({
        "url": format!("fixture:fill-proof-detach-{mode}.js"),
        "source": format!("var mode={mode};\n{SOURCE}"),
        "variant": "raw",
        "harness": [],
        "metadata": {
            "flags": ["raw"],
            "hostRequirements": ["$262.detachArrayBuffer"]
        }
    });
    let mut runner = ModernTest262Runner::start(request.to_string().as_bytes()).unwrap();
    for _ in 0..20_000 {
        if let Some(report) = runner.step() {
            return report;
        }
    }
    panic!("mode {mode}: bounded modern runner did not finish");
}

#[test]
fn all_ten_number_constructors_finish_large_setup_and_real_detachment_checks() {
    // Start-coercion detach, end-coercion detach, end detach plus prototype
    // mutation: the same three modes as the six pinned strict/sloppy cases.
    for mode in 0..3 {
        let report = run_mode(mode);
        assert_eq!(report["status"], "ok", "mode {mode}: {report}");
        assert_eq!(report["phase"], "complete", "mode {mode}: {report}");
        assert_eq!(
            report["verdict"]["category"], "pass",
            "mode {mode}: {report}"
        );
        assert_eq!(report["harnessScriptsCompleted"], 0);
        assert!(report.get("unsupportedOperations").is_none(), "{report}");
        let expected: Vec<u16> = format!("{mode}:10:10:10:10").encode_utf16().collect();
        assert_eq!(
            report["printOutput"],
            json!([expected]),
            "mode {mode}: {report}"
        );
    }
}
