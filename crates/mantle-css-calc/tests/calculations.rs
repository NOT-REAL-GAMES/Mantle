use mantle_css_calc::{
    CalcContext, CalcEvaluator, CalcKind, CalcValue, MAX_CACHE_BYTES, MAX_CACHE_ENTRIES,
};
use std::sync::Arc;

fn evaluate(source: &str) -> Result<CalcValue, String> {
    CalcEvaluator::new()
        .evaluate(source, CalcContext::default())
        .map_err(|e| e.to_string())
}
fn length(source: &str, px: f64, percent: f64) {
    let CalcValue::Length {
        px: actual_px,
        percent: actual_percent,
    } = evaluate(source).unwrap()
    else {
        panic!("expected length")
    };
    assert!(
        (actual_px - px).abs() < 0.0001,
        "{source}: {actual_px} != {px}"
    );
    assert!(
        (actual_percent - percent).abs() < 0.0001,
        "{source}: {actual_percent} != {percent}"
    );
}

#[test]
fn css_arithmetic_retains_affine_percentages_and_precedence() {
    length("calc(100% - 2rem)", -32.0, 1.0);
    length("calc((50% + 2px) * 2 - 1em / 2)", -4.0, 1.0);
    length("calc(3 * (2px + calc(10% - 1px)))", 3.0, 0.3);
    assert_eq!(
        evaluate("calc(2 + 3 * 4 - 8 / 2)").unwrap(),
        CalcValue::Number(10.0)
    );
    length("CALC( /* units */ -2REM + +3px)", -29.0, 0.0);
}

#[test]
fn unit_factors_use_current_context_and_css_absolute_units() {
    length("calc(1in + 72pt + 6pc)", 288.0, 0.0);
    length("calc(2.54cm + 25.4mm + 101.6q)", 288.0, 0.0);
    length("calc(10vw + 10vh + 10vmin + 10vmax)", 358.4, 0.0);
    let mut evaluator = CalcEvaluator::new();
    let source = "calc(2em + 1rem + 10vw)";
    let before = evaluator.compile(source).unwrap();
    let after = evaluator.compile(source).unwrap();
    assert!(Arc::ptr_eq(&before, &after));
    assert_eq!(before.kind(), CalcKind::Length);
    assert_eq!(
        before
            .evaluate(CalcContext {
                font_size: 10.0,
                root_font_size: 20.0,
                viewport_width: 300.0,
                viewport_height: 200.0
            })
            .unwrap(),
        CalcValue::Length {
            px: 70.0,
            percent: 0.0
        }
    );
    assert_eq!(
        after
            .evaluate(CalcContext {
                font_size: 20.0,
                root_font_size: 30.0,
                viewport_width: 600.0,
                viewport_height: 200.0
            })
            .unwrap(),
        CalcValue::Length {
            px: 130.0,
            percent: 0.0
        }
    );
}

#[test]
fn recursive_functions_and_loops_execute_in_existing_vm() {
    length(
        "calc({ function fib(n: number): number { if (n < 2) { return n; } return fib(n - 1) + fib(n - 2); } return css.px(fib(8)); })",
        21.0,
        0.0,
    );
    length(
        "calc({ let total = 0; for (let i = 0; i < 10; i++) { total += i; } return css.sub(css.percent(100), css.em(total)); })",
        -720.0,
        1.0,
    );
    assert_eq!(
        evaluate("calc({ let value = 1; while (value < 5) { value += 1; } return value / 2; })")
            .unwrap(),
        CalcValue::Number(2.5)
    );
    length(
        "calc({ return css.div(css.mul(css.add(css.px(2), css.percent(40)), 3), 2); })",
        3.0,
        0.6,
    );
}

#[test]
fn programmable_result_type_is_inferred_without_recompiling_twice() {
    let mut evaluator = CalcEvaluator::new();
    assert_eq!(
        evaluator.compile("calc({ return 1.5; })").unwrap().kind(),
        CalcKind::Number
    );
    assert_eq!(
        evaluator
            .compile("calc({ return css.px(42); })")
            .unwrap()
            .kind(),
        CalcKind::Length
    );
    assert_eq!(
        evaluate("calc({ return {px: 12, percent: 0.5}; })").unwrap(),
        CalcValue::Length {
            px: 12.0,
            percent: 0.5
        }
    );
    for source in [
        "calc({ return true; })",
        "calc({ return {width: 12}; })",
        "calc({ let value = 12; })",
        "calc({ if (true) { return 12; } return css.px(2); })",
    ] {
        assert!(evaluate(source).is_err(), "{source}");
    }
}

#[test]
fn mismatched_dimensions_and_non_affine_operations_fail() {
    for source in [
        "calc(2px + 2)",
        "calc(2px * 3px)",
        "calc(2px / 3px)",
        "calc(2 / 3px)",
        "calc(10deg)",
        "calc(100%-2px)",
        "calc(1px+ 2px)",
        "calc(1px +2px)",
        "calc({ return css.add(css.px(2), 3); })",
    ] {
        assert!(evaluate(source).is_err(), "{source}");
    }
}

#[test]
fn zero_division_and_nonfinite_results_fail() {
    for source in [
        "calc(2 / 0)",
        "calc(2px / 0)",
        "calc({ return 1 / 0; })",
        "calc({ return css.px(1 / 0); })",
        "calc({ return {px: 1 / 0, percent: 0}; })",
        "calc({ return css.scale(css.px(1e200), 1e200); })",
    ] {
        assert!(evaluate(source).is_err(), "{source}");
    }
}

