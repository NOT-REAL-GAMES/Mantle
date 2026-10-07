use mantle_engine::{Document, Scene};

const IMPORT_MAP_BLOCKER: &str =
    "JavaScript import maps are not supported; module resolution rules were not applied";

fn parse(source: &str) -> Document {
    Document::parse("https://example.test/index.html", source).unwrap()
}
fn scene(document: &mut Document) -> Scene {
    document
        .layout(800.0, 600.0, &mut |text, size, _, width| {
            (
                (text.chars().count() as f32 * size * 0.5).min(width),
                size * 1.25,
            )
        })
        .unwrap()
}

#[test]
fn unsupported_vendor_scrollbar_rule_does_not_hide_content_or_valid_following_css() {
    let mut document = parse(
        "<!doctype html><style>*::-webkit-scrollbar-thumb:hover { background:red } \
         p { color:blue }</style><p>Visible despite cosmetic warning</p>",
    );
    let scene = scene(&mut document);
    let item = scene
        .items
        .iter()
        .find(|item| item.text == "Visible despite cosmetic warning")
        .unwrap();
    assert_eq!(item.color, [0.0, 0.0, 1.0, 1.0]);
    assert!(scene.script_blocker.is_none());
    assert!(
        scene
            .diagnostics
            .iter()
            .any(|message| message.contains("::-webkit-scrollbar-thumb:hover"))
    );
}

#[test]
fn import_map_blocker_preserves_static_rendering_and_ordinary_diagnostics() {
    let mut document = parse(
        "<!doctype html><style>p { unsupported-property: yes }</style>\
         <script type=importmap>{}</script><p>Static content remains</p>",
    );
    assert!(document.resources().is_empty());
    assert!(document.web_scripts().is_empty());
    let scene = scene(&mut document);
    assert_eq!(scene.script_blocker.as_deref(), Some(IMPORT_MAP_BLOCKER));
    assert!(
        scene
            .items
            .iter()
            .any(|item| item.text == "Static content remains")
    );
    assert!(
        scene
            .diagnostics
            .iter()
            .any(|message| message == IMPORT_MAP_BLOCKER)
    );
    assert!(
        scene
            .diagnostics
            .iter()
            .any(|message| message.contains("unsupported-property"))
    );
}

#[test]
fn import_map_blocker_survives_full_warning_channel_and_later_stylesheets() {
    let mut source = String::from("<!doctype html>");
    for index in 0..100 {
        source.push_str(&format!("<unhandled-{index}></unhandled-{index}>"));
    }
    source.push_str("<script type=importmap>{}</script><p>Still visible</p>");
    let mut document = parse(&source);
    let initial = scene(&mut document);
    assert_eq!(initial.diagnostics.len(), 100);
    assert!(
        !initial
            .diagnostics
            .iter()
            .any(|message| message == IMPORT_MAP_BLOCKER)
    );
    assert_eq!(initial.script_blocker.as_deref(), Some(IMPORT_MAP_BLOCKER));
    document
        .add_stylesheet("p { another-unsupported-property: yes }")
        .unwrap();
    let later = scene(&mut document);
    assert_eq!(later.script_blocker.as_deref(), Some(IMPORT_MAP_BLOCKER));
    assert_eq!(later.diagnostics, initial.diagnostics);
    assert!(later.items.iter().any(|item| item.text == "Still visible"));
}

#[test]
fn import_map_failure_does_not_suppress_supported_script_resources() {
    let mut document = parse(
        "<!doctype html><script src=/classic.js></script>\
         <script type=importmap>{}</script>\
         <script type=application/rustscript src=/script.rs></script>\
         <script>var inlineClassic = true;</script><p>Mixed page</p>",
    );
    let resources = document.resources();
    assert_eq!(resources.len(), 2);
    assert!(
        resources
            .iter()
            .any(|r| r.kind == "javascript" && r.url.ends_with("/classic.js"))
    );
    assert!(
        resources
            .iter()
            .any(|r| r.kind == "rustscript" && r.url.ends_with("/script.rs"))
    );
    let scripts = document.web_scripts();
    assert_eq!(scripts.len(), 2);
    assert!(
        scripts
            .iter()
            .any(|script| script.source.contains("inlineClassic"))
    );
    assert_eq!(
        scene(&mut document).script_blocker.as_deref(),
        Some(IMPORT_MAP_BLOCKER)
    );
}

#[test]
fn data_script_types_are_inert_without_warnings_or_fetches() {
    for kind in [
        "application/ld+json",
        "application/json",
        "text/plain",
        "application/custom-data",
    ] {
        let mut document = parse(&format!(
            "<!doctype html><script type='{kind}' src='/data' onload='bad()'>\
             {{\"notJavaScript\": true}}</script><p>Data is not painted</p>"
        ));
        assert!(document.resources().is_empty(), "{kind}");
        assert!(document.web_scripts().is_empty(), "{kind}");
        let scene = scene(&mut document);
        assert!(scene.script_blocker.is_none(), "{kind}");
        assert!(
            scene.diagnostics.is_empty(),
            "{kind}: {:?}",
            scene.diagnostics
        );
        assert!(
            !scene
                .items
                .iter()
                .any(|item| item.text.contains("notJavaScript"))
        );
    }
}

