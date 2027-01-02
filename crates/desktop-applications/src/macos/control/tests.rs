use std::cell::Cell;

use super::*;
use ControlError as Error;

const PID: i32 = 456;
const START_TIME: u64 = 42;
const BUNDLE: &str = "dev.example.fixture";

const TARGET: ApplicationTarget<'_> = ApplicationTarget {
    identity: ProcessIdentity {
        process_id: PID as u32,
        start_time: START_TIME,
    },
    identifier: Some((IdentifierKind::Bundle, BUNDLE)),
    terminated: false,
};

struct FakeApplication<'a> {
    pid: i32,
    start_time: u64,
    bundle: Option<&'a str>,
    terminated: Cell<bool>,
    terminates_during_validation: bool,
    accepted: bool,
    sent: &'a Cell<Option<ApplicationControl>>,
}

impl<'a> FakeApplication<'a> {
    fn new(sent: &'a Cell<Option<ApplicationControl>>) -> Self {
        Self {
            pid: PID,
            start_time: START_TIME,
            bundle: Some(BUNDLE),
            terminated: Cell::new(false),
            terminates_during_validation: false,
            accepted: true,
            sent,
        }
    }
}

impl RunningApplication for FakeApplication<'_> {
    fn process_identifier(&self) -> i32 {
        self.pid
    }

    fn is_terminated(&self) -> bool {
        self.terminated
            .replace(self.terminated.get() || self.terminates_during_validation)
    }

    fn start_time(&self) -> u64 {
        self.start_time
    }

    fn bundle_identifier(&self) -> Option<String> {
        self.bundle.map(str::to_owned)
    }

    fn request(&self, request: ApplicationControl) -> bool {
        assert_eq!(self.sent.replace(Some(request)), None);
        self.accepted
    }
}

#[test]
fn current_activation_checks_liveness_and_forwards_the_request() {
    let sent = Cell::new(None);
    assert_eq!(
        activate_current(
            None::<FakeApplication<'_>>,
            NSApplicationActivationOptions::empty()
        ),
        Err(Error::ApplicationNotFound)
    );
    assert_eq!(
        activate_current(
            Some(FakeApplication {
                pid: 0,
                ..FakeApplication::new(&sent)
            }),
            NSApplicationActivationOptions::empty()
        ),
        Err(Error::InvalidProcessIdentifier)
    );
    let application = FakeApplication::new(&sent);
    application.terminated.set(true);
    assert_eq!(
        activate_current(Some(application), NSApplicationActivationOptions::empty()),
        Err(Error::ApplicationTerminated)
    );
    assert_eq!(sent.get(), None);

    let application = FakeApplication {
        start_time: 0,
        bundle: None,
        ..FakeApplication::new(&sent)
    };
    assert_eq!(
        activate_current(
            Some(application),
            NSApplicationActivationOptions::ActivateAllWindows
        ),
        Ok(())
    );
    assert_eq!(
        sent.take(),
        Some(ApplicationControl::Activate(
            NSApplicationActivationOptions::ActivateAllWindows
        ))
    );

    let application = FakeApplication {
        accepted: false,
        ..FakeApplication::new(&sent)
    };
    assert_eq!(
        activate_current(Some(application), NSApplicationActivationOptions::empty()),
        Err(Error::RequestRejected)
    );
    assert_eq!(
        sent.get(),
        Some(ApplicationControl::Activate(
            NSApplicationActivationOptions::empty()
        ))
    );
}

#[test]
fn invalid_pid_terminated_record_and_invalid_bundle_short_circuit_lookup_in_order() {
    let mut expected = TARGET;
    expected.terminated = true;
    expected.identifier = Some((IdentifierKind::Bundle, " \t\n"));
    let lookup = |_| -> Option<FakeApplication<'_>> { panic!("invalid record reached lookup") };
    for pid in [0, u32::MAX] {
        expected.identity.process_id = pid;
        assert_eq!(
            control_running(expected, ApplicationControl::Hide, lookup),
            Err(Error::InvalidProcessIdentifier)
        );
    }
    expected.identity.process_id = PID as u32;
    assert_eq!(
        control_running(expected, ApplicationControl::Hide, lookup),
        Err(Error::ApplicationTerminated)
    );
    expected.terminated = false;
    expected.identity.start_time = 0;
    assert_eq!(
        control_running(expected, ApplicationControl::Hide, lookup),
        Err(Error::InvalidBundleIdentifier)
    );
}

