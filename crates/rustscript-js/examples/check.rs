//! Compile explicitly trusted, local corpus files without executing them.
use rustscript_js::{SourceTrust, compile};
fn main() {
    let mut failed = false;
    for path in std::env::args().skip(1) {
        let result = std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|s| {
                compile(&path, &s, SourceTrust::TrustedFixture).map_err(|e| e.to_string())
            });
        match result {
            Ok(p) => println!(
                "{}: {} functions / {} instructions",
                path,
                p.functions.len(),
                p.functions.iter().map(|f| f.code.len()).sum::<usize>()
            ),
            Err(e) => {
                eprintln!("{e}");
                failed = true;
            }
        }
    }
    if failed {
        std::process::exit(1);
    }
}
