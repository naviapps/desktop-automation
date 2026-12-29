use nix::{
    errno::Errno,
    fcntl::{FcntlArg, OFlag, fcntl},
    spawn::{PosixSpawnAttr, PosixSpawnFileActions, PosixSpawnFlags, posix_spawn},
    sys::{
        signal::{SigSet, Signal, kill},
        stat::Mode,
        wait::{WaitPidFlag, WaitStatus, waitpid},
    },
    unistd::Pid,
};
use std::{
    ffi::CString,
    io::{self, PipeReader},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
        unix::ffi::OsStringExt,
    },
};

pub(super) struct Child {
    pid: Pid,
    status: Option<WaitStatus>,
}

impl Child {
    pub(super) fn spawn(
        executable: &str,
        arguments: &[String],
        capture: Option<RawFd>,
    ) -> io::Result<(Self, Option<PipeReader>)> {
        let mut actions = PosixSpawnFileActions::init()?;
        let mut attributes = PosixSpawnAttr::init()?;
        let mut defaults = SigSet::all();
        defaults.remove(Signal::SIGKILL);
        defaults.remove(Signal::SIGSTOP);
        attributes.set_sigmask(&SigSet::empty())?;
        attributes.set_sigdefault(&defaults)?;
        // Only explicitly redirected stdio may cross exec, even during other launches.
        // nix does not name the Darwin-specific close-on-exec flag.
        attributes.set_flags(
            PosixSpawnFlags::from_bits_retain(libc::POSIX_SPAWN_CLOEXEC_DEFAULT)
                | PosixSpawnFlags::POSIX_SPAWN_SETSIGMASK
                | PosixSpawnFlags::POSIX_SPAWN_SETSIGDEF,
        )?;
        let (reader, writer) = if capture.is_some() {
            let (reader, writer) = io::pipe()?;
            // The pipe stays blocking for the child. Keep its writer above the stdio actions.
            let writer = OwnedFd::from(writer);
            let writer = if writer.as_raw_fd() <= libc::STDERR_FILENO {
                let raw = fcntl(&writer, FcntlArg::F_DUPFD_CLOEXEC(libc::STDERR_FILENO + 1))?;
                // SAFETY: fcntl returned a newly owned duplicate descriptor.
                unsafe { OwnedFd::from_raw_fd(raw) }
            } else {
                writer
            };
            let flags = OFlag::from_bits_retain(fcntl(&reader, FcntlArg::F_GETFL)?);
            fcntl(&reader, FcntlArg::F_SETFL(flags | OFlag::O_NONBLOCK))?;
            (Some(reader), Some(writer))
        } else {
            (None, None)
        };
        for destination in [libc::STDIN_FILENO, libc::STDOUT_FILENO, libc::STDERR_FILENO] {
            if let Some(source) = writer.as_ref().filter(|_| capture == Some(destination)) {
                actions.add_dup2(source.as_raw_fd(), destination)?;
            } else {
                let mode = if destination == libc::STDIN_FILENO {
                    OFlag::O_RDONLY
                } else {
                    OFlag::O_WRONLY
                };
                actions.add_open(destination, c"/dev/null", mode, Mode::empty())?;
            }
        }

        let arguments = std::iter::once(executable)
            .chain(arguments.iter().map(String::as_str))
            .map(CString::new)
            .collect::<Result<Vec<_>, _>>()?;
        let environment = std::env::vars_os()
            .map(|(mut key, value)| {
                key.push("=");
                key.push(value);
                CString::new(key.into_vec())
            })
            .collect::<Result<Vec<_>, _>>()?;
        let pid = posix_spawn(
            arguments[0].as_c_str(),
            &actions,
            &attributes,
            &arguments,
            &environment,
        )?;
        if pid.as_raw() <= 0 {
            return Err(io::Error::other("Missing owned process ID"));
        }
        Ok((Self { pid, status: None }, reader))
    }

    pub(super) fn id(&self) -> Pid {
        self.pid
    }

    pub(super) fn signal(&self, signal: Signal) -> io::Result<()> {
        // The sole worker verifies that the owned positive PID is still unreaped.
        kill(self.pid, signal)?;
        Ok(())
    }

    pub(super) fn try_wait(&mut self) -> io::Result<Option<WaitStatus>> {
        self.wait_with(Some(WaitPidFlag::WNOHANG))
    }

    pub(super) fn wait(&mut self) -> io::Result<WaitStatus> {
        self.wait_with(None)?
            .ok_or_else(|| io::Error::other("Missing owned process exit status"))
    }

    fn wait_with(&mut self, options: Option<WaitPidFlag>) -> io::Result<Option<WaitStatus>> {
        while self.status.is_none() {
            match waitpid(self.pid, options) {
                Ok(WaitStatus::StillAlive) => return Ok(None),
                Ok(status @ (WaitStatus::Exited(..) | WaitStatus::Signaled(..))) => {
                    self.status = Some(status);
                }
                // A traced child may report a stop before it actually exits.
                Ok(_) | Err(Errno::EINTR) => continue,
                Err(error) => return Err(error.into()),
            }
        }
        Ok(self.status)
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        // Avoid signaling a recycled PID once the child has been reaped or ownership is gone.
        if matches!(self.try_wait(), Ok(None)) {
            let _ = self.signal(Signal::SIGKILL);
            let _ = self.wait();
        }
    }
}
