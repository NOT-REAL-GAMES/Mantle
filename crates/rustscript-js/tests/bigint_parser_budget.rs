use oxc_allocator::{Allocator, mantle_guard};
use oxc_ast::ast::Expression;
use oxc_parser::Parser;
use oxc_span::SourceType;
use rustscript_js::{
    CompileGoal, CompileLimits, CompilePhase, DiagnosticKind, SourceTrust,
    compile_function_profiled, compile_profiled, parser_profile_sites,
};
use std::sync::Arc;

fn site() -> usize {
    parser_profile_sites()
        .iter()
        .position(|name| *name == "js/expression.rs::parse_literal_bigint#1")
        .unwrap()
}

fn limits(calls: usize, arena_bytes: usize) -> mantle_guard::Limits {
    mantle_guard::Limits {
        depth: 128,
        tokens: 1000,
        calls,
        arena_bytes,
    }
}

fn normalized(source: &str) -> String {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, SourceType::default())
        .parse_expression()
        .unwrap();
    let Expression::BigIntLiteral(literal) = parsed else {
        panic!("expected the parser's BigInt literal");
    };
    literal.value.as_str().to_owned()
}

#[test]
fn normalization_preserves_decimal_and_all_prefixed_literal_values() {
    for (source, expected) in [
        ("0n", "0"),
        ("123_456_789_012_345_678_901n", "123456789012345678901"),
        ("0b1111_1111n", "255"),
        ("0o377n", "255"),
        ("0xFF_FFn", "65535"),
        ("0x1_0000_0000_0000_0000n", "18446744073709551616"),
    ] {
        let scope = mantle_guard::Scope::with_profile(limits(1_000_000, 32 * 1024 * 1024), true);
        assert_eq!(normalized(source), expected);
        let profile = scope.take_profile().unwrap();
        assert!(profile.rejection.is_none());
        assert_eq!(
            profile.calls_by_site.iter().sum::<u64>(),
            profile.counters.calls as u64
        );
        assert!(profile.calls_by_site[site()] > 1);
    }
}

#[test]
fn work_is_admitted_before_temporary_storage_with_exact_budget_boundaries() {
    // 0xff: n=4, one conservative 32-bit limb. Work=17+256,
    // temporary storage=16+256+256. No arena AST allocation is involved here.
    let scope = mantle_guard::Scope::with_profile(limits(273, 528), true);
    mantle_guard::bigint_literal(site(), 4, 4, false);
    let profile = scope.take_profile().unwrap();
    assert_eq!(profile.counters.calls, 273);
    assert_eq!(profile.calls_by_site[site()], 273);
    assert_eq!(profile.counters.arena_bytes, 528);
    assert_eq!(profile.counters.peak_depth, 0);
    drop(scope);

    for (calls, bytes, expected) in [
        (272, 528, mantle_guard::RejectionKind::Calls),
        (273, 527, mantle_guard::RejectionKind::Arena),
    ] {
        let scope = mantle_guard::Scope::with_profile(limits(calls, bytes), true);
        let failure = std::panic::catch_unwind(|| {
            mantle_guard::bigint_literal(site(), 4, 4, false);
        });
        assert!(failure.unwrap_err().is::<mantle_guard::Exceeded>());
        let profile = scope.take_profile().unwrap();
        let rejection = profile.rejection.unwrap();
        assert_eq!(rejection.kind, expected);
        assert_eq!(rejection.site, Some(site()));
        assert_eq!(profile.counters.arena_bytes, 0);
        assert_eq!(profile.counters.calls, if calls == 272 { 0 } else { 273 });
    }
}

#[test]
fn decimal_copy_admission_is_linear_and_shared_by_repeated_literals() {
    let scope = mantle_guard::Scope::with_profile(limits(81, 0), true);
    mantle_guard::bigint_literal(site(), 20, 0, false);
    assert_eq!(scope.take_profile().unwrap().counters.arena_bytes, 0);
    drop(scope);

    let bytes = 20 + std::mem::size_of::<String>();
    let scope = mantle_guard::Scope::with_profile(limits(162, bytes), true);
    mantle_guard::bigint_literal(site(), 20, 0, true);
    assert!(
        std::panic::catch_unwind(|| mantle_guard::bigint_literal(site(), 20, 0, true)).is_err()
    );
    let profile = scope.take_profile().unwrap();
    assert_eq!(profile.counters.calls, 162);
    assert_eq!(profile.counters.arena_bytes, bytes);
    assert_eq!(
        profile.rejection.unwrap().kind,
        mantle_guard::RejectionKind::Arena
    );
}

#[test]
fn arithmetic_overflow_rejects_without_wrapping_or_charging() {
    for (bytes, radix_bits) in [(usize::MAX, 0), (usize::MAX / 8, 4)] {
        let scope = mantle_guard::Scope::with_profile(limits(usize::MAX, usize::MAX), true);
        assert!(
            std::panic::catch_unwind(|| {
                mantle_guard::bigint_literal(site(), bytes, radix_bits, true);
            })
            .is_err()
        );
        let profile = scope.take_profile().unwrap();
        assert_eq!(profile.counters.calls, 0);
        assert_eq!(profile.counters.arena_bytes, 0);
        assert_eq!(
            profile.rejection.unwrap().kind,
            mantle_guard::RejectionKind::Calls
        );
    }
}

#[test]
fn large_prefixed_literals_fail_in_the_parser_before_native_normalization() {
    for (prefix, digit) in [("0b", '1'), ("0o", '7'), ("0x", 'f')] {
        let source = format!("var value={prefix}{}n;", digit.to_string().repeat(8192));
        let limits = CompileLimits::default();
        let (result, profile) = compile_profiled(
            "fixture:bigint-parser-budget.js",
            &source,
            SourceTrust::UntrustedDocument,
            CompileGoal::Script,
            limits,
        );
        assert_eq!(result.unwrap_err().kind, DiagnosticKind::Resource);
        assert_eq!(profile.phases.last().unwrap().phase, CompilePhase::Parser);
        let parser = profile.parser.unwrap();
        let rejection = parser.rejection.unwrap();
        assert_eq!(rejection.kind, mantle_guard::RejectionKind::Calls);
        assert_eq!(rejection.site, Some(site()));
        assert!(parser.counters.calls <= limits.parser_calls);
        assert!(parser.counters.arena_bytes <= limits.arena_bytes);
        // The grammar entry ran, but the rejected conversion admitted no work.
        assert_eq!(parser.calls_by_site[site()], 1);
    }
}

#[test]
fn dynamic_function_parser_passes_share_bigint_conversion_work() {
    let body: Arc<[u16]> = format!("return 0x{}n;", "f".repeat(64))
        .encode_utf16()
        .collect::<Vec<_>>()
        .into();
    // Each conversion is 5,449 units. The isolated body fits; the combined
    // function's second conversion must use the same budget, not a fresh one.
    let (result, profile) = compile_function_profiled(
        "fixture:dynamic-bigint-budget.js",
        &[],
        &body,
        SourceTrust::UntrustedDocument,
        CompileLimits {
            parser_calls: 6449,
            ..CompileLimits::default()
        },
    );
    assert_eq!(result.unwrap_err().kind, DiagnosticKind::Resource);
    assert_eq!(profile.phases.last().unwrap().phase, CompilePhase::Parser);
    let parser = profile.parser.unwrap();
    assert_eq!(parser.rejection.unwrap().site, Some(site()));
    assert_eq!(parser.calls_by_site[site()], 5451);
    assert!(parser.counters.calls <= 6449);
}
