use desktop_actions::*;

fn evaluate(kind: ActionKind, value: &str, shortcuts: &[&str]) -> TextInputEvaluation {
    evaluate_text_input(
        kind,
        value,
        Platform::Macos,
        shortcuts.iter().copied(),
        |_| None,
    )
    .unwrap()
}

#[test]
fn evaluation_result_serializes_proposals_and_issues() {
    let result = evaluate(ActionKind::RunShortcut, " MORNING ", &["Morning"]);
    assert_eq!(
        serde_json::to_value(result).unwrap(),
        serde_json::json!({
            "normalizedValue": "MORNING",
            "confirmedValue": "Morning",
            "issue": null,
            "canConfirm": true,
        })
    );
    let result = evaluate(ActionKind::OpenURL, "https:example", &[]);
    assert_eq!(
        serde_json::to_value(result).unwrap(),
        serde_json::json!({
            "normalizedValue": "https:example",
            "confirmedValue": "https:example",
            "issue": "invalid-url",
            "canConfirm": false,
        })
    );
}

#[test]
fn catalog_forms_match_shapes_and_never_depend_on_language_name_spelling() {
    for entry in catalog() {
        let expected = match entry.input_form {
            InputForm::None => InputShape::None,
            InputForm::WindowPlacement => InputShape::WindowPlacement,
            InputForm::WindowMove => InputShape::WindowMove,
            _ => InputShape::String,
        };
        assert_eq!(entry.input_descriptor.shape, expected);
    }
    assert_eq!(ActionKind::OpenURL.descriptor().input_form, InputForm::Url);
    assert_eq!(
        ActionKind::RunShortcut.descriptor().input_form,
        InputForm::Shortcut
    );
}

#[test]
fn input_validation_shares_executable_plans_without_changing_the_draft() {
    for (kind, value, issue) in [
        (
            ActionKind::OpenURL,
            "https:example",
            TextInputIssue::InvalidUrl,
        ),
        (
            ActionKind::OpenURL,
            "bad\0value",
            TextInputIssue::InvalidUrl,
        ),
        (
            ActionKind::KeyboardShortcut,
            "cmd",
            TextInputIssue::InvalidKeyboardShortcut,
        ),
        (
            ActionKind::OpenFolder,
            "bad\0value",
            TextInputIssue::InvalidInput,
        ),
    ] {
        let evaluation = evaluate(kind, value, &[]);
        assert_eq!(evaluation.normalized_value, value);
        assert_eq!(evaluation.confirmed_value, value);
        assert_eq!(evaluation.issue, Some(issue));
        assert!(!evaluation.can_confirm);
    }
    let evaluation = evaluate(ActionKind::OpenURL, "  https://example.com  ", &[]);
    assert_eq!(evaluation.normalized_value, "https://example.com");
    assert_eq!(evaluation.confirmed_value, "https://example.com");
    assert_eq!(evaluation.issue, None);
    assert!(evaluation.can_confirm);
    let empty = evaluate(ActionKind::OpenURL, " \u{2003}\n", &[]);
    assert_eq!(empty.normalized_value, "");
    assert_eq!(empty.confirmed_value, "");
    assert_eq!(empty.issue, None);
    assert!(!empty.can_confirm);
}

#[test]
fn shortcut_selection_is_exact_first_unambiguous_and_order_independent() {
    for names in [["Morning", "morning"], ["morning", "Morning"]] {
        for name in &names {
            let evaluation = evaluate(ActionKind::RunShortcut, name, &names);
            assert_eq!(evaluation.confirmed_value, *name);
            assert!(evaluation.can_confirm);
        }
        let evaluation = evaluate(ActionKind::RunShortcut, "MORNING", &names);
        assert_eq!(evaluation.issue, Some(TextInputIssue::AmbiguousShortcut));
        assert_eq!(evaluation.normalized_value, "MORNING");
        assert_eq!(evaluation.confirmed_value, "MORNING");
        assert!(!evaluation.can_confirm);
    }
    let evaluation = evaluate(
        ActionKind::RunShortcut,
        " MORNING ",
        &["Morning", "Morning"],
    );
    assert_eq!(evaluation.normalized_value, "MORNING");
    assert_eq!(evaluation.confirmed_value, "Morning");
    assert!(evaluation.can_confirm);
    let missing = evaluate(ActionKind::RunShortcut, "Missing", &["Morning"]);
    assert_eq!(missing.issue, Some(TextInputIssue::ShortcutNotFound));
    assert_eq!(missing.normalized_value, "Missing");
    assert_eq!(missing.confirmed_value, "Missing");
    assert!(!missing.can_confirm);
    let manual = evaluate(ActionKind::RunShortcut, " Manual ", &[]);
    assert_eq!(manual.normalized_value, "Manual");
    assert_eq!(manual.confirmed_value, "Manual");
    assert!(manual.can_confirm);
}

