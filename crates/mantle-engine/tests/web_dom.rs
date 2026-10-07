use mantle_engine::Document;

fn document(html: &str) -> Document {
    Document::parse("https://example.test/dom", html).unwrap()
}
fn layout(document: &mut Document) {
    document
        .layout(640.0, 480.0, &mut |text, size, _, width| {
            ((text.len() as f32 * size * 0.5).min(width), size * 1.25)
        })
        .unwrap();
}

#[test]
fn detached_subtree_keeps_identity_and_can_be_reinserted() {
    let mut doc = document("<div id=a><span id=b><b id=c>child</b></span></div><div id=d></div>");
    let a = doc.find("a").unwrap();
    let b = doc.find("b").unwrap();
    let c = doc.find("c").unwrap();
    let d = doc.find("d").unwrap();
    doc.web_remove(a, b).unwrap();
    assert!(!doc.web_is_connected(b));
    assert!(!doc.web_is_connected(c));
    assert_eq!(doc.web_node(b).unwrap().parent, None);
    assert_eq!(doc.web_node(c).unwrap().parent, Some(b));
    assert_eq!(doc.web_text(b).unwrap(), "child");
    assert_eq!(doc.find("b"), None);
    assert_eq!(
        doc.web_bounds(b, [0.0, 0.0, 640.0, 480.0]).unwrap(),
        [0.0; 4]
    );
    doc.web_insert(d, b, None).unwrap();
    assert_eq!(doc.find("c"), Some(c));
    assert_eq!(doc.web_node(b).unwrap().parent, Some(d));
    assert!(doc.web_is_connected(c));
}

#[test]
fn typed_set_text_retires_ui_handles_but_preserves_javascript_subtree() {
    let mut doc = document("<div id=a><span id=b><b id=c>old</b></span></div><div id=d></div>");
    let a = doc.find("a").unwrap();
    let b = doc.find("b").unwrap();
    let c = doc.find("c").unwrap();
    let d = doc.find("d").unwrap();
    doc.set_text(a, "new").unwrap();
    assert!(doc.set_text(b, "typed stale").is_err());
    assert_eq!(doc.web_text(b).unwrap(), "old");
    assert_eq!(doc.web_node(c).unwrap().parent, Some(b));
    doc.web_insert(d, b, None).unwrap();
    doc.web_set_attribute(c, "title", Some("retained")).unwrap();
    layout(&mut doc);
    assert!(doc.web_bounds(b, [0.0, 0.0, 640.0, 480.0]).unwrap()[2] > 0.0);
    assert!(doc.set_text(b, "still stale").is_err());
    assert_eq!(doc.web_text(a).unwrap(), "new");
}

#[test]
fn web_text_content_detaches_children_and_creates_one_text_node() {
    let mut doc = document("<div id=a><span id=b>old</span></div>");
    let a = doc.find("a").unwrap();
    let b = doc.find("b").unwrap();
    doc.web_set_text(a, "plain <text>").unwrap();
    let children = doc.web_node(a).unwrap().children;
    assert_eq!(children.len(), 1);
    assert_eq!(doc.web_node(children[0]).unwrap().tag, "#text");
    assert_eq!(doc.web_text(a).unwrap(), "plain <text>");
    assert_eq!(doc.web_node(b).unwrap().parent, None);
    assert_eq!(doc.web_text(b).unwrap(), "old");
    doc.web_set_text(a, "").unwrap();
    assert!(doc.web_node(a).unwrap().children.is_empty());
    assert_eq!(doc.web_node(children[0]).unwrap().parent, None);
}

#[test]
fn fragment_parser_uses_actual_table_and_row_context() {
    let mut doc = document("<table id=t><tbody id=b><tr id=old><td>old</td></tr></tbody></table>");
    let table = doc.find("t").unwrap();
    let body = doc.find("b").unwrap();
    let old = doc.find("old").unwrap();
    doc.web_set_inner_html(body, "<tr id=new><td>A</td><td>B</td></tr>")
        .unwrap();
    let row = doc.find("new").unwrap();
    assert_eq!(doc.web_node(row).unwrap().parent, Some(body));
    assert_eq!(doc.web_node(old).unwrap().parent, None);
    assert_eq!(doc.web_text(old).unwrap(), "old");
    let cells = doc.web_elements(row, "td").unwrap();
    assert_eq!(cells.len(), 2);
    doc.web_set_inner_html(row, "<td colspan=2>C</td>").unwrap();
    assert_eq!(doc.web_elements(row, "td").unwrap().len(), 1);
    assert_eq!(doc.web_node(cells[0]).unwrap().parent, None);
    doc.web_set_inner_html(table, "<tr><td>D</td></tr>")
        .unwrap();
    let child = doc.web_node(table).unwrap().children[0];
    assert_eq!(doc.web_node(child).unwrap().tag, "tbody");
    assert_eq!(doc.web_text(table).unwrap(), "D");
}

