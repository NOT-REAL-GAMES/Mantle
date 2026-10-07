use mantle_engine::{Document, PaintItem, Scene};

fn parse(html: &str) -> Document {
    Document::parse("https://example.test/checklist", html).unwrap()
}
fn layout(document: &mut Document, width: f32) -> Scene {
    document
        .layout(width, 600.0, &mut |text, size, _, available| {
            let natural = text.chars().count() as f32 * size * 0.5;
            (
                natural.min(available),
                (natural / available.max(1.0)).ceil().max(1.0) * size * 1.25,
            )
        })
        .unwrap()
}
fn item(scene: &Scene, id: u64) -> &PaintItem {
    scene
        .items
        .iter()
        .find(|item| item.id == id && item.kind != "text")
        .unwrap()
}

#[test]
fn checked_filter_uses_live_state_and_element_siblings() {
    let mut document = parse(
        r#"<style>
        #filter:checked ~ .results tr {display:none}
        #filter:checked ~ .results tr.missing {display:table-row}
        #filter + label {color:red}
        .results > table > tbody > tr > td {padding:4px}
        </style>
        <input id=filter type=checkbox checked> text <label for=filter>Missing only</label>
        <div class=results><table><tbody>
        <tr id=pass><td>Canvas</td><td>Yes</td></tr>
        <tr id=missing class=missing><td>Video</td><td>No</td></tr>
        </tbody></table></div>"#,
    );
    let filter = document.find("filter").unwrap();
    let pass = document.find("pass").unwrap();
    let missing = document.find("missing").unwrap();
    let scene = layout(&mut document, 430.0);
    assert_eq!(item(&scene, filter).kind, "checkbox");
    assert!(item(&scene, filter).checked);
    assert_eq!(item(&scene, filter).label, "Missing only");
    assert!(scene.items.iter().all(|item| item.id != pass));
    assert!(scene.items.iter().any(|item| item.id == missing));
    assert_eq!(
        scene
            .items
            .iter()
            .find(|item| item.text == "Missing only")
            .unwrap()
            .color,
        [1.0, 0.0, 0.0, 1.0]
    );
    document.web_set_checked(filter, false).unwrap();
    let scene = layout(&mut document, 430.0);
    assert!(!item(&scene, filter).checked);
    assert!(scene.items.iter().any(|item| item.id == pass));
    // A dirty checked property is independent of the default checked attribute.
    assert!(
        document
            .web_node(filter)
            .unwrap()
            .attributes
            .contains_key("checked")
    );
}

#[test]
fn child_and_sibling_combinators_do_not_match_arbitrary_descendants() {
    let mut document = parse(
        r#"<style>
        .a > .b {color:red} .a + .b {background:blue} .a ~ .c {padding:13px}
        </style><div class=a><p id=direct class=b>Direct</p><div><p id=nested class=b>Nested</p></div></div>
        whitespace <p id=adjacent class=b>Adjacent</p><div></div><p id=later class=c>Later</p>
        <div><p id=unrelated class=c>Unrelated</p></div>"#,
    );
    let direct = document.find("direct").unwrap();
    let nested = document.find("nested").unwrap();
    let adjacent = document.find("adjacent").unwrap();
    let later = document.find("later").unwrap();
    let unrelated = document.find("unrelated").unwrap();
    let scene = layout(&mut document, 800.0);
    assert_eq!(item(&scene, direct).color, [1.0, 0.0, 0.0, 1.0]);
    assert_ne!(item(&scene, nested).color, [1.0, 0.0, 0.0, 1.0]);
    assert_eq!(item(&scene, adjacent).background, [0.0, 0.0, 1.0, 1.0]);
    assert_eq!(
        item(&scene, later).content_rect[0] - item(&scene, later).x,
        13.0
    );
    assert_eq!(
        item(&scene, unrelated).content_rect[0] - item(&scene, unrelated).x,
        0.0
    );
}

