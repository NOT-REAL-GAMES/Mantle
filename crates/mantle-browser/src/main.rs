//! `mantle`: extremely lightweight Linux browser.
//!
//! Loads local files, `file://` and `http://` pages, parses HTML into a small
//! DOM, and emulates every page `<script>` through Mantlescript. No JavaScript
//! engine is linked or implemented.

mod fetch;
mod render;

use std::io::{self, BufRead, Write};

use mantlescript::runtime::Host;
use rustscript_core::{Broker, Capability};
use url::Url;

use fetch::{load, resolve_input};

const USAGE: &str = "Usage: mantle [options] [URL-or-file]\n\n\
Options:\n\
  --dump-dom          print the DOM after Mantlescript emulation\n\
  --dump-emulation    print Mantlescript operations lowered from page scripts,\n\
                      console output and unemulated-construct diagnostics\n\
  --click SELECTOR    dispatch an emulated 'click' event on matching elements\n\
  --approve-diagnostic  native approval of the Rustscript Diagnostic capability\n\
                      (only effective for HTTPS origins, which rustscript-core requires)\n\
  --width N           text layout width (default 80)\n\
  --interactive       keep a prompt for loading more pages\n\
  -h, --help          show this help\n\
\n\
Without a URL, mantle starts in interactive mode. JavaScript is never executed;\n\
page scripts are emulated by Mantlescript.";

#[derive(Default, Clone)]
struct Options {
    dump_dom: bool,
    dump_emulation: bool,
    approve_diagnostic: bool,
    interactive: bool,
    clicks: Vec<String>,
    width: usize,
    target: Option<String>,
}

fn parse_args(args: impl Iterator<Item = String>) -> Result<Option<Options>, String> {
    let mut options = Options {
        width: 80,
        ..Options::default()
    };
    let mut args = args.peekable();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(None),
            "--dump-dom" => options.dump_dom = true,
            "--dump-emulation" => options.dump_emulation = true,
            "--approve-diagnostic" => options.approve_diagnostic = true,
            "--interactive" | "-i" => options.interactive = true,
            "--click" => options
                .clicks
                .push(args.next().ok_or("--click needs a selector")?),
            "--width" => {
                options.width = args
                    .next()
                    .and_then(|w| w.parse().ok())
                    .filter(|w| *w >= 20)
                    .ok_or("--width needs an integer >= 20")?;
            }
            other if other.starts_with('-') => return Err(format!("unknown option {other}")),
            other => {
                if options.target.replace(other.to_owned()).is_some() {
                    return Err("only one URL or file can be loaded per command".into());
                }
            }
        }
    }
    Ok(Some(options))
}

struct Page {
    url: Url,
    outcome: mantlescript::PageOutcome,
    load_notes: Vec<String>,
}

/// Build native authority for this document from the browser-known URL.
fn authority(url: &Url, approve_diagnostic: bool) -> (Host, String) {
    let mut broker = Broker::new(Capability::Diagnostic as u32);
    match broker.navigate(1, 1, url.as_str(), true, false) {
        Ok(page) => {
            let grant = if approve_diagnostic {
                broker
                    .activate(page)
                    .and_then(|activation| broker.approve(page, Capability::Diagnostic, activation))
                    .ok()
            } else {
                None
            };
            let status = format!(
                "rustscript-core authority: origin {} accepted; diagnostic grant {}",
                broker.origin(page).unwrap_or("?"),
                if grant.is_some() {
                    "approved by native flag"
                } else {
                    "not approved"
                }
            );
            (
                Host {
                    broker,
                    page: Some(page),
                    diagnostic_grant: grant,
                    denial: if grant.is_none() {
                        Some("native approval not given".into())
                    } else {
                        None
                    },
                },
                status,
            )
        }
        Err(error) => {
            let reason = format!("{error:?} for {}", url.as_str());
            (
                Host {
                    broker,
                    page: None,
                    diagnostic_grant: None,
                    denial: Some(reason.clone()),
                },
                format!("rustscript-core authority: denied ({reason})"),
            )
        }
    }
}

