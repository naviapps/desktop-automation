use std::error::Error;

use desktop_applications::{
    ApplicationIdentifier, ApplicationResourceCache, ApplicationResourceIdentity,
    ApplicationSnapshot, IdentifierKind, ProcessIdentity, ValidationError, validate_target,
};
// Keep the adapter dependency in the foreign-platform compile check.
#[cfg(all(feature = "macos", not(target_os = "macos")))]
use desktop_applications_macos as _;

#[cfg(all(feature = "macos", target_os = "macos"))]
fn check_macos_discovery() {
    use desktop_applications_macos::{
        MainThreadMarker, RegularApplicationLabel, current_application,
        current_running_application, observe_resource_changes,
        ordered_unique_regular_application_labels, running_application, snapshot,
    };

    let main = MainThreadMarker::new().expect("run on the main thread");
    assert!(observe_resource_changes(main, None, None, |_| {}).is_none());

    let process_id = std::process::id();
    let current = snapshot(&current_running_application());
    assert!(current.identity.process_id == 0 || current.identity.process_id == process_id);
    let live_identity =
        (current.identity.process_id > 0 && !current.terminated).then_some(current.identity);
    assert_eq!(
        current_application().map(|value| value.identity),
        live_identity
    );

    // AppKit may omit a command-line process from lookups by PID.
    if let Some(found) = running_application(i32::try_from(process_id).unwrap()) {
        assert_eq!(found.identity.process_id, process_id);
        assert!(!found.terminated);
    }
    assert!(running_application(0).is_none());

    let rows = [
        ("com.example.Edit", "Editor 10"),
        ("com.example.Café", " "),
        ("com.example.Cafe\u{301}", "Editor 2"),
    ]
    .map(|(identifier, name)| RegularApplicationLabel {
        bundle_identifier: identifier.into(),
        display_name: name.into(),
    });
    let picker = ordered_unique_regular_application_labels(rows.into());
    assert_eq!(picker.len(), 2);
    assert_eq!(picker[0].bundle_identifier, "com.example.Cafe\u{301}");
    assert_eq!(picker[0].display_name, "Editor 2");
}

#[cfg(all(feature = "macos", target_os = "macos"))]
fn check_macos_errors() {
    use desktop_applications::RegistrationFailure;
    use desktop_applications_macos::{ApplicationControlError, ApplicationOpeningError};

    let reason = RegistrationFailure::InstalledApplicationNotFound;
    let error: Box<dyn Error> = ApplicationOpeningError::Registered(reason).into();
    assert_eq!(
        error.source().and_then(|cause| cause.downcast_ref()),
        Some(&reason)
    );

    let rejection = ApplicationControlError::RequestRejected;
    let error: Box<dyn Error> = rejection.into();
    assert_eq!(error.downcast_ref(), Some(&rejection));
}

fn main() -> Result<(), Box<dyn Error>> {
    let identifier = ApplicationIdentifier {
        kind: IdentifierKind::Bundle,
        value: "\u{2003}com.example.Cafe\u{301}\u{3000}".into(),
    };
    let normalized = identifier.normalized()?;
    assert_eq!(normalized.value, "com.example.Cafe\u{301}");

    let recorded = ApplicationSnapshot {
        identity: ProcessIdentity {
            process_id: 42,
            start_time: 100,
        },
        identifier: Some(identifier.clone()),
        display_name: None,
        terminated: false,
    };
    let mut observed = recorded.clone();
    observed.identifier = Some(normalized.clone());
    assert_eq!(validate_target(&recorded, &observed), Ok(()));
    observed.identifier.as_mut().unwrap().value = "com.example.Caf\u{e9}".into();
    assert_eq!(
        validate_target(&recorded, &observed),
        Err(ValidationError::IdentifierMismatch)
    );
    observed.identifier = Some(normalized.clone());
    observed.identity.start_time = 101;
    assert_eq!(
        validate_target(&recorded, &observed),
        Err(ValidationError::TargetChanged)
    );

    let mut cache = ApplicationResourceCache::default();
    let generation = cache
        .resolve(ApplicationResourceIdentity {
            identifier: (identifier.kind, &identifier.value),
            location: "fixture-location",
            revision: "fixture-revision",
            variant: "icon",
        })?
        .generation;
    assert!(cache.contains_generation(generation));
    assert!(cache.get(generation).is_none());
    assert_eq!(cache.admit(generation, "fixture-value"), Ok(None));
    assert_eq!(cache.get(generation), Some(&"fixture-value"));

    let invalidation = cache.invalidate(Some((normalized.kind, &normalized.value)))?;
    assert_eq!(invalidation, ["fixture-value"]);
    assert_eq!(cache.admit(generation, "stale"), Err("stale"));

    #[cfg(feature = "windows")]
    {
        use desktop_applications_windows::{
            ExecutablePathError, normalize_executable_path, same_executable_path_key,
        };

        let executable = normalize_executable_path(r"Z:/ConsumerFixture/Unused/../Editor.exe")?;
        assert_eq!(executable, r"Z:\ConsumerFixture\Editor.exe");
        let path: Vec<_> = executable.encode_utf16().collect();
        let lower: Vec<_> = executable.to_ascii_lowercase().encode_utf16().collect();
        assert_eq!(same_executable_path_key(&path, &lower), cfg!(windows));
        assert_eq!(
            normalize_executable_path("Editor.exe"),
            Err(ExecutablePathError::InvalidPath)
        );
    }

    #[cfg(all(feature = "macos", target_os = "macos"))]
    {
        check_macos_discovery();
        check_macos_errors();
    }

    #[cfg(all(feature = "windows", windows))]
    {
        use desktop_applications_windows::{Error as WindowsError, application};

        let process_id = std::process::id();
        let current = application(process_id)?;
        assert_eq!(current.identity.process_id, process_id);
        current.identity.validate()?;
        assert!(!current.terminated);
        let identifier = current
            .identifier
            .expect("the consumer has an executable path");
        assert_eq!(identifier.kind, IdentifierKind::Executable);
        assert!(std::path::Path::new(&identifier.value).is_absolute());

        let error: Box<dyn Error> = application(0)
            .expect_err("zero process ID is invalid")
            .into();
        assert_eq!(error.downcast_ref(), Some(&WindowsError::InvalidInput));
        println!(
            "Native Rust Windows application lookup inspected the consumer and rejected a zero process ID."
        );
    }

    println!(
        "Standalone Rust Git DesktopApplications consumer passed identity, stale target and cache invalidation."
    );
    Ok(())
}
