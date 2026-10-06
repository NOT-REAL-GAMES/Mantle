use mantle_engine::{Document, Scene};

fn scene(document: &mut Document) -> Scene {
    document
        .layout(800.0, 600.0, &mut |text, size, _, width| {
            let natural = text.chars().count() as f32 * size * 0.5;
            (
                natural.min(width),
                (natural / width.max(1.0)).ceil().max(1.0) * size * 1.25,
            )
        })
        .unwrap()
}
fn parse(source: &str) -> Document {
    Document::parse("https://example.test/folder/index.html", source).unwrap()
}

#[test]
fn html_recovery_entities_and_native_text_measurement() {
    let mut document = parse(
        "<!doctype html><title>Recovered &amp; typed</title><h1 id=title>Hello &lt;world&gt;</h1><p>First<p>Second",
    );
    let mut calls = 0;
    let scene = document
        .layout(800.0, 600.0, &mut |text, size, _, width| {
            calls += 1;
            ((text.len() as f32 * size / 2.0).min(width), size * 1.2)
        })
        .unwrap();
    assert_eq!(scene.title, "Recovered & typed");
    assert!(calls > 0);
    assert!(scene.items.iter().any(|item| item.text == "Hello <world>"));
    let first = scene
        .items
        .iter()
        .find(|item| item.text == "First")
        .unwrap();
    let second = scene
        .items
        .iter()
        .find(|item| item.text == "Second")
        .unwrap();
    assert!(second.y > first.y);
    assert!(
        scene
            .items
            .iter()
            .all(|item| item.x.is_finite() && item.y.is_finite())
    );
}

#[test]
fn specificity_source_order_inline_and_font_inheritance() {
    let mut document = parse(
        r#"<style>
        p {color:blue;} .area .message {color:green;} #target {color:red;}
        #target {color:#010203;} .area {font-size:24px;font-weight:700;}
    </style><div class=area><p id=target class=message>First</p><p style="color:white">Second</p></div>"#,
    );
    let scene = scene(&mut document);
    let first = scene
        .items
        .iter()
        .find(|item| item.text == "First")
        .unwrap();
    assert_eq!(first.color, [1.0 / 255.0, 2.0 / 255.0, 3.0 / 255.0, 1.0]);
    assert_eq!(first.font_size, 24.0);
    assert!(first.bold);
    assert_eq!(
        scene
            .items
            .iter()
            .find(|item| item.text == "Second")
            .unwrap()
            .color,
        [1.0; 4]
    );
}

#[test]
fn important_declarations_override_normal_inline_and_preserve_inline_priority() {
    let mut document = parse(
        r#"<style>
        p {color:red !important; background:white; font-size:20px}
        #inline {color:green !important}
        .parent {color:blue !important}
        .child {color:green}
        </style>
        <p style="color:blue; font-size:24px">Stylesheet priority</p>
        <p id=inline style="color:blue !important; color:white">Inline priority</p>
        <div class=parent><div class=child>Own declaration</div></div>"#,
    );
    let scene = scene(&mut document);
    let stylesheet = scene
        .items
        .iter()
        .find(|item| item.text == "Stylesheet priority")
        .unwrap();
    assert_eq!(stylesheet.color, [1.0, 0.0, 0.0, 1.0]);
    assert_eq!(stylesheet.font_size, 24.0);
    assert_eq!(
        scene
            .items
            .iter()
            .find(|item| item.text == "Inline priority")
            .unwrap()
            .color,
        [0.0, 0.0, 1.0, 1.0]
    );
    // Importance belongs to a declaration, not to the inherited computed value.
    assert_eq!(
        scene
            .items
            .iter()
            .find(|item| item.text == "Own declaration")
            .unwrap()
            .color,
        [0.0, 0.5, 0.0, 1.0]
    );
}