#[test]
fn lookup_errors_take_precedence_over_identity_metadata() {
    let sent = Cell::new(None);
    let expected = ApplicationTarget {
        identity: ProcessIdentity {
            start_time: 0,
            ..TARGET.identity
        },
        ..TARGET
    };
    assert_eq!(
        control_running(expected, ApplicationControl::Hide, |_| None::<
            FakeApplication<'_>,
        >),
        Err(Error::ApplicationNotFound)
    );
    for pid in [-1, PID + 1] {
        let application = FakeApplication {
            pid,
            ..FakeApplication::new(&sent)
        };
        application.terminated.set(true);
        assert_eq!(
            control_running(expected, ApplicationControl::Hide, |_| Some(application)),
            Err(Error::ApplicationNotFound)
        );
    }
    let application = FakeApplication::new(&sent);
    application.terminated.set(true);
    assert_eq!(
        control_running(expected, ApplicationControl::Hide, |_| Some(application)),
        Err(Error::ApplicationTerminated)
    );
    assert_eq!(sent.get(), None);
}

#[test]
fn failed_identity_revalidation_prevents_requests() {
    let sent = Cell::new(None);
    let cases = [
        (0, Some(BUNDLE), false, Error::ProcessIdentityUnavailable),
        (
            START_TIME + 1,
            Some(BUNDLE),
            false,
            Error::ProcessIdentityMismatch,
        ),
        (
            START_TIME,
            None,
            false,
            Error::ApplicationBundleIdentifierUnavailable,
        ),
        (
            START_TIME,
            Some("dev.example.other"),
            false,
            Error::ApplicationBundleIdentifierMismatch,
        ),
        (
            START_TIME,
            Some("\0"),
            false,
            Error::InvalidBundleIdentifier,
        ),
        (START_TIME + 1, None, true, Error::ApplicationTerminated),
    ];
    for (start_time, bundle, terminates_during_validation, error) in cases {
        let application = FakeApplication {
            start_time,
            bundle,
            terminates_during_validation,
            ..FakeApplication::new(&sent)
        };
        assert_eq!(
            control_running(TARGET, ApplicationControl::ForceTerminate, |_| Some(
                application
            )),
            Err(error)
        );
        assert_eq!(sent.get(), None);
    }

    let expected = ApplicationTarget {
        identifier: Some((IdentifierKind::Executable, BUNDLE)),
        ..TARGET
    };
    assert_eq!(
        control_running(expected, ApplicationControl::Hide, |_| Some(
            FakeApplication::new(&sent)
        )),
        Err(Error::ApplicationBundleIdentifierMismatch)
    );
    assert_eq!(sent.get(), None);
}

#[test]
fn recorded_identity_needs_a_creation_token_and_matching_identifier_bytes() {
    let sent = Cell::new(None);
    let expected = ApplicationTarget {
        identity: ProcessIdentity {
            start_time: 0,
            ..TARGET.identity
        },
        identifier: None,
        ..TARGET
    };
    assert_eq!(
        control_running(
            expected,
            ApplicationControl::Activate(NSApplicationActivationOptions::empty()),
            |_| Some(FakeApplication::new(&sent))
        ),
        Err(Error::ProcessIdentityUnavailable)
    );

    let expected = ApplicationTarget {
        identifier: Some((IdentifierKind::Bundle, "dev.example.\u{212A}")),
        ..TARGET
    };
    let application = FakeApplication {
        bundle: Some("dev.example.K"),
        ..FakeApplication::new(&sent)
    };
    assert_eq!(
        control_running(expected, ApplicationControl::ForceTerminate, |_| Some(
            application
        )),
        Err(Error::ApplicationBundleIdentifierMismatch)
    );
    assert_eq!(sent.get(), None);
}

#[test]
fn requests_use_the_revalidated_application_and_report_rejection() {
    let requests = [
        ApplicationControl::Activate(NSApplicationActivationOptions::empty()),
        ApplicationControl::Activate(NSApplicationActivationOptions::ActivateAllWindows),
        ApplicationControl::Hide,
        ApplicationControl::Terminate,
        ApplicationControl::ForceTerminate,
    ];
    let expected = ApplicationTarget {
        identifier: Some((IdentifierKind::Bundle, " dev.example.fixture\n")),
        ..TARGET
    };
    for request in requests {
        for (accepted, outcome) in [(true, Ok(())), (false, Err(Error::RequestRejected))] {
            let sent = Cell::new(None);
            let application = FakeApplication {
                bundle: Some("\tdev.example.fixture "),
                accepted,
                ..FakeApplication::new(&sent)
            };
            assert_eq!(
                control_running(expected, request, |pid| {
                    assert_eq!(pid, PID);
                    Some(application)
                }),
                outcome
            );
            assert_eq!(sent.get(), Some(request));
        }
    }
}

#[test]
fn missing_recorded_identifier_allows_a_matching_process_identity() {
    let sent = Cell::new(None);
    let expected = ApplicationTarget {
        identifier: None,
        ..TARGET
    };
    let request = ApplicationControl::Hide;
    let application = FakeApplication {
        bundle: Some("dev.example.other"),
        ..FakeApplication::new(&sent)
    };
    assert_eq!(
        control_running(expected, request, |_| Some(application)),
        Ok(())
    );
    assert_eq!(sent.get(), Some(request));
}
