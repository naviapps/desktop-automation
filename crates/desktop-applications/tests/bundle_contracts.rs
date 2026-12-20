use desktop_applications::{
    LaunchLookup, LaunchTargetKind, RegistrationFailure, plan_application_launch,
    select_display_name,
};

#[test]
fn macos_launch_plans_paths_and_orders_installed_lookups() {
    use LaunchLookup::{Named, Registered};
    use LaunchTargetKind::{ExplicitPath, InvalidPath, Search};

    for (target, kind, order, file_name) in [
        ("~/Editor.app", ExplicitPath, [].as_slice(), None),
        ("folder/Editor.app", ExplicitPath, [].as_slice(), None),
        (
            "folder/\u{301}Editor.app",
            ExplicitPath,
            [].as_slice(),
            None,
        ),
        ("folder/Editor.app\0", InvalidPath, [].as_slice(), None),
        (
            "Editor",
            Search,
            [Named, Registered].as_slice(),
            Some("Editor.app"),
        ),
        (
            "com.example.Editor",
            Search,
            [Registered, Named].as_slice(),
            Some("com.example.Editor.app"),
        ),
        (
            "Editor.ApP",
            Search,
            [Registered, Named].as_slice(),
            Some("Editor.ApP"),
        ),
        ("", Search, [Named, Registered].as_slice(), None),
        ("Editor.app\0", Search, [Registered, Named].as_slice(), None),
    ] {
        let plan = plan_application_launch(target);
        assert_eq!(plan.kind, kind, "{target:?}");
        assert_eq!(plan.order, order, "{target:?}");
        assert_eq!(plan.bundle_file_name.as_deref(), file_name, "{target:?}");
    }
}

#[test]
fn installed_names_keep_their_spelling_and_follow_foundation_extension_rules() {
    for (target, expected) in [
        (".app", ".app.app"),
        ("..app", "..app.app"),
        ("...app", "...app.app"),
        ("....app", "....app"),
        (".Hidden.APP", ".Hidden.APP"),
        ("Editor..app", "Editor..app"),
        ("Editor.app ", "Editor.app .app"),
        ("Editor.app.", "Editor.app..app"),
        ("Editor%2eapp", "Editor%2eapp.app"),
        (" Editor\u{200b}", " Editor\u{200b}.app"),
    ] {
        let plan = plan_application_launch(target);
        assert_eq!(
            plan.bundle_file_name.as_deref(),
            Some(expected),
            "{target:?}"
        );
    }
}

#[test]
fn only_an_unresolved_registration_lookup_falls_back_to_the_installed_name() {
    use RegistrationFailure::*;

    for (error, another_registration, installed_name) in [
        (InvalidApplicationBundleUrl, true, false),
        (ApplicationBundleNotFound, true, false),
        (InvalidBundleIdentifier, false, true),
        (InstalledApplicationNotFound, false, true),
        (RequestRejected, false, false),
    ] {
        let fallback = error.fallback();
        assert_eq!(fallback.try_another_registration, another_registration);
        assert_eq!(fallback.try_installed_name, installed_name);
    }
}

#[test]
fn display_name_selection_preserves_the_first_nonblank_candidate() {
    assert_eq!(
        select_display_name([
            None,
            Some(""),
            Some("\r\n\u{200b}\u{3000}"),
            Some(" Editor "),
            Some("Second")
        ]),
        Some(" Editor ")
    );
    assert_eq!(select_display_name([None, Some("\u{200b}\t")]), None);
    assert_eq!(
        select_display_name([Some("\u{2060}"), Some("Editor")]),
        Some("\u{2060}")
    );
}