#[test]
fn important_cascade_preserves_specificity_source_and_declaration_order() {
    let mut document = parse(
        r#"<style>
        p {color:red !important} .priority {color:green !important}
        p {color:blue !important} #specific {color:white !important}
        .priority {color:red !important}
        #duplicates {color:red !important; color:green; color:blue !important; color:white}
        #spacing {padding:10px !important; padding-left:40px; padding-right:20px !important}
        </style>
        <p id=specific class=priority>Specificity</p>
        <p class=priority>Source order</p>
        <p>Lower specificity</p>
        <p id=duplicates>Duplicate declarations</p>
        <div id=spacing><div id=inner style="height:10px"></div></div>"#,
    );
    let outer = document.find("spacing").unwrap();
    let inner = document.find("inner").unwrap();
    let scene = scene(&mut document);
    for (text, color) in [
        ("Specificity", [1.0; 4]),
        ("Source order", [1.0, 0.0, 0.0, 1.0]),
        ("Lower specificity", [0.0, 0.0, 1.0, 1.0]),
        ("Duplicate declarations", [0.0, 0.0, 1.0, 1.0]),
    ] {
        assert_eq!(
            scene
                .items
                .iter()
                .find(|item| item.text == text)
                .unwrap()
                .color,
            color,
            "{text}"
        );
    }
    let outer = scene.items.iter().find(|item| item.id == outer).unwrap();
    let inner = scene.items.iter().find(|item| item.id == inner).unwrap();
    assert_eq!(inner.x - outer.x, 10.0);
    assert_eq!(outer.width - inner.width, 30.0);
}

#[test]
fn important_is_case_insensitive_and_token_aware_around_comments_and_escapes() {
    let mut document = parse(
        r#"<style>
        p {color:blue}
        #case {color:red !  ImPoRtAnT/**/}
        #comments {color:/* leading */green/**/!/**/important/* !ignored */}
        #escaped {color:white !impor\74 ant}
        #ordinary {color:/* !important is just a comment */red}
        </style>
        <p id=case>Case</p><p id=comments>Comments</p>
        <p id=escaped>Escape</p><p id=ordinary>Ordinary comment</p>"#,
    );
    let scene = scene(&mut document);
    for (text, color) in [
        ("Case", [1.0, 0.0, 0.0, 1.0]),
        ("Comments", [0.0, 0.5, 0.0, 1.0]),
        ("Escape", [1.0; 4]),
        ("Ordinary comment", [1.0, 0.0, 0.0, 1.0]),
    ] {
        assert_eq!(
            scene
                .items
                .iter()
                .find(|item| item.text == text)
                .unwrap()
                .color,
            color,
            "{text}"
        );
    }
    assert!(
        scene
            .diagnostics
            .iter()
            .all(|message| !message.contains("CSS")),
        "{:?}",
        scene.diagnostics
    );
}

#[test]
fn malformed_priority_suffixes_discard_only_the_declaration() {
    for invalid in [
        "red !",
        "red !urgent",
        "red !important trailing",
        "red !!important",
        "red ! important !important",
        "red !impor/**/tant",
        "!important",
    ] {
        let mut document = parse(&format!(
            "<style>p{{color:blue;color:{invalid};font-size:22px}}</style><p>Text</p>"
        ));
        let scene = scene(&mut document);
        let text = scene.items.iter().find(|item| item.text == "Text").unwrap();
        assert_eq!(text.color, [0.0, 0.0, 1.0, 1.0], "{invalid}");
        assert_eq!(text.font_size, 22.0, "{invalid}");
        assert!(
            scene
                .diagnostics
                .iter()
                .any(|message| message.contains("malformed CSS !important")),
            "{invalid}: {:?}",
            scene.diagnostics
        );
    }
}