fn open(input: &str, base: Option<&Url>, options: &Options) -> Result<Page, String> {
    let url = resolve_input(input, base)?;
    let resource = load(&url)?;
    let (host, status) = authority(&resource.url, options.approve_diagnostic);
    let load_notes = vec![status];
    let base_url = resource.url.clone();
    let outcome = mantlescript::load_page(&resource.body, host, &|src| {
        let target = base_url.join(src).map_err(|e| e.to_string())?;
        load(&target).map(|r| r.body)
    });
    let mut page = Page {
        url: resource.url,
        outcome,
        load_notes,
    };
    for selector in &options.clicks {
        let targets = page
            .outcome
            .runtime
            .document
            .query_selector_all(selector)
            .map_err(|e| format!("--click {selector}: {e}"))?;
        let mut dispatched = 0;
        for target in targets {
            dispatched += page.outcome.runtime.dispatch(target, "click");
        }
        page.load_notes.push(format!(
            "click {selector}: dispatched to {dispatched} listener(s)"
        ));
    }
    if !options.clicks.is_empty() {
        page.outcome.document = page.outcome.runtime.document.clone();
        page.outcome.console = page.outcome.runtime.console.clone();
        page.outcome.diagnostics = page.outcome.runtime.diagnostics.clone();
    }
    Ok(page)
}

fn print_page(page: &Page, options: &Options) {
    let stdout = io::stdout();
    let mut out = stdout.lock();
    if options.dump_dom {
        let _ = writeln!(out, "{}", page.outcome.document.serialize());
    }
    if options.dump_emulation {
        let _ = writeln!(out, "Mantlescript emulation report for {}", page.url);
        let _ = writeln!(
            out,
            "JavaScript engine: none (page scripts are emulated by Mantlescript)"
        );
        for note in &page.load_notes {
            let _ = writeln!(out, "{note}");
        }
        if page.outcome.scripts.is_empty() {
            let _ = writeln!(out, "scripts: none");
        }
        for script in &page.outcome.scripts {
            let _ = writeln!(
                out,
                "--- script #{} ({}) : {} operation(s), {} unemulated",
                script.index + 1,
                script.source_kind,
                script.operations_count,
                script.unemulated
            );
            let _ = write!(out, "{}", script.operations);
        }
        let _ = writeln!(out, "--- console");
        for line in &page.outcome.console {
            let _ = writeln!(out, "{line}");
        }
        let _ = writeln!(out, "--- diagnostics");
        for line in &page.outcome.diagnostics {
            let _ = writeln!(out, "{line}");
        }
        let unemulated: usize = page.outcome.scripts.iter().map(|s| s.unemulated).sum();
        let _ = writeln!(
            out,
            "summary: {} script(s), {unemulated} unemulated construct(s)",
            page.outcome.scripts.len()
        );
    }
    if !options.dump_dom && !options.dump_emulation {
        let _ = write!(
            out,
            "{}",
            render::render_text(&page.outcome.document, options.width)
        );
        if !page.outcome.console.is_empty() {
            let _ = writeln!(out, "\n--- console ---");
            for line in &page.outcome.console {
                let _ = writeln!(out, "{line}");
            }
        }
        let unemulated: usize = page.outcome.scripts.iter().map(|s| s.unemulated).sum();
        if unemulated > 0 {
            let _ = writeln!(
                out,
                "\n[{unemulated} JavaScript construct(s) not emulated; see --dump-emulation]"
            );
        }
    }
}

fn links(page: &Page) -> Vec<String> {
    let document = &page.outcome.document;
    document
        .descendants_where(0, "a")
        .into_iter()
        .filter_map(|node| document.attribute(node, "href").map(str::to_owned))
        .collect()
}

