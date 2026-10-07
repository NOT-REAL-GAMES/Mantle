//! One case/variant per process. The parent process owns the wall deadline.
//! Evidence and execution are shared with Mantle's live native fixture.
use rustscript_js::test262::{MAX_INPUT_BYTES, Test262Runner};
use serde_json::json;
use std::io::Read;

fn main() {
    let mut input = Vec::new();
    if let Err(error) = std::io::stdin()
        .take((MAX_INPUT_BYTES + 1) as u64)
        .read_to_end(&mut input)
    {
        println!(
            "{}",
            json!({"status":"error","phase":"input","category":"protocol",
            "message":format!("could not read request: {error}")})
        );
        return;
    }
    let mut runner = match Test262Runner::start(&input) {
        Ok(runner) => runner,
        Err(result) => {
            println!("{result}");
            return;
        }
    };
    loop {
        if let Some(result) = runner.step() {
            println!("{result}");
            break;
        }
    }
}
