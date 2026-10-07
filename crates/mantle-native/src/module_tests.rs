use super::*;
use std::ffi::CString;

fn frame(browser: &mut Browser) -> Json {
    browser
        .frame(800.0, 600.0, &mut |text, size, _, width| {
            (
                (text.chars().count() as f32 * size * 0.5).min(width),
                size * 1.2,
            )
        })
        .unwrap()
}
fn settle(browser: &mut Browser) -> Json {
    let mut scene = Json::Null;
    for _ in 0..1000 {
        let mut current = frame(browser);
        assert_ne!(
            current["runtime_state"], "error",
            "{}",
            current["diagnostics"]
        );
        if !current["scene"].is_null() {
            scene = current["scene"].clone();
        }
        if current["runtime_state"] != "runnable" {
            current["scene"] = scene;
            return current;
        }
    }
    panic!("Module did not settle within bounded pump count")
}
fn failed(browser: &mut Browser) -> Json {
    for _ in 0..1000 {
        let current = frame(browser);
        if current["runtime_state"] == "error" {
            assert!(browser.javascript.is_none());
            assert!(current["next_wake_ms"].is_null());
            return current;
        }
    }
    panic!("Expected an explicit module error")
}
fn text(browser: &Browser, id: &str) -> String {
    let document = browser.document.as_ref().unwrap().borrow();
    document.web_text(document.find(id).unwrap()).unwrap()
}
fn module_resource(opened: &Json) -> u64 {
    opened["resources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|resource| resource["kind"] == "javascript-module")
        .unwrap()["node"]
        .as_u64()
        .unwrap()
}
fn provide(browser: &mut Browser, node: u64, source: &str) {
    browser
        .javascript
        .as_mut()
        .unwrap()
        .provide(node, Ok(source.into()))
        .unwrap();
}

#[test]
fn module_defers_until_after_classic_scripts_and_before_dom_content_loaded() {
    let mut browser = Browser::new();
    let opened = browser
        .open(
            "https://example.test/index.html",
            r#"<!doctype html><head>
        <script type="module" src="/entry.js"></script>
        <script>
            window.order = 'classic';
            document.addEventListener('DOMContentLoaded', function () {
                window.order += ':ready';
                document.getElementById('result').textContent = window.order;
            });
        </script></head><body><p id="result">Initial</p></body>"#,
        )
        .unwrap();
    provide(
        &mut browser,
        module_resource(&opened),
        "if (!document.getElementById('result')) throw new Error('body unavailable'); window.order += ':module:' + document.readyState;",
    );
    let result = settle(&mut browser);
    assert_eq!(text(&browser, "result"), "classic:module:interactive:ready");
    assert_eq!(result["runtime_state"], "waiting");
    assert!(result["scene"]["script_blocker"].is_null());
}

#[test]
fn pending_module_does_not_block_classic_execution_or_reveal_dom_content_loaded_early() {
    let mut browser = Browser::new();
    let opened = browser
        .open(
            "https://example.test/index.html",
            r#"<!doctype html><p id="result">Initial</p>
        <script type="module" src="/entry.js"></script><script>
            document.getElementById('result').textContent = 'classic';
            document.addEventListener('DOMContentLoaded', function () {
                document.getElementById('result').textContent += ':ready';
            });
        </script>"#,
        )
        .unwrap();
    settle(&mut browser);
    assert_eq!(text(&browser, "result"), "classic");
    provide(
        &mut browser,
        module_resource(&opened),
        "document.getElementById('result').textContent += ':module';",
    );
    settle(&mut browser);
    assert_eq!(text(&browser, "result"), "classic:module:ready");
}

#[test]
fn modules_have_strict_this_and_private_top_level_var_function_bindings() {
    let mut browser = Browser::new();
    browser
        .open(
            "https://example.test/index.html",
            r#"<!doctype html><p id="result"></p>
        <script type="module">
            var privateNumber = 17;
            function privateFunction() { return this === undefined; }
            document.getElementById('result').textContent =
                String(this === undefined) + ':' + String(privateFunction()) + ':' +
                typeof window.privateNumber + ':' + typeof window.privateFunction;
        </script>"#,
        )
        .unwrap();
    settle(&mut browser);
    assert_eq!(text(&browser, "result"), "true:true:undefined:undefined");
}

#[test]
fn independent_inline_modules_keep_lexical_scopes_and_earlier_closures() {
    let mut browser = Browser::new();
    browser.open("https://example.test/index.html", r#"<!doctype html><p id="result"></p>
        <script type="module">let local = 'first'; window.readFirst = () => local;</script>
        <script type="module">let local = 'second'; document.getElementById('result').textContent = window.readFirst() + ':' + local;</script>
        "#).unwrap();
    settle(&mut browser);
    assert_eq!(text(&browser, "result"), "first:second");
}

#[test]
fn duplicate_external_module_is_requested_and_evaluated_once() {
    let mut browser = Browser::new();
    let opened = browser.open("https://example.test/index.html", r#"<!doctype html><p id="result">0</p>
        <script type="module" src="./same.js"></script><script type="module" src="/same.js"></script>"#).unwrap();
    assert_eq!(opened["resources"].as_array().unwrap().len(), 1);
    provide(
        &mut browser,
        module_resource(&opened),
        "window.runs = (window.runs || 0) + 1; document.getElementById('result').textContent = String(window.runs);",
    );
    let current = settle(&mut browser);
    assert_eq!(text(&browser, "result"), "1");
    assert!(current["resources"].as_array().unwrap().is_empty());
}

#[test]
fn module_callback_retains_private_lexical_state_after_later_module_evaluation() {
    let mut browser = Browser::new();
    browser.open("https://example.test/index.html", r#"<!doctype html><button id="button">Run</button><p id="result"></p>
        <script type="module">
            let count = 40;
            const write = () => { count++; document.getElementById('result').textContent = String(count) + ':' + String(this === undefined); };
            document.getElementById('button').onclick = write;
        </script>
        <script type="module">let count = 100;</script>"#).unwrap();
    settle(&mut browser);
    let button = browser
        .document
        .as_ref()
        .unwrap()
        .borrow()
        .find("button")
        .unwrap();
    for expected in ["41:true", "42:true"] {
        browser.event(button, "click", "", "").unwrap();
        let current = settle(&mut browser);
        assert_eq!(text(&browser, "result"), expected);
        assert!(
            current["scene"]["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["text"] == expected)
        );
    }
}

#[test]
fn module_bad_source_urls_and_unsupported_imports_fail_explicitly() {
    for source in ["", "javascript:alert(1)", "http://example.test/plain.js"] {
        let mut browser = Browser::new();
        browser.open("https://example.test/index.html", &format!(
            "<!doctype html><script type=module src='{source}'></script><p id=result>Static fallback</p>"
        )).unwrap();
        let current = failed(&mut browser);
        assert!(
            current["diagnostics"].to_string().contains("src URL"),
            "{current}"
        );
        assert_eq!(text(&browser, "result"), "Static fallback");
    }
    let mut browser = Browser::new();
    let opened = browser.open("https://example.test/index.html",
        "<!doctype html><script type=module src='/entry.js'></script><p id=result>Static fallback</p>").unwrap();
    provide(
        &mut browser,
        module_resource(&opened),
        "import './dependency.js'; document.getElementById('result').textContent = 'must not run';",
    );
    let current = failed(&mut browser);
    let diagnostic = current["diagnostics"].to_string().to_lowercase();
    assert!(
        diagnostic.contains("import")
            && (diagnostic.contains("unsupported")
                || diagnostic.contains("not implemented")
                || diagnostic.contains("not supported")),
        "{current}"
    );
    assert_eq!(text(&browser, "result"), "Static fallback");
    assert!(current["resources"].as_array().unwrap().is_empty());
}

#[test]
fn nomodule_fallback_is_not_fetched_or_executed() {
    let mut browser = Browser::new();
    let opened = browser.open("https://example.test/index.html", r#"<!doctype html><p id="result">Initial</p>
        <script nomodule src="/fallback.js"></script><script nomodule>throw new Error('fallback executed');</script>
        <script type="module">document.getElementById('result').textContent = 'Module';</script>"#).unwrap();
    assert!(opened["resources"].as_array().unwrap().is_empty());
    settle(&mut browser);
    assert_eq!(text(&browser, "result"), "Module");
}

#[test]
fn navigation_rejects_old_module_response_without_mutating_the_new_document() {
    let mut browser = Browser::new();
    let opened = browser
        .open(
            "https://example.test/old",
            "<!doctype html><script type=module src='/old.js'></script><p id=result>Old</p>",
        )
        .unwrap();
    let old_generation = browser.generation;
    let old_node = module_resource(&opened);
    settle(&mut browser);
    browser
        .open(
            "https://example.test/new",
            "<!doctype html><p id=result>New</p>",
        )
        .unwrap();
    let source = CString::new("document.getElementById('result').textContent = 'stale';").unwrap();
    let accepted = unsafe {
        mantle_script_response(
            (&mut browser as *mut Browser).cast(),
            old_generation,
            old_node,
            source.as_ptr(),
            std::ptr::null(),
        )
    };
    assert_eq!(accepted, 0);
    let current = settle(&mut browser);
    assert_eq!(text(&browser, "result"), "New");
    assert!(browser.javascript.is_none());
    assert!(current["next_wake_ms"].is_null());
    assert!(current["resources"].as_array().unwrap().is_empty());
}

#[test]
fn navigation_cancels_module_timers_and_retained_callbacks() {
    let mut browser = Browser::new();
    browser.open("https://example.test/old", r#"<!doctype html><button id="button">Old</button><p id="result">Old</p>
        <script type="module">
            let privateValue = 'old callback';
            document.getElementById('button').onclick = () => { document.getElementById('result').textContent = privateValue; };
            setTimeout(() => { document.getElementById('result').textContent = privateValue; }, 60000);
        </script>"#).unwrap();
    let current = settle(&mut browser);
    assert!(current["next_wake_ms"].as_f64().is_some());
    let button = browser
        .document
        .as_ref()
        .unwrap()
        .borrow()
        .find("button")
        .unwrap();
    browser
        .open(
            "https://example.test/new",
            "<!doctype html><p id=result>New</p>",
        )
        .unwrap();
    assert!(browser.event(button, "click", "", "").is_err());
    let current = settle(&mut browser);
    assert_eq!(text(&browser, "result"), "New");
    assert!(browser.javascript.is_none());
    assert!(current["next_wake_ms"].is_null());
}

#[test]
fn external_module_load_listeners_run_before_next_module_and_dom_content_loaded() {
    let mut browser = Browser::new();
    let opened = browser.open("https://example.test/index.html", r#"<!doctype html><p id="result">Initial</p>
        <script id="first" type="module" src="/first.js"></script>
        <script id="inline" type="module">window.order += ':inline';</script>
        <script id="second" type="module" src="/second.js"></script>
        <script>
            window.order = '';
            document.getElementById('first').onload = function () { window.order += ':first-load'; };
            document.getElementById('inline').onload = function () { window.order += ':unexpected-inline-load'; };
            document.getElementById('second').onload = function () { window.order += ':second-load'; };
            document.addEventListener('DOMContentLoaded', function () {
                document.getElementById('result').textContent = window.order + ':ready';
            });
        </script>"#).unwrap();
    let resources = opened["resources"].as_array().unwrap();
    assert_eq!(resources.len(), 2);
    for resource in resources {
        let source = if resource["url"].as_str().unwrap().ends_with("/first.js") {
            "window.order += 'first';"
        } else {
            "window.order += ':second';"
        };
        provide(&mut browser, resource["node"].as_u64().unwrap(), source);
    }
    settle(&mut browser);
    assert_eq!(
        text(&browser, "result"),
        "first:first-load:inline:second:second-load:ready"
    );
}

#[test]
fn unchanged_generated_content_fixture_builds_and_updates_the_real_document() {
    let mut browser = Browser::new();
    let opened = browser
        .open(
            "mantle://fixture/generated-content/index.html",
            include_str!("../../../fixtures/browser/generated-content/index.html"),
        )
        .unwrap();
    assert_eq!(opened["resources"].as_array().unwrap().len(), 1);
    provide(
        &mut browser,
        module_resource(&opened),
        include_str!("../../../fixtures/browser/generated-content/page.js"),
    );
    let initial = settle(&mut browser);
    assert!(
        initial["scene"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["text"] == "Built by JavaScript.")
    );
    assert_eq!(text(&browser, "generated-status"), "Cards: 3");
    let document = browser.document.as_ref().unwrap().clone();
    let list = document.borrow().find("generated-list").unwrap();
    let cards = document.borrow().web_node(list).unwrap().children;
    assert_eq!(cards.len(), 3);
    for (index, node) in cards.iter().enumerate() {
        assert_eq!(
            document.borrow().web_text(*node).unwrap(),
            format!("Generated card {}", index + 1)
        );
    }
    for name in ["main", "count", "appendCard"] {
        assert_eq!(
            browser
                .javascript
                .as_ref()
                .unwrap()
                .runtime
                .inspect_global_property(name),
            rustscript_vm::js::JsValue::Undefined
        );
    }
    let button = initial["scene"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["kind"] == "button" && item["text"] == "Add a card")
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    browser.event(button, "click", "", "").unwrap();
    let updated = settle(&mut browser);
    assert_eq!(text(&browser, "generated-status"), "Cards: 4");
    let cards = document.borrow().web_node(list).unwrap().children;
    assert_eq!(cards.len(), 4);
    assert_eq!(
        document.borrow().web_text(cards[3]).unwrap(),
        "Generated card 4"
    );
    assert!(
        updated["scene"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["text"] == "Generated card 4")
    );
}

#[test]
fn component_classes_build_dom_and_edit_a_live_document_stylesheet() {
    let mut browser = Browser::new();
    let opened = browser
        .open(
            "mantle://fixture/components/index.html",
            include_str!("../../../fixtures/browser/components/index.html"),
        )
        .unwrap();
    provide(
        &mut browser,
        module_resource(&opened),
        include_str!("../../../fixtures/browser/components/page.js"),
    );
    let initial = settle(&mut browser);
    let items = initial["scene"]["items"].as_array().unwrap();
    assert!(
        items
            .iter()
            .any(|item| item["text"] == "JavaScript components.")
    );
    assert_eq!(text(&browser, "component-status"), "Cards: 3");
    let first = items
        .iter()
        .find(|item| item["text"] == "01 / First card")
        .unwrap();
    assert!((first["color"][1].as_f64().unwrap() - 105.0 / 255.0).abs() < 0.0001);
    let button = items
        .iter()
        .find(|item| item["kind"] == "button" && item["text"] == "Add and restyle")
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    browser.event(button, "click", "", "").unwrap();
    let updated = settle(&mut browser);
    let items = updated["scene"]["items"].as_array().unwrap();
    assert_eq!(text(&browser, "component-status"), "Cards: 4");
    for label in ["01 / First card", "04 / Added card"] {
        let item = items.iter().find(|item| item["text"] == label).unwrap();
        assert!((item["color"][2].as_f64().unwrap() - 159.0 / 255.0).abs() < 0.0001);
    }
    assert!(
        updated["diagnostics"].as_array().unwrap().is_empty(),
        "{}",
        updated["diagnostics"]
    );
}

#[test]
fn inline_layout_fixture_keeps_wrapped_controls_live() {
    let mut browser = Browser::new();
    browser
        .open(
            "mantle://fixture/inline-layout/index.html",
            include_str!("../../../fixtures/browser/inline-layout/index.html"),
        )
        .unwrap();
    let result = settle(&mut browser);
    let items = result["scene"]["items"].as_array().unwrap();
    let find = |text: &str| items.iter().find(|i| i["text"] == text).unwrap();
    let (a, b, c) = (find("Alpha"), find("Beta"), find("Gamma"));
    assert_eq!(a["y"], b["y"]);
    assert!(b["x"].as_f64().unwrap() > a["x"].as_f64().unwrap());
    assert!(c["y"].as_f64().unwrap() > a["y"].as_f64().unwrap());
    let (a, b, after) = (
        find("First link"),
        find("Second link"),
        find("After floats"),
    );
    assert_eq!(a["y"], b["y"]);
    assert!(b["x"].as_f64().unwrap() > a["x"].as_f64().unwrap());
    assert!(
        after["y"].as_f64().unwrap() >= a["y"].as_f64().unwrap() + a["height"].as_f64().unwrap()
    );
    let button = find("Activate inline button")["id"].as_u64().unwrap();
    browser.event(button, "click", "", "").unwrap();
    settle(&mut browser);
    assert_eq!(text(&browser, "inline-status"), "Activated");
}
