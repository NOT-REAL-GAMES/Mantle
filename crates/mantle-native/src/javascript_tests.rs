use super::*;

fn pump(browser: &mut Browser) -> Json {
    let mut latest = json!(null);
    for _ in 0..1000 {
        let response = browser
            .frame(800.0, 600.0, &mut |text, size, _, width| {
                (
                    (text.chars().count() as f32 * size * 0.5).min(width),
                    size * 1.2,
                )
            })
            .unwrap();
        assert_ne!(
            response["runtime_state"], "error",
            "{}",
            response["diagnostics"]
        );
        if !response["scene"].is_null() {
            latest = response["scene"].clone();
        }
        if response["runtime_state"] != "runnable" {
            return latest;
        }
    }
    panic!("JavaScript failed to become idle within bounded pump count")
}

#[test]
fn translated_javascript_button_updates_the_real_document() {
    let mut browser = Browser::new();
    let opened = browser
        .open(
            "mantle://fixture/javascript/index.html",
            include_str!("../../../fixtures/browser/javascript/index.html"),
        )
        .unwrap();
    let resource = opened["resources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["kind"] == "javascript")
        .unwrap();
    browser
        .javascript
        .as_mut()
        .unwrap()
        .provide(
            resource["node"].as_u64().unwrap(),
            Ok(include_str!("../../../fixtures/browser/javascript/main.js").into()),
        )
        .unwrap();
    pump(&mut browser);
    let document = browser.document.as_ref().unwrap().clone();
    let result = document.borrow().find("result").unwrap();
    assert_eq!(document.borrow().web_text(result).unwrap(), "Count: 0");
    let button = document.borrow().find("add").unwrap();
    browser.event(button, "click", "", "").unwrap();
    let scene = pump(&mut browser);
    assert_eq!(document.borrow().web_text(result).unwrap(), "Count: 1");
    assert!(
        scene["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["text"] == "Count: 1")
    );
}

#[test]
fn inline_scripts_share_globals_and_retain_earlier_closures() {
    let mut browser = Browser::new();
    browser.open("mantle://fixture/javascript/inline.html",r#"<p id="result"></p><button id="button">Run</button>
    <script>var n=40;function old(){return ++n;} document.getElementById('button').onclick=function(){document.getElementById('result').textContent=String(old());};</script>
    <script>old();</script>"#).unwrap();
    pump(&mut browser);
    let document = browser.document.as_ref().unwrap().clone();
    let button = document.borrow().find("button").unwrap();
    browser.event(button, "click", "", "").unwrap();
    pump(&mut browser);
    assert_eq!(
        document
            .borrow()
            .web_text(document.borrow().find("result").unwrap())
            .unwrap(),
        "42"
    );
}

#[test]
fn promise_microtasks_finish_before_the_next_parser_script_and_async_events_update_dom() {
    let mut browser = Browser::new();
    browser
        .open(
            "mantle://fixture/javascript/promises.html",
            r#"
        <p id="result"></p><button id="button">Run</button>
        <script>var log='a';Promise.resolve().then(function(){log+='b';});
        document.getElementById('button').onclick=async function(){
            var AF=(async function(){}).constructor;
            var value=await AF('await 0;return 7;')();
            document.getElementById('result').textContent=log+value;
        };</script><script>log+='c';</script>
    "#,
        )
        .unwrap();
    pump(&mut browser);
    let document = browser.document.as_ref().unwrap().clone();
    let button = document.borrow().find("button").unwrap();
    browser.event(button, "click", "", "").unwrap();
    pump(&mut browser);
    let result = document.borrow().find("result").unwrap();
    assert_eq!(document.borrow().web_text(result).unwrap(), "abc7");
}

#[test]
fn async_generator_events_and_dynamic_constructors_update_the_real_document() {
    let mut browser = Browser::new();
    browser
        .open(
            "mantle://fixture/javascript/async-iteration.html",
            r#"
        <p id="result"></p><button id="button">Run</button>
        <script>var log='a';
        async function* values(){try{yield await 2;yield 4;}finally{log+='f';}}
        document.getElementById('button').onclick=async function(){
            var AG=(async function*(){}).constructor;
            var dynamic=AG('yield 7; return 8;')();
            var first=await dynamic.next();
            for await(var value of values()){
                log+=value;
                break;
            }
            document.getElementById('result').textContent=log+first.value;
        };</script><script>log+='b';</script>
    "#,
        )
        .unwrap();
    pump(&mut browser);
    let document = browser.document.as_ref().unwrap().clone();
    let button = document.borrow().find("button").unwrap();
    browser.event(button, "click", "", "").unwrap();
    let scene = pump(&mut browser);
    let result = document.borrow().find("result").unwrap();
    assert_eq!(document.borrow().web_text(result).unwrap(), "ab2f7");
    assert!(
        scene["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["text"] == "ab2f7")
    );
}

#[test]
fn navigating_away_cancels_pending_async_generator_requests() {
    let mut browser = Browser::new();
    browser
        .open(
            "mantle://fixture/javascript/pending-iteration.html",
            r#"<p id="result">old</p><script>
            async function* pending(){await new Promise(function(){});yield 'late';}
            var g=pending();
            g.next().then(function(r){document.getElementById('result').textContent=r.value;});
            g.next();g.return(8);
            </script>"#,
        )
        .unwrap();
    pump(&mut browser);
    browser
        .open(
            "mantle://fixture/javascript/after-iteration.html",
            r#"<p id="result">new</p><script>
            Promise.resolve().then(function(){document.getElementById('result').textContent='ready';});
            </script>"#,
        )
        .unwrap();
    pump(&mut browser);
    let document = browser.document.as_ref().unwrap();
    let result = document.borrow().find("result").unwrap();
    assert_eq!(document.borrow().web_text(result).unwrap(), "ready");
}

#[test]
fn unhandled_promise_diagnostics_do_not_stop_later_scripts_or_report_handled_rejections() {
    let mut browser = Browser::new();
    browser
        .open(
            "mantle://fixture/javascript/rejections.html",
            r#"
        <p id="result"></p>
        <script>var p=Promise.reject(new Error('handled'));
        Promise.resolve().then(function(){p.catch(function(){});});
        Promise.reject(new TypeError('unhandled'));</script>
        <script>document.getElementById('result').textContent='still running';</script>
    "#,
        )
        .unwrap();
    pump(&mut browser);
    // Frame diagnostics are the browser's retained snapshot, not an event
    // stream. Repeated idle frames must preserve the single rejection entry.
    for _ in 0..3 {
        let response = browser
            .frame(800.0, 600.0, &mut |_, size, _, _| (50.0, size * 1.2))
            .unwrap();
        assert_ne!(response["runtime_state"], "error", "{response}");
        assert_ne!(response["runtime_state"], "runnable", "{response}");
        let rejections: Vec<_> = response["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Json::as_str)
            .filter(|text| text.starts_with("Unhandled promise rejection:"))
            .collect();
        assert_eq!(
            rejections,
            vec!["Unhandled promise rejection: TypeError: unhandled"]
        );
    }
    let document = browser.document.as_ref().unwrap();
    let result = document.borrow().find("result").unwrap();
    assert_eq!(document.borrow().web_text(result).unwrap(), "still running");
}

#[test]
fn checkbox_label_updates_checked_state_without_a_script() {
    let mut browser = Browser::new();
    browser
        .open(
            "mantle://fixture/check/",
            "<input id='check' type='checkbox'><label id='label' for='check'>Missing</label>",
        )
        .unwrap();
    let document = browser.document.as_ref().unwrap().clone();
    let check = document.borrow().find("check").unwrap();
    let label = document.borrow().find("label").unwrap();
    browser.event(label, "click", "", "").unwrap();
    assert!(document.borrow().web_node(check).unwrap().checked);
    browser.event(check, "click", "", "").unwrap();
    assert!(!document.borrow().web_node(check).unwrap().checked);
}

#[test]
fn navigation_destroys_callbacks_and_rejects_old_node_ids() {
    let mut browser = Browser::new();
    browser.open("mantle://fixture/first/","<button id='button'>Run</button><script>document.getElementById('button').onclick=function(){throw 'old realm';};</script>").unwrap();
    pump(&mut browser);
    let old = browser
        .document
        .as_ref()
        .unwrap()
        .borrow()
        .find("button")
        .unwrap();
    browser
        .open("mantle://fixture/second/", "<p id='new'>New document</p>")
        .unwrap();
    assert!(browser.event(old, "click", "", "").is_err());
    let scene = pump(&mut browser);
    assert_eq!(
        scene["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["kind"] == "text")
            .unwrap()["text"],
        "New document"
    );
}

#[test]
fn image_errors_are_delivered_after_handler_assignment() {
    let mut browser = Browser::new();
    browser
        .open(
            "mantle://fixture/image/",
            r#"<p id="result">waiting</p><script>
    var image=new Image();image.src='data:image/unsupported;base64,AA==';
    image.onerror=function(){document.getElementById('result').textContent='error delivered';};
    </script>"#,
        )
        .unwrap();
    pump(&mut browser);
    let document = browser.document.as_ref().unwrap().borrow();
    assert_eq!(
        document.web_text(document.find("result").unwrap()).unwrap(),
        "error delivered"
    );
}

#[test]
fn script_responses_check_generation_and_copy_source() {
    let handle = mantle_create();
    unsafe {
        let url = CString::new("mantle://fixture/javascript/").unwrap();
        let html = CString::new("<p id='result'></p><script src='test.js'></script>").unwrap();
        let result = mantle_open(handle, url.as_ptr(), html.as_ptr());
        let opened: Json = serde_json::from_str(CStr::from_ptr(result).to_str().unwrap()).unwrap();
        mantle_string_free(result);
        let node = opened["resources"][0]["node"].as_u64().unwrap();
        let generation = opened["generation"].as_u64().unwrap();
        let source =
            CString::new("document.getElementById('result').textContent='copied';").unwrap();
        assert_eq!(
            mantle_script_response(
                handle,
                generation + 1,
                node,
                source.as_ptr(),
                std::ptr::null()
            ),
            0
        );
        assert_eq!(
            mantle_script_response(handle, generation, node, source.as_ptr(), std::ptr::null()),
            1
        );
        drop(source);
        pump(browser(handle).unwrap());
        let document = browser(handle).unwrap().document.as_ref().unwrap().borrow();
        assert_eq!(
            document.web_text(document.find("result").unwrap()).unwrap(),
            "copied"
        );
        drop(document);
        mantle_destroy(handle);
    }
}

#[test]
fn oversized_pending_script_response_terminates_and_reveals_static_content() {
    let mut browser = Browser::new();
    let opened = browser.open("https://example.test/", "<!doctype html><head><script src='/large.js'></script></head><body><p>Static content survives</p></body>").unwrap();
    let node = opened["resources"][0]["node"].as_u64().unwrap();
    let generation = browser.generation;
    let oversized = CString::new(" ".repeat(256 * 1024 + 1)).unwrap();
    let handle = (&mut browser as *mut Browser).cast();
    assert_eq!(
        unsafe {
            mantle_script_response(
                handle,
                generation,
                node,
                oversized.as_ptr(),
                std::ptr::null(),
            )
        },
        0
    );
    assert_eq!(browser.state, "error");
    assert!(browser.javascript.is_none());
    assert!(!browser.last_javascript_statistics.is_null());
    let frame = wait_for_javascript_error(&mut browser);
    assert!(
        frame["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d.as_str().unwrap().contains("exceeds 256 KiB"))
    );
    assert!(
        frame["scene"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["text"] == "Static content survives")
    );
    assert!(frame["next_wake_ms"].is_null());
}

#[test]
fn stale_unknown_and_duplicate_script_deliveries_do_not_destroy_current_realm() {
    let mut browser = Browser::new();
    let opened = browser
        .open(
            "https://example.test/",
            "<!doctype html><p id='result'></p><script src='/good.js'></script>",
        )
        .unwrap();
    let node = opened["resources"][0]["node"].as_u64().unwrap();
    let generation = browser.generation;
    let source =
        CString::new("document.getElementById('result').textContent='still running';").unwrap();
    let oversized = CString::new(" ".repeat(256 * 1024 + 1)).unwrap();
    let handle = (&mut browser as *mut Browser).cast();
    assert_eq!(
        unsafe {
            mantle_script_response(
                handle,
                generation + 1,
                node,
                oversized.as_ptr(),
                std::ptr::null(),
            )
        },
        0
    );
    assert_eq!(
        unsafe {
            mantle_script_response(
                handle,
                generation,
                u64::MAX,
                oversized.as_ptr(),
                std::ptr::null(),
            )
        },
        0
    );
    assert!(browser.javascript.is_some());
    assert_eq!(
        unsafe {
            mantle_script_response(handle, generation, node, source.as_ptr(), std::ptr::null())
        },
        1
    );
    assert_eq!(
        unsafe {
            mantle_script_response(
                handle,
                generation,
                node,
                oversized.as_ptr(),
                std::ptr::null(),
            )
        },
        0
    );
    assert!(browser.javascript.is_some());
    let scene = pump(&mut browser);
    assert!(
        scene["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["text"] == "still running")
    );
}

#[test]
fn static_png_metadata_reflows_without_a_script_realm_and_rejects_navigation() {
    let handle = mantle_create();
    unsafe {
        let url = CString::new("https://example.test/").unwrap();
        let html = CString::new("<img src='small.png'>").unwrap();
        let raw = mantle_open(handle, url.as_ptr(), html.as_ptr());
        let opened: Json = serde_json::from_str(CStr::from_ptr(raw).to_str().unwrap()).unwrap();
        mantle_string_free(raw);
        let generation = opened["generation"].as_u64().unwrap();
        let node = opened["resources"][0]["node"].as_u64().unwrap();
        assert_eq!(
            mantle_image_response(handle, generation + 1, node, 0, 10, 5, std::ptr::null()),
            0
        );
        assert_eq!(
            mantle_image_response(handle, generation, node, 0, 10, 5, std::ptr::null()),
            1
        );
        let browser = browser(handle).unwrap();
        assert!(browser.javascript.is_none());
        let scene = pump(browser);
        let image = scene["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["kind"] == "image")
            .unwrap();
        assert_eq!(image["width"], 10.0);
        assert_eq!(image["height"], 5.0);
        assert_eq!(browser.state, "finished");
        mantle_destroy(handle);
    }
}

fn wait_for_javascript_error(browser: &mut Browser) -> Json {
    for _ in 0..1000 {
        let frame = browser
            .frame(800.0, 600.0, &mut |text, size, _, width| {
                (
                    (text.chars().count() as f32 * size * 0.5).min(width),
                    size * 1.2,
                )
            })
            .unwrap();
        if frame["runtime_state"] == "error" {
            return frame;
        }
    }
    panic!("expected a bounded explicit JavaScript failure");
}

#[test]
fn failed_head_script_reveals_static_html_and_destroys_callbacks() {
    let mut browser = Browser::new();
    browser
        .open(
            "https://example.test/",
            r#"<head>
        <script>setTimeout(function(){throw 'stale callback';},10000);</script>
        <script>const broken = ;</script></head>
        <body><p id='after'>Leita að myndum</p><input id='input' type='text'></body>"#,
        )
        .unwrap();
    let frame = wait_for_javascript_error(&mut browser);
    assert!(
        frame["scene"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["text"] == "Leita að myndum")
    );
    assert!(
        frame["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d.as_str().unwrap().contains("parse error"))
    );
    assert!(browser.javascript.is_none());
    assert!(frame["next_wake_ms"].is_null());
    assert!(frame["resources"].as_array().unwrap().is_empty());
    let input = browser
        .document
        .as_ref()
        .unwrap()
        .borrow()
        .find("input")
        .unwrap();
    browser.event(input, "input", "still editable", "").unwrap();
    let next = wait_for_javascript_error(&mut browser);
    assert!(
        next["javascript_statistics"]["jobs_completed"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert!(browser.javascript.is_none());
    assert_eq!(
        browser
            .document
            .as_ref()
            .unwrap()
            .borrow()
            .get_value(input)
            .unwrap(),
        "still editable"
    );
}

#[test]
fn unsupported_script_admission_keeps_static_document_and_styles() {
    let mut browser = Browser::new();
    let opened = browser.open("https://example.test/", "<head><link rel='stylesheet' href='/style.css'><script async src='/script.js'></script></head><body><p>Static body</p></body>").unwrap();
    let resources = opened["resources"].as_array().unwrap();
    assert!(
        resources
            .iter()
            .any(|resource| resource["kind"] == "stylesheet")
    );
    assert!(
        !resources
            .iter()
            .any(|resource| resource["kind"] == "javascript")
    );
    let frame = wait_for_javascript_error(&mut browser);
    assert!(
        frame["scene"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["text"] == "Static body")
    );
    assert!(browser.javascript.is_none());
}

#[test]
fn failed_javascript_admission_cannot_restart_through_queued_rustscript() {
    let mut browser = Browser::new();
    let opened = browser
        .open(
            "https://example.test/",
            "<head><link rel='stylesheet' href='/style.css'>\
             <script async src='/script.js'></script>\
             <script type='application/rustscript' src='/main.rscr'></script></head>\
             <body><p>Static body</p><img src='/image.png'></body>",
        )
        .unwrap();
    let resources = opened["resources"].as_array().unwrap();
    assert!(resources.iter().all(|resource| {
        !matches!(resource["kind"].as_str(), Some("javascript" | "rustscript"))
    }));
    for kind in ["stylesheet", "image"] {
        assert!(resources.iter().any(|resource| resource["kind"] == kind));
    }
    let stale_response = include_str!("../../../fixtures/browser/counter/app.rts");
    assert!(
        browser
            .script(stale_response)
            .unwrap_err()
            .contains("document execution has failed")
    );
    assert!(browser.pending_program.is_none());
    assert!(browser.vm.is_none());
    assert!(browser.host.is_none());
    assert!(browser.javascript.is_none());
    for _ in 0..3 {
        let frame = wait_for_javascript_error(&mut browser);
        assert_eq!(frame["runtime_state"], "error");
        assert!(frame["next_wake_ms"].is_null());
        assert!(frame["resources"].as_array().unwrap().is_empty());
    }
    browser
        .open("mantle://fixture/counter/index.html", "<p id='count'>0</p>")
        .unwrap();
    browser.script(stale_response).unwrap();
    assert_eq!(browser.state, "runnable");
    assert!(browser.pending_program.is_some());
    assert!(browser.host.is_some());
}

#[test]
fn failed_external_script_reveals_body_without_claiming_success() {
    let mut browser = Browser::new();
    let opened = browser
        .open(
            "https://example.test/",
            "<head><script src='/missing.js'></script></head><body><p>Remaining HTML</p></body>",
        )
        .unwrap();
    let node = opened["resources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["kind"] == "javascript")
        .unwrap()["node"]
        .as_u64()
        .unwrap();
    browser
        .javascript
        .as_mut()
        .unwrap()
        .provide(node, Err("dependency unavailable".into()))
        .unwrap();
    let frame = wait_for_javascript_error(&mut browser);
    assert!(
        frame["scene"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["text"] == "Remaining HTML")
    );
    assert!(
        frame["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d.as_str().unwrap().contains("dependency unavailable"))
    );
    assert!(browser.javascript.is_none());
    assert!(frame["next_wake_ms"].is_null());
}

#[test]
fn import_map_blocker_survives_later_css_warning_and_clears_on_navigation() {
    let mut browser = Browser::new();
    let opened = browser
        .open(
            "mantle://fixture/script-diagnostics/index.html",
            include_str!("../../../fixtures/browser/script-diagnostics/index.html"),
        )
        .unwrap();
    assert!(opened["resources"].as_array().unwrap().is_empty());
    assert!(browser.javascript.is_none());
    // Simulate a stylesheet completing after the initial script diagnosis.
    browser
        .style(None, "*::-webkit-scrollbar-thumb:hover { background: red }")
        .unwrap();
    let scene = pump(&mut browser);
    assert!(
        scene["script_blocker"]
            .as_str()
            .unwrap()
            .to_ascii_lowercase()
            .contains("import maps")
    );
    assert!(
        scene["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| message.as_str().unwrap().contains("scrollbar-thumb"))
    );
    assert!(
        scene["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["text"] == "Static content remains visible.")
    );
    assert_eq!(browser.state, "finished");

    browser
        .open(
            "https://example.test/next",
            "<!doctype html><p>Next document</p>",
        )
        .unwrap();
    let next = pump(&mut browser);
    assert!(next["script_blocker"].is_null());
    assert!(
        next["diagnostics"].as_array().unwrap().is_empty(),
        "{}",
        next["diagnostics"]
    );
    assert!(
        next["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["text"] == "Next document")
    );
    assert!(browser.diagnostics.is_empty());
}

#[test]
fn json_data_scripts_create_neither_realm_nor_script_failure() {
    let mut browser = Browser::new();
    let opened = browser
        .open(
            "https://example.test/metadata",
            r#"<!doctype html>
        <head><script type="application/ld+json">{"@type":"WebPage","name":"Metadata"}</script>
        <script type="application/json">{"configuration":true}</script></head>
        <body><p>Ordinary static page</p></body>"#,
        )
        .unwrap();
    assert!(opened["resources"].as_array().unwrap().is_empty());
    assert!(browser.javascript.is_none());
    let scene = pump(&mut browser);
    assert!(scene["script_blocker"].is_null());
    assert!(
        scene["diagnostics"].as_array().unwrap().is_empty(),
        "{}",
        scene["diagnostics"]
    );
    assert!(
        scene["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["text"] == "Ordinary static page")
    );
    assert!(browser.diagnostics.is_empty());
    assert_eq!(browser.state, "finished");
    assert!(browser.last_javascript_statistics.is_null());
}

#[test]
fn runtime_error_stays_distinct_from_import_map_blocker_and_css_diagnostics() {
    let mut browser = Browser::new();
    browser
        .open(
            "https://example.test/mixed",
            r#"
        <head><script type="importmap">{}</script>
        <script>throw new Error('deliberate runtime failure');</script></head>
        <body><p>Static body after runtime failure</p></body>"#,
        )
        .unwrap();
    browser
        .style(None, "*::-webkit-scrollbar-thumb:hover { background: red }")
        .unwrap();
    let frame = wait_for_javascript_error(&mut browser);
    assert_eq!(frame["runtime_state"], "error");
    assert!(
        frame["diagnostics"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .as_str()
            .unwrap()
            .contains("deliberate runtime failure")
    );
    assert!(
        frame["scene"]["script_blocker"]
            .as_str()
            .unwrap()
            .to_ascii_lowercase()
            .contains("import maps")
    );
    assert!(
        frame["scene"]["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| message.as_str().unwrap().contains("scrollbar-thumb"))
    );
    assert!(
        frame["scene"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["text"] == "Static body after runtime failure")
    );
    assert!(browser.javascript.is_none());
    assert!(frame["resources"].as_array().unwrap().is_empty());
    assert!(frame["next_wake_ms"].is_null());
}