fn interactive(mut current: Option<Page>, options: &Options) -> i32 {
    let stdin = io::stdin();
    if let Some(page) = &current {
        print_page(page, options);
    }
    loop {
        let location = current
            .as_ref()
            .map_or_else(|| "(no page)".to_owned(), |p| p.url.to_string());
        print!("mantle [{location}]> ");
        let _ = io::stdout().flush();
        let mut line = String::new();
        match stdin.lock().read_line(&mut line) {
            Ok(0) => return 0,
            Ok(_) => {}
            Err(e) => {
                eprintln!("input error: {e}");
                return 1;
            }
        }
        let line = line.trim();
        let (command, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let rest = rest.trim();
        match command {
            "" => {}
            "quit" | "exit" | "q" => return 0,
            "help" => println!(
                "open URL|FILE   load a page\ngo N            follow link N from `links`\nlinks           list links\ndom             dump DOM\nemulation       dump Mantlescript emulation report\nrender          render text layout\nclick SELECTOR  dispatch click listeners\nquit            exit"
            ),
            "open" | "o" | "go-url" => {
                match open(rest, current.as_ref().map(|p| &p.url), options) {
                    Ok(page) => {
                        print_page(&page, options);
                        current = Some(page);
                    }
                    Err(e) => eprintln!("error: {e}"),
                }
            }
            "links" => {
                if let Some(page) = &current {
                    for (index, href) in links(page).iter().enumerate() {
                        println!("[{}] {href}", index + 1);
                    }
                }
            }
            "go" => {
                let href = current.as_ref().and_then(|page| {
                    rest.parse::<usize>()
                        .ok()
                        .and_then(|n| links(page).get(n.wrapping_sub(1)).cloned())
                });
                match href {
                    Some(href) => match open(&href, current.as_ref().map(|p| &p.url), options) {
                        Ok(page) => {
                            print_page(&page, options);
                            current = Some(page);
                        }
                        Err(e) => eprintln!("error: {e}"),
                    },
                    None => eprintln!("go needs a link number from `links`"),
                }
            }
            "dom" | "emulation" | "render" => {
                if let Some(page) = &current {
                    let mut view = options.clone();
                    view.dump_dom = command == "dom";
                    view.dump_emulation = command == "emulation";
                    print_page(page, &view);
                }
            }
            "click" => {
                if let Some(page) = current.as_mut() {
                    match page.outcome.runtime.document.query_selector_all(rest) {
                        Ok(targets) => {
                            let mut dispatched = 0;
                            for target in targets {
                                dispatched += page.outcome.runtime.dispatch(target, "click");
                            }
                            page.outcome.document = page.outcome.runtime.document.clone();
                            page.outcome.console = page.outcome.runtime.console.clone();
                            println!("dispatched click to {dispatched} listener(s)");
                            print_page(
                                page,
                                &Options {
                                    dump_dom: false,
                                    dump_emulation: false,
                                    ..options.clone()
                                },
                            );
                        }
                        Err(e) => eprintln!("error: {e}"),
                    }
                }
            }
            other => {
                // Bare input is treated as a URL or path.
                let input = if rest.is_empty() {
                    other.to_owned()
                } else {
                    format!("{other} {rest}")
                };
                match open(&input, current.as_ref().map(|p| &p.url), options) {
                    Ok(page) => {
                        print_page(&page, options);
                        current = Some(page);
                    }
                    Err(e) => eprintln!("error: {e} (type `help`)"),
                }
            }
        }
    }
}

fn main() {
    let options = match parse_args(std::env::args().skip(1)) {
        Ok(Some(options)) => options,
        Ok(None) => {
            println!("{USAGE}");
            return;
        }
        Err(e) => {
            eprintln!("error: {e}\n{USAGE}");
            std::process::exit(2);
        }
    };
    let page = match &options.target {
        Some(target) => match open(target, None, &options) {
            Ok(page) => Some(page),
            Err(e) => {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        },
        None => None,
    };
    if options.interactive || page.is_none() {
        if page.is_none() && options.target.is_none() {
            println!("Mantle lightweight browser. Type `help` for commands, `quit` to exit.");
        }
        std::process::exit(interactive(page, &options));
    }
    if let Some(page) = &page {
        print_page(page, &options);
    }
}
