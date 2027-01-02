use desktop_actions::{ActionDescriptor, ActionInput, CodecErrorCode, InputShape, catalog};

#[test]
fn tagged_inputs_reject_missing_null_malformed_duplicate_and_unknown_fields() {
    for bad in [
        r#"{}"#,
        r#"{"shape":"none","value":null}"#,
        r#"{"shape":"string"}"#,
        r#"{"shape":"string","value":" \t\u0085"}"#,
        r#"{"shape":"string","value":null}"#,
        r#"{"shape":"string","value":{"direction":"next"}}"#,
        r#"{"shape":"string","value":"x","value":"y"}"#,
        r#"{"shape":"string","value":"x","metadata":{}}"#,
        r#"{"shape":"window-placement","value":{"placement":{"kind":"fill","columns":2}}}"#,
        r#"{"shape":"window-placement","value":{"placement":{"kind":"fill"},"screen":null}}"#,
        r#"{"shape":"window-move","value":{"direction":"next","direction":"previous"}}"#,
        r#"{"shape":"window-move","value":{"direction":"next","preservesRelativePosition":null}}"#,
    ] {
        assert_eq!(
            ActionInput::decode(bad.as_bytes()).unwrap_err().code,
            CodecErrorCode::InvalidData,
            "{bad}"
        );
    }
}

#[test]
fn tagged_inputs_normalize_text_and_window_values_without_losing_identity() {
    for (source, canonical) in [
        (
            r#"{"shape":"string","value":" \t\u200bExample\u200b\n "}"#,
            "{\"shape\":\"string\",\"value\":\"\u{200b}Example\u{200b}\"}",
        ),
        (
            r#"{"shape":"window-placement","value":{"placement":{"kind":"fill"},"screen":{"kind":"display-identifier","displayIdentifier":18446744073709551615},"inset":-1}}"#,
            r#"{"shape":"window-placement","value":{"placement":{"kind":"fill"},"screen":{"kind":"display-identifier","displayIdentifier":18446744073709551615},"area":"visible","inset":0.0}}"#,
        ),
        (
            r#"{"shape":"window-move","value":{"direction":"previous","preservesRelativePosition":false}}"#,
            r#"{"shape":"window-move","value":{"direction":"previous","preservesRelativePosition":false}}"#,
        ),
    ] {
        let value = ActionInput::decode(source.as_bytes()).unwrap();
        assert_eq!(serde_json::to_string(&value).unwrap(), canonical);
        assert_eq!(ActionInput::decode(canonical.as_bytes()).unwrap(), value);
    }
    assert_ne!(
        ActionInput::decode(br#"{"shape":"string","value":"\u00e9"}"#).unwrap(),
        ActionInput::decode(br#"{"shape":"string","value":"e\u0301"}"#).unwrap()
    );
}

#[test]
fn catalog_examples_match_their_actions_and_every_entry_keeps_its_saved_form() {
    for entry in catalog() {
        let input = &entry.input_descriptor;
        assert_eq!(
            input
                .parameter
                .as_ref()
                .map_or(InputShape::None, |parameter| parameter
                    .example_input
                    .shape()),
            input.shape
        );
        if let Some(parameter) = &input.parameter {
            for label in [&parameter.name, &parameter.description] {
                assert!(!label.is_empty() && label.trim() == label, "{label:?}");
            }
            let example = parameter.example_input.clone();
            assert_eq!(example.clone().normalized().unwrap(), example);
        }
        let saved = serde_json::to_string(entry).unwrap();
        assert_eq!(
            &serde_json::from_str::<ActionDescriptor>(&saved).unwrap(),
            entry
        );
    }
}

#[test]
fn input_values_keep_their_saved_form() {
    for (shape, saved) in [
        (InputShape::String, r#""text""#),
        (
            InputShape::WindowPlacement,
            r#"{"placement":{"kind":"fill"},"screen":{"kind":"main"},"area":"visible","inset":8.0}"#,
        ),
        (
            InputShape::WindowPlacement,
            r#"{"placement":{"kind":"fill"},"screen":{"kind":"main"},"area":"full","inset":0.0,"gap":4.0}"#,
        ),
        (
            InputShape::WindowMove,
            r#"{"direction":"next","preservesRelativePosition":false}"#,
        ),
    ] {
        let input = ActionInput::decode_value(shape, saved).unwrap();
        assert_eq!(input.shape(), shape);
        assert_eq!(input.encode_value(), saved);
    }
    for (shape, invalid) in [
        (InputShape::None, "null"),
        (InputShape::String, r#""  ""#),
        (
            InputShape::WindowPlacement,
            r#"{"placement":{"kind":"fill"},"display":{"kind":"main"}}"#,
        ),
        (InputShape::WindowMove, r#"{"kind":"fill"}"#),
    ] {
        let error = ActionInput::decode_value(shape, invalid).unwrap_err();
        assert_eq!(error.code, CodecErrorCode::InvalidData, "{invalid}");
    }
}
