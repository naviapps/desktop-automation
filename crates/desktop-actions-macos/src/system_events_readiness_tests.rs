use super::{Coordinator, Next};
use std::cell::Cell;
use std::time::Duration;

const POLL_INTERVAL: Duration = Duration::from_millis(50);

#[track_caller]
fn complete<T>(next: Option<Next<T>>, expected_running: bool) -> Vec<T> {
    let Some(Next::Complete(waiters, running)) = next else {
        panic!("expected readiness completion");
    };
    assert_eq!(running, expected_running);
    waiters
}

#[track_caller]
fn start_polling<T>(coordinator: &mut Coordinator<T>, attempt: u64) {
    assert!(matches!(
        coordinator.checked(attempt, false),
        Some(Next::Launch)
    ));
    assert!(matches!(
        coordinator.launch_completed(attempt),
        Some(Next::CheckAfter(Duration::ZERO))
    ));
}

#[test]
fn a_running_process_completes_at_the_initial_check() {
    let mut coordinator = Coordinator::new();
    let (waiter, attempt) = coordinator.add("caller");
    let attempt = attempt.unwrap();

    assert!(coordinator.launch_completed(attempt).is_none());
    assert_eq!(
        complete(coordinator.checked(attempt, true), true),
        ["caller"]
    );
    assert!(!coordinator.is_active(attempt));
    assert!(coordinator.cancel(waiter).is_none());
    assert!(coordinator.checked(attempt, true).is_none());

    let (_, next_attempt) = coordinator.add("later caller");
    assert_ne!(next_attempt.unwrap(), attempt);
}

#[test]
fn opening_requires_a_running_check_before_success() {
    let mut coordinator = Coordinator::new();
    let (_, attempt) = coordinator.add("caller");
    let attempt = attempt.unwrap();

    assert!(matches!(
        coordinator.checked(attempt, false),
        Some(Next::Launch)
    ));
    assert!(coordinator.checked(attempt, true).is_none());
    assert!(matches!(
        coordinator.launch_completed(attempt),
        Some(Next::CheckAfter(Duration::ZERO))
    ));
    assert!(coordinator.launch_completed(attempt).is_none());
    assert!(matches!(
        coordinator.checked(attempt, false),
        Some(Next::CheckAfter(POLL_INTERVAL))
    ));
    assert_eq!(
        complete(coordinator.checked(attempt, true), true),
        ["caller"]
    );
}

#[test]
fn readiness_uses_twenty_delays_and_accepts_the_final_check() {
    for running_on_final_check in [false, true] {
        let mut coordinator = Coordinator::new();
        let (_, attempt) = coordinator.add("caller");
        let attempt = attempt.unwrap();

        start_polling(&mut coordinator, attempt);
        for _ in 0..20 {
            assert!(matches!(
                coordinator.checked(attempt, false),
                Some(Next::CheckAfter(POLL_INTERVAL))
            ));
        }
        assert_eq!(
            complete(
                coordinator.checked(attempt, running_on_final_check),
                running_on_final_check
            ),
            ["caller"]
        );
        assert!(!coordinator.is_active(attempt));
        assert!(coordinator.checked(attempt, true).is_none());
    }
}

#[test]
fn the_next_caller_can_retry_after_an_open_that_never_becomes_ready() {
    let mut coordinator = Coordinator::new();
    let (_, failed_attempt) = coordinator.add("first");
    let failed_attempt = failed_attempt.unwrap();

    start_polling(&mut coordinator, failed_attempt);
    for _ in 0..20 {
        assert!(matches!(
            coordinator.checked(failed_attempt, false),
            Some(Next::CheckAfter(POLL_INTERVAL))
        ));
    }
    assert_eq!(
        complete(coordinator.checked(failed_attempt, false), false),
        ["first"]
    );

    let (_, retry_attempt) = coordinator.add("retry");
    let retry_attempt = retry_attempt.unwrap();
    assert_ne!(retry_attempt, failed_attempt);
    start_polling(&mut coordinator, retry_attempt);
    assert_eq!(
        complete(coordinator.checked(retry_attempt, true), true),
        ["retry"]
    );
}

#[test]
fn cancelling_one_waiter_leaves_the_shared_launch_with_both_survivors() {
    let mut coordinator = Coordinator::new();
    let (cancelled, attempt) = coordinator.add("cancelled");
    let attempt = attempt.unwrap();
    let (first, during_check) = coordinator.add("first");
    assert!(during_check.is_none());
    assert!(matches!(
        coordinator.checked(attempt, false),
        Some(Next::Launch)
    ));
    let (second, during_launch) = coordinator.add("second");
    assert!(during_launch.is_none());

    assert_eq!(coordinator.cancel(cancelled), Some("cancelled"));
    assert_eq!(coordinator.cancel(cancelled), None);
    assert!(coordinator.is_active(attempt));
    assert!(matches!(
        coordinator.launch_completed(attempt),
        Some(Next::CheckAfter(Duration::ZERO))
    ));
    let mut completed = complete(coordinator.checked(attempt, true), true);
    completed.sort_unstable();
    assert_eq!(completed, ["first", "second"]);
    assert!(coordinator.cancel(first).is_none());
    assert!(coordinator.cancel(second).is_none());
}