#[test]
fn external_stylesheets_preserve_document_source_order() {
    for priority in ["", " !important"] {
        let mut document = parse(&format!(
            "<link rel=stylesheet href=a.css><style>p{{color:blue{priority}}}</style><link rel=stylesheet href=b.css><p>Text</p>"
        ));
        document
            .add_stylesheet_for(
                "https://example.test/folder/b.css",
                &format!("p{{color:green{priority}}}"),
            )
            .unwrap();
        document
            .add_stylesheet_for(
                "https://example.test/folder/a.css",
                &format!("p{{color:red{priority}}}"),
            )
            .unwrap();
        assert_eq!(
            scene(&mut document)
                .items
                .iter()
                .find(|item| item.text == "Text")
                .unwrap()
                .color,
            [0.0, 0.5, 0.0, 1.0]
        );
        assert!(
            document
                .add_stylesheet_for("https://example.test/unknown.css", "")
                .is_err()
        );
    }
}

#[test]
fn flex_layout_dimensions_padding_gap_and_percentage() {
    let mut document = parse(
        r#"<style>body{margin:0} #row{display:flex;width:400px;padding:10px;gap:20px;align-items:start} .cell{width:25%;height:50px;flex-shrink:0}</style><div id=row><div id=a class=cell></div><div id=b class=cell></div></div>"#,
    );
    let a = document.find("a").unwrap();
    let b = document.find("b").unwrap();
    let scene = scene(&mut document);
    let a = scene.items.iter().find(|item| item.id == a).unwrap();
    let b = scene.items.iter().find(|item| item.id == b).unwrap();
    assert_eq!(a.width, 100.0);
    assert_eq!(a.height, 50.0);
    assert_eq!(a.x, 10.0);
    assert_eq!(b.x - a.x, 120.0);
    assert_eq!(a.y, b.y);
}

#[test]
fn mutation_invalidates_removed_and_foreign_nodes_and_reflows() {
    let mut document = parse(
        "<style>.red{color:red}</style><p id=parent><span id=child>Old</span></p><input id=field value=before>",
    );
    let parent = document.find("parent").unwrap();
    let child = document.find("child").unwrap();
    let field = document.find("field").unwrap();
    assert!(parent < (1u64 << 53));
    document.set_text(parent, "New").unwrap();
    assert!(!document.element_exists(child));
    assert!(document.set_text(child, "stale").is_err());
    document.set_class(parent, "red").unwrap();
    document.set_value(field, "after").unwrap();
    assert_eq!(document.get_value(field).unwrap(), "after");
    assert!(document.get_value(parent).is_err());
    let next = parse("<p id=parent>Other</p>");
    assert!(!next.element_exists(parent));
    let scene = scene(&mut document);
    let text = scene.items.iter().find(|item| item.text == "New").unwrap();
    assert_eq!(text.color, [1.0, 0.0, 0.0, 1.0]);
    assert!(
        scene
            .items
            .iter()
            .any(|item| item.kind == "input" && item.text == "after")
    );
}

#[test]
fn resources_are_resolved_and_script_selection_is_explicit() {
    let mut document = parse(
        r#"<link rel="stylesheet" href="/base.css"><img src="photo.png" width=20 height=30><script src="app.rts" type="application/rustscript"></script><script>danger()</script><button onclick="danger()">OK</button><a href="../next">Next</a>"#,
    );
    let resources = document.resources();
    assert_eq!(resources.len(), 3);
    assert!(
        resources
            .iter()
            .any(|r| r.kind == "stylesheet" && r.url == "https://example.test/base.css")
    );
    assert!(
        resources
            .iter()
            .any(|r| r.kind == "rustscript" && r.url == "https://example.test/folder/app.rts")
    );
    assert!(
        resources
            .iter()
            .any(|r| r.kind == "image" && r.url.ends_with("/photo.png"))
    );
    let scene = scene(&mut document);
    assert!(scene.diagnostics.iter().any(|d| d.contains("JavaScript")));
    assert_eq!(
        scene.items.iter().find(|i| i.kind == "link").unwrap().href,
        "https://example.test/next"
    );
    let image = scene.items.iter().find(|i| i.kind == "image").unwrap();
    assert_eq!((image.width, image.height), (20.0, 30.0));
    let multiple = parse(
        "<script src=a.rts type=application/rustscript></script><script src=b.rts type=application/rustscript></script>",
    );
    assert!(multiple.resources().iter().all(|r| r.kind != "rustscript"));
}

