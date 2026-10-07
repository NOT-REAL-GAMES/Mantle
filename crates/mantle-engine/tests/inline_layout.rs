use mantle_engine::{Document, PaintItem, Scene};

fn parse(source: &str) -> Document {
    Document::parse("https://example.test/inline", source).unwrap()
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
fn box_for<'a>(scene: &'a Scene, document: &Document, name: &str) -> &'a PaintItem {
    let id = document.find(name).unwrap();
    scene
        .items
        .iter()
        .find(|item| item.id == id && item.kind != "text")
        .unwrap()
}
fn near(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 1.1, "{actual} != {expected}");
}

#[test]
fn atomic_inline_blocks_share_lines_wrap_and_keep_dom_geometry() {
    let mut document = parse(
        "<style>body{margin:0}.item{display:inline-block;width:70px;height:25px;vertical-align:top}</style><div id=p><span id=a class=item>A</span><span id=b class=item>B</span><span id=c class=item>C</span></div>",
    );
    let scene = layout(&mut document, 160.0);
    let a = box_for(&scene, &document, "a");
    let b = box_for(&scene, &document, "b");
    let c = box_for(&scene, &document, "c");
    near(a.x, 0.0);
    near(b.x, 70.0);
    near(a.y, b.y);
    near(c.x, 0.0);
    near(c.y, a.y + 25.0);
    assert_eq!(
        document
            .web_bounds(document.find("b").unwrap(), [0.0, 0.0, 160.0, 600.0])
            .unwrap(),
        [b.x as f64, b.y as f64, b.width as f64, b.height as f64]
    );
    let scene = layout(&mut document, 240.0);
    near(
        box_for(&scene, &document, "c").y,
        box_for(&scene, &document, "a").y,
    );
    assert!(
        !scene
            .diagnostics
            .iter()
            .any(|message| message.contains("unsupported CSS declaration: display: inline-block"))
    );
}

#[test]
fn collapsed_whitespace_separates_boxes_but_not_adjacent_markup() {
    let mut document = parse(
        "<style>body{margin:0;font-size:20px}span{display:inline-block;width:40px;height:20px}</style><div><span id=a>A</span> \n\t <span id=b>B</span><span id=c>C</span></div>",
    );
    let scene = layout(&mut document, 200.0);
    near(box_for(&scene, &document, "b").x, 50.0);
    near(box_for(&scene, &document, "c").x, 90.0);
    let scene = layout(&mut document, 85.0);
    near(box_for(&scene, &document, "b").x, 0.0);
    near(box_for(&scene, &document, "c").x, 40.0);
}

#[test]
fn nested_inline_text_boundary_spaces_collapse_between_atomic_runs() {
    let mut document = parse(
        "<style>body{margin:0;font-size:20px}</style><div><span id=a>Hello </span><span id=b> world</span><span id=c><b> again </b></span><span id=d>next</span><span id=e style='display:inline-block'> end </span><span id=f>last</span></div>",
    );
    let scene = layout(&mut document, 500.0);
    near(box_for(&scene, &document, "b").x, 60.0);
    near(box_for(&scene, &document, "c").x, 120.0);
    near(box_for(&scene, &document, "d").x, 180.0);
    // Inner inline-block whitespace must not add an outer gap.
    near(box_for(&scene, &document, "e").x, 220.0);
    near(box_for(&scene, &document, "f").x, 250.0);
    let scene = layout(&mut document, 110.0);
    near(box_for(&scene, &document, "c").x, 0.0);
    assert!(box_for(&scene, &document, "c").y > box_for(&scene, &document, "a").y);
}

#[test]
fn default_inline_flex_items_keep_authored_dimensions_and_vertical_margins() {
    let mut document = parse(
        "<style>body{margin:0}#p{display:flex;align-items:flex-start}#a{width:80px;height:30px;margin-top:10px}#b{display:inline;width:60px;min-width:60px;max-width:60px;height:20px;margin-top:5px}</style><div id=p><span id=a>A</span><a id=b>B</a></div>",
    );
    let scene = layout(&mut document, 300.0);
    near(box_for(&scene, &document, "a").width, 80.0);
    near(box_for(&scene, &document, "a").height, 30.0);
    near(box_for(&scene, &document, "a").y, 10.0);
    near(box_for(&scene, &document, "b").x, 80.0);
    near(box_for(&scene, &document, "b").width, 60.0);
    near(box_for(&scene, &document, "b").y, 5.0);
}

#[test]
fn shrink_to_fit_uses_content_with_padding_and_margins() {
    let mut document = parse(
        "<style>body{margin:0;font-size:20px}.item{display:inline-block;padding:5px;margin:2px;vertical-align:top}</style><div><span id=a class=item>hello</span><span id=b class=item>world</span></div>",
    );
    let scene = layout(&mut document, 300.0);
    let a = box_for(&scene, &document, "a");
    let b = box_for(&scene, &document, "b");
    near(a.width, 60.0);
    near(a.x, 2.0);
    near(b.x, 66.0);
    near(a.height, 35.0);
    near(a.y, b.y);
}