#[test]
fn cancelling_the_last_waiter_while_checking_prevents_launch() {
    let mut coordinator = Coordinator::new();
    let (old_waiter, old_attempt) = coordinator.add("cancelled");
    let old_attempt = old_attempt.unwrap();

    assert_eq!(coordinator.cancel(old_waiter), Some("cancelled"));
    assert!(!coordinator.is_active(old_attempt));

    let (_, new_attempt) = coordinator.add("replacement");
    let new_attempt = new_attempt.unwrap();
    assert_ne!(new_attempt, old_attempt);
    assert!(coordinator.cancel(old_waiter).is_none());
    assert!(coordinator.checked(old_attempt, false).is_none());
    assert_eq!(
        complete(coordinator.checked(new_attempt, true), true),
        ["replacement"]
    );
}

#[test]
fn a_late_opening_callback_cannot_start_polling_for_the_replacement() {
    let mut coordinator = Coordinator::new();
    let (old_waiter, old_attempt) = coordinator.add("cancelled");
    let old_attempt = old_attempt.unwrap();
    assert!(matches!(
        coordinator.checked(old_attempt, false),
        Some(Next::Launch)
    ));
    assert_eq!(coordinator.cancel(old_waiter), Some("cancelled"));
    assert!(!coordinator.is_active(old_attempt));

    let (_, new_attempt) = coordinator.add("replacement");
    let new_attempt = new_attempt.unwrap();
    assert_ne!(new_attempt, old_attempt);
    assert!(matches!(
        coordinator.checked(new_attempt, false),
        Some(Next::Launch)
    ));
    assert!(coordinator.launch_completed(old_attempt).is_none());
    assert!(matches!(
        coordinator.launch_completed(new_attempt),
        Some(Next::CheckAfter(Duration::ZERO))
    ));
    assert_eq!(
        complete(coordinator.checked(new_attempt, true), true),
        ["replacement"]
    );
}

#[test]
fn a_late_poll_result_cannot_finish_or_reschedule_a_replacement() {
    let mut coordinator = Coordinator::new();
    let (old_waiter, old_attempt) = coordinator.add("cancelled");
    let old_attempt = old_attempt.unwrap();
    start_polling(&mut coordinator, old_attempt);
    assert!(matches!(
        coordinator.checked(old_attempt, false),
        Some(Next::CheckAfter(POLL_INTERVAL))
    ));
    assert_eq!(coordinator.cancel(old_waiter), Some("cancelled"));
    assert!(!coordinator.is_active(old_attempt));

    let (_, new_attempt) = coordinator.add("replacement");
    let new_attempt = new_attempt.unwrap();
    assert_ne!(new_attempt, old_attempt);
    start_polling(&mut coordinator, new_attempt);
    assert!(coordinator.checked(old_attempt, true).is_none());
    assert!(coordinator.checked(old_attempt, false).is_none());
    assert_eq!(
        complete(coordinator.checked(new_attempt, true), true),
        ["replacement"]
    );
}

#[test]
fn each_terminal_transition_returns_callback_ownership_once() {
    struct Callback<'a>(&'a Cell<u8>);
    impl Drop for Callback<'_> {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }

    let cancelled_releases = Cell::new(0);
    let ready_releases = Cell::new(0);
    let mut coordinator = Coordinator::new();
    let (cancelled, attempt) = coordinator.add(Callback(&cancelled_releases));
    let (survivor, _) = coordinator.add(Callback(&ready_releases));
    let attempt = attempt.unwrap();

    let cancelled_callback = coordinator.cancel(cancelled).unwrap();
    assert!(coordinator.cancel(cancelled).is_none());
    assert_eq!(cancelled_releases.get(), 0);
    drop(cancelled_callback);
    assert_eq!(cancelled_releases.get(), 1);
    assert_eq!(ready_releases.get(), 0);

    let callbacks = complete(coordinator.checked(attempt, true), true);
    assert!(coordinator.cancel(survivor).is_none());
    assert_eq!(ready_releases.get(), 0);
    drop(callbacks);
    drop(coordinator);
    assert_eq!(cancelled_releases.get(), 1);
    assert_eq!(ready_releases.get(), 1);
}
