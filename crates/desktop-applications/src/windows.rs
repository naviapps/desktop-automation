//! Applications on Windows.
use std::fmt;

#[cfg(windows)]
mod desktop;

#[cfg(windows)]
pub use desktop::*;

/// Why a Windows application could not be read or controlled.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub enum Error {
    /// An argument is invalid.
    InvalidInput,
    /// The application is not running or has no window.
    Unavailable,
    /// The process ID now belongs to another process.
    TargetChanged,
    /// Windows rejected the request.
    RequestRejected,
    /// A Windows error code.
    Native(u32),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput => f.write_str("Invalid Windows application input"),
            Self::Unavailable => f.write_str("Windows application is unavailable"),
            Self::TargetChanged => f.write_str("Windows application target changed"),
            Self::RequestRejected => f.write_str("Windows rejected the application request"),
            Self::Native(code) => write!(f, "Windows application operation returned error {code}"),
        }
    }
}

impl std::error::Error for Error {}

#[cfg(any(windows, test))]
#[derive(Clone, Copy, PartialEq, Eq)]
struct WindowOwner {
    process_id: u32,
    thread_id: u32,
}

#[cfg(any(windows, test))]
impl WindowOwner {
    fn request(
        self,
        read_owner: impl FnOnce() -> Option<Self>,
        operation: impl FnOnce() -> Result<(), Error>,
    ) -> Result<(), Error> {
        if read_owner() != Some(self) {
            return Err(Error::TargetChanged);
        }
        operation()
    }
}

#[cfg(any(windows, test))]
fn sample_applications(
    enumerate: impl FnOnce(&mut dyn FnMut(u32)) -> Result<(), Error>,
    mut read: impl FnMut(u32) -> Result<crate::ApplicationSnapshot, Error>,
) -> Result<Vec<crate::ApplicationSnapshot>, Error> {
    // One PID can have several windows and can acquire a new creation token
    // during enumeration. Read one generation of each PID for this sample.
    let mut process_ids = std::collections::BTreeSet::new();
    enumerate(&mut |pid| {
        process_ids.insert(pid);
    })?;
    Ok(process_ids
        .into_iter()
        .filter_map(|pid| read(pid).ok())
        .filter(|snapshot| !snapshot.terminated)
        .collect())
}

#[cfg(any(windows, test))]
fn keep_running(
    previous: &[crate::ApplicationSnapshot],
    current: &mut Vec<crate::ApplicationSnapshot>,
    mut read: impl FnMut(u32) -> Result<crate::ApplicationSnapshot, Error>,
) {
    // An application without a visible window, such as one in the notification area, still runs.
    let hidden: Vec<_> = previous
        .iter()
        .filter(|known| !current.iter().any(|app| app.identity == known.identity))
        .filter(|known| {
            read(known.identity.process_id)
                .is_ok_and(|app| app.identity == known.identity && !app.terminated)
        })
        .cloned()
        .collect();
    current.extend(hidden);
    current.sort_by_key(|app| app.identity.process_id);
}

#[cfg(any(windows, test))]
fn finish_foreground_sample<T>(
    process_id: u32,
    terminated: bool,
    sample: Result<T, Error>,
    read_foreground_pid: impl FnOnce() -> Option<u32>,
    is_terminated: impl FnOnce() -> Result<bool, Error>,
) -> Result<T, Error> {
    let sample = sample?;
    if terminated || read_foreground_pid() != Some(process_id) || is_terminated()? {
        return Err(Error::TargetChanged);
    }
    Ok(sample)
}

#[cfg(any(windows, test))]
fn can_request_graceful_close(
    target: &crate::ApplicationSnapshot,
    current: Result<crate::ApplicationSnapshot, Error>,
    is_terminated: impl FnOnce() -> Result<bool, Error>,
) -> Result<bool, Error> {
    let current = match current {
        Ok(current) => current,
        Err(error) => {
            // A prior close may have exited the process while its metadata was read.
            return if is_terminated() == Ok(true) {
                Ok(false)
            } else {
                Err(error)
            };
        }
    };
    if current.identity == target.identity && current.terminated {
        return Ok(false);
    }
    crate::validate_target(target, &current).map_err(|_| Error::TargetChanged)?;
    Ok(true)
}

#[cfg(test)]
mod observation_tests {
    use super::*;
    use crate::{ApplicationSnapshot, ApplicationState, ProcessIdentity};

    fn snapshot(process_id: u32, start_time: u64) -> ApplicationSnapshot {
        ApplicationSnapshot {
            identity: ProcessIdentity {
                process_id,
                start_time,
            },
            identifier: None,
            display_name: None,
            terminated: false,
        }
    }

