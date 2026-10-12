use rustscript_js::test262_modern::ModernTest262Runner;
use serde_json::{Value, json};

#[test]
fn shared_async_iteration_semantics_use_real_completion_and_quiescence() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/js-async-iteration.json"
    ))
    .unwrap();
    let cases = fixture["cases"].as_array().unwrap();
    assert!(!cases.is_empty());
    for case in cases {
        let source = format!(
            "{}\ncompletion.then(function(v){{print(v===true?'Test262:AsyncTestComplete':'Test262:AsyncTestFailure:'+String(v));}},function(e){{print('Test262:AsyncTestFailure:'+String(e));}});",
            case["source"].as_str().unwrap()
        );
        let request = json!({
            "url":"fixture:async-iteration.js", "source":source, "variant":"raw",
            "metadata":{"flags":["raw","async"],"features":[],"includes":[]},
            "harness":[]
        });
        let mut runner = ModernTest262Runner::start(request.to_string().as_bytes())
            .unwrap_or_else(|error| panic!("{}: {error}", case["name"]));
        let report = loop {
            if let Some(report) = runner.step() {
                break report;
            }
        };
        assert_eq!(
            report["verdict"]["category"], "pass",
            "{}: {report}",
            case["name"]
        );
        assert_eq!(report["asyncCompletion"]["successNotifications"], 1);
        assert_eq!(report["asyncCompletion"]["failureNotifications"], 0);
        assert_eq!(report["asyncCompletion"]["quiescent"], true);
    }
}
