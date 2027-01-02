pub(super) mod action;
mod child;
mod shortcuts;

use super::{Capture, Outcome, Request, Status};
use child::Child;
use nix::{
    errno::Errno,
    sys::{
        event::{EvFlags, EventFilter, FilterFlag, KEvent, Kqueue},
        signal::Signal,
        wait::WaitStatus,
    },
};
use std::{
    io::{self, PipeReader, Read},
    os::fd::AsRawFd,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const GRACE: Duration = Duration::from_millis(100);
const CANCEL_EVENT: usize = 1;

impl Outcome {
    fn completed(exit: WaitStatus, capture: Capture, bytes: Vec<u8>) -> Self {
        let mut result = match exit {
            WaitStatus::Exited(_, code) => Self {
                termination_status: Some(code),
                ..Status::Exited.into()
            },
            WaitStatus::Signaled(_, signal, _) => Self {
                termination_status: Some(signal as i32),
                ..Status::Signaled.into()
            },
            _ => return Status::ExecutionFailed.into(),
        };
        let success = matches!(exit, WaitStatus::Exited(_, 0));
        match capture {
            Capture::Shortcuts if success => {
                let Some(names) = shortcuts::names(&bytes) else {
                    return Status::InvalidOutput.into();
                };
                result.shortcut_names = Some(names);
            }
            Capture::AppleScriptError if !success => {
                result.error_number = apple_script_number(&bytes);
            }
            Capture::Shortcuts | Capture::AppleScriptError | Capture::None => {}
        }
        result
    }
}

fn apple_script_number(stderr: &[u8]) -> Option<i64> {
    let suffix = std::str::from_utf8(stderr)
        .ok()?
        .trim_end()
        .strip_suffix(')')?;
    let (_, number) = suffix.rsplit_once('(')?;
    let digits = number.strip_prefix('-').unwrap_or(number);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    number.parse().ok()
}

/// Runs one child process and can cancel it from another thread. Create one for each child.
pub struct Control {
    queue: Queue,
    cancelled: AtomicBool,
    admitted: AtomicBool,
}

impl Control {
    /// Creates a control. It starts no child.
    pub fn new() -> io::Result<Self> {
        let queue = Queue::new()?;
        queue.change(
            CANCEL_EVENT,
            EventFilter::EVFILT_USER,
            EvFlags::EV_ADD | EvFlags::EV_CLEAR,
            FilterFlag::empty(),
        )?;
        Ok(Self {
            queue,
            cancelled: AtomicBool::new(false),
            admitted: AtomicBool::new(false),
        })
    }

    /// Cancels the child, or keeps it from starting. This does not wait for its end.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        let _ = self.queue.change(
            CANCEL_EVENT,
            EventFilter::EVFILT_USER,
            EvFlags::empty(),
            FilterFlag::NOTE_TRIGGER,
        );
    }

    /// Runs a child and waits for its end. Use a worker thread. The result is `None` if the request
    /// is invalid or the control has run a child before.
    pub fn run(&self, mut request: Request) -> Option<Outcome> {
        if !request.valid() || self.admitted.swap(true, Ordering::AcqRel) {
            return None;
        }
        let deadline = request
            .timeout_nanoseconds
            .and_then(|nanos| Instant::now().checked_add(Duration::from_nanos(nanos)));
        if let Some(status) = self.stop_reason(deadline) {
            return Some(status.into());
        }
        let capture = match request.capture {
            Capture::None => None,
            Capture::Shortcuts => {
                if !shortcuts::is_executable(&request.executable) {
                    return Some(Status::Unavailable.into());
                }
                request.arguments.push("list".into());
                if let Some(status) = self.stop_reason(deadline) {
                    return Some(status.into());
                }
                Some(libc::STDOUT_FILENO)
            }
            Capture::AppleScriptError => Some(libc::STDERR_FILENO),
        };
        let Ok((mut child, pipe)) = Child::spawn(&request.executable, &request.arguments, capture)
        else {
            return Some(Status::ExecutionFailed.into());
        };
        let result = self
            .collect(&mut child, pipe, &request, deadline)
            .unwrap_or_else(|_| Status::ExecutionFailed.into());
        if !matches!(
            result.status,
            Status::Exited | Status::Signaled | Status::InvalidOutput
        ) {
            self.allow_graceful_shutdown(&mut child);
        }
        // The owner's destructor reaps even if setup, pipe reads or the wait failed.
        Some(result)
    }

    fn stop_reason(&self, deadline: Option<Instant>) -> Option<Status> {
        if self.cancelled.load(Ordering::Acquire) {
            Some(Status::Cancelled)
        } else if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            Some(Status::TimedOut)
        } else {
            None
        }
    }

    fn collect(
        &self,
        child: &mut Child,
        mut pipe: Option<PipeReader>,
        request: &Request,
        deadline: Option<Instant>,
    ) -> io::Result<Outcome> {
        if let Some(file) = &pipe {
            self.queue.change(
                file.as_raw_fd() as usize,
                EventFilter::EVFILT_READ,
                EvFlags::EV_ADD,
                FilterFlag::empty(),
            )?;
        }
        let observe_exit = self.queue.change(
            child.id().as_raw() as usize,
            EventFilter::EVFILT_PROC,
            EvFlags::EV_ADD | EvFlags::EV_ONESHOT,
            FilterFlag::NOTE_EXIT,
        );
        let mut exit_status = child.try_wait()?;
        if exit_status.is_none() {
            match observe_exit {
                // An exiting child is gone for kqueue before its exit status is reapable.
                Err(error) if error.raw_os_error() == Some(libc::ESRCH) => {
                    exit_status = Some(child.wait()?);
                }
                result => result?,
            }
        }
        let mut bytes = Vec::new();
        let mut buffer = [0; 16 * 1024];

        loop {
            if let Some(status) = self.stop_reason(deadline) {
                return Ok(status.into());
            }
            if exit_status.is_none() {
                exit_status = child.try_wait()?;
            }
            if let Some(file) = &mut pipe {
                let remaining = request.maximum_output_bytes - bytes.len();
                let limit = buffer.len().min(remaining.saturating_add(1));
                match file.read(&mut buffer[..limit]) {
                    Ok(0) => pipe = None,
                    Ok(size) if size > remaining => return Ok(Status::OutputLimitExceeded.into()),
                    Ok(size) => {
                        bytes.extend_from_slice(&buffer[..size]);
                        continue;
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                    Err(error) => return Err(error),
                }
            }
            if let Some(status) = exit_status
                && pipe.is_none()
            {
                return Ok(Outcome::completed(status, request.capture, bytes));
            }
            if self.queue.wait(deadline)? && exit_status.is_none() {
                // NOTE_EXIT is one-shot. Wait for the kernel to make the exit status reapable.
                exit_status = Some(child.wait()?);
            }
        }
    }
    fn allow_graceful_shutdown(&self, child: &mut Child) {
        if !matches!(child.try_wait(), Ok(None)) || child.signal(Signal::SIGTERM).is_err() {
            return;
        }
        let deadline = Instant::now() + GRACE;
        while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
            match self.queue.wait(Some(deadline)) {
                Ok(true) => {
                    let _ = child.wait();
                    return;
                }
                Err(_) => return,
                Ok(false) => {}
            }
        }
    }
}

