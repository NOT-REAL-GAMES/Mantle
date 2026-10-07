//! Compile local source without executing it, using unchanged production limits.
//! Usage: profile [--module | --script] FILE... (one bounded JSON report per file).
use rustscript_js::{
    CompileGoal, CompileLimits, CompileProfile, SourceTrust, compile_profiled,
    parser_profile_metering_policy, parser_profile_site_guarded, parser_profile_site_table_sha256,
    parser_profile_sites,
};
use serde_json::{Value, json};
use std::io::Read;

fn counters(c: oxc_allocator::mantle_guard::Counters) -> Value {
    json!({"calls": c.calls, "token_quota_units": c.token_quota_units,
        "arena_bytes": c.arena_bytes, "peak_depth": c.peak_depth})
}
fn report(profile: &CompileProfile) -> Value {
    let sites = parser_profile_sites();
    let guarded = parser_profile_site_guarded();
    let parser = profile.parser.as_ref().map(|p| {
        let mut histogram: Vec<_> = p
            .calls_by_site
            .iter()
            .enumerate()
            .filter(|(id, calls)| **calls != 0 || (*id < guarded.len() && !guarded[*id]))
            .collect();
        histogram.sort_by_key(|&(id, calls)| (std::cmp::Reverse(*calls), id));
        json!({"consumed": counters(p.counters),
            "rejection": p.rejection.map(|r| json!({"kind": format!("{:?}", r.kind),
                "site_id": r.site, "site": r.site.and_then(|id| sites.get(id)),
                "requested_bytes": r.requested_bytes})),
            "lexer_peeks": p.lexer_peeks, "lexer_rewinds": p.lexer_rewinds,
            "last_lexer_offset": p.last_lexer_offset,
            "furthest_lexer_offset": p.furthest_lexer_offset,
            "sites": histogram.into_iter().map(|(id, calls)|
                json!({"id":id,"site":sites[id],"guarded":guarded[id],"calls":calls})).collect::<Vec<_>>()})
    });
    json!({"goal":format!("{:?}",profile.goal), "source_bytes":profile.source_bytes,
        "completed":profile.completed,
        "worker_active_nanos":profile.worker_active_time.as_nanos() as u64,
        "uses_thread_cpu":profile.uses_thread_cpu,
        "ast_nodes":profile.ast.nodes,"ast_peak_depth":profile.ast.peak_depth,
        "phases":profile.phases.iter().map(|p|json!({"phase":format!("{:?}",p.phase),
            "completed":p.completed,"active_nanos":p.active_time.as_nanos() as u64,
            "consumed":counters(p.counters)})).collect::<Vec<_>>(), "parser":parser})
}
fn main() {
    let limits = CompileLimits::default();
    let mut goal = CompileGoal::Script;
    let mut failed = false;
    let mut files = 0;
    for path in std::env::args().skip(1) {
        match path.as_str() {
            "--module" => {
                goal = CompileGoal::Module;
                continue;
            }
            "--script" => {
                goal = CompileGoal::Script;
                continue;
            }
            _ if path.starts_with("--") => {
                eprintln!("unknown option: {path}");
                std::process::exit(2);
            }
            _ => {}
        }
        files += 1;
        if files > 32 {
            eprintln!("at most 32 input files per invocation");
            std::process::exit(2);
        }
        let mut bytes = Vec::new();
        let source = std::fs::File::open(&path)
            .and_then(|file| {
                file.take(limits.source_bytes as u64 + 1)
                    .read_to_end(&mut bytes)
            })
            .map_err(|e| e.to_string())
            .and_then(|_| String::from_utf8(bytes).map_err(|e| e.to_string()));
        let source = match source {
            Ok(source) => source,
            Err(error) => {
                println!("{}", json!({"path":path,"input_error":error}));
                failed = true;
                continue;
            }
        };
        let truncated = source.len() > limits.source_bytes;
        // Explicitly labelled non-cryptographic fingerprint; audit manifests
        // retain their SHA-256 identities. Do not fingerprint truncated input.
        let fingerprint = (!truncated).then(|| {
            format!(
                "{:016x}",
                source
                    .as_bytes()
                    .iter()
                    .fold(0xcbf29ce484222325u64, |hash, byte| (hash
                        ^ u64::from(*byte))
                    .wrapping_mul(0x100000001b3))
            )
        });
        let (result, profile) =
            compile_profiled(&path, &source, SourceTrust::UntrustedDocument, goal, limits);
        let outcome = match result {
            Ok(program) => json!({"functions":program.functions.len(),
                "instructions":program.functions.iter().map(|f|f.code.len()).sum::<usize>()}),
            Err(error) => {
                failed = true;
                json!({"kind":format!("{:?}",error.kind),
                "message":error.message,"start":error.start,"end":error.end})
            }
        };
        println!(
            "{}",
            json!({"path":path,"oxc_version":"0.153.0",
            "site_table_sha256":parser_profile_site_table_sha256(),
            "metering_policy":{"name":parser_profile_metering_policy().0,
                "sha256":parser_profile_metering_policy().1,
                "guarded_site_count":parser_profile_site_guarded().iter().filter(|&&v|v).count(),
                "exempt_site_ids":parser_profile_site_guarded().iter().enumerate()
                    .filter_map(|(id,&guarded)|(!guarded).then_some(id)).collect::<Vec<_>>()},
            "input_truncated":truncated,"source_fnv1a64":fingerprint,
            "limits":{"source_bytes":limits.source_bytes,"parser_depth":limits.parser_depth,
                "tokens":limits.tokens,"parser_calls":limits.parser_calls,"arena_bytes":limits.arena_bytes,
                "ast_nodes":limits.ast_nodes,"lowering_depth":limits.lowering_depth,
                "functions":limits.functions,"instructions":limits.instructions,
                "registers_per_function":limits.registers_per_function},
            "outcome":outcome,"profile":report(&profile)})
        );
    }
    if files == 0 {
        eprintln!("usage: profile [--module | --script] FILE...");
        std::process::exit(2);
    }
    if failed {
        std::process::exit(1);
    }
}