#[test]
fn percent_width_border_box_and_text_alignment_use_containing_width() {
    let mut document = parse(
        "<style>body{margin:0}.item{display:inline-block;box-sizing:border-box;width:25%;padding:5px;height:30px}#p{text-align:right}</style><div id=p><span id=a class=item>A</span><span id=b class=item>B</span></div>",
    );
    let scene = layout(&mut document, 240.0);
    near(box_for(&scene, &document, "a").width, 60.0);
    near(box_for(&scene, &document, "a").x, 120.0);
    near(box_for(&scene, &document, "b").x, 180.0);
}

#[test]
fn block_siblings_end_line_runs_without_becoming_flex_items() {
    let mut document = parse(
        "<style>body{margin:0}.item{display:inline-block;width:60px;height:30px;vertical-align:top}#block{height:40px}</style><div><span id=a class=item>A</span><div id=block>Block</div><span id=b class=item>B</span></div>",
    );
    let scene = layout(&mut document, 250.0);
    near(box_for(&scene, &document, "a").y, 0.0);
    near(box_for(&scene, &document, "block").y, 30.0);
    near(box_for(&scene, &document, "block").width, 250.0);
    near(box_for(&scene, &document, "b").y, 70.0);
}

#[test]
fn inline_block_internal_blocks_and_nested_lines_remain_independent() {
    let mut document = parse(
        "<style>body{margin:0}.outer{display:inline-block;width:100px;vertical-align:top}.inner{display:inline-block;width:45px;height:20px}.row{height:30px;margin-top:10px}</style><section><div id=a class=outer><span id=i class=inner>A</span><span id=j class=inner>B</span><p id=row class=row>Row</p></div><div id=b class=outer>Next</div></section>",
    );
    let scene = layout(&mut document, 300.0);
    near(box_for(&scene, &document, "b").x, 100.0);
    near(
        box_for(&scene, &document, "i").y,
        box_for(&scene, &document, "j").y,
    );
    near(box_for(&scene, &document, "row").y, 30.0);
    assert!(box_for(&scene, &document, "a").height >= 60.0);
}

#[test]
fn flex_items_and_table_cells_do_not_acquire_anonymous_inline_runs() {
    let mut document = parse(
        "<style>body{margin:0}#flex{display:flex;justify-content:space-between}.item{display:inline-block;width:30px;height:20px}</style><div id=flex><span id=a class=item>A</span><span id=b class=item>B</span></div><table><tr><td id=c><span>C</span><span>D</span></td><td id=d>E</td></tr></table>",
    );
    let scene = layout(&mut document, 200.0);
    near(box_for(&scene, &document, "a").x, 0.0);
    near(box_for(&scene, &document, "b").x, 170.0);
    near(
        box_for(&scene, &document, "c").y,
        box_for(&scene, &document, "d").y,
    );
}

#[test]
fn real_floats_and_clear_lay_out_navigation_with_inline_block_contents() {
    let mut document = parse(
        "<style>body{margin:0}#nav{overflow:hidden}.left{float:left;width:120px}.right{float:right;width:60px}.link{float:left;width:50px;height:25px}.badge{display:inline-block;width:15px;height:15px}#clear{clear:both;height:10px}</style><div id=nav><div id=left class=left><a id=a class=link>A</a><a id=b class=link>B</a><div id=clear></div></div><div id=right class=right><span id=c class=badge>C</span><span id=d class=badge>D</span></div></div>",
    );
    let scene = layout(&mut document, 240.0);
    near(box_for(&scene, &document, "left").x, 0.0);
    near(box_for(&scene, &document, "right").x, 180.0);
    near(
        box_for(&scene, &document, "a").y,
        box_for(&scene, &document, "b").y,
    );
    near(box_for(&scene, &document, "b").x, 50.0);
    near(box_for(&scene, &document, "clear").y, 25.0);
    near(
        box_for(&scene, &document, "d").x - box_for(&scene, &document, "c").x,
        15.0,
    );
    assert!(box_for(&scene, &document, "nav").height >= 35.0);
}

#[test]
fn mixed_float_text_exclusion_is_reported_as_pending() {
    let mut document = parse(
        "<style>.float{float:left;width:50px;height:50px}</style><div><div class=float></div><span>Text around a float</span></div>",
    );
    let scene = layout(&mut document, 200.0);
    assert!(
        scene
            .diagnostics
            .iter()
            .any(|message| message.contains("inline text wrapping around floats is unsupported"))
    );
}

#[test]
fn rtl_lines_preserve_physical_margins_and_relative_offsets_after_resize() {
    let mut document = parse(
        "<style>body{margin:0}#p{direction:rtl;text-align:start}.item{display:inline-block;width:30px;height:20px;margin-left:3px;margin-right:7px}#a{position:relative;left:5px}</style><div id=p><span id=a class=item>A</span><span id=b class=item>B</span></div>",
    );
    let scene = layout(&mut document, 200.0);
    // First margin box occupies [160,200]; physical right margin is 7,
    // then relative left moves the painted border box right by 5.
    near(box_for(&scene, &document, "a").x, 168.0);
    near(box_for(&scene, &document, "b").x, 123.0);
    let scene = layout(&mut document, 65.0);
    near(box_for(&scene, &document, "a").x, 33.0);
    near(box_for(&scene, &document, "b").x, 28.0);
    assert!(box_for(&scene, &document, "b").y > box_for(&scene, &document, "a").y);
}
