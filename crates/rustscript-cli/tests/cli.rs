use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_FILE: AtomicU64 = AtomicU64::new(0);

struct Source(PathBuf);
impl Source {
    fn new(contents: &str) -> Self {
        let file = std::env::temp_dir().join(format!(
            "mantle-rustscript-{}-{}.rts",
            std::process::id(),
            NEXT_FILE.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::write(&file, contents).unwrap();
        Self(file)
    }
    fn invoke(&self, command: &str, flags: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_rustscript"))
            .arg(command)
            .arg(&self.0)
            .args(flags)
            .output()
            .unwrap()
    }
}
impl Drop for Source {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn success(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn checks_without_executing_and_runs_records_arrays_recursion() {
    let source = Source::new(include_str!("../../../examples/rustscript/basics.rts"));
    assert_eq!(success(source.invoke("check", &[])), "");
    assert_eq!(
        success(source.invoke("run", &[])),
        "factorial(5), transformed last value:\n120\n12\n"
    );
}

#[test]
fn concurrent_timers_produce_a_checked_result() {
    let source = Source::new(include_str!("../../../examples/rustscript/tasks.rts"));
    assert_eq!(
        success(source.invoke("run", &["--max-wall-ms", "1000"])),
        "42\n"
    );
}

#[test]
fn diagnostic_authority_requires_an_explicit_cli_flag() {
    let source = Source::new("console.log(diagnostic.probeAdd(20, 22));");
    assert!(!source.invoke("run", &[]).status.success());
    assert_eq!(
        success(source.invoke("run", &["--allow-diagnostic"])),
        "42\n"
    );
}

#[test]
fn errors_show_location_and_do_not_report_success() {
    let source = Source::new("const value: number = \"wrong\";\n");
    let output = source.invoke("check", &[]);
    assert!(!output.status.success());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains(".rts:1:"), "{error}");
    assert!(error.contains('^'), "{error}");
    assert!(error.contains("const value"), "{error}");
}

#[test]
fn read_budget_and_execution_budget_fail_closed() {
    let source = Source::new("let i = 0; while (true) { i = i + 1; }");
    let too_large = source.invoke("check", &["--max-source-bytes", "8"]);
    assert!(!too_large.status.success());
    assert!(String::from_utf8_lossy(&too_large.stderr).contains("8-byte limit"));
    let out_of_fuel = source.invoke("run", &["--fuel", "100"]);
    assert!(!out_of_fuel.status.success());
    assert!(String::from_utf8_lossy(&out_of_fuel.stderr).contains("fuel"));
}

#[test]
fn benchmark_checks_every_result_and_rejects_incorrect_expectations() {
    let source = Source::new("console.log(6 * 7);");
    let output = success(source.invoke(
        "bench",
        &["--expect", "42", "--warmups", "1", "--samples", "2"],
    ));
    assert!(output.contains("\"executionNs\":["));
    assert!(output.contains("\"samples\":2"));
    let wrong = source.invoke("bench", &["--expect", "41"]);
    assert!(!wrong.status.success());
    assert!(String::from_utf8_lossy(&wrong.stderr).contains("incorrect benchmark result"));
}