#[test]
fn format_characters_and_unicode_names_survive_input_evaluation() {
    for kind in [
        ActionKind::RunShortcut,
        ActionKind::OpenFolder,
        ActionKind::LaunchApplication,
    ] {
        let value = "\u{200b}日本語\u{200b}";
        assert_eq!(
            evaluate(kind, &format!("  {value}\n"), &[]).confirmed_value,
            value
        );
    }
    let evaluation = evaluate(
        ActionKind::RunShortcut,
        " \u{200b}Example ",
        &["Example", "\u{200b}Example"],
    );
    assert_eq!(evaluation.normalized_value, "\u{200b}Example");
    assert_eq!(evaluation.confirmed_value, "\u{200b}Example");
    assert!(evaluation.can_confirm);
}

#[test]
fn keyboard_confirmation_distinguishes_unsupported_platform_from_malformed_input() {
    for (value, platform, expected_issue) in [
        (
            "fn+f11",
            Platform::Windows,
            Some(TextInputIssue::UnsupportedPlatform),
        ),
        ("fn+f11", Platform::Macos, None),
        ("ctrl+f24", Platform::Windows, None),
        (
            "fn++f11",
            Platform::Windows,
            Some(TextInputIssue::InvalidKeyboardShortcut),
        ),
    ] {
        let evaluation = evaluate_text_input(
            ActionKind::KeyboardShortcut,
            value,
            platform,
            std::iter::empty(),
            |_| None,
        )
        .unwrap();
        assert_eq!(evaluation.issue, expected_issue);
        assert_eq!(evaluation.can_confirm, expected_issue.is_none());
        assert_eq!(evaluation.normalized_value, value);
        assert_eq!(evaluation.confirmed_value, value);
    }
}

#[test]
fn unsupported_actions_and_non_text_forms_cannot_be_confirmed() {
    let evaluation = evaluate_text_input(
        ActionKind::RunShortcut,
        "Morning",
        Platform::Windows,
        ["Morning"].into_iter(),
        |_| panic!("no directory observation required"),
    )
    .unwrap();
    assert_eq!(evaluation.issue, Some(TextInputIssue::UnsupportedPlatform));
    assert_eq!(evaluation.normalized_value, "Morning");
    assert_eq!(evaluation.confirmed_value, "Morning");
    assert!(!evaluation.can_confirm);
    assert!(
        evaluate_text_input(
            ActionKind::Copy,
            "draft",
            Platform::Macos,
            std::iter::empty(),
            |_| panic!("no directory observation required"),
        )
        .is_none()
    );
}

#[test]
fn directory_lookup_uses_the_validated_folder_path() {
    for (available, issue) in [
        (Some(true), None),
        (Some(false), Some(TextInputIssue::DirectoryUnavailable)),
        (None, None),
    ] {
        for (platform, folder) in [
            (Platform::Macos, "/fixture/例\u{200b}"),
            (Platform::Windows, "C:\\例\u{200b}"),
        ] {
            let evaluation = evaluate_text_input(
                ActionKind::OpenFolder,
                &format!(" \u{2003}{folder} \n"),
                platform,
                std::iter::empty(),
                |path| {
                    assert_eq!(path, folder);
                    available
                },
            )
            .unwrap();
            assert_eq!(evaluation.normalized_value, folder);
            assert_eq!(evaluation.confirmed_value, folder);
            assert_eq!(evaluation.issue, issue);
            assert_eq!(evaluation.can_confirm, issue.is_none());
        }
    }
    for (kind, value, can_confirm) in [
        (ActionKind::OpenFolder, " \n", false),
        (ActionKind::OpenFolder, "C:\\bad\0path", false),
        (ActionKind::OpenFolder, "relative", false),
        (ActionKind::OpenURL, "https://example.com", true),
    ] {
        let evaluation =
            evaluate_text_input(kind, value, Platform::Windows, std::iter::empty(), |_| {
                panic!("no directory observation required")
            })
            .unwrap();
        assert_eq!(evaluation.can_confirm, can_confirm);
    }
}
