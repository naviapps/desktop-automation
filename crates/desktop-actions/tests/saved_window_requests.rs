//! Applications hold these forms in their files.

use desktop_actions::{
    Direction, DisplayArea, DisplayTarget, MoveRequest, Placement, PlacementRequest,
};
use serde_json::{Value, from_str, to_string, to_value};

#[test]
fn placement_requests_keep_their_saved_form() {
    for (placement, display, area) in [
        (
            r#"{"kind":"grid","columns":2,"rows":3,"column":1,"row":2,"columnSpan":1,"rowSpan":1}"#,
            r#"{"kind":"ordered-index","orderedIndex":2}"#,
            "full",
        ),
        (
            r#"{"kind":"centered","widthRatio":0.7,"heightRatio":0.5}"#,
            r#"{"kind":"main"}"#,
            "visible",
        ),
        (
            r#"{"kind":"fill"}"#,
            r#"{"kind":"point","x":-10.0,"y":20.5}"#,
            "full",
        ),
        (
            r#"{"kind":"fill"}"#,
            r#"{"kind":"display-identifier","displayIdentifier":18446744073709551615}"#,
            "full",
        ),
        (
            r#"{"kind":"fill"}"#,
            r#"{"kind":"containing-window"}"#,
            "visible",
        ),
    ] {
        let saved = format!(
            r#"{{"placement":{placement},"screen":{display},"area":"{area}","inset":6.0,"gap":4.0}}"#
        );
        let request: PlacementRequest = from_str(&saved).unwrap();
        let expected: Value = from_str(&saved).unwrap();
        assert_eq!(to_value(request).unwrap(), expected);
    }
}

#[test]
fn left_out_fields_get_their_defaults() {
    let request: PlacementRequest = from_str(r#"{"placement":{"kind":"fill"}}"#).unwrap();
    assert_eq!(request, Placement::Fill.into());
    assert_eq!(request.display, DisplayTarget::ContainingWindow);
    assert_eq!(request.area, DisplayArea::Visible);
    let request: MoveRequest = from_str(r#"{"direction":"previous"}"#).unwrap();
    assert_eq!(request, Direction::Previous.into());
    assert_eq!(
        to_string(&request).unwrap(),
        r#"{"direction":"previous","preservesRelativePosition":true}"#
    );
}

#[test]
fn coordinates_keep_every_bit() {
    for value in [
        f64::MAX,
        -0.0,
        f64::from_bits(1),
        9_223_372_036_854_774_784.0,
    ] {
        let target = DisplayTarget::Point {
            x: value,
            y: -value,
        };
        let saved = to_string(&target).unwrap();
        let DisplayTarget::Point { x, y } = from_str(&saved).unwrap() else {
            panic!("expected a point");
        };
        assert_eq!(
            (x.to_bits(), y.to_bits()),
            (value.to_bits(), (-value).to_bits())
        );
    }
}

#[test]
fn invalid_requests_are_errors() {
    for invalid in [
        r#"[{"kind":"fill"}]"#,
        r#"{"placement":["fill"]}"#,
        r#"{"placement":{"kind":"fill"},"screen":["main"]}"#,
        r#"{"screen":{"kind":"main"}}"#,
        r#"{"placement":null}"#,
        r#"{"placement":{"kind":"fill"},"screen":null}"#,
        r#"{"placement":{"kind":"fill"},"area":null}"#,
        r#"{"placement":{"kind":"fill"},"inset":null}"#,
        r#"{"placement":{"kind":"fill"},"other":{}}"#,
        r#"{"placement":{"kind":"fill"},"inset":1,"inset":2}"#,
        r#"{"placement":{"kind":"fill","columns":2}}"#,
        r#"{"placement":{"kind":"centered","widthRatio":0.7,"heightRatio":0.5,"column":1}}"#,
        r#"{"placement":{"kind":"fill"},"screen":{"kind":"main","x":10}}"#,
        r#"{"placement":{"kind":"fill"},"screen":{"kind":"containing-window","orderedIndex":2}}"#,
        r#"{"placement":{"kind":"fill"},"screen":{"kind":"point","x":10,"y":20,"orderedIndex":7}}"#,
    ] {
        assert!(from_str::<PlacementRequest>(invalid).is_err(), "{invalid}");
    }
    for invalid in [
        r#"["next",false]"#,
        r#"{"preservesRelativePosition":true}"#,
        r#"{"direction":"NEXT"}"#,
        r#"{"direction":"next","preservesRelativePosition":null}"#,
        r#"{"direction":"next","other":{}}"#,
    ] {
        assert!(from_str::<MoveRequest>(invalid).is_err(), "{invalid}");
    }
}