#[test]
fn visibility_retains_layout_geometry_and_allows_visible_descendants() {
    let mut document = parse(
        r#"<style>body{margin:0} #hidden{visibility:hidden;height:100px}
        #revealed{visibility:visible} #after{height:20px}</style>
        <div id=hidden><button>Invisible button</button><p id=revealed>Visible descendant</p></div>
        <div id=after>After</div>"#,
    );
    let hidden = document.find("hidden").unwrap();
    let after = document.find("after").unwrap();
    let scene = layout(&mut document, 430.0);
    assert!(
        scene
            .items
            .iter()
            .all(|item| item.id != hidden && item.text != "Invisible button")
    );
    assert!(
        scene
            .items
            .iter()
            .any(|item| item.text == "Visible descendant")
    );
    assert_eq!(item(&scene, after).y, 100.0);
    assert!(
        document
            .relative_geometry("erel", "", hidden, [0.0, 0.0], [0.0, 0.0, 430.0, 600.0])
            .is_ok()
    );
}

#[test]
fn width_media_queries_recascade_on_resize_and_nest() {
    let mut document = parse(
        r#"<style>body{margin:0} #box{width:200px;height:20px}
        @media screen and (max-width:680px) {#box{width:100%}}
        @media (max-width:432px) {#box{width:90% !important}
            @media (min-width:400px) {#box{height:40px}}}
        @media print {#box{display:none}}
        </style><div id=box></div>"#,
    );
    let id = document.find("box").unwrap();
    assert_eq!(item(&layout(&mut document, 800.0), id).width, 200.0);
    assert_eq!(item(&layout(&mut document, 600.0), id).width, 600.0);
    let narrow = layout(&mut document, 430.0);
    assert_eq!(item(&narrow, id).width, 387.0);
    assert_eq!(item(&narrow, id).height, 40.0);
    assert_eq!(item(&layout(&mut document, 390.0), id).height, 20.0);
    assert!(
        narrow
            .diagnostics
            .iter()
            .any(|message| message.contains("media query"))
    );
}

#[test]
fn tables_share_columns_across_groups_and_span_headers() {
    let mut document = parse(
        r#"<style>body{margin:0} table{width:100%;border-spacing:0}
        th,td{padding:5px} .hidden{display:none}</style>
        <table id=table><thead><tr><th id=heading colspan=2>Features</th></tr></thead>
        <tbody><tr id=r1><td id=a>Long feature label with wrapping words</td><td id=b>Yes</td></tr>
        <tr id=r2><td id=c>Short</td><td id=d>No</td></tr>
        <tr class=hidden><td>Not visible</td><td>No</td></tr></tbody></table>"#,
    );
    let ids: Vec<_> = ["table", "heading", "a", "b", "c", "d", "r1", "r2"]
        .iter()
        .map(|id| document.find(id).unwrap())
        .collect();
    for width in [430.0, 800.0] {
        let scene = layout(&mut document, width);
        let nodes: Vec<_> = ids.iter().map(|id| item(&scene, *id)).collect();
        assert_eq!(nodes[1].width, nodes[0].width);
        assert_eq!(nodes[2].x, nodes[4].x);
        assert_eq!(nodes[3].x, nodes[5].x);
        assert_eq!(nodes[2].width, nodes[4].width);
        assert_eq!(nodes[3].width, nodes[5].width);
        assert!(nodes[3].x >= nodes[2].x + nodes[2].width - 1.0);
        assert!(nodes[3].x + nodes[3].width <= width + 1.0);
        assert!(nodes[7].y >= nodes[6].y + nodes[6].height - 1.0);
        assert!(scene.items.iter().all(|item| item.text != "Not visible"));
    }
}

#[test]
fn positioned_grade_does_not_grow_or_overlap_the_next_table_row() {
    let mut document = parse(
        r#"<style>body{margin:0} th{position:relative;height:44px}
        .grade{position:absolute;top:0;right:0;width:50px;height:44px}</style>
        <table><thead><tr id=head><th colspan=2>Features<div id=grade class=grade>0/10</div></th></tr></thead>
        <tbody><tr id=row><td>Canvas</td><td>No</td></tr></tbody></table>"#,
    );
    let heading = document.find("head").unwrap();
    let grade = document.find("grade").unwrap();
    let row = document.find("row").unwrap();
    let scene = layout(&mut document, 430.0);
    assert_eq!(item(&scene, heading).height, 44.0);
    assert_eq!(item(&scene, grade).y, item(&scene, heading).y);
    assert!(item(&scene, grade).x > 300.0);
    assert_eq!(item(&scene, row).y, 44.0);
}

#[test]
fn nested_absolute_grade_uses_positioned_cell_instead_of_empty_static_wrapper() {
    let mut document = parse(
        r#"<style>body{margin:0} th{position:relative;height:44px;padding:0}
        .grade{position:absolute;top:0;right:0;width:50px;height:44px}
        .grade span{display:block;height:100%;line-height:44px}</style>
        <table><thead><tr id=head><th colspan=2>Features<div id=wrapper><div id=grade class=grade><span>0/5</span></div></div></th></tr></thead>
        <tbody><tr id=row><td>Parser</td><td>No</td></tr></tbody></table>"#,
    );
    let heading = document.find("head").unwrap();
    let wrapper = document.find("wrapper").unwrap();
    let grade = document.find("grade").unwrap();
    let row = document.find("row").unwrap();
    for width in [430.0, 800.0] {
        let scene = layout(&mut document, width);
        assert_eq!(item(&scene, grade).y, item(&scene, heading).y);
        assert_eq!(item(&scene, grade).height, 44.0);
        assert_eq!(item(&scene, row).y, 44.0);
        assert_eq!(item(&scene, grade).x + item(&scene, grade).width, width);
        assert_eq!(document.web_node(grade).unwrap().parent, Some(wrapper));
    }
}

#[test]
fn skipped_static_ancestors_preserve_percent_bases_inheritance_and_dom_paint_order() {
    let mut document = parse(
        r#"<style>body{margin:0} #outer{position:relative;width:400px;height:200px}
        #wrapper{margin-left:100px;padding-top:60px;width:100px;color:red}
        #target{position:absolute;right:5%;top:10%;width:25%;height:50%}
        #later{height:10px;background:blue}</style>
        <div id=outer><div id=wrapper><div id=target>Overlay</div></div><div id=later>Later</div></div>"#,
    );
    let wrapper = document.find("wrapper").unwrap();
    let target = document.find("target").unwrap();
    let later = document.find("later").unwrap();
    let scene = layout(&mut document, 800.0);
    let positioned = item(&scene, target);
    assert_eq!(
        [
            positioned.x,
            positioned.y,
            positioned.width,
            positioned.height
        ],
        [280.0, 20.0, 100.0, 100.0]
    );
    assert_eq!(positioned.color, [1.0, 0.0, 0.0, 1.0]);
    assert_eq!(document.web_node(target).unwrap().parent, Some(wrapper));
    assert!(
        scene
            .items
            .iter()
            .position(|item| item.id == target)
            .unwrap()
            < scene
                .items
                .iter()
                .position(|item| item.id == later)
                .unwrap()
    );
    let rect = document
        .web_bounds(target, [0.0, 0.0, 800.0, 600.0])
        .unwrap();
    assert_eq!(rect, [280.0, 20.0, 100.0, 100.0]);
}

#[test]
fn nearest_relative_wrapper_remains_the_absolute_containing_block() {
    let mut document = parse(
        r#"<style>body{margin:0} #outer{position:relative;width:400px;height:200px}
        #wrapper{position:relative;width:100px;height:80px;margin-left:60px;top:10px}
        #static{padding-top:40px;width:30px}
        #target{position:absolute;bottom:0;right:0;width:50%;height:25%}</style>
        <div id=outer><div id=wrapper><div id=static><div id=target>Badge</div></div></div></div>"#,
    );
    let target = document.find("target").unwrap();
    let wrapper = document.find("wrapper").unwrap();
    let scene = layout(&mut document, 800.0);
    let positioned = item(&scene, target);
    let parent = item(&scene, wrapper);
    assert_eq!([positioned.width, positioned.height], [50.0, 20.0]);
    assert_eq!(positioned.x + positioned.width, parent.x + parent.width);
    assert_eq!(positioned.y + positioned.height, parent.y + parent.height);
}

#[test]
fn skipped_static_ancestor_auto_position_is_diagnosed() {
    let mut document = parse(
        "<div style='position:relative'><div><div style='position:absolute;right:0'>Auto axis</div></div></div>",
    );
    let scene = layout(&mut document, 430.0);
    assert!(
        scene
            .diagnostics
            .iter()
            .any(|message| message.contains("hypothetical static positioning"))
    );
}

#[test]
fn reparented_nodes_inherit_from_newer_parents() {
    let mut document =
        parse("<div id=old><p id=child>Child</p></div><div id=new style='color:red'></div>");
    let child = document.find("child").unwrap();
    let new_parent = document.find("new").unwrap();
    document.web_insert(new_parent, child, None).unwrap();
    let scene = layout(&mut document, 430.0);
    assert_eq!(item(&scene, child).color, [1.0, 0.0, 0.0, 1.0]);
}

#[test]
fn javascript_enabled_pages_do_not_paint_noscript_fallback() {
    let mut document =
        parse("<noscript><h2>Enable JavaScript</h2></noscript><p id=result>Real result</p>");
    let scene = layout(&mut document, 640.0);
    assert!(
        scene
            .items
            .iter()
            .all(|item| !item.text.contains("Enable JavaScript"))
    );
    assert!(scene.items.iter().any(|item| item.text == "Real result"));
}

#[test]
fn repeated_rows_share_ancestor_matching_work_with_a_bounded_prefix_cache() {
    let rows = "<tr><th><div><span>Name</span></div></th><td><div><span>No</span></div></td></tr>"
        .repeat(400);
    let mut document = parse(&format!(
        "<style>.results table tbody tr th div span {{color:red}} .results table tbody tr td div span {{color:blue}}</style><main class=results><table><tbody>{rows}</tbody></table></main>"
    ));
    let scene = layout(&mut document, 640.0);
    assert!(scene.items.iter().any(|item| item.text == "No"));
    let statistics = document.css_statistics();
    assert!(statistics.prefix_cache_hits > 500, "{statistics:?}");
    assert!(statistics.prefix_cache_entries <= 32768);
    assert!(statistics.matching_work_units < 100_000, "{statistics:?}");
}

#[test]
fn admitted_png_data_urls_and_intrinsic_sizes_drive_image_layout_only() {
    let png = "data:image/png;base64,AA==";
    let mut document = parse(&format!(
        "<img id=natural src='{png}'><img id=scaled src='{png}' width=20><a id=link href='{png}'>Link</a><script src='{png}'></script>"
    ));
    let natural = document.find("natural").unwrap();
    let scaled = document.find("scaled").unwrap();
    document.web_image_size(natural, 8, 4).unwrap();
    document.web_image_size(scaled, 8, 4).unwrap();
    assert!(document.web_image_size(natural, 4000, 4000).is_err());
    let resources = document.resources();
    assert_eq!(
        resources
            .iter()
            .filter(|r| r.url == png && r.kind == "image")
            .count(),
        2
    );
    assert!(resources.iter().all(|r| r.kind != "javascript"));
    let scene = layout(&mut document, 640.0);
    let first = item(&scene, natural);
    let second = item(&scene, scaled);
    assert_eq!(first.src, png);
    assert_eq!((first.width, first.height), (8.0, 4.0));
    assert_eq!((second.width, second.height), (20.0, 10.0));
    assert!(item(&scene, document.find("link").unwrap()).href.is_empty());
}
