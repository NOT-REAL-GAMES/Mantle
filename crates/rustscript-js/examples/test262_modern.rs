//! One bounded modern case variant per process. Parent owns the wall deadline.
//! --admit-stream validates newline-delimited requests without guest execution.
use rustscript_js::test262_modern::{MAX_INPUT_BYTES, ModernTest262Runner};
use serde_json::json;
use std::io::{BufRead, Read};
fn main() {
    if std::env::args().any(|arg| arg == "--admit-stream") {
        let mut reader = std::io::stdin().lock();
        loop {
            let mut input = vec![];
            match reader
                .by_ref()
                .take((MAX_INPUT_BYTES + 1) as u64)
                .read_until(b'\n', &mut input)
            {
                Ok(0) => break,
                Ok(_) => {
                    let report = match ModernTest262Runner::start(&input) {
                        Ok(_) => json!({"status":"admitted","protocolVersion":2}),
                        Err(report) => report,
                    };
                    println!("{report}");
                    if input.len() > MAX_INPUT_BYTES {
                        break;
                    }
                }
                Err(error) => {
                    println!(
                        "{}",
                        json!({"status":"error","phase":"input","category":"protocol","message":error.to_string()})
                    );
                    break;
                }
            }
        }
        return;
    }
    let mut input = vec![];
    if let Err(error) = std::io::stdin()
        .take((MAX_INPUT_BYTES + 1) as u64)
        .read_to_end(&mut input)
    {
        println!(
            "{}",
            json!({"status":"error","phase":"input","category":"protocol","protocolVersion":2,"message":format!("could not read request: {error}")})
        );
        return;
    }
    let mut runner = match ModernTest262Runner::start(&input) {
        Ok(runner) => runner,
        Err(report) => {
            println!("{report}");
            return;
        }
    };
    loop {
        if let Some(report) = runner.step() {
            println!("{report}");
            break;
        }
    }
}
