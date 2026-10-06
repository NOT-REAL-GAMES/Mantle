use mantle_css_calc::{
    CalcContext, CalcEvaluator, CalcValue, GeometryContext, RelativeGeometry, RelativeRect,
};
use std::cell::RefCell;
fn geometry() -> RelativeGeometry {
    let mut value =
        RelativeGeometry::new(RelativeRect::new([0.0, 0.0, 1000.0, 2000.0]).unwrap()).unwrap();
    value
        .insert_element(
            1,
            Some("self"),
            RelativeRect::new([100.0, 200.0, 400.0, 80.0]).unwrap(),
        )
        .unwrap();
    value
        .insert_element(
            2,
            Some("other"),
            RelativeRect::new([300.0, 500.0, 200.0, 100.0]).unwrap(),
        )
        .unwrap();
    value
        .insert_viewport(
            "other-window",
            RelativeRect::new([0.0, 400.0, 300.0, 300.0]).unwrap(),
        )
        .unwrap();
    value
}
#[test]
fn relative_queries_share_document_coordinates_and_explicit_identifiers() {
    let geometry = geometry();
    let viewport = RelativeRect::new([0.0, 100.0, 1000.0, 500.0]).unwrap();
    let erel = geometry
        .sample("erel", "", 1, viewport, [300.0, 240.0])
        .unwrap();
    assert_eq!(
        (erel.x, erel.y, erel.width, erel.left),
        (0.5, 0.5, 400.0, 100.0)
    );
    assert_eq!(
        geometry
            .sample("vrel", "", 1, viewport, [300.0, 240.0])
            .unwrap()
            .y,
        0.28
    );
    assert_eq!(
        geometry
            .sample("drel", "", 1, viewport, [300.0, 240.0])
            .unwrap()
            .y,
        0.12
    );
    assert_eq!(
        geometry
            .sample("erel", "other", 1, viewport, [100.0, 800.0])
            .unwrap()
            .x,
        -1.0
    );
    assert!(
        geometry
            .sample("erel", "missing", 1, viewport, [0.0, 0.0])
            .is_err()
    );
    assert!(
        geometry
            .sample("drel", "other", 1, viewport, [0.0, 0.0])
            .is_err()
    );
    assert!(
        RelativeRect::new([0.0, 0.0, 0.0, 1.0])
            .unwrap()
            .sample([0.0, 0.0])
            .is_err()
    );
}
#[test]
fn programmable_relative_lengths_coordinates_and_clock_are_typed_and_pure() {
    let geometry = geometry();
    let dependencies = RefCell::new(vec![]);
    let context = GeometryContext {
        geometry: &geometry,
        viewport: RelativeRect::new([0.0, 100.0, 1000.0, 500.0]).unwrap(),
        self_node: 1,
        point: [300.0, 240.0],
        time_seconds: 2.0,
        dependencies: Some(&dependencies),
    };
    let mut evaluator = CalcEvaluator::new();
    for (source, expected) in [
        (
            "calc({ return 200 + 600 * erel().x; })",
            CalcValue::Number(500.0),
        ),
        ("calc({ return vrel().y; })", CalcValue::Number(0.28)),
        ("calc({ return drel().height; })", CalcValue::Number(2000.0)),
        (
            "calc({ return erel(\"other\").width; })",
            CalcValue::Number(200.0),
        ),
        (
            "calc({ return css.vrel(50, \"x\"); })",
            CalcValue::Length {
                px: 500.0,
                percent: 0.0,
            },
        ),
        (
            "calc({ return css.erel(25, \"y\", \"other\"); })",
            CalcValue::Length {
                px: 25.0,
                percent: 0.0,
            },
        ),
        (
            "calc({ return css.drel(10, \"y\"); })",
            CalcValue::Length {
                px: 200.0,
                percent: 0.0,
            },
        ),
        (
            "calc({ return 300 + css.time() * 100; })",
            CalcValue::Number(500.0),
        ),
    ] {
        let program = evaluator.compile(source).unwrap();
        assert!(program.uses_geometry() || program.uses_time());
        assert_eq!(
            program
                .evaluate_geometry(CalcContext::default(), context, 512)
                .unwrap(),
            expected,
            "{source}"
        );
        assert!(program.evaluate(CalcContext::default()).is_err());
    }
    assert!(
        dependencies
            .borrow()
            .iter()
            .any(|dependency| dependency.node == Some(2))
    );
    assert!(
        dependencies
            .borrow()
            .iter()
            .any(|dependency| dependency.space == "drel")
    );
    assert!(
        evaluator
            .compile("calc({ return css.drel(50, \"x\", \"bad\"); })")
            .is_err()
    );
    assert!(evaluator.compile("calc({ return vrel(12); })").is_err());
}
#[test]
fn actual_dynamic_references_are_recorded_and_effect_fuel_is_bounded() {
    let geometry = geometry();
    let dependencies = RefCell::new(vec![]);
    let context = GeometryContext {
        geometry: &geometry,
        viewport: RelativeRect::new([0.0, 0.0, 1000.0, 500.0]).unwrap(),
        self_node: 1,
        point: [300.0, 240.0],
        time_seconds: 0.0,
        dependencies: Some(&dependencies),
    };
    let program = CalcEvaluator::new()
        .compile("calc({ let target = \"other\"; return erel(target).width; })")
        .unwrap();
    assert_eq!(
        program
            .evaluate_geometry(CalcContext::default(), context, 512)
            .unwrap(),
        CalcValue::Number(200.0)
    );
    assert_eq!(dependencies.borrow()[0].node, Some(2));
    let forever = CalcEvaluator::new()
        .compile("calc({ while (true) {} return erel().x; })")
        .unwrap();
    assert!(
        forever
            .evaluate_geometry(CalcContext::default(), context, 512)
            .unwrap_err()
            .message
            .contains("fuel")
    );
}
