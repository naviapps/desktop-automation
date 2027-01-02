use std::time::{SystemTime, UNIX_EPOCH};

use objc2::{AnyThread, DefinedClass, define_class, msg_send};

use super::*;

#[test]
fn bundle_lookup_trims_input_and_compares_canonical_spelling() {
    autoreleasepool(|_| {
        let spelling = "com.example.cafe\u{301}";
        let input = normalized_bundle_identifier("\u{2003}com.example.café\n").unwrap();
        let actual = NSString::from_str(spelling);
        assert!(bundle_identifier_matches(&actual, &input));
        assert_eq!(copy_string(&actual), spelling);

        for distinct in ["com.example.Café", " com.example.café", "com.example.cafe"] {
            assert!(!bundle_identifier_matches(
                &NSString::from_str(distinct),
                &input
            ));
        }
    });
}

#[test]
fn bundle_lookup_preserves_live_candidates_and_recorded_names_in_order() {
    autoreleasepool(|_| check_bundle_lookup_order());
}

fn check_bundle_lookup_order() {
    let identifier = "com.example.café";
    let matching = Some(identifier);
    let alternate_spelling = "com.example.cafe\u{301}";
    let localized_name = "  Localized 名  ";
    let applications = matching_running_applications("\tcom.example.café \n", |query| {
        assert_eq!(copy_string(query), identifier);
        NSArray::from_retained_slice(&[
            application(0, matching, Some("Zero PID"), false),
            application(55, matching, None, false),
            application(-1, matching, Some("Negative PID"), false),
            application(39, matching, Some(""), false),
            application(41, matching, Some("Terminated"), true),
            application(27, None, Some("Missing Identifier"), false),
            application(67, Some("com.example.Café"), Some("Different Case"), false),
            application(13, matching, Some(" \n"), false),
            application(24, Some(alternate_spelling), Some(localized_name), false),
        ])
    })
    .collect::<Vec<_>>();
    let pids: Vec<_> = applications
        .iter()
        .map(|application| application.processIdentifier())
        .collect();
    assert_eq!(pids, [55, 39, 13, 24]);

    let names: Vec<_> = applications
        .iter()
        .map(|application| recorded_display_name(application))
        .collect();
    assert_eq!(
        names,
        [
            None,
            Some("".into()),
            Some(" \n".into()),
            Some(localized_name.into())
        ]
    );

    let candidates = matching_running_applications(identifier, |_| {
        applications.into_iter().chain(std::iter::once_with(|| {
            panic!("selection inspected a candidate after the first usable name");
        }))
    });
    assert_eq!(
        first_usable_running_display_name(
            candidates.map(|application| recorded_display_name(&application)),
            usize::MAX,
        )
        .as_deref(),
        Some(localized_name)
    );
}

#[test]
fn running_name_selection_preserves_order_spelling_and_byte_limit() {
    let maximum_bytes = 10;
    let oversized = "é".repeat(maximum_bytes / 2 + 1);
    let recorded = " E\u{301}\0 \n";
    let names = [
        None,
        Some("\u{200b}\t".into()),
        Some(oversized),
        Some(recorded.into()),
    ]
    .into_iter()
    .chain(std::iter::once_with(|| {
        panic!("selection read past the first usable name");
    }));
    assert_eq!(
        first_usable_running_display_name(names, maximum_bytes).as_deref(),
        Some(recorded)
    );

    let limit = "é".repeat(maximum_bytes / 2);
    assert_eq!(
        first_usable_running_display_name([Some(limit)].into_iter(), maximum_bytes)
            .map(|name| name.len()),
        Some(maximum_bytes)
    );
    assert_eq!(
        first_usable_running_display_name([None, Some("".into())].into_iter(), maximum_bytes),
        None
    );
}

#[test]
fn invalid_bundle_queries_do_not_lookup_candidates() {
    autoreleasepool(|_| {
        for invalid in ["", "\t\n", "com.example.\0app", "com.example.\napp"] {
            let mut applications = matching_running_applications(invalid, |_| -> Vec<_> {
                panic!("invalid bundle identifier reached AppKit")
            });
            assert!(applications.next().is_none());
        }
        assert!(
            matching_running_applications("com.example.missing", |_| Vec::new())
                .next()
                .is_none()
        );
    });
}

