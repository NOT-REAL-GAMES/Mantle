use oxc_allocator::mantle_guard::{self, RejectionKind};
use rustscript_js::{
    CompileGoal, CompileLimits, CompilePhase, DiagnosticKind, SourceTrust, compile_module,
    compile_profiled, compile_with_limits, parser_profile_metering_policy,
    parser_profile_site_guarded, parser_profile_site_table_sha256, parser_profile_sites,
};

fn profile(
    source: &str,
    limits: CompileLimits,
) -> (
    Result<rustscript_vm::js::JsProgram, rustscript_js::Diagnostic>,
    rustscript_js::CompileProfile,
) {
    compile_profiled(
        "fixture:profile.js",
        source,
        SourceTrust::UntrustedDocument,
        CompileGoal::Script,
        limits,
    )
}
fn consistent(p: &rustscript_js::CompileProfile, limits: CompileLimits) {
    let g = p.parser.as_ref().expect("worker guard profile");
    assert_eq!(g.calls_by_site.iter().sum::<u64>(), g.counters.calls as u64);
    assert!(g.counters.calls <= limits.parser_calls);
    assert!(g.counters.token_quota_units <= limits.tokens);
    assert!(g.counters.arena_bytes <= limits.arena_bytes);
    assert!(g.counters.peak_depth <= limits.parser_depth);
    assert!(
        g.calls_by_site[parser_profile_sites().len()..]
            .iter()
            .all(|&n| n == 0)
    );
    assert!(p.phases.len() <= 4);
    assert_eq!(p.phases.last().unwrap().counters, g.counters);
    assert!(
        p.phases
            .iter()
            .map(|p| p.active_time)
            .sum::<std::time::Duration>()
            <= p.worker_active_time
    );
}

#[test]
fn profiling_preserves_compiler_results_and_module_goal() {
    let limits = CompileLimits::default();
    for source in [
        "let n=1;const f=()=>++n;var result=f();",
        "function f( {",
        "var x=()=>asyncFunction();",
        "class Missing{}",
    ] {
        let plain = compile_with_limits(
            "fixture:profile.js",
            source,
            SourceTrust::UntrustedDocument,
            limits,
        );
        let (measured, p) = profile(source, limits);
        assert_eq!(format!("{plain:?}"), format!("{measured:?}"));
        consistent(&p, limits);
        assert_eq!(p.completed, measured.is_ok());
    }
    let source = "let n=1;globalThis.f=()=>++n;";
    let plain = compile_module("fixture:module.js", source, SourceTrust::UntrustedDocument);
    let (measured, p) = compile_profiled(
        "fixture:module.js",
        source,
        SourceTrust::UntrustedDocument,
        CompileGoal::Module,
        limits,
    );
    assert_eq!(format!("{plain:?}"), format!("{measured:?}"));
    assert_eq!(p.goal, CompileGoal::Module);
    assert!(p.phases.iter().all(|p| p.completed));
    consistent(&p, limits);
}

#[test]
fn rejection_profiles_survive_unwinding_without_relaxing_limits() {
    let source = "var first=1;var second=2;";
    for (limits, kind) in [
        (
            CompileLimits {
                parser_calls: 4,
                ..CompileLimits::default()
            },
            RejectionKind::Calls,
        ),
        (
            CompileLimits {
                parser_depth: 2,
                ..CompileLimits::default()
            },
            RejectionKind::Depth,
        ),
        (
            CompileLimits {
                tokens: 2,
                ..CompileLimits::default()
            },
            RejectionKind::Tokens,
        ),
        (
            CompileLimits {
                arena_bytes: 8,
                ..CompileLimits::default()
            },
            RejectionKind::Arena,
        ),
    ] {
        let plain = compile_with_limits(
            "fixture:profile.js",
            source,
            SourceTrust::UntrustedDocument,
            limits,
        )
        .unwrap_err();
        let (result, p) = profile(source, limits);
        assert_eq!(plain, result.unwrap_err());
        assert_eq!(p.parser.as_ref().unwrap().rejection.unwrap().kind, kind);
        assert_eq!(p.phases.last().unwrap().phase, CompilePhase::Parser);
        assert!(!p.phases.last().unwrap().completed);
        consistent(&p, limits);
    }
    assert!(
        profile("var result=42;", CompileLimits::default())
            .0
            .is_ok()
    );
}