#[test]
fn failed_tree_mutations_leave_both_parents_unchanged() {
    let mut doc =
        document("<div id=a><span id=b>text</span></div><div id=c><p id=d>other</p></div>");
    let a = doc.find("a").unwrap();
    let b = doc.find("b").unwrap();
    let c = doc.find("c").unwrap();
    let d = doc.find("d").unwrap();
    let a_children = doc.web_node(a).unwrap().children;
    let c_children = doc.web_node(c).unwrap().children;
    assert!(doc.web_insert(b, a, None).unwrap_err().contains("cycle"));
    assert!(doc.web_insert(c, b, Some(a)).is_err());
    assert!(doc.web_remove(c, b).is_err());
    assert!(doc.web_insert(a, doc.web_root(), None).is_err());
    assert!(doc.web_set_inner_html(a, &"x".repeat(65 * 1024)).is_err());
    assert!(doc.web_set_text(a, &"x".repeat(65 * 1024)).is_err());
    assert!(doc.web_set_attribute(a, "bad name", Some("x")).is_err());
    assert_eq!(doc.web_node(a).unwrap().children, a_children);
    assert_eq!(doc.web_node(c).unwrap().children, c_children);
    assert_eq!(doc.web_node(b).unwrap().parent, Some(a));
    assert_eq!(doc.web_node(d).unwrap().parent, Some(c));
    doc.web_insert(a, b, Some(b)).unwrap();
    assert_eq!(doc.web_node(a).unwrap().children, a_children);
}

#[test]
fn depth_rejection_happens_before_detaching_old_children() {
    let mut doc = document("<div id=root>initial</div><div id=other>other</div>");
    let root = doc.find("root").unwrap();
    let other = doc.find("other").unwrap();
    let mut deepest = root;
    loop {
        let child = doc.web_create("div", "").unwrap();
        match doc.web_insert(deepest, child, None) {
            Ok(()) => deepest = child,
            Err(error) => {
                assert!(error.contains("depth"));
                assert_eq!(doc.web_node(child).unwrap().parent, None);
                break;
            }
        }
    }
    let old_parent = doc.web_node(other).unwrap().parent;
    assert!(
        doc.web_insert(deepest, other, None)
            .unwrap_err()
            .contains("depth")
    );
    assert_eq!(doc.web_node(other).unwrap().parent, old_parent);
    let old = doc.web_node(deepest).unwrap().children;
    assert!(
        doc.web_set_text(deepest, "new")
            .unwrap_err()
            .contains("depth")
    );
    assert!(
        doc.web_set_inner_html(deepest, "<b>new</b>")
            .unwrap_err()
            .contains("depth")
    );
    assert_eq!(doc.web_node(deepest).unwrap().children, old);
}

#[test]
fn checked_attribute_and_dirty_live_property_are_independent() {
    let mut doc =
        document("<input id=a type=checkbox checked><input id=b type=checkbox><input id=c>");
    let a = doc.find("a").unwrap();
    let b = doc.find("b").unwrap();
    let c = doc.find("c").unwrap();
    assert!(doc.web_node(a).unwrap().checked);
    doc.web_set_attribute(a, "checked", None).unwrap();
    assert!(!doc.web_node(a).unwrap().checked);
    doc.web_set_attribute(a, "checked", Some("")).unwrap();
    assert!(doc.web_node(a).unwrap().checked);
    doc.web_set_checked(a, false).unwrap();
    doc.web_set_attribute(a, "checked", Some("checked"))
        .unwrap();
    assert!(!doc.web_node(a).unwrap().checked);
    assert!(doc.web_node(a).unwrap().attributes.contains_key("checked"));
    doc.web_set_checked(b, true).unwrap();
    assert!(doc.web_node(b).unwrap().checked);
    assert!(!doc.web_node(b).unwrap().attributes.contains_key("checked"));
    assert!(doc.web_set_checked(c, true).is_err());
    let clone = doc.web_clone(b, false).unwrap();
    assert!(doc.web_node(clone).unwrap().checked);
}

#[test]
fn foreign_document_ids_are_rejected_without_mutation() {
    let mut one = document("<div id=a>one</div>");
    let two = document("<div id=b>two</div>");
    let a = one.find("a").unwrap();
    let b = two.find("b").unwrap();
    assert!(one.web_node(b).is_err());
    assert!(one.web_insert(a, b, None).is_err());
    assert!(one.web_insert(b, a, None).is_err());
    assert!(one.web_set_text(b, "bad").is_err());
    assert!(one.web_clone(b, true).is_err());
    assert!(!one.web_is_connected(b));
    assert_eq!(one.web_text(a).unwrap(), "one");
}

