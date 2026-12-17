//! Mantlescript: Mantle's Rust-native script operation engine.
//!
//! Page `<script>` JavaScript is **emulated** by lowering recognized JavaScript
//! source patterns into Mantlescript operations, which this crate executes
//! against a lightweight DOM. JavaScript itself is never implemented or
//! executed: unrecognized constructs are reported as unemulated and skipped.

pub mod dom;
pub mod html;
pub mod js;
pub mod runtime;

use dom::{Document, NodeId};
use runtime::{Host, Runtime};

/// Format a number the way browser consoles print integral doubles.
pub fn format_number(n: f64) -> String {
    if n.is_nan() {
        "NaN".into()
    } else if n.is_infinite() {
        if n > 0.0 {
            "Infinity".into()
        } else {
            "-Infinity".into()
        }
    } else if n == n.trunc() && n.abs() < 1e21 {
        format!("{}", n as i128)
    } else {
        format!("{n}")
    }
}

#[derive(Debug, Clone)]
pub struct ScriptReport {
    pub index: usize,
    pub source_kind: String,
    pub operations: String,
    pub unemulated: usize,
    pub operations_count: usize,
}

pub struct PageOutcome {
    pub document: Document,
    pub scripts: Vec<ScriptReport>,
    pub console: Vec<String>,
    pub diagnostics: Vec<String>,
    pub runtime: Runtime,
}

fn count(program: &[js::Stmt]) -> (usize, usize) {
    let mut total = 0;
    let mut unemulated = 0;
    for stmt in program {
        total += 1;
        match stmt {
            js::Stmt::Unemulated { .. } => unemulated += 1,
            js::Stmt::If {
                then_body,
                else_body,
                ..
            } => {
                let (a, b) = count(then_body);
                let (c, d) = count(else_body);
                total += a + c;
                unemulated += b + d;
            }
            js::Stmt::While { body, .. } | js::Stmt::Function { body, .. } => {
                let (a, b) = count(body);
                total += a;
                unemulated += b;
            }
            js::Stmt::For { body, .. } => {
                let (a, b) = count(body);
                total += a;
                unemulated += b;
            }
            _ => {}
        }
    }
    (total, unemulated)
}

/// Inline classic scripts of a document, in tree order.
pub fn inline_scripts(document: &Document) -> Vec<(NodeId, String, Option<String>)> {
    document
        .descendants_where(0, "script")
        .into_iter()
        .map(|node| {
            let kind = document.attribute(node, "type").map(str::to_owned);
            let src = document.attribute(node, "src").map(str::to_owned);
            (
                node,
                src.unwrap_or_else(|| document.text_content(node)),
                kind,
            )
        })
        .collect()
}

