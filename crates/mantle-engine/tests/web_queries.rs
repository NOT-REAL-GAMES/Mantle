use mantle_engine::{Document, EngineErrorKind, classify_error};
fn doc(source: &str) -> Document {
    Document::parse("https://example.test/", source).unwrap()
}
fn query(d: &Document, root: u64, selector: &str) -> Vec<u64> {
    d.web_query_selector(root, selector, false).unwrap()
}

#[test]
fn queries_handle_attribute_operators_lists_combinators_and_tree_order() {
    let d = doc(
        "<main id=m><p id=a class='one two' data-name='Ab,c' lang=en-US></p><p id=b class=two><b id=c></b></p></main>",
    );
    let (m, a, b, c) = (
        d.find("m").unwrap(),
        d.find("a").unwrap(),
        d.find("b").unwrap(),
        d.find("c").unwrap(),
    );
    assert_eq!(query(&d, m, "#c, p.one, #c"), vec![a, c]);
    for selector in [
        "[data-name]",
        "[data-name='Ab,c']",
        "[data-name^=ab i]",
        "[data-name$=',c']",
        "[data-name*=b]",
        "[lang|=en]",
        "[class~=one]",
    ] {
        assert_eq!(query(&d, m, selector), vec![a], "{selector}");
    }
    assert!(query(&d, m, "[data-name=ab s]").is_empty());
    assert_eq!(query(&d, m, ":scope > p + p"), vec![b]);
    assert_eq!(query(&d, m, "main p ~ p > b"), vec![c]);
    assert_eq!(query(&d, m, "p:first-child"), vec![a]);
    assert_eq!(query(&d, m, "p:last-child"), vec![b]);
    assert_eq!(query(&d, m, "p b:only-child"), vec![c]);
    assert!(query(&d, m, ":scope").is_empty());
    assert!(query(&d, m, "p::before").is_empty());
}

#[test]
fn scopes_and_detached_queries_match_real_ancestors_without_leaking_candidates() {
    let mut d = doc(
        "<section id=outside><main id=scope><p id=inside></p></main><p id=other></p></section>",
    );
    let outside = d.find("outside").unwrap();
    let scope = d.find("scope").unwrap();
    let inside = d.find("inside").unwrap();
    assert_eq!(query(&d, scope, "section p"), vec![inside]);
    assert_eq!(
        d.web_matches_selector(inside, "section", true).unwrap(),
        Some(outside)
    );
    assert_eq!(
        d.web_matches_selector(scope, ":scope", false).unwrap(),
        Some(scope)
    );
    d.web_remove(outside, scope).unwrap();
    assert!(query(&d, d.web_root(), "#inside").is_empty());
    assert_eq!(query(&d, scope, ":scope > p"), vec![inside]);
    assert_eq!(
        d.web_matches_selector(inside, "section", true).unwrap(),
        None
    );
}

#[test]
fn selector_failures_are_strict_and_quota_errors_are_classified() {
    let d = doc("<p></p>");
    for selector in [
        "",
        " ",
        "p,",
        ",p",
        "p,,span",
        "p >",
        "> p",
        "p[",
        "p[x",
        "p[x='unterminated]",
        "[x=]",
        "p:unknown",
        "p::unknown",
        "p:not(span)",
    ] {
        assert!(
            d.web_query_selector(d.web_root(), selector, false).is_err(),
            "{selector}"
        );
    }
    let error = d
        .web_query_selector(d.web_root(), &"x".repeat(1025), false)
        .unwrap_err();
    assert_eq!(classify_error(&error), EngineErrorKind::Resource);
    let error = d
        .web_query_selector(d.web_root(), &["p"; 10].join(" "), false)
        .unwrap_err();
    assert_eq!(classify_error(&error), EngineErrorKind::Resource);
}

#[test]
fn queries_follow_parser_frontier_and_charge_scanning_work() {
    let mut d = doc("<p id=before></p><script id=script></script><p id=after></p>");
    let script = d.find("script").unwrap();
    let before = d.find("before").unwrap();
    let after = d.find("after").unwrap();
    d.begin_parser_script(script).unwrap();
    d.take_web_work_units();
    assert_eq!(query(&d, d.web_root(), "p"), vec![before]);
    assert!(d.take_web_work_units() > 3);
    d.finish_parser().unwrap();
    assert_eq!(query(&d, d.web_root(), "p"), vec![before, after]);
}

