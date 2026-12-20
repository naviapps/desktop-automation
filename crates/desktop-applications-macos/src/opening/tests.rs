use std::{cell::Cell, ptr};

use super::*;

fn resolver() -> OpeningResolver<'static> {
    OpeningResolver {
        preferred: &|_| None,
        registrations: &|_| Vec::new(),
        path_is_directory: &|_| Some(true),
        can_open_bundle: &|_, _| true,
        is_cancelled: &|| false,
    }
}

fn file_path(url: &NSURL) -> String {
    url.path().unwrap().to_string()
}

#[test]
fn direct_opening_retains_the_exact_url_and_configuration_and_keeps_optional_identifier() {
    let url = directory_url("/fixtures/Selected.APP");
    let configuration = NSWorkspaceOpenConfiguration::configuration();
    let expected = Cell::new(None);
    let resolver = OpeningResolver {
        can_open_bundle: &|_, identifier| {
            expected.set(identifier.map(ToString::to_string));
            true
        },
        ..resolver()
    };
    for expected_identifier in [None, Some(""), Some(" com.Example.App ")] {
        let resolved = resolver
            .resolve(ApplicationOpeningTarget::Bundle {
                url: &url,
                expected_identifier,
                configuration: &configuration,
            })
            .unwrap();
        assert!(ptr::eq(resolved.url(), &*url));
        assert!(ptr::eq(resolved.configuration(), &*configuration));
        assert_eq!(resolved.source(), OpeningSource::Bundle);
        assert_eq!(expected.take().as_deref(), expected_identifier);
    }
}

#[test]
fn valid_preferred_registration_never_queries_secondaries() {
    let preferred = directory_url("/fixtures/Preferred.app");
    let configuration = NSWorkspaceOpenConfiguration::configuration();
    let bundle_identifier = NSString::from_str("com.Example.App");
    let resolver = OpeningResolver {
        preferred: &|identifier| {
            assert_eq!(identifier, &*bundle_identifier);
            Some(preferred.clone())
        },
        registrations: &|_| panic!("the preferred installation already resolved"),
        can_open_bundle: &|url, identifier| {
            assert!(ptr::eq(url, &*preferred));
            assert_eq!(identifier, Some(&*bundle_identifier));
            true
        },
        ..resolver()
    };
    let resolved = resolver
        .resolve(ApplicationOpeningTarget::Registered {
            identifier: " com.Example.App ",
            configuration: &configuration,
        })
        .unwrap();
    assert!(ptr::eq(resolved.url(), &*preferred));
    assert!(ptr::eq(resolved.configuration(), &*configuration));
    assert_eq!(resolved.source(), OpeningSource::Registered);
}

#[test]
fn stale_registrations_dedupe_standardized_urls_and_report_the_first_failure() {
    let stale = directory_url("/fixtures/Stale.app");
    let duplicate = directory_url("/fixtures/Other/../Stale.app");
    let invalid = directory_url("/fixtures/Invalid.app");
    let valid = directory_url("/fixtures/Valid.app");
    let bundle_identifier = NSString::from_str("com.Example.App");
    let make_valid = Cell::new(false);
    let stale_checks = Cell::new(0);
    let resolver = OpeningResolver {
        preferred: &|_| Some(stale.clone()),
        registrations: &|identifier| {
            assert_eq!(identifier, &*bundle_identifier);
            vec![
                duplicate.clone(),
                invalid.clone(),
                valid.clone(),
                directory_url("/fixtures/Unvisited.app"),
            ]
        },
        path_is_directory: &|url| match file_path(url).as_str() {
            "/fixtures/Stale.app" => {
                stale_checks.set(stale_checks.get() + 1);
                None
            }
            "/fixtures/Other/../Stale.app" => panic!("duplicate must be skipped"),
            "/fixtures/Valid.app" | "/fixtures/Invalid.app" => Some(true),
            "/fixtures/Unvisited.app" if make_valid.get() => panic!("first valid candidate wins"),
            _ => None,
        },
        can_open_bundle: &|url, identifier| {
            assert_eq!(identifier, Some(&*bundle_identifier));
            make_valid.get() && ptr::eq(url, &*valid)
        },
        ..resolver()
    };

    let result = resolver.resolve_registered(" com.Example.App ");
    assert_eq!(
        result,
        Err(OpeningError::Bundle(
            RegistrationFailure::ApplicationBundleNotFound
        ))
    );
    assert_eq!(stale_checks.get(), 1);

    make_valid.set(true);
    let resolved = resolver.resolve_registered(" com.Example.App ").unwrap();
    assert!(ptr::eq(&*resolved, &*valid));
    assert_eq!(stale_checks.get(), 2);
}

