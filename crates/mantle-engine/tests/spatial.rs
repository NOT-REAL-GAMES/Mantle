use mantle_engine::{Document, Scene};
fn parse(source: &str) -> Document {
    Document::parse("https://example.test/", source).unwrap()
}
fn layout(document: &mut Document) -> Scene {
    document
        .layout_styled(800.0, 600.0, &mut |text, style, width| {
            (
                (text.len() as f32 * style.font_size * 0.5).min(width),
                style.font_size,
            )
        })
        .unwrap()
}
fn width(scene: &Scene, id: u64) -> f32 {
    scene
        .items
        .iter()
        .find(|item| item.id == id && item.kind != "text")
        .unwrap()
        .width
}
#[test]
fn numeric_weight_axes_inheritance_and_invalid_fallback_reach_measurement_and_scene() {
    let mut document = parse(
        r#"<style>body{font-weight:250.5;font-variation-settings:'wght' 320, 'wdth' 110} #invalid{font-weight:530;font-weight:1001;font-variation-settings:'bad' 9} #reset{font-weight:normal;font-variation-settings:normal}</style><p id=one>Thin</p><p id=invalid>Fallback</p><p id=reset>Normal</p>"#,
    );
    let scene = layout(&mut document);
    let thin = scene.items.iter().find(|item| item.text == "Thin").unwrap();
    assert_eq!(thin.font_weight, 250.5);
    assert!(!thin.bold);
    assert_eq!(thin.font_variations[0].tag, "wght");
    assert_eq!(thin.font_variations[1].value, 110.0);
    let fallback = scene
        .items
        .iter()
        .find(|item| item.text == "Fallback")
        .unwrap();
    assert_eq!(fallback.font_weight, 530.0);
    assert_eq!(fallback.font_variations, thin.font_variations);
    let reset = scene
        .items
        .iter()
        .find(|item| item.text == "Normal")
        .unwrap();
    assert_eq!(reset.font_weight, 400.0);
    assert!(reset.font_variations.is_empty());
}
#[test]
fn spatial_weight_uses_final_stable_geometry_and_scroll_does_not_relayout() {
    let mut document = parse(
        r#"<style>body{margin:0} p{width:400px;height:100px;margin:0;font-weight:350;font-weight:calc({ return 200 + 600 * erel().x; })}</style><p id=text>Spatial</p>"#,
    );
    let node = document.find("text").unwrap();
    let scene = layout(&mut document);
    let item = scene
        .items
        .iter()
        .find(|item| item.text == "Spatial")
        .unwrap();
    assert_eq!(item.font_weight, 350.0);
    assert!(item.spatial_weight && !item.animated_weight);
    document.begin_spatial_frame();
    assert_eq!(
        document
            .sample_font_weights(
                node,
                &[[0.0, 0.0], [200.0, 0.0], [400.0, 0.0]],
                [0.0, 0.0, 800.0, 600.0]
            )
            .unwrap(),
        [200.0, 500.0, 800.0]
    );
    let relative = document
        .relative_geometry(
            "vrel",
            "current",
            node,
            [200.0, 200.0],
            [0.0, 100.0, 800.0, 600.0],
        )
        .unwrap();
    assert_eq!(relative.y, 1.0 / 6.0);
    assert_eq!(
        document
            .relative_geometry("erel", "", node, [200.0, 50.0], [0.0, 100.0, 800.0, 600.0])
            .unwrap()
            .x,
        0.5
    );
    assert!(
        document
            .relative_geometry("erel", "", node, [0.0; 2], [0.0, 0.0, 900.0, 600.0])
            .unwrap_err()
            .contains("resize")
    );
    document.set_text(node, "New").unwrap();
    assert!(
        document
            .relative_geometry("erel", "", node, [0.0; 2], [0.0, 0.0, 800.0, 600.0])
            .unwrap_err()
            .contains("dirty")
    );
}
#[test]
fn relative_length_reference_pass_is_bounded_and_rejects_feedback_loops() {
    let mut document = parse(
        r#"<style>body{margin:0}div{height:20px} #v{width:calc({ return css.vrel(50, "x"); })} #a{width:120px;width:calc({ return css.erel(50,"x","b"); })} #b{width:300px} #self{width:77px;width:calc({ return css.erel(50,"x"); })} #doc{height:20px;width:88px;width:calc({ return css.drel(20,"x"); })}</style><div id=v></div><div id=a></div><div id=b></div><div id=self></div><div id=doc></div>"#,
    );
    let ids = ["v", "a", "b", "self", "doc"].map(|name| document.find(name).unwrap());
    let scene = layout(&mut document);
    assert_eq!(
        ids.map(|id| width(&scene, id)),
        [400.0, 150.0, 300.0, 77.0, 88.0]
    );
    assert!(
        scene
            .diagnostics
            .iter()
            .any(|message| message.contains("feedback loop rejected"))
    );
    let second = layout(&mut document);
    assert_eq!(
        ids.map(|id| width(&second, id)),
        [400.0, 150.0, 300.0, 77.0, 88.0]
    );
}
#[test]
fn mutual_and_ancestor_feedback_fall_back_but_ink_only_self_reference_is_allowed() {
    let mut document = parse(
        r#"<style>div{height:20px} #a{width:111px;width:calc({ let id="b";return css.erel(50,"x",id); })} #b{width:222px;width:calc({return css.erel(50,"x","a");})} #parent{width:333px} #child{width:44px;width:calc({return css.erel(50,"x","parent");});font-weight:calc({return 300 + erel().x * 300;})}</style><div id=a></div><div id=b></div><div id=parent><div id=child>Child</div></div>"#,
    );
    let ids = ["a", "b", "child"].map(|name| document.find(name).unwrap());
    let scene = layout(&mut document);
    assert_eq!(ids.map(|id| width(&scene, id)), [111.0, 222.0, 44.0]);
    assert!(
        scene
            .items
            .iter()
            .any(|item| item.id == ids[2] && item.spatial_weight)
    );
}
#[test]
fn animation_clock_is_explicit_and_time_cannot_drive_layout() {
    let mut document = parse(
        r#"<style>p{width:100px;width:calc({return css.px(css.time());});font-weight:calc({return 300+css.time()*100;})}</style><p id=text>Time</p>"#,
    );
    let node = document.find("text").unwrap();
    let scene = layout(&mut document);
    assert_eq!(width(&scene, node), 100.0);
    assert!(
        scene
            .items
            .iter()
            .any(|item| item.id == node && item.animated_weight)
    );
    document.begin_spatial_frame_at(2.0).unwrap();
    assert_eq!(
        document
            .sample_font_weights(node, &[[0.0, 0.0]], [0.0, 0.0, 800.0, 600.0])
            .unwrap(),
        [500.0]
    );
    assert!(document.begin_spatial_frame_at(f64::NAN).is_err());
    document.begin_spatial_frame();
    assert!(
        document
            .sample_font_weights(node, &vec![[0.0, 0.0]; 4097], [0.0, 0.0, 800.0, 600.0])
            .unwrap_err()
            .contains("budget")
    );
}