#[test]
fn script_discovery_and_execution_share_type_classification() {
    let mut document = parse(
        "<!doctype html><script type=' TEXT/JAVASCRIPT ' src='/one.js'></script>\
         <script type='application/javascript' src='/two.js'></script>\
         <script type='' src='/three.js'></script>\
         <script language='JavaScript' src='/four.js'></script>\
         <script type='application/ecmascript' src='/five.js'></script>\
         <script type='text/javascript1.5' src='/six.js'></script>\
         <script type='text/javascript;charset=utf-8' src='/inert-one'></script>\
         <script type=' ' src='/inert-two'></script>\
         <script type=' module ' src='/inert-three'></script>\
         <script language='json' src='/inert-four'></script>",
    );
    assert_eq!(document.resources().len(), 6);
    assert_eq!(document.web_scripts().len(), 6);
    assert!(scene(&mut document).script_blocker.is_none());
}

#[test]
fn import_map_failure_outranks_metadata_and_new_documents_clear_it() {
    let mut speculation = parse("<!doctype html><script type=speculationrules>{}</script>");
    let metadata_scene = scene(&mut speculation);
    assert!(metadata_scene.script_blocker.is_none());
    assert!(
        metadata_scene
            .diagnostics
            .iter()
            .any(|message| message.contains("prefetch"))
    );
    let mut document = parse(
        "<!doctype html><script type=importmap>{}</script>\
         <script type=ImPoRtMaP>{}</script>\
         <script type=speculationrules>{}</script>",
    );
    assert_eq!(
        scene(&mut document).script_blocker.as_deref(),
        Some(IMPORT_MAP_BLOCKER)
    );
    let mut fresh = parse("<!doctype html><p>A fresh document</p>");
    assert!(scene(&mut fresh).script_blocker.is_none());
}

#[test]
fn empty_script_metadata_placeholders_have_no_diagnostic() {
    for kind in ["module", "importmap", "speculationrules"] {
        let mut empty = parse(&format!(
            "<!doctype html><script type='{kind}'></script><p>Static page</p>"
        ));
        let empty_scene = scene(&mut empty);
        assert!(empty_scene.script_blocker.is_none(), "{kind}");
        assert!(empty_scene.diagnostics.is_empty(), "{kind}");
        assert!(empty.resources().is_empty(), "{kind}");
        assert!(empty.web_scripts().is_empty(), "{kind}");
        // Nonempty source (including whitespace) and present src attributes
        // pass the HTML preparation gate, even if an attribute value is empty.
        for source in [
            format!("<script type='{kind}'> </script>"),
            format!("<script type='{kind}' src=''></script>"),
            format!("<script type='{kind}' src='/unsupported.js'></script>"),
        ] {
            let mut prepared = parse(&format!("<!doctype html>{source}"));
            let prepared_scene = scene(&mut prepared);
            assert_eq!(
                prepared_scene.diagnostics.is_empty(),
                kind == "module",
                "{source}"
            );
            assert_eq!(
                prepared_scene.script_blocker.is_some(),
                kind == "importmap",
                "{source}"
            );
            if kind == "module" {
                assert_eq!(prepared.web_scripts().len(), 1, "{source}");
                assert!(prepared.web_scripts()[0].module);
            }
        }
    }
}

#[test]
fn modules_are_discovered_inline_and_external_without_a_blocker() {
    let mut document = parse(
        "<!doctype html><script type=MoDuLe src='/module.js'></script>\
        <script type=module>document.title = 'Generated';</script><p>Static</p>",
    );
    let resources = document.resources();
    assert_eq!(resources.len(), 1);
    assert_eq!(resources[0].kind, "javascript-module");
    assert_eq!(resources[0].url, "https://example.test/module.js");
    let scripts = document.web_scripts();
    assert_eq!(scripts.len(), 2);
    assert!(scripts.iter().all(|script| script.module));
    assert!(scripts[0].url.is_some());
    assert!(scripts[1].url.is_none());
    assert!(scripts[1].source.contains("Generated"));
    assert!(scene(&mut document).script_blocker.is_none());
}

#[test]
fn duplicate_module_urls_share_one_resource_but_retain_script_elements() {
    let document = parse(
        "<!doctype html><script type=module src='./same.js'></script>\
        <script type=module src='/same.js'></script>",
    );
    assert_eq!(document.resources().len(), 1);
    let scripts = document.web_scripts();
    assert_eq!(scripts.len(), 2);
    assert_eq!(scripts[0].url, scripts[1].url);
    assert_ne!(scripts[0].node, scripts[1].node);
    assert_eq!(document.resources()[0].node, scripts[0].node);
}

#[test]
fn nomodule_skips_classic_fallback_but_not_a_module() {
    let mut document = parse(
        "<!doctype html><script nomodule src='/fallback.js'></script>\
        <script nomodule>throw new Error('must not run');</script>\
        <script type=module nomodule src='/module.js'></script><script>var classic = true;</script>",
    );
    let resources = document.resources();
    assert_eq!(resources.len(), 1);
    assert_eq!(resources[0].kind, "javascript-module");
    let scripts = document.web_scripts();
    assert_eq!(scripts.len(), 2);
    assert!(scripts[0].module);
    assert!(!scripts[1].module);
    assert!(
        !scripts
            .iter()
            .any(|script| script.source.contains("must not run"))
    );
    assert!(scene(&mut document).script_blocker.is_none());
}
