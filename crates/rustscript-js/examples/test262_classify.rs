//! Bounded bulk adapter used to compare the native verdict with the JS authority.
use rustscript_js::test262::classify_result;
use serde_json::Value;
use std::io::Read;

const MAX_BYTES: usize = 1024 * 1024;
const MAX_RECORDS: usize = 4096;

fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        std::process::exit(2);
    }
}
fn run() -> Result<(), String> {
    let mut input = Vec::new();
    std::io::stdin()
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut input)
        .map_err(|e| e.to_string())?;
    if input.len() > MAX_BYTES {
        return Err("classification input byte limit exceeded".into());
    }
    let input: Value =
        serde_json::from_slice(&input).map_err(|e| format!("invalid classification JSON: {e}"))?;
    let cases = input
        .as_array()
        .ok_or("classification input must be an array")?;
    if cases.len() > MAX_RECORDS {
        return Err("classification record limit exceeded".into());
    }
    let results: Vec<_> = cases
        .iter()
        .map(|case| classify_result(&case["record"], &case["result"]))
        .collect();
    println!(
        "{}",
        serde_json::to_string(&results).map_err(|e| e.to_string())?
    );
    Ok(())
}
