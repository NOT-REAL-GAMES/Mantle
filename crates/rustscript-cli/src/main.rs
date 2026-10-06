use rustscript_compiler::{CompileLimits, compile_with_limits};
use rustscript_vm::bytecode::standard_hosts;
use rustscript_vm::{Limits, StandardHost, run};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Instant;

const USAGE: &str = "rustscript check <file> [--max-source-bytes N]\n\
rustscript run <file> [--allow-diagnostic] [--fuel N] [--quantum N]\n\
    [--max-heap-bytes N] [--max-frames N] [--max-tasks N] [--max-source-bytes N]\n\
    [--max-registers N] [--max-wall-ms N]\n\
rustscript bench [<file> --expect OUTPUT] [--allow-diagnostic]\n\
    [--warmups N] [--samples N]\n\
\nWithout a file, bench runs the six-workload JavaScript comparison suite.\n\
Set RUSTSCRIPT_NODE to a Node.js executable and RUSTSCRIPT_BENCH_REPORT to the report path.\n\
Diagnostic authority belongs only to this CLI harness, not a browser page.";

struct Options {
    command: String,
    file: Option<PathBuf>,
    allow_diagnostic: bool,
    limits: Limits,
    max_source_bytes: usize,
    expected: Option<String>,
    warmups: usize,
    samples: usize,
}

fn parse_options() -> Result<Option<Options>, String> {
    let mut args = std::env::args().skip(1);
    let Some(command) = args.next() else {
        return Err(USAGE.into());
    };
    if command == "--help" || command == "-h" {
        println!("{USAGE}");
        return Ok(None);
    }
    if command == "--version" {
        println!("rustscript {}", env!("CARGO_PKG_VERSION"));
        return Ok(None);
    }
    if !matches!(command.as_str(), "check" | "run" | "bench") {
        return Err(format!("unknown command {command:?}\n{USAGE}"));
    }
    let mut options = Options {
        command,
        file: None,
        allow_diagnostic: false,
        limits: Limits::default(),
        max_source_bytes: 1024 * 1024,
        expected: None,
        warmups: 5,
        samples: 20,
    };
    while let Some(arg) = args.next() {
        if arg == "--allow-diagnostic" {
            options.allow_diagnostic = true;
        } else if arg == "--expect" {
            options.expected = Some(args.next().ok_or("--expect requires an output string")?);
        } else if arg.starts_with("--") {
            let value: usize = args
                .next()
                .ok_or_else(|| format!("{arg} requires a positive integer"))?
                .parse()
                .map_err(|_| format!("{arg} requires a positive integer"))?;
            if value == 0 {
                return Err(format!("{arg} requires a positive integer"));
            }
            match arg.as_str() {
                "--fuel" => options.limits.fuel = value as u64,
                "--quantum" => options.limits.quantum = value,
                "--max-registers" => options.limits.max_registers = value,
                "--max-wall-ms" => {
                    options.limits.max_wall_time = std::time::Duration::from_millis(value as u64);
                }
                "--max-heap-bytes" => options.limits.max_heap_bytes = value,
                "--max-frames" => options.limits.max_frames = value,
                "--max-tasks" => options.limits.max_tasks = value,
                "--max-source-bytes" => options.max_source_bytes = value,
                "--warmups" => options.warmups = value,
                "--samples" => options.samples = value,
                _ => return Err(format!("unknown option {arg:?}")),
            }
        } else if options.file.is_none() {
            options.file = Some(arg.into());
        } else {
            return Err(format!("unexpected argument {arg:?}"));
        }
    }
    if options.command != "bench" && options.file.is_none() {
        return Err("a source file is required".into());
    }
    if options.command == "bench" && options.file.is_some() && options.expected.is_none() {
        return Err("bench <file> requires --expect OUTPUT to check correctness".into());
    }
    if options.max_source_bytes > 16 * 1024 * 1024 {
        return Err("--max-source-bytes cannot exceed 16777216".into());
    }
    if options.warmups > 1000 || options.samples > 1000 {
        return Err("benchmark warmups and samples cannot exceed 1000".into());
    }
    Ok(Some(options))
}

