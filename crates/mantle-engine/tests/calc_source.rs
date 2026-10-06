use mantle_engine::{Document, Scene};

fn layout(document: &mut Document) -> Scene {
    document
        .layout_styled(800.0, 600.0, &mut |_, _, width| (width.min(10.0), 16.0))
        .unwrap()
}

#[test]
fn external_calc_line_comment_cannot_close_its_rule_or_add_a_declaration() {
    let mut document = Document::parse(
        "https://example.test/index.html",
        "<!doctype html><link rel=stylesheet href=style.css><p id=target>Target</p><div id=next>Next rule</div>",
    )
    .unwrap();
    document
        .add_stylesheet_for(
            "https://example.test/style.css",
            "p { width:calc({ // } ); color:red; 💻\n return css.px(25); }); height:40px; color:blue; } div {height:7px}",
        )
        .unwrap();
    let target = document.find("target").unwrap();
    let next = document.find("next").unwrap();
    let scene = layout(&mut document);
    let target = scene
        .items
        .iter()
        .find(|item| item.id == target && item.kind == "box")
        .unwrap();
    assert_eq!((target.width, target.height), (25.0, 40.0));
    assert_eq!(target.color, [0.0, 0.0, 1.0, 1.0]);
    assert_eq!(
        scene
            .items
            .iter()
            .find(|item| item.id == next && item.kind == "box")
            .unwrap()
            .height,
        7.0
    );
    assert!(scene.diagnostics.is_empty(), "{:?}", scene.diagnostics);
}

#[test]
fn inline_calc_line_comments_and_quoted_delimiters_preserve_following_properties() {
    let mut document = Document::parse(
        "https://example.test/index.html",
        r#"<!doctype html><p style='width:calc({ // } ); color:red;
        let text = "quote: \" }); https://example.test/";
        /* } ); color:green; */
        if (text == "quote: \" }); https://example.test/") { return css.px(27); }
        return css.px(2);
        }); height:40px; color:blue;'>Target</p>"#,
    )
    .unwrap();
    let scene = layout(&mut document);
    let target = scene
        .items
        .iter()
        .find(|item| item.kind == "box" && item.width == 27.0)
        .unwrap();
    assert_eq!(target.height, 40.0);
    assert_eq!(target.color, [0.0, 0.0, 1.0, 1.0]);
    assert!(scene.diagnostics.is_empty(), "{:?}", scene.diagnostics);
}