#[test]
fn css_host_has_no_side_effect_or_suspension_capabilities() {
    for source in [
        "calc({ console.log(1); return 2; })",
        "calc({ ui.find(\"name\"); return 2; })",
        "calc({ sleep(1); return 2; })",
        "calc({ diagnostic.probeAdd(1, 2); return 2; })",
        "calc({ async function f(): Task<number> { return 2; } return 2; })",
    ] {
        assert!(evaluate(source).is_err(), "{source}");
    }
}

#[test]
fn runaway_loop_and_recursion_are_bounded() {
    let looping = evaluate("calc({ while (true) {} return css.px(1); })").unwrap_err();
    assert!(
        looping.contains("fuel") || looping.contains("wall time"),
        "{looping}"
    );
    let recursion =
        evaluate("calc({ function f(n: number): number { return f(n + 1); } return f(0); })")
            .unwrap_err();
    assert!(
        recursion.contains("frame") || recursion.contains("wall time"),
        "{recursion}"
    );
}

#[test]
fn malformed_unicode_source_and_deep_inputs_never_panic() {
    for source in [
        "ééé",
        "🦀🦀",
        "calc(é)",
        "calc({ return \"}\"; })",
        "calc({ return css.px(2); }",
    ] {
        assert!(evaluate(source).is_err(), "{source}");
    }
    assert!(evaluate(&format!("calc({}1px{})", "(".repeat(40), ")".repeat(40))).is_err());
    assert!(evaluate(&format!("calc({})", "1 + ".repeat(3000))).is_err());
}

#[test]
fn code_and_failure_cache_stays_bounded_and_reuses_entries() {
    let mut evaluator = CalcEvaluator::new();
    for value in 0..200 {
        evaluator.compile(&format!("calc({value}px)")).unwrap();
        assert!(evaluator.cache_entries() <= MAX_CACHE_ENTRIES);
        assert!(evaluator.cache_bytes() <= MAX_CACHE_BYTES);
    }
    for value in 0..200 {
        assert!(evaluator.compile(&format!("calc({value}unknown)")).is_err());
        assert!(evaluator.cache_entries() <= MAX_CACHE_ENTRIES);
        assert!(evaluator.cache_bytes() <= MAX_CACHE_BYTES);
    }
    let before = evaluator.cache_entries();
    assert!(evaluator.compile("calc(199unknown)").is_err());
    assert_eq!(before, evaluator.cache_entries());
}

#[test]
fn large_record_metadata_is_charged_recursively_and_not_retained() {
    let fields = (0..100)
        .map(|n| format!("field_{n}: {n}"))
        .collect::<Vec<_>>()
        .join(",");
    let aliases = (0..100)
        .map(|n| format!("let copy{n} = record;"))
        .collect::<String>();
    let source = format!("calc({{ let record = {{{fields}}}; {aliases} return 1; }})");
    let mut evaluator = CalcEvaluator::new();
    let program = evaluator.compile(&source).unwrap();
    assert_eq!(program.kind(), CalcKind::Number);
    // Repeated structural record metadata exceeds the code-cache cap although
    // the source is only a few KiB and the bytecode instruction count is small.
    assert_eq!(evaluator.cache_entries(), 0);
    assert_eq!(evaluator.cache_bytes(), 0);
}

#[test]
fn context_validation_rejects_invalid_host_dimensions() {
    let program = CalcEvaluator::new().compile("calc(1em)").unwrap();
    assert!(
        program
            .evaluate(CalcContext {
                font_size: f64::NAN,
                ..CalcContext::default()
            })
            .is_err()
    );
    assert!(
        program
            .evaluate(CalcContext {
                viewport_width: -1.0,
                ..CalcContext::default()
            })
            .is_err()
    );
}

#[test]
fn seeded_random_is_deterministic_bounded_and_validates_integer_inputs() {
    for (source, expected) in [
        ("calc({ return css.random(0, 0, 0); })", 0.0),
        ("calc({ return css.random(7, 0, 0); })", 0.5802556215785444),
        ("calc({ return css.random(7, 0, 10); })", 0.4749846688937396),
        ("calc({ return css.random(7, 1, 0); })", 0.652674765791744),
        (
            "calc({ return css.random(4294967295, 4294967295, 4294967295); })",
            0.32513875886797905,
        ),
    ] {
        assert_eq!(evaluate(source).unwrap(), CalcValue::Number(expected));
        assert_eq!(evaluate(source).unwrap(), CalcValue::Number(expected));
    }
    for invalid in ["-1", "4294967296", "0.5", "1 / 0"] {
        for args in [
            format!("{invalid}, 0, 0"),
            format!("0, {invalid}, 0"),
            format!("0, 0, {invalid}"),
        ] {
            assert!(evaluate(&format!("calc({{ return css.random({args}); }})")).is_err());
        }
    }
    let mut evaluator = CalcEvaluator::new();
    for tick in 0..8 {
        for stop in 0..=10 {
            let program = evaluator
                .compile(&format!(
                    "calc({{ return css.random(7, {tick}, {stop}); }})"
                ))
                .unwrap();
            assert!(!program.uses_geometry() && !program.uses_time());
            let CalcValue::Number(value) = program.evaluate(CalcContext::default()).unwrap() else {
                panic!("expected scalar");
            };
            assert!((0.0..1.0).contains(&value));
        }
    }
}