#[test]
fn cloning_preserves_structure_without_parent_or_action_listener_state() {
    let mut doc = document("<div id=a><span id=b>text</span></div>");
    let a = doc.find("a").unwrap();
    let b = doc.find("b").unwrap();
    doc.web_set_clickable(a, true).unwrap();
    let clone = doc.web_clone(a, true).unwrap();
    assert_ne!(clone, a);
    assert_eq!(doc.web_node(clone).unwrap().parent, None);
    assert_eq!(doc.web_text(clone).unwrap(), "text");
    let child = doc.web_node(clone).unwrap().children[0];
    assert_ne!(child, b);
    assert_eq!(doc.web_node(child).unwrap().parent, Some(clone));
    doc.web_set_text(child, "changed").unwrap();
    assert_eq!(doc.web_text(a).unwrap(), "text");
    assert_eq!(doc.web_text(clone).unwrap(), "changed");
    let parent = doc.web_node(a).unwrap().parent.unwrap();
    doc.web_insert(parent, clone, None).unwrap();
    let scene = doc
        .layout(640.0, 480.0, &mut |_, size, _, _| (40.0, size * 1.25))
        .unwrap();
    assert!(
        scene
            .items
            .iter()
            .any(|item| item.id == a && item.clickable)
    );
    assert!(
        scene
            .items
            .iter()
            .filter(|item| item.id == clone)
            .all(|item| !item.clickable)
    );
    assert!(doc.web_clone(doc.web_root(), true).is_err());
}

#[test]
fn inner_html_serializes_current_children_with_escaping_and_void_elements() {
    let mut doc =
        document("<div id=a><p title='a&amp;&quot;b'>A&lt;B &amp; C</p><br><input value=x></div>");
    let a = doc.find("a").unwrap();
    assert_eq!(
        doc.web_inner_html(a).unwrap(),
        "<p title=\"a&amp;&quot;b\">A&lt;B &amp; C</p><br><input value=\"x\">"
    );
    doc.web_set_inner_html(a, "<script>if (a < b && c > d) {}</script>")
        .unwrap();
    assert_eq!(
        doc.web_inner_html(a).unwrap(),
        "<script>if (a < b && c > d) {}</script>"
    );
}

#[test]
fn parser_frontier_hides_future_dom_and_styles_until_resumed() {
    let mut doc = document(
        "<head><style>p {color:red}</style><script id=first>var x=1;</script><style>p {color:blue}</style></head><body><p id=future>Later</p><script id=last></script></body>",
    );
    let first = doc.find("first").unwrap();
    let last = doc.find("last").unwrap();
    let future = doc.find("future").unwrap();
    let html = doc.web_elements(doc.web_root(), "html").unwrap()[0];
    let head = doc.web_elements(html, "head").unwrap()[0];
    doc.begin_parser_script(first).unwrap();
    assert!(doc.find("future").is_none());
    assert!(doc.web_elements(html, "body").unwrap().is_empty());
    assert_eq!(doc.web_node(head).unwrap().children.len(), 2);
    assert_eq!(doc.web_text(first).unwrap(), "var x=1;");
    assert!(doc.web_node(future).is_err());
    assert!(!doc.element_exists(future));
    let probe = doc.web_create("p", "").unwrap();
    doc.web_set_text(probe, "probe").unwrap();
    doc.web_insert(html, probe, None).unwrap();
    let scene = doc
        .layout(640.0, 480.0, &mut |_, size, _, _| (40.0, size * 1.25))
        .unwrap();
    assert_eq!(
        scene
            .items
            .iter()
            .find(|item| item.id == probe)
            .unwrap()
            .color,
        [1.0, 0.0, 0.0, 1.0]
    );
    assert!(scene.items.iter().all(|item| item.id != future));
    doc.begin_parser_script(last).unwrap();
    assert_eq!(doc.find("future"), Some(future));
    let scene = doc
        .layout(640.0, 480.0, &mut |_, size, _, _| (40.0, size * 1.25))
        .unwrap();
    assert_eq!(
        scene
            .items
            .iter()
            .find(|item| item.id == probe)
            .unwrap()
            .color,
        [0.0, 0.0, 1.0, 1.0]
    );
    doc.finish_parser().unwrap();
    assert!(doc.web_is_connected(future));
}

