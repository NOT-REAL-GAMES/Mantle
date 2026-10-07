use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsLimits, JsRunResult, JsRuntime, JsValue};

fn evaluate(source: &str) -> JsValue {
    let mut runtime = JsRuntime::new(JsLimits::default());
    runtime
        .install(
            compile(
                "fixture:date-accessors.js",
                source,
                SourceTrust::TrustedFixture,
            )
            .unwrap(),
        )
        .unwrap();
    while runtime.run(&mut JsEmptyHost).unwrap() != JsRunResult::Idle {}
    runtime.get_global("result")
}

#[test]
fn utc_accessors_and_mutators_preserve_calendar_semantics() {
    assert_eq!(
        evaluate(
            r#"
        var d = new Date(-1);
        var a = [d.getUTCFullYear(), d.getUTCMonth(), d.getUTCDate(), d.getUTCDay(),
          d.getUTCHours(), d.getUTCMinutes(), d.getUTCSeconds(), d.getUTCMilliseconds()];
        d.setUTCFullYear(1, 0, 1);
        a.push(d.toISOString());
        d.setUTCHours(24, 0, 0, 0);
        a.push(d.toISOString());
        d.setUTCMonth(1, 0);
        a.push(d.toISOString());
        var result = a.join('|');
    "#
        ),
        JsValue::string(
            "1969|11|31|3|23|59|59|999|0001-01-01T23:59:59.999Z|0001-01-02T00:00:00.000Z|0001-01-31T00:00:00.000Z"
        )
    );
}

#[test]
fn local_calendar_fields_round_trip_through_platform_timezone() {
    assert_eq!(
        evaluate(
            r#"
        var d = new Date(2000, 1, 29, 12, 34, 56, 789);
        var original = d.getTime();
        var valid = d.getFullYear() === 2000 && d.getMonth() === 1 && d.getDate() === 29 &&
            d.getDay() === 2 && d.getHours() === 12 && d.getMinutes() === 34 &&
            d.getSeconds() === 56 && d.getMilliseconds() === 789;
        d.setFullYear(d.getFullYear(), d.getMonth(), d.getDate());
        d.setHours(d.getHours(), d.getMinutes(), d.getSeconds(), d.getMilliseconds());
        var result = valid && d.getTime() === original &&
            original === Date.UTC(2000, 1, 29, 12, 34, 56, 789) + d.getTimezoneOffset() * 60000;
    "#
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn invalid_dates_missing_arguments_and_brand_checks_remain_observable() {
    assert_eq!(
        evaluate(
            r#"
        var invalid = new Date(NaN);
        var ok = isNaN(invalid.getTimezoneOffset()) && isNaN(invalid.getUTCFullYear());
        ok = ok && isNaN(invalid.setUTCMonth(1));
        ok = ok && invalid.setUTCFullYear(2000) === Date.UTC(2000, 0, 1);
        ok = ok && isNaN(invalid.setTime()) && invalid.setTime(0) === 0;
        try { Date.prototype.getUTCDate.call({}); ok = false; } catch (e) { ok = ok && e instanceof TypeError; }
        try { Date.prototype.setUTCDate.call({}); ok = false; } catch (e) { ok = ok && e instanceof TypeError; }
        var result = ok;
    "#
        ),
        JsValue::Boolean(true)
    );
}
