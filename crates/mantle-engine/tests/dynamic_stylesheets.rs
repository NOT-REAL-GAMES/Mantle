use mantle_engine::{Document, EngineErrorKind, classify_error};

fn layout(d: &mut Document, width: f32) -> mantle_engine::Scene {
    d.layout(width, 480.0, &mut |text, size, _, available| {
        ((text.len() as f32 * size * 0.5).min(available), size)
    })
    .unwrap()
}
fn color(d: &mut Document) -> [f32; 4] {
    layout(d, 640.0)
        .items
        .iter()
        .find(|i| i.text == "Target")
        .unwrap()
        .color
}
fn style(d: &mut Document, css: &str) -> u64 {
    let s = d.web_create("style", "").unwrap();
    d.web_set_text(s, css).unwrap();
    s
}
fn head(d: &Document) -> u64 {
    d.web_query_selector(d.web_root(), "head", true).unwrap()[0]
}
const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
const BLUE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

#[test]
fn generated_sheets_follow_attachment_text_edits_and_removal() {
    let mut d = Document::parse("https://example.test/", "<p id=target>Target</p>").unwrap();
    let baseline = color(&mut d);
    let parent = head(&d);
    let s = style(&mut d, "#target {color:red}");
    assert_eq!(color(&mut d), baseline);
    d.web_insert(parent, s, None).unwrap();
    assert_eq!(color(&mut d), RED);
    d.web_set_text(s, "#target {color:blue}").unwrap();
    assert_eq!(color(&mut d), BLUE);
    let text = d.web_node(s).unwrap().children[0];
    d.web_set_text(text, "#target {color:red}").unwrap();
    assert_eq!(color(&mut d), RED);
    d.web_remove(parent, s).unwrap();
    assert_eq!(color(&mut d), baseline);
    d.web_insert(parent, s, None).unwrap();
    assert_eq!(color(&mut d), RED);
}

#[test]
fn cascade_uses_tree_order_after_reorder_and_batch_subtree_changes() {
    let mut d = Document::parse("https://example.test/", "<style id=a>#target{color:red}</style><style id=b>#target{color:blue}</style><p id=target>Target</p>").unwrap();
    let (a, b, parent) = (d.find("a").unwrap(), d.find("b").unwrap(), head(&d));
    assert_eq!(color(&mut d), BLUE);
    d.web_insert(parent, a, None).unwrap();
    assert_eq!(color(&mut d), RED);
    d.web_insert_many(parent, &[a, b], None, false, true)
        .unwrap();
    assert_eq!(color(&mut d), BLUE);
    d.web_insert_many(parent, &[], None, false, true).unwrap();
    assert_ne!(color(&mut d), BLUE);
    let container = d.web_create("div", "").unwrap();
    d.web_insert(container, b, None).unwrap();
    d.web_insert(parent, container, None).unwrap();
    assert_eq!(color(&mut d), BLUE);
    d.web_remove(parent, container).unwrap();
    assert_ne!(color(&mut d), BLUE);
}

#[test]
fn stylesheet_type_media_and_parser_frontier_are_live() {
    let mut d = Document::parse("https://example.test/", "<style id=a>#target{color:red}</style><script id=script></script><style id=b>#target{color:blue}</style><p id=target>Target</p>").unwrap();
    let b = d.find("b").unwrap();
    assert_eq!(color(&mut d), BLUE);
    d.web_set_attribute(b, "type", Some("text/plain")).unwrap();
    assert_eq!(color(&mut d), RED);
    d.web_set_attribute(b, "type", Some("TEXT/CSS")).unwrap();
    d.web_set_attribute(b, "media", Some("(min-width: 700px)"))
        .unwrap();
    assert_eq!(color(&mut d), RED);
    assert_eq!(
        layout(&mut d, 800.0)
            .items
            .iter()
            .find(|i| i.text == "Target")
            .unwrap()
            .color,
        BLUE
    );
    d.web_set_attribute(b, "media", Some("screen { } @media all"))
        .unwrap();
    assert_eq!(color(&mut d), RED);
    d.web_set_attribute(b, "media", None).unwrap();
    d.begin_parser_script(d.find("script").unwrap()).unwrap();
    let text = d.web_create("p", "").unwrap();
    d.web_set_attribute(text, "id", Some("target")).unwrap();
    d.web_set_text(text, "Target").unwrap();
    let html = d.web_query_selector(d.web_root(), "html", true).unwrap()[0];
    d.web_insert(html, text, None).unwrap();
    assert_eq!(color(&mut d), RED);
    d.finish_parser().unwrap();
    assert_eq!(color(&mut d), BLUE);
}