#[test]
fn launch_search_switches_sources_only_when_the_first_lookup_is_unresolved() {
    let registered = directory_url("/registered/Example.app");
    let name_available = Cell::new(true);
    let registration_available = Cell::new(true);
    let usable = Cell::new(true);
    let lookups = Cell::new(0);
    let resolver = OpeningResolver {
        preferred: &|_| {
            lookups.set(lookups.get() + 1);
            registration_available.get().then(|| registered.clone())
        },
        path_is_directory: &|url| {
            Some(file_path(url).starts_with("/registered/") || name_available.get())
        },
        can_open_bundle: &|_, _| usable.get(),
        ..resolver()
    };
    let launch = |target| {
        resolver.resolve(ApplicationOpeningTarget::Launch {
            target,
            search_directories: &["/names\0", "/names"],
        })
    };

    let named = launch("Example").unwrap();
    assert_eq!(named.source(), OpeningSource::Named);
    assert_eq!(file_path(named.url()), "/names/Example.app");
    assert!(named.configuration().activates());
    assert!(named.configuration().allowsRunningApplicationSubstitution());
    assert_eq!(lookups.get(), 0);

    let active = launch("Example.app").unwrap();
    assert_eq!(active.source(), OpeningSource::Registered);
    assert!(ptr::eq(active.url(), &*registered));
    assert_eq!(lookups.get(), 1);

    registration_available.set(false);
    assert_eq!(
        launch("Example.app").unwrap().source(),
        OpeningSource::Named
    );
    registration_available.set(true);
    name_available.set(false);
    assert_eq!(
        launch("Example").unwrap().source(),
        OpeningSource::Registered
    );
    name_available.set(true);
    usable.set(false);
    assert_eq!(
        launch("Example").unwrap_err(),
        OpeningError::Named(RegistrationFailure::InvalidApplicationBundleUrl)
    );
    assert_eq!(
        launch("Example.app").unwrap_err(),
        OpeningError::Registered(RegistrationFailure::InvalidApplicationBundleUrl)
    );
}

#[test]
fn explicit_paths_distinguish_missing_existing_and_unusable_items() {
    let home_app = format!("{}/Valid.app", objc2_foundation::NSHomeDirectory());
    let probes = Cell::new(0);
    let resolver = OpeningResolver {
        preferred: &|_| panic!("an explicit path must not query registrations"),
        path_is_directory: &|url| {
            probes.set(probes.get() + 1);
            match file_path(url).as_str() {
                "/fixtures/Missing.txt" => None,
                "/fixtures/File.app" => Some(false),
                "/fixtures/Directory" | "/fixtures/Unusable.app" => Some(true),
                path if path == home_app => Some(true),
                path => panic!("unexpected path {path}"),
            }
        },
        can_open_bundle: &|url, expected| {
            assert_eq!(expected, None);
            file_path(url) == home_app
        },
        ..resolver()
    };
    let launch = |target| {
        resolver.resolve(ApplicationOpeningTarget::Launch {
            target,
            search_directories: &[],
        })
    };
    for (target, error) in [
        ("/fixtures/Missing.txt", OpeningError::PathNotFound),
        ("/fixtures/File.app", OpeningError::InvalidPath),
        ("/fixtures/Directory", OpeningError::InvalidPath),
        ("/fixtures/Nul\0.app", OpeningError::InvalidPath),
        (
            "/fixtures/Unusable.app",
            OpeningError::ExplicitPath(RegistrationFailure::InvalidApplicationBundleUrl),
        ),
    ] {
        assert_eq!(launch(target).unwrap_err(), error, "{target}");
    }
    let resolved = launch("~/Valid.app").unwrap();
    assert_eq!(file_path(resolved.url()), home_app);
    assert_eq!(probes.get(), 5);
    assert_eq!(resolved.source(), OpeningSource::ExplicitPath);
    assert!(resolved.configuration().activates());
    assert!(
        !resolved
            .configuration()
            .allowsRunningApplicationSubstitution()
    );
}

#[test]
fn cancellation_during_registered_validation_prevents_secondary_lookup() {
    let cancelled = Cell::new(false);
    let resolver = OpeningResolver {
        preferred: &|_| Some(directory_url("/fixtures/Stale.app")),
        registrations: &|_| panic!("cancelled before secondary lookup"),
        path_is_directory: &|_| {
            cancelled.set(true);
            None
        },
        can_open_bundle: &|_, _| panic!("cancelled before metadata validation"),
        is_cancelled: &|| cancelled.get(),
    };
    let configuration = NSWorkspaceOpenConfiguration::configuration();
    assert_eq!(
        resolver
            .resolve(ApplicationOpeningTarget::Registered {
                identifier: "com.example.app",
                configuration: &configuration,
            })
            .unwrap_err(),
        OpeningError::Cancelled
    );
}