#[test]
fn source_and_ast_failures_have_explicit_stages() {
    let (result, p) = profile(
        "var result=42;",
        CompileLimits {
            source_bytes: 1,
            ..CompileLimits::default()
        },
    );
    assert_eq!(result.unwrap_err().kind, DiagnosticKind::Resource);
    assert!(p.parser.is_none());
    assert_eq!(p.worker_active_time, std::time::Duration::ZERO);
    assert_eq!(p.phases[0].phase, CompilePhase::Source);
    let limits = CompileLimits {
        ast_nodes: 2,
        ..CompileLimits::default()
    };
    let (result, p) = profile("var result=42;", limits);
    assert_eq!(result.unwrap_err().kind, DiagnosticKind::Resource);
    assert_eq!(p.ast.nodes, 2);
    assert_eq!(p.phases.last().unwrap().phase, CompilePhase::AstGuard);
    assert!(p.parser.as_ref().unwrap().rejection.is_none());
    consistent(&p, limits);
}

#[test]
fn repeated_profiles_and_independent_workers_have_identical_counts() {
    let limits = CompileLimits::default();
    let source = "let result=0;for(let i=0;i<20;i++){result+=i;}";
    let (_, first) = profile(source, limits);
    std::thread::scope(|s| {
        let workers: Vec<_> = (0..2)
            .map(|_| s.spawn(|| profile(source, limits)))
            .collect();
        for worker in workers {
            let (result, p) = worker.join().unwrap();
            assert!(result.is_ok());
            assert_eq!(first.parser, p.parser);
            assert_eq!(first.ast, p.ast);
            consistent(&p, limits);
        }
    });
    assert_eq!(parser_profile_site_table_sha256().len(), 64);
    assert!((400..=1024).contains(&parser_profile_sites().len()));
}

#[test]
fn nested_guard_scopes_restore_parent_histogram_after_quota_unwind() {
    let limits = mantle_guard::Limits {
        depth: 4,
        tokens: 4,
        calls: 4,
        arena_bytes: 64,
    };
    let outer = mantle_guard::Scope::with_profile(limits, true);
    let site = parser_profile_site_guarded()
        .iter()
        .position(|&guarded| guarded)
        .unwrap();
    let _entry = mantle_guard::enter(site);
    {
        let inner =
            mantle_guard::Scope::with_profile(mantle_guard::Limits { calls: 0, ..limits }, true);
        assert!(std::panic::catch_unwind(|| mantle_guard::enter(site)).is_err());
        let p = inner.take_profile().unwrap();
        assert_eq!(p.counters.calls, 0);
        assert_eq!(p.rejection.unwrap().kind, RejectionKind::Calls);
    }
    mantle_guard::token(7);
    let p = outer.take_profile().unwrap();
    assert_eq!(p.counters.calls, 1);
    assert_eq!(p.counters.peak_depth, 1);
    assert_eq!(p.counters.token_quota_units, 1);
    assert_eq!(p.calls_by_site[site], 1);
    assert!(p.rejection.is_none());
}

#[test]
fn adversarial_inputs_retain_resource_failures_and_bounded_profiles() {
    let limits = CompileLimits::default();
    for source in [
        format!("{}0{};", "(".repeat(5000), ")".repeat(5000)),
        format!("{}0;", "!".repeat(5000)),
        format!("{}0;", "a=".repeat(5000)),
        format!("{}0{}", "{".repeat(5000), "}".repeat(5000)),
        format!("var x=0{};", "+1".repeat(5000)),
        format!("/*#__PURE__*/ a{};", ".member".repeat(5000)),
    ] {
        let plain = compile_with_limits(
            "fixture:profile.js",
            &source,
            SourceTrust::UntrustedDocument,
            limits,
        )
        .unwrap_err();
        let (result, p) = profile(&source, limits);
        assert_eq!(plain, result.unwrap_err());
        assert_eq!(plain.kind, DiagnosticKind::Resource);
        consistent(&p, limits);
    }
}