#[test]
fn implicit_coordinate_and_flex_feedback_are_conservatively_rejected() {
    let mut document = parse(
        r#"<style>body{margin:0} #a{height:20px;height:calc({return css.px(erel("b").top+10);})} #b{height:20px} #offset{height:20px;margin-left:0px;margin-left:calc({return css.px(vrel().x*800+10);})} #flex{display:flex;width:200px;height:30px} #c{width:20px;width:calc({return css.erel(50,"x","d");})} #d{width:400px}</style><div id=a></div><div id=b></div><div id=offset></div><div id=flex><div id=c></div><div id=d></div></div>"#,
    );
    let ids = ["a", "b", "offset", "c"].map(|name| document.find(name).unwrap());
    let scene = layout(&mut document);
    assert_eq!(
        scene
            .items
            .iter()
            .find(|item| item.id == ids[0])
            .unwrap()
            .height,
        20.0
    );
    assert_eq!(
        scene.items.iter().find(|item| item.id == ids[1]).unwrap().y,
        20.0
    );
    assert_eq!(
        scene.items.iter().find(|item| item.id == ids[2]).unwrap().x,
        0.0
    );
    assert!(width(&scene, ids[3]) < 20.0); // Normal flex shrink, not the unsafe100px reference.
    assert!(
        scene
            .diagnostics
            .iter()
            .any(|message| message.contains("feedback loop rejected"))
    );
}
#[test]
fn overwritten_reference_declarations_do_not_form_false_mutual_cycles() {
    let mut document = parse(
        r#"<style>div{height:20px}#a{width:calc({return css.erel(50,"x","b");});width:100px}#b{width:200px;width:calc({return css.erel(50,"x","a");});}</style><div id=a></div><div id=b></div>"#,
    );
    let ids = ["a", "b"].map(|name| document.find(name).unwrap());
    let scene = layout(&mut document);
    assert_eq!(ids.map(|id| width(&scene, id)), [100.0, 50.0]);
    assert!(
        !scene
            .diagnostics
            .iter()
            .any(|message| message.contains("feedback loop rejected")),
        "{:?}",
        scene.diagnostics
    );
    assert_eq!(scene.calc_statistics.errors, 0);
}
#[test]
fn shorthand_coordinate_feedback_is_traced_and_rejected_atomically() {
    let mut document = parse(
        r#"<style>body{margin:0}#a{width:20px;height:20px;margin:1px 2px;margin:calc({return css.px(vrel().y+10);}) calc({return css.px(vrel().x+10);});}</style><div id=a></div>"#,
    );
    let node = document.find("a").unwrap();
    let scene = layout(&mut document);
    let item = scene.items.iter().find(|item| item.id == node).unwrap();
    assert_eq!(item.x, 2.0);
    assert!(
        scene
            .diagnostics
            .iter()
            .any(|message| message.contains("feedback loop rejected"))
    );
}
#[test]
fn named_viewports_are_explicit_bounded_and_invalidate_snapshots() {
    let mut document = parse(
        r#"<style>div{height:20px;width:calc({return css.vrel(50,"x","preview");})}</style><div id=a></div>"#,
    );
    let node = document.find("a").unwrap();
    document
        .set_viewport_reference("preview", [100.0, 200.0, 600.0, 400.0])
        .unwrap();
    let scene = layout(&mut document);
    assert_eq!(width(&scene, node), 300.0);
    assert_eq!(
        document
            .relative_geometry(
                "vrel",
                "preview",
                node,
                [400.0, 400.0],
                [0.0, 0.0, 800.0, 600.0]
            )
            .unwrap()
            .x,
        0.5
    );
    assert!(
        document
            .set_viewport_reference("current", [0.0, 0.0, 1.0, 1.0])
            .is_err()
    );
    assert!(
        document
            .set_viewport_reference("bad", [0.0, 0.0, 0.0, 1.0])
            .is_err()
    );
    document
        .set_viewport_reference("preview", [0.0, 0.0, 400.0, 300.0])
        .unwrap();
    assert!(
        document
            .relative_geometry("vrel", "preview", node, [0.0; 2], [0.0, 0.0, 800.0, 600.0])
            .is_err()
    );
    assert_eq!(width(&layout(&mut document), node), 200.0);
}