#[test]
fn native_string_projection_keeps_null_and_non_ascii_bytes() {
    let spelling = "cafe\u{301}\0🦀\0";
    assert_eq!(copy_string(&NSString::from_str(spelling)), spelling);
    assert_eq!(copy_string(&NSString::from_str("")), "");
}

#[test]
fn launch_date_preserves_existing_rounded_epoch_token() {
    assert_eq!(launch_token(1.0 / 128.0), 7_813);
    assert_eq!(launch_token(1_700_000_000.125), 1_700_000_000_125_000);
    for invalid in [0.0, 0.000_000_1, -1.0, f64::INFINITY, f64::NAN, 1e20] {
        assert_eq!(launch_token(invalid), 0);
    }
}

#[test]
fn the_kernel_reports_the_start_time_of_live_processes() {
    let own = i32::try_from(std::process::id()).unwrap();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let started = process_start_time(own).unwrap();
    assert!(started > 0 && u128::from(started) <= now.as_micros());
    assert_eq!(process_start_time(own), Some(started));
    assert!(process_start_time(1).is_some_and(|first| first < started));
    for invalid in [-1, 0, i32::MAX] {
        assert_eq!(process_start_time(invalid), None);
    }
}

#[test]
fn every_running_application_has_a_start_time() {
    autoreleasepool(|_| {
        for application in native_running_applications(&NSWorkspace::sharedWorkspace()) {
            // AppKit can list a process that has quit.
            if process_start_time(application.processIdentifier()).is_some() {
                assert!(start_time(&application) > 0, "{:?}", snapshot(&application));
            }
        }
    });
}

#[test]
fn current_and_pid_queries_agree_with_appkit() {
    autoreleasepool(|_| {
        // The test only observes its own process, which may lack a Launch Services registration.
        let native = NSRunningApplication::currentApplication();
        let pid = native.processIdentifier();
        let expected = (pid > 0 && !native.isTerminated()).then(|| ApplicationSnapshot {
            identity: ProcessIdentity {
                process_id: pid as u32,
                start_time: start_time(&native),
            },
            identifier: native
                .bundleIdentifier()
                .map(|value| ApplicationIdentifier {
                    kind: IdentifierKind::Bundle,
                    value: value.to_string(),
                }),
            display_name: native.localizedName().map(|value| value.to_string()),
            terminated: false,
        });
        assert_eq!(current_application(), expected);

        let pid = i32::try_from(std::process::id()).unwrap();
        let expected = NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
            .filter(|application| {
                application.processIdentifier() == pid && !application.isTerminated()
            })
            .map(|application| snapshot(&application));
        assert_eq!(running_application(pid), expected);
        assert!(running_application(0).is_none());
        assert!(running_application(-1).is_none());
        assert!(running_application(i32::MAX).is_none());
    });
}

struct ApplicationFixtureData {
    process_identifier: i32,
    bundle_identifier: Option<&'static str>,
    localized_name: Option<&'static str>,
    terminated: bool,
}

define_class!(
    // SAFETY: The fixture uses the superclass initializer and matches the inherited selectors.
    #[unsafe(super(NSRunningApplication))]
    #[name = "NAVDesktopApplicationsQueryFixture"]
    #[ivars = ApplicationFixtureData]
    struct ApplicationFixture;

    impl ApplicationFixture {
        #[unsafe(method(processIdentifier))]
        fn process_identifier(&self) -> i32 {
            self.ivars().process_identifier
        }

        #[unsafe(method(isTerminated))]
        fn is_terminated(&self) -> bool {
            self.ivars().terminated
        }

        #[unsafe(method_id(bundleIdentifier))]
        fn bundle_identifier(&self) -> Option<Retained<NSString>> {
            self.ivars().bundle_identifier.map(NSString::from_str)
        }

        #[unsafe(method_id(localizedName))]
        fn localized_name(&self) -> Option<Retained<NSString>> {
            self.ivars().localized_name.map(NSString::from_str)
        }
    }
);

fn application(
    process_identifier: i32,
    bundle_identifier: Option<&'static str>,
    localized_name: Option<&'static str>,
    terminated: bool,
) -> Retained<NSRunningApplication> {
    let fixture = ApplicationFixture::alloc().set_ivars(ApplicationFixtureData {
        process_identifier,
        bundle_identifier,
        localized_name,
        terminated,
    });
    // SAFETY: This calls the superclass's supported initializer on the allocated instance.
    let application: Retained<ApplicationFixture> = unsafe { msg_send![super(fixture), init] };
    Retained::into_super(application)
}