#[test]
fn parser_future_children_follow_script_mutations_and_are_not_cloned_early() {
    let mut doc = document(
        "<div id=a>before<script id=first></script><span id=future>later</span><script id=last></script></div>",
    );
    let a = doc.find("a").unwrap();
    let first = doc.find("first").unwrap();
    let last = doc.find("last").unwrap();
    let future = doc.find("future").unwrap();
    doc.begin_parser_script(first).unwrap();
    let clone = doc.web_clone(a, true).unwrap();
    assert_eq!(doc.web_elements(clone, "span").unwrap().len(), 0);
    doc.web_set_text(a, "new").unwrap();
    assert_eq!(doc.web_text(a).unwrap(), "new");
    assert!(doc.web_inner_html(a).unwrap().contains("new"));
    doc.begin_parser_script(last).unwrap();
    assert_eq!(doc.web_text(a).unwrap(), "newlater");
    assert_eq!(doc.web_node(future).unwrap().parent, Some(a));
    assert_eq!(doc.web_node(first).unwrap().parent, None);
    doc.finish_parser().unwrap();
    let children = doc.web_node(a).unwrap().children;
    assert_eq!(doc.web_node(children[0]).unwrap().tag, "#text");
    assert_eq!(children[1], future);
}

#[test]
fn dom_text_content_does_not_insert_layout_line_breaks() {
    let doc = document("<div id=a>one<br>two<p>three</p><span>four</span></div>");
    assert_eq!(
        doc.web_text(doc.find("a").unwrap()).unwrap(),
        "onetwothreefour"
    );
}

#[test]
fn mutation_accounting_does_not_rescan_the_growing_detached_arena() {
    let mut doc = document("");
    doc.take_web_work_units();
    for _ in 0..4000 {
        let node = doc.web_create("div", "").unwrap();
        doc.web_set_attribute(node, "data", Some("x")).unwrap();
        doc.web_set_text(node, "value").unwrap();
    }
    assert_eq!(doc.retained_dom_bytes(), 40_000);
    let work = doc.take_web_work_units();
    assert!(
        work < 100_000,
        "mutation admission rescanned the arena: {work}"
    );
}

#[test]
fn detached_text_stays_charged_and_replacement_recovers_only_its_own_bytes() {
    let mut doc = document("");
    let block = "x".repeat(64 * 1024);
    let mut nodes = vec![];
    for _ in 0..32 {
        nodes.push(doc.web_create("#text", &block).unwrap());
    }
    assert_eq!(doc.retained_dom_bytes(), 2 * 1024 * 1024);
    assert!(doc.web_create("#text", "x").unwrap_err().contains("2 MiB"));
    doc.web_set_text(nodes[0], &"y".repeat(64 * 1024)).unwrap();
    assert_eq!(doc.retained_dom_bytes(), 2 * 1024 * 1024);
    assert!(
        doc.web_set_text(nodes[0], &"z".repeat(64 * 1024 + 1))
            .is_err()
    );
    assert_eq!(doc.web_text(nodes[0]).unwrap(), "y".repeat(64 * 1024));
    assert_eq!(doc.retained_dom_bytes(), 2 * 1024 * 1024);
    doc.web_set_text(nodes[0], "").unwrap();
    let target = doc.web_create("div", "").unwrap();
    doc.web_set_attribute(target, "data", Some("present"))
        .unwrap();
    let before = doc.retained_dom_bytes();
    assert!(
        doc.web_set_inner_html(target, &format!("<b>{block}</b>"))
            .is_err()
    );
    assert_eq!(doc.retained_dom_bytes(), before);
    assert!(doc.web_node(target).unwrap().children.is_empty());
    doc.web_set_attribute(target, "data", None).unwrap();
    assert_eq!(doc.retained_dom_bytes(), 31 * 64 * 1024);
}

#[test]
fn retained_bytes_follow_typed_and_web_mutations_fragments_and_clones() {
    let mut doc = document("<div id=a><span>old</span></div><input id=i>");
    let a = doc.find("a").unwrap();
    let input = doc.find("i").unwrap();
    assert_eq!(doc.retained_dom_bytes(), 9);
    doc.set_class(a, "x").unwrap();
    doc.set_class(a, "yz").unwrap();
    assert_eq!(doc.retained_dom_bytes(), 16);
    doc.set_text(a, "new").unwrap();
    assert_eq!(doc.retained_dom_bytes(), 19); // old span remains detached
    doc.web_set_text(a, "web").unwrap();
    assert_eq!(doc.retained_dom_bytes(), 19);
    doc.web_set_inner_html(a, "<b title=b>q</b>").unwrap();
    assert_eq!(doc.retained_dom_bytes(), 26); // previous text node stays alive
    let copy = doc.web_clone(a, true).unwrap();
    assert_eq!(doc.retained_dom_bytes(), 43);
    doc.web_set_attribute(copy, "ID", None).unwrap();
    assert_eq!(doc.retained_dom_bytes(), 40);
    doc.set_value(input, "input").unwrap();
    doc.set_value(input, "").unwrap();
    assert_eq!(doc.retained_dom_bytes(), 40); // empty live value adds no content attribute
}
