//! Native counterpart of tools/test262/results.mjs. Keep the phase/identity
//! checks in the same order; the Node differential test guards drift.
use serde_json::{Value, json};

pub const EARLY_ERROR_PATTERN: &str = "^((?!NotEarlyError).)*$";
const PHASES: &[&str] = &[
    "input",
    "complete",
    "harness_compile",
    "harness_runtime",
    "test_compile",
    "test_runtime",
];
const CATEGORIES: &[&str] = &[
    "syntax",
    "unsupported",
    "resource",
    "runtime",
    "verification",
    "internal",
    "protocol",
];
const INTRINSIC_ERRORS: &[&str] = &[
    "Error",
    "EvalError",
    "RangeError",
    "ReferenceError",
    "SyntaxError",
    "TypeError",
    "URIError",
];
const PRIMITIVE_THROWS: &[&str] = &[
    "undefined",
    "null",
    "boolean",
    "number",
    "string",
    "symbol",
    "bigint",
];

fn verdict(category: &str, reason: &str) -> Value {
    json!({"category":category,"reason":reason})
}
fn forwarded(category: &str, reason: Option<&Value>) -> Value {
    let mut value = json!({"category":category});
    if let Some(reason) = reason {
        value["reason"] = reason.clone();
    }
    value
}
fn matches(value: Option<&str>, options: &[&str]) -> bool {
    value.is_some_and(|value| options.contains(&value))
}
fn js_whitespace(character: char) -> bool {
    matches!(character, '\u{0009}'..='\u{000d}' | '\u{0020}' | '\u{00a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

/// Classify trusted driver evidence without turning runtime limits, translation
/// failures, harness failures or spoofed exception names into negative passes.
/// Malformed negative metadata is a protocol error: the JS reference throws for
/// those invalid inputs, rather than producing a verdict.
pub fn classify_result(record: &Value, result: &Value) -> Value {
    let status = result.get("status").and_then(Value::as_str);
    let phase = result.get("phase").and_then(Value::as_str);
    let category = result.get("category").and_then(Value::as_str);
    if !matches(status, &["ok", "error"]) || !matches(phase, PHASES) {
        return verdict("protocol", "Invalid driver result envelope");
    }
    let status = status.expect("validated status");
    let phase = phase.expect("validated phase");
    if status == "ok" && phase != "complete" {
        return verdict("protocol", "Success did not complete the test");
    }
    if status == "error" && (!matches(category, CATEGORIES) || phase == "complete") {
        return verdict("protocol", "Invalid error phase/category");
    }
    if phase.starts_with("harness_") {
        return forwarded("harness", result.get("category"));
    }
    if status == "error"
        && matches(
            category,
            &[
                "unsupported",
                "resource",
                "verification",
                "internal",
                "protocol",
            ],
        )
    {
        return forwarded(category.expect("validated failure"), result.get("message"));
    }
    // Null is the sole JSON value for which Object.hasOwn(record, ...) throws.
    if record.is_null() {
        return verdict("protocol", "Invalid test record metadata");
    }
    let negative = record.get("negative");
    let Some(negative) = negative else {
        return if status == "ok" {
            verdict("pass", "completed")
        } else {
            verdict("fail", "unexpected exception")
        };
    };
    if status == "ok" {
        return verdict("fail", "Expected a guest exception, but the test completed");
    }
    let genuine_syntax = phase == "test_compile"
        && category == Some("syntax")
        && matches(
            result.get("compileStage").and_then(Value::as_str),
            &["parser", "semantic"],
        )
        && result.get("errorType").and_then(Value::as_str) == Some("SyntaxError");
    let genuine_runtime = phase == "test_runtime" && category == Some("runtime");
    if !genuine_syntax && !genuine_runtime {
        return verdict(
            "unsupported",
            "Negative test did not produce a supported guest exception",
        );
    }
    let Some(expectation) = negative.as_str() else {
        return verdict("protocol", "negative must be a string");
    };
    let expectation = expectation.trim_matches(js_whitespace);
    let error_type = result.get("errorType").and_then(Value::as_str);
    let matching = if expectation == EARLY_ERROR_PATTERN {
        genuine_syntax
    } else if expectation == "NotEarlyError" {
        genuine_runtime
            && error_type == Some("Error")
            && result.get("message").and_then(Value::as_str) == Some("NotEarlyError")
    } else if INTRINSIC_ERRORS.contains(&expectation) {
        error_type == Some(expectation)
    } else if expectation.is_empty() || expectation == "." {
        let thrown_type = match result.get("valueType") {
            Some(value) if !value.is_null() => value.as_str(),
            _ => result
                .get("thrown")
                .and_then(|v| v.get("kind"))
                .and_then(Value::as_str),
        };
        genuine_syntax
            || genuine_runtime
                && (matches(error_type, INTRINSIC_ERRORS) || matches(thrown_type, PRIMITIVE_THROWS))
    } else {
        return verdict(
            "harness",
            &format!("Unsupported legacy negative metadata: {expectation}"),
        );
    };
    if matching {
        verdict("pass", "expected guest exception")
    } else {
        verdict("fail", "Wrong exception kind or phase")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn runtime() -> Value {
        json!({"status":"error","phase":"test_runtime","category":"runtime","errorType":"TypeError","message":"actual"})
    }
    fn syntax(stage: &str) -> Value {
        json!({"status":"error","phase":"test_compile","category":"syntax","compileStage":stage,"errorType":"SyntaxError"})
    }

    #[test]
    fn malformed_envelopes_and_harness_blocks_never_pass() {
        for result in [
            Value::Null,
            json!({}),
            json!({"status":"ok","phase":"test_runtime"}),
            json!({"status":"error","phase":"complete","category":"runtime"}),
            json!({"status":"error","phase":"test_runtime","category":"other"}),
        ] {
            assert_eq!(
                classify_result(&json!({"negative":""}), &result)["category"],
                "protocol"
            );
        }
        let mut result = runtime();
        result["phase"] = json!("harness_runtime");
        result["category"] = json!("resource");
        assert_eq!(
            classify_result(&json!({"negative":"TypeError"}), &result),
            verdict("harness", "resource")
        );
    }
    #[test]
    fn limits_and_translation_failures_keep_their_categories() {
        for category in [
            "unsupported",
            "resource",
            "verification",
            "internal",
            "protocol",
        ] {
            let result = json!({"status":"error","phase":"test_compile","category":category});
            assert_eq!(
                classify_result(&json!({"negative":"SyntaxError"}), &result),
                json!({"category":category})
            );
        }
    }
    #[test]
    fn early_errors_require_genuine_parser_or_semantic_evidence() {
        for stage in ["parser", "semantic"] {
            assert_eq!(
                classify_result(&json!({"negative":EARLY_ERROR_PATTERN}), &syntax(stage))["category"],
                "pass"
            );
        }
        for stage in ["source", "ast_guard", "lowering", "worker"] {
            assert_eq!(
                classify_result(&json!({"negative":EARLY_ERROR_PATTERN}), &syntax(stage))["category"],
                "unsupported"
            );
        }
        assert_eq!(
            classify_result(&json!({"negative":EARLY_ERROR_PATTERN}), &runtime())["category"],
            "fail"
        );
    }
    #[test]
    fn sentinel_requires_error_identity_and_exact_runtime_message() {
        let mut result = runtime();
        result["errorType"] = json!("Error");
        result["message"] = json!("NotEarlyError");
        assert_eq!(
            classify_result(&json!({"negative":"NotEarlyError"}), &result)["category"],
            "pass"
        );
        result["errorType"] = Value::Null;
        result["reportedName"] = json!("Error");
        assert_eq!(
            classify_result(&json!({"negative":"NotEarlyError"}), &result)["category"],
            "fail"
        );
    }
    #[test]
    fn untyped_negatives_reject_assertion_objects_and_accept_primitives() {
        let mut result = runtime();
        result["errorType"] = Value::Null;
        result["reportedName"] = json!("TypeError");
        result["thrown"] = json!({"kind":"object"});
        assert_eq!(
            classify_result(&json!({"negative":"."}), &result)["category"],
            "fail"
        );
        for kind in PRIMITIVE_THROWS {
            result["thrown"] = json!({"kind":kind});
            assert_eq!(
                classify_result(&json!({"negative":""}), &result)["category"],
                "pass"
            );
        }
        result["valueType"] = json!(false);
        assert_eq!(
            classify_result(&json!({"negative":""}), &result)["category"],
            "fail"
        );
    }
    #[test]
    fn metadata_whitespace_matches_javascript_not_rust_trim() {
        assert_eq!(
            classify_result(
                &json!({"negative":"\u{feff}\u{a0}TypeError\u{2000}"}),
                &runtime()
            )["category"],
            "pass"
        );
        assert_eq!(
            classify_result(&json!({"negative":"\u{85}TypeError"}), &runtime())["category"],
            "harness"
        );
        assert_eq!(
            classify_result(&json!({"negative":true}), &runtime())["category"],
            "protocol"
        );
    }
}