    #[test]
    fn foreground_sample_rejects_a_changed_or_exited_process() {
        let captured = snapshot(20, 100).identity;
        for (foreground, exited) in [(Some(21), false), (None, false), (Some(20), true)] {
            assert_eq!(
                finish_foreground_sample(20, false, Ok(captured), || foreground, || Ok(exited)),
                Err(Error::TargetChanged)
            );
        }
        assert_eq!(
            finish_foreground_sample(20, true, Ok(captured), || Some(20), || Ok(true)),
            Err(Error::TargetChanged)
        );
        assert_eq!(
            finish_foreground_sample(20, false, Ok(captured), || Some(20), || Ok(false)),
            Ok(captured)
        );
    }

    #[test]
    fn foreground_sample_preserves_projection_errors_before_process_rechecks() {
        assert_eq!(
            finish_foreground_sample::<ProcessIdentity>(
                20,
                true,
                Err(Error::InvalidInput),
                || panic!("invalid image metadata must reject before checking foreground"),
                || panic!("invalid image metadata must reject before checking process exit"),
            ),
            Err(Error::InvalidInput)
        );
    }

    #[test]
    fn repeated_window_owners_never_create_duplicate_pids_in_a_sample() {
        let old = snapshot(20, 100);
        let replacement = snapshot(20, 101);
        let other = snapshot(10, 100);
        let mut reads = 0;
        let applications = sample_applications(
            |record| {
                [20, 10, 20, 30, 40].into_iter().for_each(record);
                Ok(())
            },
            |pid| match pid {
                10 => Ok(other.clone()),
                20 => {
                    reads += 1;
                    Ok(if reads == 1 {
                        old.clone()
                    } else {
                        replacement.clone()
                    })
                }
                30 => Ok(ApplicationSnapshot {
                    terminated: true,
                    ..snapshot(pid, 100)
                }),
                _ => Err(Error::Unavailable),
            },
        )
        .unwrap();
        let current = ApplicationState {
            applications,
            frontmost: None,
        };

        // The public observer sends each native sample through this validation.
        ApplicationState::default().reconcile(&current).unwrap();
        assert_eq!(reads, 1);
        assert_eq!(current.applications, [other, old]);
    }

    #[test]
    fn an_application_without_windows_stays_until_its_process_ends() {
        let previous = [10, 20, 30, 40, 50].map(|pid| snapshot(pid, 100));
        let mut current = vec![snapshot(10, 100), snapshot(20, 101)];
        keep_running(&previous, &mut current, |pid| match pid {
            20 => Ok(snapshot(20, 101)),
            30 => Ok(ApplicationSnapshot {
                terminated: true,
                ..snapshot(30, 100)
            }),
            40 => Ok(snapshot(40, 100)),
            50 => Err(Error::Unavailable),
            _ => panic!("a listed application was read again"),
        });
        assert_eq!(
            current,
            [snapshot(10, 100), snapshot(20, 101), snapshot(40, 100)]
        );
    }

    #[test]
    fn failed_window_capture_does_not_read_a_partial_application_sample() {
        assert_eq!(
            sample_applications(
                |record| {
                    record(20);
                    Err(Error::Native(5))
                },
                |_| panic!("partial capture must not read a process"),
            ),
            Err(Error::Native(5))
        );
    }

    #[test]
    fn graceful_close_stops_when_the_validated_process_exits_during_metadata_read() {
        let target = snapshot(40, 100);
        let failure = Error::Native(6);
        assert_eq!(
            can_request_graceful_close(&target, Err(failure.clone()), || Ok(true)),
            Ok(false)
        );
        assert_eq!(
            can_request_graceful_close(&target, Err(failure.clone()), || Ok(false)),
            Err(failure.clone())
        );
        assert_eq!(
            can_request_graceful_close(&target, Err(failure.clone()), || Err(Error::Native(5))),
            Err(failure)
        );
        assert_eq!(
            can_request_graceful_close(&target, Ok(target.clone()), || panic!(
                "unneeded exit probe"
            )),
            Ok(true)
        );
        let exited = ApplicationSnapshot {
            terminated: true,
            ..target.clone()
        };
        assert_eq!(
            can_request_graceful_close(&target, Ok(exited), || panic!("unneeded exit probe")),
            Ok(false)
        );
        assert_eq!(
            can_request_graceful_close(&target, Ok(snapshot(40, 101)), || panic!(
                "unneeded exit probe"
            )),
            Err(Error::TargetChanged)
        );
    }
}

#[cfg(test)]
mod window_owner_tests {
    use super::*;

    #[test]
    fn vanished_or_reassigned_window_never_reaches_the_requested_effect() {
        let recorded = WindowOwner {
            process_id: 20,
            thread_id: 30,
        };
        for actual in [
            None,
            Some(WindowOwner {
                process_id: 21,
                ..recorded
            }),
            Some(WindowOwner {
                thread_id: 31,
                ..recorded
            }),
        ] {
            let mut requested = false;
            let result = recorded.request(
                || actual,
                || {
                    requested = true;
                    Ok(())
                },
            );
            assert_eq!(result, Err(Error::TargetChanged));
            assert!(!requested);
        }
        assert_eq!(
            recorded.request(|| Some(recorded), || Err(Error::RequestRejected)),
            Err(Error::RequestRejected)
        );
    }
}
