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
        "<style>p{height:1e99px;position:absolute;display:grid} p:hover{color:red} @supports (display:grid){p{color:blue}}</style><p>Safe</p>",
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

#[test]
fn styled_measurement_and_display_list_share_computed_text_values() {
    let mut document = parse(
        r#"<style>
        body { font-size:20px; font-family:'Times New Roman', serif; line-height:1.5; text-align:center; direction:rtl }
        p { font-size:150%; }
        </style><p>Styled</p>"#,
    );
    let mut measured = false;
    let output = document
        .layout_styled(800.0, 600.0, &mut |text, style, width| {
            if text == "Styled" {
                measured = true;
                assert_eq!(style.font_size, 30.0);
                assert_eq!(style.font_family, ["Times New Roman", "serif"]);
                assert_eq!(style.line_height, 45.0);
                assert_eq!(style.text_align, "center");
                assert_eq!(style.direction, "rtl");
            }
            (width.min(100.0), style.line_height.max(style.font_size))
        })
        .unwrap();
    assert!(measured);
    let item = output
        .items
        .iter()
        .find(|item| item.text == "Styled")
        .unwrap();
    assert_eq!(item.font_size, 30.0);
    assert_eq!(item.font_family, ["Times New Roman", "serif"]);
    assert_eq!(item.line_height, 45.0);
    assert_eq!(item.text_align, "center");
    assert_eq!(item.direction, "rtl");
    assert!(
        output.diagnostics.iter().all(|line| !line.contains("CSS")),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn text_alignment_direction_and_family_cascade_and_css_wide_keywords() {
    let mut document = parse(
        r#"<style>
        body {text-align:right;direction:rtl;font-family:serif;line-height:2}
        p {text-align:center !important}
        #override {text-align:justify !important;direction:ltr;font-family:monospace}
        #reset {text-align:initial !important;direction:initial;font-family:initial;line-height:initial}
        #inherit {text-align:inherit !important;direction:unset;font-family:unset;line-height:unset}
        #end {text-align:end !important}
        #left {text-align:left !important}
        </style>
        <p style="text-align:left">Stylesheet</p>
        <p id=override style="text-align:left !important">Inline</p>
        <p id=reset>Reset</p><p id=inherit>Inherited</p>
        <p id=end>End</p><p id=left>Left</p>"#,
    );
    let output = scene(&mut document);
    let item = |text| output.items.iter().find(|item| item.text == text).unwrap();
    assert_eq!(item("Stylesheet").text_align, "center");
    assert_eq!(item("Inline").text_align, "left");
    assert_eq!(item("Inline").direction, "ltr");
    assert_eq!(item("Inline").font_family, ["monospace"]);
    assert_eq!(item("Reset").text_align, "start");
    assert_eq!(item("Reset").direction, "ltr");
    assert_eq!(item("Reset").font_family, ["system-ui"]);
    assert_eq!(item("Reset").line_height, -1.0);
    assert_eq!(item("Inherited").text_align, "right");
    assert_eq!(item("Inherited").direction, "rtl");
    assert_eq!(item("Inherited").font_family, ["serif"]);
    assert_eq!(item("Inherited").line_height, 32.0);
    assert_eq!(item("End").text_align, "end");
    assert_eq!(item("Left").text_align, "left");
}

#[test]
fn line_height_preserves_unitless_inheritance_and_resolves_lengths_at_parent() {
    let mut document = parse(
        r#"<style>
        .parent {font-size:20px} .child {font-size:10px}
        #number {line-height:1.5} #percent {line-height:150%}
        #em {line-height:1.5em} #px {line-height:30px}
        #normal {line-height:normal} #zero {line-height:0}
        </style>
        <div class=parent id=number><div class=child>Number</div></div>
        <div class=parent id=percent><div class=child>Percent</div></div>
        <div class=parent id=em><div class=child>Em</div></div>
        <div class=parent id=px><div class=child>Pixels</div></div>
        <div class=parent id=normal><div class=child>Normal</div></div>
        <div class=parent id=zero><div class=child>Zero</div></div>"#,
    );
    let output = scene(&mut document);
    for (text, expected) in [
        ("Number", 15.0),
        ("Percent", 30.0),
        ("Em", 30.0),
        ("Pixels", 30.0),
        ("Normal", -1.0),
        ("Zero", 0.0),
    ] {
        assert_eq!(
            output
                .items
                .iter()
                .find(|item| item.text == text)
                .unwrap()
                .line_height,
            expected,
            "{text}"
        );
    }
    assert!(
        output.diagnostics.iter().all(|line| !line.contains("CSS")),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn relative_lengths_resolve_after_font_cascade_and_again_on_resize() {
    let mut document = parse(
        r#"<style>
        html {font-size:125%} body {margin:0;font-size:2em}
        #target {width:10em;height:10vh;padding:1em;margin-left:2rem;font-size:50%}
        #viewport {width:50vw;height:10vmin;margin-left:1vmax}
        </style><div id=target>Relative</div><div id=viewport>Viewport</div>"#,
    );
    let target = document.find("target").unwrap();
    let viewport = document.find("viewport").unwrap();
    for (width, height, expected_height, expected_width, expected_margin) in [
        (800.0, 600.0, 100.0, 400.0, 8.0),
        (400.0, 300.0, 70.0, 200.0, 4.0),
    ] {
        let output = document
            .layout(width, height, &mut |_, size, _, _| (10.0, size))
            .unwrap();
        let outer = output
            .items
            .iter()
            .find(|item| item.id == target && item.kind == "box")
            .unwrap();
        assert_eq!(outer.x, 40.0);
        assert_eq!(outer.width, 240.0);
        assert_eq!(outer.height, expected_height);
        let text = output
            .items
            .iter()
            .find(|item| item.text == "Relative")
            .unwrap();
        assert_eq!(text.font_size, 20.0);
        assert_eq!(text.x - outer.x, 20.0);
        let box_item = output
            .items
            .iter()
            .find(|item| item.id == viewport && item.kind == "box")
            .unwrap();
        assert_eq!(box_item.width, expected_width);
        assert_eq!(box_item.x, expected_margin);
        assert_eq!(box_item.height, height.min(width) * 0.1);
    }
}

#[test]
fn rem_on_root_font_uses_initial_font_and_relative_percent_spacing_stays_percentage() {
    let mut document = parse(
        r#"<style>
        html {font-size:2rem} body {margin:0}
        #target {font-size:2em;font-size:50% !important; width:50%;padding-left:10%;margin-left:5%;height:1rem}
        </style><div id=target>Root</div>"#,
    );
    let output = scene(&mut document);
    let item = output
        .items
        .iter()
        .find(|item| item.text == "Root")
        .unwrap();
    assert_eq!(item.font_size, 16.0);
    assert_eq!(item.x, 120.0);
    assert_eq!(item.width, 400.0);
    let background = output
        .items
        .iter()
        .find(|candidate| candidate.id == item.id && candidate.kind == "box")
        .unwrap();
    assert_eq!(background.height, 32.0);
    assert_eq!(item.height, 20.0);
}

#[test]
fn invalid_typography_and_relative_shorthands_do_not_partially_override() {
    let mut document = parse(
        r#"<style>
        p {font-family:'Courier New',monospace;line-height:24px;text-align:center;direction:rtl;
        font-family:Arial,;font-family:serif,,sans-serif;font-family:inherit,serif;font-family:url(x);
        line-height:-2;line-height:NaN;line-height:3furlongs;text-align:middle;direction:auto;
        padding:8px;padding:2em -1px;border:3px solid invalid;
        width:100px;width:2qu;height:10px;font-size:20px;font-size:NaN;}
        </style><p>Valid survivors</p>"#,
    );
    let output = scene(&mut document);
    let item = output
        .items
        .iter()
        .find(|item| item.text == "Valid survivors")
        .unwrap();
    assert_eq!(item.font_family, ["Courier New", "monospace"]);
    assert_eq!(item.line_height, 24.0);
    assert_eq!(item.text_align, "center");
    assert_eq!(item.direction, "rtl");
    assert_eq!(item.font_size, 20.0);
    assert_eq!(item.border_width, 0.0);
    assert_eq!(item.width, 100.0);
    assert_eq!(item.x, 16.0);
    let background = output
        .items
        .iter()
        .find(|candidate| candidate.id == item.id && candidate.kind == "box")
        .unwrap();
    assert_eq!(background.border_width, 0.0);
    assert!(
        output
            .diagnostics
            .iter()
            .any(|line| line.contains("font-family: Arial,"))
    );
    assert!(
        output
            .diagnostics
            .iter()
            .any(|line| line.contains("padding: 2em -1px"))
    );
}

#[test]
fn family_lists_are_bounded_and_css_escaped_names_are_decoded() {
    let many = ["a"; 9].join(",");
    let long = "a".repeat(129);
    let mut document = parse(&format!(
        r#"<p style='font-family:Courier\20 New,monospace;font-family:{many};font-family:"{long}"'>Bounded</p>"#
    ));
    let output = scene(&mut document);
    let item = output
        .items
        .iter()
        .find(|item| item.text == "Bounded")
        .unwrap();
    assert_eq!(item.font_family, ["Courier New", "monospace"]);
    assert!(
        output
            .diagnostics
            .iter()
            .filter(|line| line.contains("font-family"))
            .count()
            >= 2
    );
}

#[test]
fn buttons_center_by_default_and_author_alignment_overrides() {
    let mut document = parse(
        r#"<div style="text-align:right">
        <button>Default button</button>
        <button style="text-align:left">Author button</button>
        <button style="text-align:inherit">Inherited button</button>
        <a href="/">Inherited link</a></div><a href="/">Default link</a>"#,
    );
    let output = scene(&mut document);
    for (text, expected) in [
        ("Default button", "center"),
        ("Author button", "left"),
        ("Inherited button", "right"),
        ("Inherited link", "right"),
        ("Default link", "start"),
    ] {
        assert_eq!(
            output
                .items
                .iter()
                .find(|item| item.text == text)
                .unwrap()
                .text_align,
            expected,
            "{text}"
        );
    }
}

#[test]
fn fixed_height_text_retains_visible_overflow_without_changing_flow_boxes() {
    let mut document = parse(
        r#"<style>body {margin:0} p {margin:0;width:100px;height:1px;line-height:1000px}</style>
        <p id=text>Two lines</p><div id=after style="height:10px"></div>"#,
    );
    let text_id = document.find("text").unwrap();
    let after_id = document.find("after").unwrap();
    let output = document
        .layout_styled(800.0, 600.0, &mut |text, style, width| {
            assert_eq!(text, "Two lines");
            assert_eq!(width, 100.0);
            (width, style.line_height * 2.0)
        })
        .unwrap();
    let item = |id, kind| {
        output
            .items
            .iter()
            .find(|item| item.id == id && item.kind == kind)
            .unwrap()
    };
    assert_eq!(item(text_id, "box").height, 1.0);
    assert_eq!(item(text_id, "box").content_rect[3], 1.0);
    assert_eq!(item(after_id, "box").y, 1.0);
    assert_eq!(item(text_id, "text").height, 2000.0);
    assert_eq!(
        item(text_id, "text").content_rect,
        [0.0, 0.0, 100.0, 2000.0]
    );
    assert_eq!(output.content_height, 2000.0);
}

#[test]
fn fixed_height_text_overflow_respects_clips_and_zero_line_height() {
    for (overflow, line_height, expected_height, expected_content) in [
        ("hidden", 1000.0, 2000.0, 600.0),
        ("visible", 0.0, 0.0, 600.0),
        ("visible", 0.25, 0.5, 600.0),
    ] {
        let mut document = parse(&format!(
            "<p style='margin:0;width:100px;height:1px;overflow:{overflow};line-height:{line_height}px'>Two lines</p>"
        ));
        let output = document
            .layout_styled(800.0, 600.0, &mut |_, style, width| {
                (width, style.line_height * 2.0)
            })
            .unwrap();
        let text = output
            .items
            .iter()
            .find(|item| item.kind == "text")
            .unwrap();
        assert_eq!(text.line_height, line_height);
        assert_eq!(text.height, expected_height);
        assert_eq!(text.content_rect[3], expected_height);
        if overflow == "hidden" {
            assert_eq!(text.clip.unwrap()[3], 1.0);
        } else {
            assert_eq!(text.clip, None);
        }
        assert_eq!(output.content_height, expected_content);
    }
}

#[test]
fn final_text_extent_measurement_validates_callback_dimensions() {
    for invalid in [f32::NAN, f32::INFINITY, -1.0, 1_000_001.0] {
        let mut document = parse("<p style='width:100px;height:1px'>Measured after layout</p>");
        let error = document
            .layout_styled(800.0, 600.0, &mut |_, _, width| (width, invalid))
            .unwrap_err();
        assert!(error.contains("native text measurement"), "{error}");
    }
}

#[test]
fn actions_and_inputs_expose_the_same_content_box_used_for_text_measurement() {
    let mut document = parse(
        r#"<style>
        button,a,input,p {width:120px;height:24px;padding:4px 8px;border:3px solid red}
        a {display:inline-block}
        </style><button>Button text</button><a href="/">Link text</a>
        <input value="Input text"><p>Paragraph text</p>"#,
    );
    let mut measured_widths = vec![];
    let output = document
        .layout_styled(800.0, 600.0, &mut |text, style, width| {
            measured_widths.push((text.to_string(), width));
            (width.min(50.0), style.font_size)
        })
        .unwrap();
    for (kind, text) in [
        ("button", "Button text"),
        ("link", "Link text"),
        ("input", "Input text"),
    ] {
        let item = output
            .items
            .iter()
            .find(|item| item.kind == kind && item.text == text)
            .unwrap();
        assert_eq!(item.width, 142.0);
        assert_eq!(item.height, 38.0);
        assert_eq!(
            item.content_rect,
            [item.x + 11.0, item.y + 7.0, 120.0, 24.0],
            "{kind}"
        );
    }
    let text = output
        .items
        .iter()
        .find(|item| item.text == "Paragraph text")
        .unwrap();
    assert_eq!(text.content_rect, [text.x, text.y, text.width, text.height]);
    assert!(
        measured_widths
            .iter()
            .any(|(text, width)| text == "Button text" && *width == 120.0),
        "{measured_widths:?}"
    );
}

#[test]
fn css_calc_uses_containing_block_percentage_bases_and_preserves_shorthands() {
    let mut document = parse(
        r#"<style>
        body {margin:0} #parent {width:400px;height:200px}
        #child {width:calc(100% - 2rem);height:calc(100% - 20px);
            margin:calc(1px + 2px) calc(5% - 10px);padding:calc(2px * 2) calc(3px + 2px)}
        </style><div id=parent><div id=child>Child</div></div>"#,
    );
    let id = document.find("child").unwrap();
    let output = scene(&mut document);
    let item = output
        .items
        .iter()
        .find(|item| item.id == id && item.kind == "box")
        .unwrap();
    assert_eq!(item.content_rect[2], 368.0);
    assert_eq!(item.content_rect[3], 180.0);
    assert_eq!(item.x, 10.0);
    assert_eq!(item.y, 3.0);
    assert_eq!(item.width, 378.0);
    assert_eq!(item.height, 188.0);
    assert_eq!(item.content_rect[0], 15.0);
    assert_eq!(output.calc_statistics.errors, 0, "{:?}", output.diagnostics);
    assert!(output.calc_statistics.evaluations > 0);
}

#[test]
fn css_calc_keeps_program_blocks_semicolons_and_important_priority_intact() {
    let mut document = parse(
        r#"<style>
        #target {width:calc({
            function triangular(n: number): number {
                let result = 0;
                for (let i=1; i<=n; i=i+1) { result=result+i; }
                return result;
            }
            return css.px(triangular(6)*8);
        }) !important; height:20px; color:red;}
        </style><div id=target style="width:20px">Program</div>"#,
    );
    let output = scene(&mut document);
    let item = output
        .items
        .iter()
        .find(|item| item.text == "Program")
        .unwrap();
    assert_eq!(item.width, 168.0);
    assert_eq!(item.color, [1.0, 0.0, 0.0, 1.0]);
    assert_eq!(output.calc_statistics.errors, 0, "{:?}", output.diagnostics);
}