#[test]
fn hidden_overflow_has_inherited_clip_and_document_scrolling_extents() {
    let mut document = parse(
        "<style>body{margin:0} #clip{height:40px;overflow:hidden} #tall{height:1000px} #visible{height:700px}</style><div id=clip><div id=tall><button>Hidden button</button></div></div><div id=visible></div>",
    );
    let tall = document.find("tall").unwrap();
    let scene = scene(&mut document);
    let tall = scene.items.iter().find(|item| item.id == tall).unwrap();
    assert_eq!(tall.clip.unwrap()[3], 40.0);
    assert!(
        scene.content_height >= 740.0 && scene.content_height < 1000.0,
        "{}",
        scene.content_height
    );
}

#[test]
fn unsupported_css_is_reported_and_cannot_inject_nonfinite_geometry() {
    let mut document = parse(
        "<style>p{height:1e99px;position:absolute;display:grid} p:hover{color:red} @media screen{p{color:blue}}</style><p>Safe</p>",
    );
    let scene = scene(&mut document);
    assert!(scene.items.iter().all(|i| i.height.is_finite()));
    assert!(scene.diagnostics.iter().any(|d| d.contains("height")));
    assert!(scene.diagnostics.iter().any(|d| d.contains("selector")));
    assert!(scene.diagnostics.iter().any(|d| d.contains("at-rule")));
    assert!(
        document
            .layout(f32::NAN, 100.0, &mut |_, _, _, _| (1.0, 1.0))
            .is_err()
    );
    assert!(
        document
            .layout(100.0, 100.0, &mut |_, _, _, _| (f32::INFINITY, 1.0))
            .is_err()
    );
}

#[test]
fn bounded_html_css_depth_nodes_and_mutations() {
    assert!(Document::parse("https://example.test/", &"x".repeat(2 * 1024 * 1024 + 1)).is_err());
    let deep = format!("{}x{}", "<div>".repeat(140), "</div>".repeat(140));
    assert!(
        Document::parse("https://example.test/", &deep)
            .unwrap_err_string()
            .contains("depth")
    );
    let broad = "<i></i>".repeat(10_001);
    assert!(Document::parse("https://example.test/", &broad).is_err());
    let mut document = parse("<p id=p>Text</p>");
    assert!(
        document
            .add_stylesheet(&"x".repeat(256 * 1024 + 1))
            .is_err()
    );
    assert!(
        document
            .set_text(document.find("p").unwrap(), &"x".repeat(64 * 1024 + 1))
            .is_err()
    );
}

#[test]
fn controls_have_accessible_names_and_unsupported_inputs_stay_uneditable() {
    let mut document = parse(
        r#"<label for=name>Your name</label><input id=name><input id=secret type=password value=hidden><button aria-label="Increment counter">+</button><input aria-label="Search documents">"#,
    );
    let scene = scene(&mut document);
    let inputs: Vec<_> = scene
        .items
        .iter()
        .filter(|item| item.kind == "input")
        .collect();
    assert_eq!(inputs.len(), 2);
    assert_eq!(inputs[0].label, "Your name");
    assert_eq!(inputs[1].label, "Search documents");
    assert_eq!(
        scene
            .items
            .iter()
            .find(|item| item.kind == "button")
            .unwrap()
            .label,
        "Increment counter"
    );
    assert!(scene.items.iter().all(|item| item.text != "hidden"));
    assert!(
        document
            .set_value(document.find("secret").unwrap(), "new")
            .is_err()
    );
}