/// Parse HTML and emulate its inline scripts through Mantlescript.
/// `external` supplies fetched external script sources keyed by `src`.
pub fn load_page(
    html: &str,
    host: Host,
    external: &dyn Fn(&str) -> Result<String, String>,
) -> PageOutcome {
    let document = html::parse_html(html);
    let scripts = inline_scripts(&document);
    let mut runtime = Runtime::new(document, host);
    let mut reports = Vec::new();
    for (index, (node, text, kind)) in scripts.into_iter().enumerate() {
        let src = runtime.document.attribute(node, "src").map(str::to_owned);
        let source = match &src {
            Some(src) => match external(src) {
                Ok(source) => source,
                Err(error) => {
                    runtime
                        .diagnostics
                        .push(format!("external script {src:?} not loaded: {error}"));
                    continue;
                }
            },
            None => text,
        };
        let classic = kind.as_deref().is_none_or(|k| {
            matches!(
                k.trim().to_ascii_lowercase().as_str(),
                "" | "text/javascript" | "application/javascript" | "module"
            )
        });
        if !classic {
            reports.push(ScriptReport {
                index,
                source_kind: format!("type={}", kind.clone().unwrap_or_default()),
                operations: format!(
                    "UNEMULATED script type {:?} is not emulated\n",
                    kind.clone().unwrap_or_default()
                ),
                unemulated: 1,
                operations_count: 1,
            });
            continue;
        }
        let program = js::lower(&source);
        let (operations_count, unemulated) = count(&program);
        reports.push(ScriptReport {
            index,
            source_kind: src.map_or_else(|| "inline".into(), |s| format!("src={s}")),
            operations: js::format_program(&program),
            unemulated,
            operations_count,
        });
        runtime.run(&program);
    }
    PageOutcome {
        document: runtime.document.clone(),
        scripts: reports,
        console: runtime.console.clone(),
        diagnostics: runtime.diagnostics.clone(),
        runtime,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use runtime::Host;
    use rustscript_core::{Broker, Capability};

    fn no_authority() -> Host {
        Host {
            broker: Broker::new(0),
            page: None,
            diagnostic_grant: None,
            denial: Some("test".into()),
        }
    }

    fn page(html: &str) -> PageOutcome {
        load_page(html, no_authority(), &|_| Err("no external loader".into()))
    }

    #[test]
    fn html_parser_builds_tree_decodes_entities_and_keeps_raw_script_text() {
        let document = html::parse_html(
            "<!DOCTYPE html><html><head><title>A &amp; B</title></head><body><p id=x>1 &lt; 2<ul><li>a<li>b</ul><script>if (a < b) {}</script></body></html>",
        );
        assert_eq!(
            document.text_content(document.descendants_where(0, "title")[0]),
            "A & B"
        );
        assert_eq!(document.descendants_where(0, "li").len(), 2);
        let script = document.descendants_where(0, "script")[0];
        assert_eq!(document.text_content(script), "if (a < b) {}");
        assert_eq!(
            document
                .get_element_by_id("x")
                .map(|p| document.text_content(p)),
            Some("1 < 2".into())
        );
    }

    #[test]
    fn selectors_support_compounds_and_reject_combinators() {
        let document = html::parse_html("<div class='a b' id=d data-k=v></div><p class=a></p>");
        assert_eq!(
            document
                .query_selector_all("div.a#d[data-k=v]")
                .unwrap()
                .len(),
            1
        );
        assert_eq!(document.query_selector_all(".a").unwrap().len(), 2);
        assert_eq!(document.query_selector_all("p, div").unwrap().len(), 2);
        assert!(document.query_selector("div p").is_err());
    }

    #[test]
    fn dom_scripts_are_emulated_through_mantlescript_operations() {
        let outcome = page(
            r##"<body><p id="s">old</p><ul id="l"></ul><script>
            document.getElementById("s").textContent = "new";
            for (let i = 0; i < 3; i++) {
              const li = document.createElement("li");
              li.textContent = "n" + i;
              document.querySelector("#l").appendChild(li);
            }
            let x = 2;
            x += 3;
            if (x === 5) { console.log("five", x); } else { console.log("no"); }
            function twice(v) { return v * 2; }
            console.log(twice(x));
            </script></body>"##,
        );
        let document = &outcome.document;
        assert_eq!(
            document.text_content(document.get_element_by_id("s").unwrap()),
            "new"
        );
        assert_eq!(document.descendants_where(0, "li").len(), 3);
        assert_eq!(outcome.console, vec!["five 5", "10"]);
        assert_eq!(outcome.scripts[0].unemulated, 0);
        assert!(
            outcome.scripts[0].operations.contains("bind s")
                || outcome.scripts[0].operations.contains("set-property")
        );
    }

    #[test]
    fn unemulated_javascript_is_reported_and_skipped_not_executed() {
        let outcome = page(
            r##"<p id="a">x</p><script>
            const re = /a+/g;
            const o = { k: 1 };
            document.getElementById("a").textContent = "changed";
            fetch("/x").then(r => r.json());
            class C {}
            </script>"##,
        );
        let document = &outcome.document;
        assert_eq!(
            document.text_content(document.get_element_by_id("a").unwrap()),
            "changed"
        );
        assert!(
            outcome.scripts[0].unemulated >= 3,
            "{}",
            outcome.scripts[0].operations
        );
        assert!(outcome.scripts[0].operations.contains("UNEMULATED"));
        assert!(
            outcome
                .diagnostics
                .iter()
                .any(|d| d.contains("skipped unemulated"))
        );
    }

    #[test]
    fn event_listeners_run_only_when_dispatched() {
        let mut outcome = page(
            r##"<button id="b">go</button><p id="o">before</p><script>
            document.getElementById("b").addEventListener("click", function () {
              document.getElementById("o").textContent = "after";
            });
            </script>"##,
        );
        let target = outcome.runtime.document.get_element_by_id("o").unwrap();
        assert_eq!(outcome.runtime.document.text_content(target), "before");
        let button = outcome.runtime.document.get_element_by_id("b").unwrap();
        assert_eq!(outcome.runtime.dispatch(button, "click"), 1);
        assert_eq!(outcome.runtime.document.text_content(target), "after");
    }

    #[test]
    fn rustscript_calls_use_native_authority_and_are_denied_without_grant() {
        let source = "<script>console.log(navigator.rustscript.abiVersion(), navigator.rustscript.probeAdd(20, 22));</script>";
        let denied = page(source);
        assert_eq!(denied.console, vec!["undefined undefined"]);
        assert!(
            denied
                .diagnostics
                .iter()
                .any(|d| d.contains("denied by native authority"))
        );

        let mut broker = Broker::new(Capability::Diagnostic as u32);
        let token = broker
            .navigate(1, 1, "https://example.org/", true, false)
            .unwrap();
        let activation = broker.activate(token).unwrap();
        let grant = broker
            .approve(token, Capability::Diagnostic, activation)
            .unwrap();
        let allowed = load_page(
            source,
            Host {
                broker,
                page: Some(token),
                diagnostic_grant: Some(grant),
                denial: None,
            },
            &|_| Err("none".into()),
        );
        assert_eq!(allowed.console, vec!["1 42"]);

        // HTTP origins are rejected by rustscript-core itself.
        let mut broker = Broker::new(1);
        assert!(
            broker
                .navigate(1, 1, "http://example.org/", true, false)
                .is_err()
        );
    }

    #[test]
    fn runaway_loops_are_bounded() {
        let outcome = page("<script>while (true) {} console.log(\"never\");</script>");
        assert!(outcome.console.is_empty());
        assert!(
            outcome
                .diagnostics
                .iter()
                .any(|d| d.contains("budget exhausted"))
        );
    }
}