struct Queue(Kqueue);

impl Queue {
    fn new() -> io::Result<Self> {
        // kqueue yields a new close-on-exec descriptor on Darwin.
        Ok(Self(Kqueue::new()?))
    }

    fn change(
        &self,
        ident: usize,
        filter: EventFilter,
        flags: EvFlags,
        filter_flags: FilterFlag,
    ) -> io::Result<()> {
        let event = KEvent::new(ident, filter, flags, filter_flags, 0, 0);
        loop {
            match self.0.kevent(&[event], &mut [], None) {
                Err(Errno::EINTR) => continue,
                result => return result.map(|_| ()).map_err(Into::into),
            }
        }
    }

    /// Returns whether the owned process delivered its one-shot exit event.
    fn wait(&self, deadline: Option<Instant>) -> io::Result<bool> {
        loop {
            let timeout = deadline.map(|deadline| {
                let remaining = deadline.saturating_duration_since(Instant::now());
                libc::timespec {
                    tv_sec: remaining.as_secs().try_into().unwrap_or(libc::time_t::MAX),
                    tv_nsec: remaining.subsec_nanos().into(),
                }
            });
            let mut event = KEvent::new(
                0,
                EventFilter::EVFILT_READ,
                EvFlags::empty(),
                FilterFlag::empty(),
                0,
                0,
            );
            match self
                .0
                .kevent(&[], std::slice::from_mut(&mut event), timeout)
            {
                Err(Errno::EINTR) => continue,
                Err(error) => return Err(error.into()),
                Ok(0) => return Ok(false),
                Ok(_) => {
                    if event.flags().contains(EvFlags::EV_ERROR) {
                        return Err(io::Error::from_raw_os_error(event.data() as i32));
                    }
                    return Ok(matches!(event.filter(), Ok(EventFilter::EVFILT_PROC)));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Capture, Child, Control, Request, Status, apple_script_number};
    use nix::{
        fcntl::{FcntlArg, FdFlag, fcntl},
        sys::signal::{SigSet, SigmaskHow, Signal},
    };
    use std::{
        fs::File,
        io,
        os::fd::{AsRawFd, FromRawFd, OwnedFd},
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };

    #[test]
    fn apple_script_number_requires_valid_utf8_and_a_final_signed_decimal() {
        for (output, expected) in [
            (b"private detail (-1743)\r\n".as_slice(), Some(-1743)),
            ("detail (12)\u{0085}".as_bytes(), Some(12)),
            (b"detail (12) trailing", None),
            ("detail (12)\u{200b}".as_bytes(), None),
            ("detail (１２)".as_bytes(), None),
            (b"detail (+12)", None),
            (b"detail (9223372036854775808)", None),
            (b"\xff (12)", None),
        ] {
            assert_eq!(apple_script_number(output), expected);
        }
    }

    #[test]
    fn subprocess_without_capture_preserves_argument_boundaries_and_exit_status() {
        let script = r#"[ "$#" -eq 3 ] && [ "$1" = '-i' ] && [ "$2" = '-W' ] &&
[ "$3" = 'literal * argument' ] || exit 2"#;
        for (arguments, expected_status) in [
            (["-i", "-W", "literal * argument"], 0),
            (["-W", "-i", "literal * argument"], 2),
        ] {
            let result = Control::new()
                .unwrap()
                .run(Request {
                    executable: "/bin/sh".into(),
                    arguments: ["-c", script, "owned-argv-fixture"]
                        .into_iter()
                        .chain(arguments)
                        .map(str::to_owned)
                        .collect(),
                    capture: Capture::None,
                    maximum_output_bytes: 0,
                    timeout_nanoseconds: Some(3_000_000_000),
                })
                .unwrap();
            assert!(result.status == Status::Exited);
            assert_eq!(result.termination_status, Some(expected_status));
        }
    }

    #[test]
    fn a_child_reports_its_terminating_signal_despite_the_calling_threads_mask() {
        let result = thread::spawn(|| {
            let control = Control::new().unwrap();
            let mut blocked = SigSet::empty();
            blocked.add(Signal::SIGTERM);
            let original = blocked.thread_swap_mask(SigmaskHow::SIG_BLOCK).unwrap();
            let result = control.run(Request {
                executable: "/bin/sh".into(),
                arguments: ["-c", "kill -TERM $$; exit 42"].map(str::to_owned).into(),
                capture: Capture::None,
                maximum_output_bytes: 0,
                timeout_nanoseconds: Some(3_000_000_000),
            });
            original.thread_set_mask().unwrap();
            result.unwrap()
        })
        .join()
        .unwrap();
        assert_eq!(result.status, Status::Signaled);
        assert_eq!(result.termination_status, Some(libc::SIGTERM));
    }

    #[test]
    fn rapid_exits_without_a_capture_or_deadline_are_reaped() {
        for _ in 0..32 {
            let control = Control::new().unwrap();
            let flags = fcntl(&control.queue.0, FcntlArg::F_GETFD).unwrap();
            assert!(FdFlag::from_bits_retain(flags).contains(FdFlag::FD_CLOEXEC));
            let result = thread::scope(|scope| {
                let (completed, finished) = mpsc::channel();
                let cancellation = &control;
                scope.spawn(move || {
                    if finished.recv_timeout(Duration::from_secs(3)).is_err() {
                        cancellation.cancel();
                    }
                });
                let result = control.run(Request {
                    executable: "/usr/bin/true".into(),
                    arguments: vec![],
                    capture: Capture::None,
                    maximum_output_bytes: 0,
                    timeout_nanoseconds: None,
                });
                let _ = completed.send(());
                result.unwrap()
            });
            assert!(result.status == Status::Exited);
            assert_eq!(result.termination_status, Some(0));
        }
    }

    #[test]
    fn concurrent_children_only_inherit_redirected_stdio() {
        let file = File::open("/dev/null").unwrap();
        // SAFETY: The test owns the live source and will take ownership of the duplicate.
        let unrelated = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_DUPFD, 64) };
        assert!(unrelated >= 64);
        let unrelated = unsafe { OwnedFd::from_raw_fd(unrelated) };
        let test_descriptor = || {
            let result = Control::new()
                .unwrap()
                .run(Request {
                    executable: "/bin/sh".into(),
                    arguments: vec![
                        "-c".into(),
                        "test ! -e \"/dev/fd/$1\" || exit 4; printf 'stdio ready (-1743)' >&2; exit 3".into(),
                        "owned-descriptor-test".into(),
                        unrelated.as_raw_fd().to_string(),
                    ],
                    capture: Capture::AppleScriptError,
                    maximum_output_bytes: 32,
                    timeout_nanoseconds: Some(3_000_000_000),
                })
                .unwrap();
            assert!(result.status == Status::Exited);
            assert_eq!(result.termination_status, Some(3));
            assert_eq!(result.error_number, Some(-1743));
        };
        thread::scope(|scope| {
            scope.spawn(test_descriptor);
            test_descriptor();
        });
    }

    #[test]
    fn a_live_child_respects_the_deadline_even_after_its_capture_closes() {
        let timeout = Duration::from_millis(50);
        let request = Request::list_shortcuts("/bin/sleep", 32, timeout);
        for capture_open in [true, false] {
            let control = Control::new().unwrap();
            let (mut child, pipe) = Child::spawn(
                "/bin/sleep",
                &["5".into()],
                capture_open.then_some(libc::STDOUT_FILENO),
            )
            .unwrap();
            let pipe = pipe.unwrap_or_else(|| {
                // Start with EOF while the owned process is still running.
                let (reader, writer) = io::pipe().unwrap();
                drop(writer);
                reader
            });
            let start = Instant::now();
            let result = control
                .collect(&mut child, Some(pipe), &request, Some(start + timeout))
                .unwrap();
            assert_eq!(
                result,
                Status::TimedOut.into(),
                "capture open: {capture_open}"
            );
            assert!(start.elapsed() < Duration::from_secs(3));
        }
    }

    #[test]
    fn a_descendant_holding_the_capture_pipe_does_not_disable_the_deadline() {
        let result = Control::new()
            .unwrap()
            .run(Request {
                executable: "/bin/sh".into(),
                // The fixture leaves a short-lived owned child holding stderr after its shell exits.
                arguments: ["-c", "/bin/sleep 0.4 & exit 0"].map(str::to_owned).into(),
                capture: Capture::AppleScriptError,
                maximum_output_bytes: 32,
                timeout_nanoseconds: Some(100_000_000),
            })
            .unwrap();
        assert!(result.status == Status::TimedOut);
        assert!(result.error_number.is_none());
    }
}