#[test]
fn atomic_batch_insert_handles_duplicates_moves_replacements_and_cycles() {
    let mut d =
        doc("<div id=p><b id=a>A</b><i id=b>B</i><span id=c>C</span></div><main id=q></main>");
    let p = d.find("p").unwrap();
    let q = d.find("q").unwrap();
    let a = d.find("a").unwrap();
    let b = d.find("b").unwrap();
    let c = d.find("c").unwrap();
    d.web_insert_many(p, &[c, a, c], None, false, false)
        .unwrap();
    assert_eq!(d.web_node(p).unwrap().children, vec![b, a, c]);
    d.web_insert_many(p, &[c], Some(b), true, false).unwrap();
    assert_eq!(d.web_node(p).unwrap().children, vec![c, a]);
    assert_eq!(d.web_node(b).unwrap().parent, None);
    assert!(d.web_insert_many(a, &[q, p], None, false, false).is_err());
    assert_eq!(
        d.web_node(q).unwrap().parent,
        Some(d.web_query_selector(d.web_root(), "body", true).unwrap()[0])
    );
    assert_eq!(d.web_node(p).unwrap().children, vec![c, a]);
    d.web_insert_many(q, &[a, c], None, false, true).unwrap();
    assert!(d.web_node(p).unwrap().children.is_empty());
    assert_eq!(d.web_text(q).unwrap(), "AC");
    assert!(d.web_contains(q, c).unwrap());
    assert!(!d.web_contains(p, c).unwrap());
}

#[test]
fn batch_mutations_invalidate_geometry_and_preserve_live_node_handles() {
    let mut d = doc("<main id=p><p id=c>old</p></main>");
    let p = d.find("p").unwrap();
    let c = d.find("c").unwrap();
    d.layout(640.0, 480.0, &mut |text, size, _, width| {
        ((text.len() as f32 * size).min(width), size)
    })
    .unwrap();
    d.web_insert_many(p, &[], None, false, true).unwrap();
    assert_eq!(d.web_text(c).unwrap(), "old");
    assert!(d.web_bounds(p, [0.0, 0.0, 640.0, 480.0]).is_err());
    d.web_insert_many(p, &[c], None, false, false).unwrap();
    assert!(d.web_is_connected(c));
}

#[test]
fn repeated_single_child_appends_do_not_copy_the_whole_document() {
    let mut d = doc("<main id=p></main>");
    let p = d.find("p").unwrap();
    d.take_web_work_units();
    for _ in 0..500 {
        let c = d.web_create("span", "").unwrap();
        d.web_insert_many(p, &[c], None, false, false).unwrap();
    }
    // The parent-child vector insertion remains charged, but whole-arena
    // topology snapshots would add much more work and allocation per append.
    assert!(d.take_web_work_units() < 160_000);
    assert_eq!(d.web_node(p).unwrap().children.len(), 500);
}

#[test]
fn batch_prepend_preserves_linear_topology_work_and_exact_order() {
    let mut d = doc("<div id=p></div>");
    let parent = d.find("p").unwrap();
    let mut old = Vec::new();
    let mut added = Vec::new();
    for _ in 0..1000 {
        old.push(d.web_create("i", "").unwrap());
        added.push(d.web_create("b", "").unwrap());
    }
    d.web_insert_many(parent, &old, None, false, false).unwrap();
    d.take_web_work_units();
    d.web_insert_many(parent, &added, Some(old[0]), false, false)
        .unwrap();
    let work = d.take_web_work_units();
    let expected = added.iter().chain(&old).copied().collect::<Vec<_>>();
    assert_eq!(d.web_node(parent).unwrap().children, expected);
    assert!(
        work < 80_000,
        "batch topology work should be linear: {work}"
    );
}

#[test]
fn moving_many_existing_siblings_scans_each_old_parent_once() {
    let mut d = doc("<div id=p></div>");
    let parent = d.find("p").unwrap();
    let old = (0..2000)
        .map(|_| d.web_create("i", "").unwrap())
        .collect::<Vec<_>>();
    d.web_insert_many(parent, &old, None, false, false).unwrap();
    let mut moved = old[1000..].to_vec();
    moved.reverse();
    d.take_web_work_units();
    d.web_insert_many(parent, &moved, Some(old[0]), false, false)
        .unwrap();
    let work = d.take_web_work_units();
    let expected = moved
        .iter()
        .chain(&old[..1000])
        .copied()
        .collect::<Vec<_>>();
    assert_eq!(d.web_node(parent).unwrap().children, expected);
    assert!(
        work < 15_000,
        "moving existing siblings must stay linear: {work}"
    );
}
