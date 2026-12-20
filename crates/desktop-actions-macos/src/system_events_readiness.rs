//! Shared launch and readiness polling for the macOS System Events process.

use std::collections::HashMap;
use std::time::Duration;

const MAX_POLL_DELAYS: u8 = 20;
const POLL_INTERVAL: Duration = Duration::from_millis(50);

struct Coordinator<T> {
    last_waiter: u64,
    attempt: Option<Attempt<T>>,
}

struct Attempt<T> {
    id: u64,
    phase: Phase,
    waiters: HashMap<u64, T>,
}

enum Phase {
    Preflight,
    Launching,
    Polling { remaining_delays: u8 },
}

enum Next<T> {
    Launch,
    CheckAfter(Duration),
    Complete(Vec<T>, bool),
}

impl<T> Coordinator<T> {
    const fn new() -> Self {
        Self {
            last_waiter: 0,
            attempt: None,
        }
    }

    fn add(&mut self, callback: T) -> (u64, Option<u64>) {
        let waiter = self
            .last_waiter
            .checked_add(1)
            .expect("waiter ID exhausted");
        self.last_waiter = waiter;
        if let Some(attempt) = &mut self.attempt {
            attempt.waiters.insert(waiter, callback);
            (waiter, None)
        } else {
            self.attempt = Some(Attempt {
                id: waiter,
                phase: Phase::Preflight,
                waiters: HashMap::from([(waiter, callback)]),
            });
            (waiter, Some(waiter))
        }
    }

    fn cancel(&mut self, waiter: u64) -> Option<T> {
        let attempt = self.attempt.as_mut()?;
        let callback = attempt.waiters.remove(&waiter)?;
        if attempt.waiters.is_empty() {
            self.attempt = None;
        }
        Some(callback)
    }

    fn is_active(&self, id: u64) -> bool {
        self.attempt
            .as_ref()
            .is_some_and(|attempt| attempt.id == id)
    }

    fn checked(&mut self, id: u64, running: bool) -> Option<Next<T>> {
        let attempt = self.attempt.as_mut().filter(|attempt| attempt.id == id)?;
        match &mut attempt.phase {
            Phase::Launching => return None,
            Phase::Preflight if !running => {
                attempt.phase = Phase::Launching;
                return Some(Next::Launch);
            }
            Phase::Polling { remaining_delays } if !running && *remaining_delays > 0 => {
                *remaining_delays -= 1;
                return Some(Next::CheckAfter(POLL_INTERVAL));
            }
            Phase::Preflight | Phase::Polling { .. } => {}
        }
        let attempt = self.attempt.take().expect("checked the active attempt");
        Some(Next::Complete(
            attempt.waiters.into_values().collect(),
            running,
        ))
    }

    fn launch_completed(&mut self, id: u64) -> Option<Next<T>> {
        let attempt = self.attempt.as_mut().filter(|attempt| attempt.id == id)?;
        if !matches!(attempt.phase, Phase::Launching) {
            return None;
        }
        attempt.phase = Phase::Polling {
            remaining_delays: MAX_POLL_DELAYS,
        };
        Some(Next::CheckAfter(Duration::ZERO))
    }
}

#[cfg(target_os = "macos")]
pub use macos::{begin, cancel, is_running};

#[cfg(target_os = "macos")]
mod macos {
    use super::{Coordinator, Duration, Next};
    use crate::native::application;
    use dispatch2::{DispatchQueue, DispatchTime};
    use objc2::MainThreadMarker;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::Mutex;

    type Callback = Box<dyn FnOnce(bool) + Send>;

    static COORDINATOR: Mutex<Coordinator<Callback>> = Mutex::new(Coordinator::new());

    /// Returns whether System Events is running.
    pub fn is_running(_main: MainThreadMarker) -> bool {
        catch_unwind(application::system_events_is_running).unwrap_or(false)
    }

    /// Joins the shared readiness attempt after host approval and returns its
    /// waiter ID. Process discovery and nonactivating launch are deferred to the
    /// main queue. Completion receives `true` for a running process or `false`
    /// on failure or cancellation, and may run on any thread.
    pub fn begin(_main: MainThreadMarker, complete: impl FnOnce(bool) + Send + 'static) -> u64 {
        let (waiter, attempt) = COORDINATOR.lock().unwrap().add(Box::new(complete));
        if let Some(attempt) = attempt {
            schedule_check(attempt, Duration::ZERO);
        }
        waiter
    }

    /// Cancels a waiter from any thread. When cancellation removes the
    /// waiter, it runs completion on the calling thread before returning.
    /// A completion already committed to delivery can race this call.
    pub fn cancel(waiter: u64) {
        let callback = COORDINATOR.lock().unwrap().cancel(waiter);
        if let Some(callback) = callback {
            complete(callback, false);
        }
    }

    fn schedule_check(attempt: u64, delay: Duration) {
        let queue = DispatchQueue::main();
        if delay.is_zero() {
            queue.exec_async(move || check_running(attempt));
        } else {
            let deadline = DispatchTime::try_from(delay).expect("poll interval fits dispatch time");
            queue
                .after(deadline, move || check_running(attempt))
                .expect("valid dispatch poll deadline");
        }
    }

    fn check_running(attempt: u64) {
        if !COORDINATOR.lock().unwrap().is_active(attempt) {
            return;
        }
        let main = MainThreadMarker::new().expect("readiness checks run on the main queue");
        let running = is_running(main);
        let next = COORDINATOR.lock().unwrap().checked(attempt, running);
        proceed(attempt, next);
    }

    fn launch(attempt: u64) {
        let is_cancelled = || !COORDINATOR.lock().unwrap().is_active(attempt);
        if is_cancelled() {
            return;
        }
        let main = MainThreadMarker::new().expect("readiness checks run on the main queue");
        let started = catch_unwind(|| {
            application::launch_system_events(main, is_cancelled, move || launch_completed(attempt))
        })
        .unwrap_or(false);
        if !started {
            launch_completed(attempt);
        }
    }

    fn launch_completed(attempt: u64) {
        let next = COORDINATOR.lock().unwrap().launch_completed(attempt);
        proceed(attempt, next);
    }

    fn proceed(attempt: u64, next: Option<Next<Callback>>) {
        match next {
            Some(Next::Launch) => launch(attempt),
            Some(Next::CheckAfter(delay)) => schedule_check(attempt, delay),
            Some(Next::Complete(waiters, running)) => {
                for callback in waiters {
                    complete(callback, running);
                }
            }
            None => {}
        }
    }

    fn complete(callback: Callback, running: bool) {
        // A waiter can panic without disrupting the other completions.
        let _ = catch_unwind(AssertUnwindSafe(|| callback(running)));
    }
}

#[cfg(test)]
#[path = "system_events_readiness_tests.rs"]
mod tests;