#[test]
fn pinned_html5test_corpus_has_identical_profiled_compilation() {
    for (path, source) in [
        (
            "base.js",
            include_str!("../../../tests/corpus/html5test/scripts/base.js"),
        ),
        (
            "engine.js",
            include_str!("../../../tests/corpus/html5test/scripts/9/engine.js"),
        ),
        (
            "data.js",
            include_str!("../../../tests/corpus/html5test/scripts/9/data.js"),
        ),
    ] {
        let limits = CompileLimits::default();
        let plain = compile_with_limits(path, source, SourceTrust::UntrustedDocument, limits);
        let (measured, p) = compile_profiled(
            path,
            source,
            SourceTrust::UntrustedDocument,
            CompileGoal::Script,
            limits,
        );
        assert!(plain.is_ok(), "{path}: {plain:?}");
        assert_eq!(format!("{plain:?}"), format!("{measured:?}"), "{path}");
        consistent(&p, limits);
    }
}

#[test]
fn semantic_and_lowering_rejections_keep_completed_parser_statistics() {
    for (source, limits, failed_phase) in [
        (
            "let x=1;let x=2;",
            CompileLimits::default(),
            CompilePhase::Semantic,
        ),
        (
            "var x=1;var y=2;",
            CompileLimits {
                instructions: 2,
                ..CompileLimits::default()
            },
            CompilePhase::Lowering,
        ),
    ] {
        let (result, p) = profile(source, limits);
        assert!(result.is_err());
        assert_eq!(p.phases.last().unwrap().phase, failed_phase);
        assert!(!p.phases.last().unwrap().completed);
        assert!(p.phases[0].completed);
        assert!(p.parser.as_ref().unwrap().rejection.is_none());
        consistent(&p, limits);
    }
}

#[test]
fn metering_policy_preserves_ids_and_exempts_only_audited_constant_getters() {
    let sites = parser_profile_sites();
    let guarded = parser_profile_site_guarded();
    assert_eq!(sites.len(), 478);
    assert_eq!(sites.len(), guarded.len());
    assert_eq!(
        parser_profile_site_table_sha256(),
        "8960525d91b74761f06dc973b7e1fb59561d153379420d49dd04e0c19a71665c"
    );
    let exemptions: Vec<_> = sites
        .iter()
        .zip(guarded)
        .enumerate()
        .filter_map(|(id, (&name, &guarded))| (!guarded).then_some((id, name)))
        .collect();
    assert_eq!(
        exemptions,
        vec![
            (0, "cursor.rs::cur_start#1"),
            (1, "cursor.rs::end_span#1"),
            (2, "cursor.rs::cur_token#1"),
            (3, "cursor.rs::cur_kind#1"),
            (5, "cursor.rs::token_source#1"),
            (8, "cursor.rs::at#1"),
            (318, "lib.rs::allocator#1"),
            (319, "lib.rs::builder#1"),
        ]
    );
    assert_eq!(
        parser_profile_metering_policy().0,
        "oxc-0.153.0-bigint-normalization-v2"
    );
    assert_eq!(parser_profile_metering_policy().1.len(), 64);
    let limits = CompileLimits::default();
    let (result, p) = profile("let n=0;for(let i=0;i<4;i++){n+=i;}", limits);
    assert!(result.is_ok());
    assert_eq!(p.metering_policy_sha256, parser_profile_metering_policy().1);
    assert_eq!(p.site_table_sha256, parser_profile_site_table_sha256());
    assert_eq!(p.guarded_sites, guarded);
    let parser = p.parser.as_ref().unwrap();
    for (id, _) in exemptions {
        assert_eq!(parser.calls_by_site[id], 0);
    }
    for name in [
        "cursor.rs::advance#1",
        "cursor.rs::eat#1",
        "cursor.rs::expect#1",
    ] {
        let id = sites.iter().position(|&s| s == name).unwrap();
        assert!(guarded[id]);
        assert!(parser.calls_by_site[id] > 0, "{name} must still be metered");
    }
    consistent(&p, limits);
}