#[test]
fn fixture_scheme_resolves_and_unsafe_resource_schemes_are_ignored() {
    let document=Document::parse("mantle://fixtures/counter/index.html",r#"<script src="app.rts" type="application/rustscript"></script><link rel=stylesheet href=style.css><img src="file:///private/data.png"><img src="http://example.test/mixed.png">"#).unwrap();
    let resources = document.resources();
    assert_eq!(resources.len(), 2);
    assert!(
        resources
            .iter()
            .any(|resource| resource.url == "mantle://fixtures/counter/app.rts")
    );
    assert!(
        resources
            .iter()
            .any(|resource| resource.url == "mantle://fixtures/counter/style.css")
    );
}

#[test]
fn malformed_formatting_tables_and_templates_recover_without_panics() {
    for html in [
        "<table>Before<div>Odd</div><tr><td>Cell</table>After",
        "<b><i>A</b>B</i>",
        "<p><b>one<div>two</b>three</div>",
        "<form><form><input></form>",
        "<template><div>hidden</div></template><p>shown</p>",
        "<svg><foreignObject><p>hi</p></foreignObject></svg>",
    ] {
        let mut document = parse(html);
        let scene = scene(&mut document);
        assert!(scene.items.iter().all(|item| item.width.is_finite()));
    }
}

#[test]
fn inline_styles_count_toward_the_shared_css_budget() {
    let css = "color:red;".repeat(27_000);
    let html = format!("<p style='{css}'>text</p>");
    assert!(Document::parse("https://example.test/", &html).is_err());
}

#[test]
fn selector_lists_do_not_expand_oversized_values_or_diagnostics() {
    let selectors = vec!["p"; 1024].join(",");
    let value = format!("{}1px", "0".repeat(60_000));
    let mut document = parse(&format!(
        "<style>{selectors}{{width:{value}}}</style><p>Text</p>"
    ));
    let scene = scene(&mut document);
    assert!(
        scene
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.contains("1024 byte limit"))
    );
    assert!(
        scene
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.chars().count() <= 512)
    );
    assert!(
        scene
            .items
            .iter()
            .find(|item| item.text == "Text")
            .unwrap()
            .width
            > 1.0
    );
}

#[test]
fn repeated_class_tokens_are_indexed_once_for_many_selectors() {
    let selectors = vec![".missing"; 1024].join(",");
    let classes = "x ".repeat(30_000);
    let mut document = parse(&format!(
        "<style>{selectors}{{color:red}}</style><p class='{classes}'>Text</p>"
    ));
    let scene = scene(&mut document);
    assert_ne!(
        scene
            .items
            .iter()
            .find(|item| item.text == "Text")
            .unwrap()
            .color,
        [1.0, 0.0, 0.0, 1.0]
    );
}

#[test]
fn selector_matching_has_a_work_budget_independent_of_source_size() {
    let selectors = vec!["div.a.b.c.d.e.f"; 1024].join(",");
    let nodes = "<div class='a b c d e f'>text</div>".repeat(500);
    let mut document = parse(&format!("<style>{selectors}{{color:red}}</style>{nodes}"));
    let error = document
        .layout(800.0, 600.0, &mut |_, _, _, _| (10.0, 20.0))
        .unwrap_err();
    assert!(
        error.contains("CSS") && error.contains("complexity"),
        "{error}"
    );
}

#[test]
fn template_fragment_ownership_counts_toward_the_depth_limit() {
    let html = format!("{}x{}", "<template>".repeat(140), "</template>".repeat(140));
    let error = Document::parse("https://example.test/", &html)
        .err()
        .expect("deep templates must fail");
    assert!(error.contains("depth"), "{error}");
}

trait ErrorString {
    fn unwrap_err_string(self) -> String;
}
impl ErrorString for Result<Document, String> {
    fn unwrap_err_string(self) -> String {
        match self {
            Ok(_) => panic!("expected error"),
            Err(error) => error,
        }
    }
}