#[test]
fn loaded_link_rules_follow_ownership_order_and_current_href() {
    let mut d=Document::parse("https://example.test/", "<link id=link rel=stylesheet type='text/css; charset=utf-8' href='/base.css'><style id=inline>#target{color:blue}</style><p id=target>Target</p>").unwrap();
    d.add_stylesheet_for("https://example.test/base.css", "#target{color:red}")
        .unwrap();
    assert_eq!(color(&mut d), BLUE);
    let link = d.find("link").unwrap();
    let parent = head(&d);
    d.web_insert(parent, link, None).unwrap();
    assert_eq!(color(&mut d), RED);
    d.web_remove(parent, link).unwrap();
    assert_eq!(color(&mut d), BLUE);
    d.web_insert(parent, link, None).unwrap();
    d.web_set_attribute(link, "href", Some("/other.css"))
        .unwrap();
    assert_eq!(color(&mut d), BLUE);
    d.web_set_attribute(link, "href", Some("/base.css"))
        .unwrap();
    assert_eq!(color(&mut d), RED);
}

#[test]
fn style_element_uses_direct_child_text_without_nested_element_text() {
    let mut d = Document::parse("https://example.test/", "<p id=target>Target</p>").unwrap();
    let baseline = color(&mut d);
    let parent = head(&d);
    let s = style(&mut d, "");
    let child = d.web_create("span", "").unwrap();
    d.web_set_text(child, "#target{color:red}").unwrap();
    d.web_insert(s, child, None).unwrap();
    d.web_insert(parent, s, None).unwrap();
    assert_eq!(color(&mut d), baseline);
    let text = d.web_create("#text", "#target{color:blue}").unwrap();
    d.web_insert(s, text, None).unwrap();
    assert_eq!(color(&mut d), BLUE);
}

#[test]
fn fragment_sheets_and_deep_clones_follow_the_connected_tree() {
    let mut d = Document::parse(
        "https://example.test/",
        "<div id=container></div><p id=target>Target</p>",
    )
    .unwrap();
    let container = d.find("container").unwrap();
    let baseline = color(&mut d);
    d.web_set_inner_html(container, "<style>#target{color:blue}</style>")
        .unwrap();
    assert_eq!(color(&mut d), BLUE);
    let copy = d.web_clone(container, true).unwrap();
    d.web_set_inner_html(container, "").unwrap();
    assert_eq!(color(&mut d), baseline);
    let body = d.web_query_selector(d.web_root(), "body", true).unwrap()[0];
    d.web_insert(body, copy, None).unwrap();
    assert_eq!(color(&mut d), BLUE);
    d.web_remove(body, copy).unwrap();
    assert_eq!(color(&mut d), baseline);
}

#[test]
fn dynamic_css_and_inline_attribute_bytes_cannot_bypass_document_css_quota() {
    let mut d = Document::parse("https://example.test/", "<p id=target>Target</p>").unwrap();
    let parent = head(&d);
    for _ in 0..4 {
        let s = style(&mut d, &" ".repeat(60_000));
        d.web_insert(parent, s, None).unwrap();
    }
    let target = d.find("target").unwrap();
    d.web_set_attribute(target, "style", Some(&" ".repeat(30_000)))
        .unwrap();
    let error = d
        .layout(640.0, 480.0, &mut |_, _, _, _| (0.0, 0.0))
        .unwrap_err();
    assert_eq!(classify_error(&error), EngineErrorKind::Resource);
    d.web_set_attribute(target, "style", None).unwrap();
    assert!(d.layout(640.0, 480.0, &mut |_, _, _, _| (0.0, 0.0)).is_ok());
}

#[test]
fn external_sheet_admission_uses_inline_attributes_after_edits_before_layout() {
    let mut html = "<link rel=stylesheet href='/base.css'><p id=target>Target</p>".to_string();
    for i in 0..4 {
        html.push_str(&format!(
            "<div id=a{i} style='{}'></div>",
            " ".repeat(60_000)
        ));
    }
    let mut d = Document::parse("https://example.test/", &html).unwrap();
    for i in 0..4 {
        d.web_set_attribute(d.find(&format!("a{i}")).unwrap(), "style", None)
            .unwrap();
    }
    let source = format!("{}#target{{color:blue}}", " ".repeat(30_000));
    d.add_stylesheet_for("https://example.test/base.css", &source)
        .unwrap();
    assert_eq!(color(&mut d), BLUE);
}