#[test]
fn weight_effect_errors_are_explicit_and_resource_accounting_is_separate() {
    let mut document = parse(
        r#"<style>#weight{width:100px;height:30px;font-weight:450;font-weight:calc({return 200 + erel().x * 600;})}#loop{width:100px;height:30px;font-weight:calc({while(true){} return erel().x;})}</style><p id=weight>Weights</p><p id=loop>Fuel</p>"#,
    );
    let ids = ["weight", "loop"].map(|name| document.find(name).unwrap());
    let scene = layout(&mut document);
    assert_eq!(scene.calc_statistics.evaluations, 0);
    let retained = document.spatial_statistics().retained_program_bytes;
    assert!(retained > 0 && retained <= 512 * 1024);
    document.begin_spatial_frame();
    assert!(
        document
            .sample_font_weights(ids[0], &[[1000.0, 0.0]], [0.0, 0.0, 800.0, 600.0])
            .unwrap_err()
            .contains("1 to 1000")
    );
    assert!(
        document
            .sample_font_weights(ids[1], &[[0.0, 0.0]], [0.0, 0.0, 800.0, 600.0])
            .unwrap_err()
            .contains("fuel")
    );
    let stats = document.spatial_statistics();
    assert_eq!(stats.samples, 2);
    assert_eq!(stats.errors, 2);
    assert_eq!(stats.retained_program_bytes, retained);
    document.begin_spatial_frame();
    assert_eq!(document.spatial_statistics().samples, 0);
}