fn read_source(path: &Path, limit: usize) -> Result<String, String> {
    let file = File::open(path).map_err(|error| format!("{}: {error}", path.display()))?;
    if !file
        .metadata()
        .map_err(|error| error.to_string())?
        .is_file()
    {
        return Err(format!(
            "{}: expected a regular source file",
            path.display()
        ));
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    if bytes.len() > limit {
        return Err(format!(
            "{}: source exceeds the {limit}-byte limit",
            path.display()
        ));
    }
    String::from_utf8(bytes)
        .map_err(|error| format!("{}: source must be UTF-8: {error}", path.display()))
}

fn diagnostic(path: &Path, source: &str, start: usize, message: &str) -> String {
    let mut offset = start.min(source.len());
    while !source.is_char_boundary(offset) {
        offset -= 1;
    }
    let prefix = &source[..offset];
    let line = prefix.bytes().filter(|byte| *byte == b'\n').count() + 1;
    let line_start = prefix.rfind('\n').map_or(0, |index| index + 1);
    let column = source[line_start..offset].chars().count() + 1;
    let excerpt = source[line_start..].lines().next().unwrap_or("");
    format!(
        "{}:{line}:{column}: {message}\n{excerpt}\n{}^",
        path.display(),
        " ".repeat(column - 1)
    )
}

fn json_string(value: &str) -> String {
    let mut encoded = String::from("\"");
    for ch in value.chars() {
        match ch {
            '"' => encoded.push_str("\\\""),
            '\\' => encoded.push_str("\\\\"),
            '\n' => encoded.push_str("\\n"),
            '\r' => encoded.push_str("\\r"),
            '\t' => encoded.push_str("\\t"),
            ch if ch < ' ' => encoded.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => encoded.push(ch),
        }
    }
    encoded.push('"');
    encoded
}

fn run_suite(options: &Options) -> Result<(), String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let node = std::env::var_os("RUSTSCRIPT_NODE").unwrap_or_else(|| "node".into());
    let status = Command::new(node)
        .arg(root.join("scripts/rustscript-bench.mjs"))
        .arg("--warmups")
        .arg(options.warmups.to_string())
        .arg("--samples")
        .arg(options.samples.to_string())
        .env(
            "RUSTSCRIPT_BIN",
            std::env::current_exe().map_err(|error| error.to_string())?,
        )
        .status()
        .map_err(|error| format!("could not start benchmark harness: {error}"))?;
    if !status.success() {
        return Err(format!("benchmark suite failed with {status}"));
    }
    Ok(())
}

fn execute(options: Options) -> Result<(), String> {
    let Some(path) = options.file.as_ref() else {
        return run_suite(&options);
    };
    let source = read_source(path, options.max_source_bytes)?;
    let compile_start = Instant::now();
    let program = compile_with_limits(
        &source,
        standard_hosts(),
        CompileLimits {
            max_source_bytes: options.max_source_bytes,
            ..CompileLimits::default()
        },
    )
    .map_err(|error| diagnostic(path, &source, error.span.start, &error.message))?;
    let compile_ns = compile_start.elapsed().as_nanos();
    if options.command == "check" {
        return Ok(());
    }
    let benchmark = options.command == "bench";
    let iterations = if benchmark {
        options.warmups + options.samples
    } else {
        1
    };
    let mut timings = Vec::new();
    let mut instruction_count = 0;
    let mut peak_heap_bytes = 0;
    for iteration in 0..iterations {
        let started = Instant::now();
        let mut host = StandardHost::new();
        host.allow_diagnostics(options.allow_diagnostic);
        let result = run(&program, &mut host, options.limits.clone());
        let elapsed = started.elapsed().as_nanos();
        let output = host.output().join("\n");
        if !benchmark && !output.is_empty() {
            println!("{output}");
        }
        let result =
            result.map_err(|error| diagnostic(path, &source, error.span.start, &error.message))?;
        if benchmark {
            let expected = options.expected.as_deref().unwrap_or_default();
            if output != expected {
                return Err(format!(
                    "{}: incorrect benchmark result: expected {expected:?}, got {output:?}",
                    path.display()
                ));
            }
            if iteration >= options.warmups {
                timings.push(elapsed);
            }
            instruction_count = result.instructions;
            peak_heap_bytes = peak_heap_bytes.max(result.peak_heap_bytes);
        }
    }
    if benchmark {
        let raw = timings
            .iter()
            .map(u128::to_string)
            .collect::<Vec<_>>()
            .join(",");
        println!(
            "{{\"runtime\":\"rustscript\",\"version\":{},\"file\":{},\"output\":{},\"compileNs\":{compile_ns},\"warmups\":{},\"samples\":{},\"executionNs\":[{raw}],\"instructions\":{instruction_count},\"peakHeapBytes\":{peak_heap_bytes}}}",
            json_string(env!("CARGO_PKG_VERSION")),
            json_string(&path.to_string_lossy()),
            json_string(options.expected.as_deref().unwrap_or_default()),
            options.warmups,
            options.samples,
        );
    }
    Ok(())
}

fn main() -> ExitCode {
    let result = parse_options().and_then(|options| match options {
        Some(options) => execute(options),
        None => Ok(()),
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