#[test]
fn css_calc_lengths_and_scalars_use_final_font_context_and_recompute_on_resize() {
    let mut document = parse(
        r#"<style>
        html {font-size:20px} body {margin:0}
        p {width:calc(50vw - 1rem);font-size:calc(150% + 2px);padding-left:calc(2em);
          line-height:calc({ return 1.5; });font-weight:calc(400 + 300)}
        </style><p>Context</p>"#,
    );
    for (width, expected) in [(800.0, 380.0), (400.0, 180.0)] {
        let output = document
            .layout(width, 600.0, &mut |_, size, _, _| (10.0, size))
            .unwrap();
        let item = output
            .items
            .iter()
            .find(|item| item.text == "Context")
            .unwrap();
        assert_eq!(item.font_size, 32.0);
        assert_eq!(item.width, expected);
        assert_eq!(item.x, 64.0);
        assert_eq!(item.line_height, 48.0);
        assert!(item.bold);
        assert_eq!(output.calc_statistics.errors, 0, "{:?}", output.diagnostics);
    }
}

#[test]
fn css_calc_failures_are_bounded_and_retain_prior_valid_declarations() {
    // Parsing stores these bodies without executing them. Their independent
    // calculation budgets are applied only when layout computes declarations.
    let mut document = parse(
        r#"<style>
        p {width:123px;line-height:1.25;padding:4px;color:red;}
        #loop {width:calc({while(true) {} return css.px(1);});color:blue;}
        #bad {width:calc(4px + );}
        #dimension {width:calc(5);}
        #divide {width:calc(3px / 0);}
        #host {width:calc({return ui.find('target');});}
        #atomic {padding:calc(2px) calc(4);}
        </style><p id=loop>Loop</p><p id=bad>Parse</p><p id=dimension>Dimension</p>
        <p id=divide>Zero</p><p id=host>Authority</p><p id=atomic>Atomic</p>"#,
    );
    let output = scene(&mut document);
    for text in ["Loop", "Parse", "Dimension", "Zero", "Authority", "Atomic"] {
        let item = output.items.iter().find(|item| item.text == text).unwrap();
        assert_eq!(item.width, 123.0, "{text}");
        assert_eq!(item.x, 12.0, "{text}");
        assert_eq!(item.line_height, 20.0);
    }
    assert_eq!(
        output
            .items
            .iter()
            .find(|item| item.text == "Loop")
            .unwrap()
            .color,
        [0.0, 0.0, 1.0, 1.0]
    );
    assert!(output.calc_statistics.evaluations <= 7);
    assert!(output.calc_statistics.errors >= 6);
    assert!(
        output.diagnostics.iter().any(|s| s.contains("fuel")),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn css_calc_memoization_and_aggregate_budget_bound_repeated_and_unique_work() {
    let source = (0..70)
        .map(|index| format!("<div style='width:77px;width:calc({index}px + 1px)'>N{index}</div>"))
        .collect::<String>();
    let mut document = parse(&source);
    let output = scene(&mut document);
    assert_eq!(output.calc_statistics.evaluations, 64);
    assert!(output.calc_statistics.errors >= 6);
    assert_eq!(
        output
            .items
            .iter()
            .find(|item| item.text == "N63")
            .unwrap()
            .width,
        64.0
    );
    assert_eq!(
        output
            .items
            .iter()
            .find(|item| item.text == "N64")
            .unwrap()
            .width,
        77.0
    );
    let mut repeated = parse("<style>p {width:calc(50% - 1px)}</style><p>A</p><p>B</p><p>C</p>");
    let output = scene(&mut repeated);
    assert_eq!(output.calc_statistics.evaluations, 1);
    assert_eq!(output.calc_statistics.cache_hits, 2);
    assert_eq!(output.calc_statistics.errors, 0);
}

#[test]
fn css_calc_late_used_value_overflow_is_an_explicit_layout_error() {
    let mut document = parse(
        "<div style='width:100000px'><div style='width:calc(10000% + 1px)'>Too wide</div></div>",
    );
    let result = document.layout(800.0, 600.0, &mut |_, _, _, _| (1.0, 1.0));
    assert!(result.unwrap_err().contains("calc used value"));
}

#[test]
fn calc_fixture_renders_recursion_loops_percentages_and_scalar_line_height() {
    let mut document = Document::parse(
        "mantle://fixture/calc/index.html",
        include_str!("../../../fixtures/browser/calc/index.html"),
    )
    .unwrap();
    document
        .add_stylesheet(include_str!("../../../fixtures/browser/calc/style.css"))
        .unwrap();
    let ids = [
        "recursive-width",
        "loop-width",
        "standard-percent",
        "program-percent",
        "viewport-width",
        "scalar-line-height",
    ]
    .map(|name| document.find(name).unwrap());
    let output = scene(&mut document);
    for (id, expected) in ids[..5].iter().zip([168.0, 168.0, 368.0, 368.0, 384.0]) {
        let item = output
            .items
            .iter()
            .find(|item| item.id == *id && item.kind == "box")
            .unwrap();
        assert_eq!(item.content_rect[2], expected);
    }
    let scalar = output
        .items
        .iter()
        .find(|item| item.id == ids[5] && item.kind == "text")
        .unwrap();
    assert_eq!(scalar.line_height, 24.0);
    assert_eq!(output.calc_statistics.errors, 0, "{:?}", output.diagnostics);
}

#[test]
fn css_calc_zero_negative_lengths_and_fixed_intrinsic_heights_remain_well_defined() {
    let mut document = parse(
        r#"<style>
        body {margin:0} #parent {width:400px}
        #fixed {height:calc(100px);width:calc(0px);padding:calc(-2px);}
        #maximum {width:100px;max-width:calc(10% - 100px);height:1px}
        #margin {width:20px;height:calc(30px);margin-left:calc(-12px)}
        #text {font-size:16px;font-size:calc(0px);line-height:calc(0)}
        </style><div id=parent><div id=fixed></div><div id=maximum></div><div id=margin></div><p id=text>Zero lines</p></div>"#,
    );
    let ids = ["fixed", "maximum", "margin"].map(|name| document.find(name).unwrap());
    let output = scene(&mut document);
    let fixed = output.items.iter().find(|item| item.id == ids[0]).unwrap();
    assert_eq!(fixed.width, 0.0);
    assert_eq!(fixed.height, 100.0);
    let maximum = output.items.iter().find(|item| item.id == ids[1]).unwrap();
    assert_eq!(maximum.width, 0.0);
    let margin = output.items.iter().find(|item| item.id == ids[2]).unwrap();
    assert_eq!(margin.x, -12.0);
    assert_eq!(margin.height, 30.0);
    let text = output
        .items
        .iter()
        .find(|item| item.text == "Zero lines")
        .unwrap();
    assert_eq!(text.font_size, 16.0); // Retain engine's1pxminimumfont budget.
    assert_eq!(text.line_height, 0.0);
}

#[test]
fn css_calc_percent_padding_and_flex_gap_use_container_width() {
    let mut document = parse(
        r#"<style>
        body {margin:0} #row {display:flex;width:400px;padding:calc(10% - 20px);gap:calc(10% - 10px)}
        .child {width:50px;height:10px;flex-shrink:0}
        </style><div style="width:600px"><div id=row><div class=child id=first></div><div class=child id=second></div></div></div>"#,
    );
    let ids = ["row", "first", "second"].map(|name| document.find(name).unwrap());
    let output = scene(&mut document);
    let row = output.items.iter().find(|item| item.id == ids[0]).unwrap();
    let first = output.items.iter().find(|item| item.id == ids[1]).unwrap();
    let second = output.items.iter().find(|item| item.id == ids[2]).unwrap();
    assert_eq!(row.content_rect[2], 400.0);
    assert_eq!(first.x - row.x, 40.0); //10% of containing600px minus20px.
    assert_eq!(second.x - first.x - first.width, 30.0); //10% of row400px minus10px.
    assert_eq!(output.calc_statistics.errors, 0, "{:?}", output.diagnostics);
}