#[test]
fn malformed_variation_axes_and_effect_types_keep_previous_valid_style() {
    let mut document = parse(
        r#"<style>p{font-weight:320.5;font-weight:calc({return css.erel(50,"x");});font-variation-settings:'wght' 330, 'wdth' 90;font-variation-settings:'wght' 1e100}</style><p>Atomic</p>"#,
    );
    let scene = layout(&mut document);
    let item = scene
        .items
        .iter()
        .find(|item| item.text == "Atomic")
        .unwrap();
    assert_eq!(item.font_weight, 320.5);
    assert!(!item.spatial_weight);
    assert_eq!(item.font_variations.len(), 2);
    assert!(
        scene
            .diagnostics
            .iter()
            .any(|message| message.contains("font-weight"))
    );
}

#[test]
fn eleven_seeded_weight_stops_change_only_at_240_hz_without_layout() {
    let source = r#"<style>body{margin:0}p{margin:0;width:1000px;height:40px;font-weight:calc({
        let tick = css.time()*240; tick -= tick%1;
        let p = erel().x; if(p<0){p=0;} if(p>1){p=1;} p*=10;
        let lo = p-p%1; let hi=lo+1; if(hi>10){hi=10;}
        let a=100+800*css.random(7,tick,lo);
        let b=100+800*css.random(7,tick,hi);
        return a+(b-a)*(p-lo);
    });}</style><p id=weight>Eleven stops</p>"#;
    let mut document = parse(source);
    let node = document.find("weight").unwrap();
    let scene = layout(&mut document);
    let before = scene
        .items
        .iter()
        .find(|item| item.id == node)
        .unwrap()
        .clone();
    let points: Vec<_> = (0..=10).map(|stop| [stop as f32 * 100.0, 20.0]).collect();
    let viewport = [0.0, 0.0, 800.0, 600.0];
    document.begin_spatial_frame_at(0.0).unwrap();
    let at_zero = document
        .sample_font_weights(node, &points, viewport)
        .unwrap();
    document
        .begin_spatial_frame_at(1.0 / 240.0 - 0.000001)
        .unwrap();
    assert_eq!(
        document
            .sample_font_weights(node, &points, viewport)
            .unwrap(),
        at_zero
    );
    document
        .begin_spatial_frame_at(1.0 / 240.0 + 0.000001)
        .unwrap();
    let next = document
        .sample_font_weights(node, &points, viewport)
        .unwrap();
    assert!(at_zero.iter().zip(&next).all(|(left, right)| left != right));
    assert!(
        at_zero
            .iter()
            .chain(&next)
            .all(|weight| (100.0..900.0).contains(weight))
    );
    assert!((at_zero[0] - 564.2045).abs() < 0.001);
    assert!((next[0] - 622.1398).abs() < 0.001);
    document.begin_spatial_frame_at(0.0).unwrap();
    let middle = document
        .sample_font_weights(node, &[[50.0, 20.0]], viewport)
        .unwrap();
    assert!((middle[0] - (at_zero[0] + at_zero[1]) * 0.5).abs() < 0.001);
    let geometry = document
        .relative_geometry("erel", "", node, [500.0, 20.0], viewport)
        .unwrap();
    assert_eq!(
        (geometry.left, geometry.top, geometry.width, geometry.height),
        (
            f64::from(before.x),
            f64::from(before.y),
            f64::from(before.width),
            f64::from(before.height)
        )
    );
    assert_eq!(scene.calc_statistics.evaluations, 0);
}
