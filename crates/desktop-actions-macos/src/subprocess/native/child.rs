use super::cvt;
use std::{
    ffi::CString,
    io::{self, PipeReader},
    mem::MaybeUninit,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
        unix::{ffi::OsStringExt, process::ExitStatusExt},
    },
    process::ExitStatus,
    ptr,
};

pub(super) struct Child {
    pid: libc::pid_t,
    status: Option<ExitStatus>,
}

impl Child {
    pub(super) fn spawn(
        executable: &str,
        arguments: &[String],
        capture: Option<RawFd>,
    ) -> io::Result<(Self, Option<PipeReader>)> {
        let mut actions = FileActions::new()?;
        let attributes = Attributes::new()?;
        let (reader, writer) = if capture.is_some() {
            let (reader, writer) = io::pipe()?;
            // The pipe stays blocking for the child. Keep its writer above the stdio actions.
            let writer = OwnedFd::from(writer);
            let writer = if writer.as_raw_fd() <= libc::STDERR_FILENO {
                // SAFETY: The original writer is live and the returned descriptor is newly owned.
                let raw = cvt(unsafe {
                    libc::fcntl(
                        writer.as_raw_fd(),
                        libc::F_DUPFD_CLOEXEC,
                        libc::STDERR_FILENO + 1,
                    )
                })?;
                unsafe { OwnedFd::from_raw_fd(raw) }
            } else {
                writer
            };
            let raw = reader.as_raw_fd();
            // SAFETY: The worker owns the live read end, which is separate from the write end.
            let flags = cvt(unsafe { libc::fcntl(raw, libc::F_GETFL) })?;
            cvt(unsafe { libc::fcntl(raw, libc::F_SETFL, flags | libc::O_NONBLOCK) })?;
            (Some(reader), Some(writer))
        } else {
            (None, None)
        };
        for destination in [libc::STDIN_FILENO, libc::STDOUT_FILENO, libc::STDERR_FILENO] {
            let source = writer.as_ref().filter(|_| capture == Some(destination));
            actions.redirect(destination, source.map(AsRawFd::as_raw_fd))?;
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
        let argv = terminated_pointers(&arguments);
        let envp = terminated_pointers(&environment);
        let mut pid = 0;
        // SAFETY: The actions and attributes are initialized. The argument and environment
        // vectors and their NUL-terminated strings stay live until spawn returns.
        check(unsafe {
            libc::posix_spawn(
                &mut pid,
                argv[0],
                &actions.0,
                &attributes.0,
                argv.as_ptr(),
                envp.as_ptr(),
            )
        })?;
        Ok((Self { pid, status: None }, reader))
    }

    pub(super) fn id(&self) -> libc::pid_t {
        self.pid
    }

    pub(super) fn signal(&self, signal: i32) -> io::Result<()> {
        // SAFETY: The sole worker verifies that the owned positive PID is still unreaped.
        cvt(unsafe { libc::kill(self.pid, signal) }).map(|_| ())
    }

    pub(super) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.wait_with(libc::WNOHANG)
    }

    pub(super) fn wait(&mut self) -> io::Result<ExitStatus> {
        self.wait_with(0)?
            .ok_or_else(|| io::Error::other("Missing owned process exit status"))
    }

    fn wait_with(&mut self, options: i32) -> io::Result<Option<ExitStatus>> {
        while self.status.is_none() {
            let mut status = 0;
            // SAFETY: This worker owns the positive child PID and the output slot.
            match cvt(unsafe { libc::waitpid(self.pid, &mut status, options) }) {
                Ok(0) => return Ok(None),
                Ok(_) => self.status = Some(ExitStatus::from_raw(status)),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
        Ok(self.status)
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        // Avoid signaling a recycled PID once the child has been reaped or ownership is gone.
        if matches!(self.try_wait(), Ok(None)) {
            let _ = self.signal(libc::SIGKILL);
            let _ = self.wait();
        }
    }
}

struct FileActions(libc::posix_spawn_file_actions_t);

impl FileActions {
    fn new() -> io::Result<Self> {
        let mut actions = MaybeUninit::uninit();
        // SAFETY: The init function initializes the output slot on success.
        unsafe {
            check(libc::posix_spawn_file_actions_init(actions.as_mut_ptr()))?;
            Ok(Self(actions.assume_init()))
        }
    }

    fn redirect(&mut self, destination: RawFd, source: Option<RawFd>) -> io::Result<()> {
        // SAFETY: The actions and optional source descriptor are live.
        check(unsafe {
            if let Some(source) = source {
                libc::posix_spawn_file_actions_adddup2(&mut self.0, source, destination)
            } else {
                let mode = if destination == libc::STDIN_FILENO {
                    libc::O_RDONLY
                } else {
                    libc::O_WRONLY
                };
                libc::posix_spawn_file_actions_addopen(
                    &mut self.0,
                    destination,
                    c"/dev/null".as_ptr(),
                    mode,
                    0,
                )
            }
        })
    }
}

impl Drop for FileActions {
    fn drop(&mut self) {
        // SAFETY: The handle was initialized successfully and has no other owner.
        unsafe { libc::posix_spawn_file_actions_destroy(&mut self.0) };
    }
}

struct Attributes(libc::posix_spawnattr_t);

impl Attributes {
    fn new() -> io::Result<Self> {
        let mut attributes = MaybeUninit::uninit();
        // SAFETY: The init function initializes the output slot on success. All remaining
        // calls borrow the initialized handle or the two local signal sets.
        unsafe {
            check(libc::posix_spawnattr_init(attributes.as_mut_ptr()))?;
            let mut attributes = Self(attributes.assume_init());
            let mut unblocked = 0;
            let mut defaults = 0;
            cvt(libc::sigemptyset(&mut unblocked))?;
            cvt(libc::sigfillset(&mut defaults))?;
            cvt(libc::sigdelset(&mut defaults, libc::SIGKILL))?;
            cvt(libc::sigdelset(&mut defaults, libc::SIGSTOP))?;
            check(libc::posix_spawnattr_setsigmask(
                &mut attributes.0,
                &unblocked,
            ))?;
            check(libc::posix_spawnattr_setsigdefault(
                &mut attributes.0,
                &defaults,
            ))?;
            // Only explicitly redirected stdio may cross exec, even during other launches.
            let flags = libc::POSIX_SPAWN_CLOEXEC_DEFAULT
                | libc::POSIX_SPAWN_SETSIGMASK
                | libc::POSIX_SPAWN_SETSIGDEF;
            check(libc::posix_spawnattr_setflags(
                &mut attributes.0,
                flags as i16,
            ))?;
            Ok(attributes)
        }
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: The handle was initialized successfully and has no other owner.
        unsafe { libc::posix_spawnattr_destroy(&mut self.0) };
    }
}

fn terminated_pointers(strings: &[CString]) -> Vec<*mut libc::c_char> {
    strings
        .iter()
        .map(|string| string.as_ptr().cast_mut())
        .chain(std::iter::once(ptr::null_mut()))
        .collect()
}

fn check(error: i32) -> io::Result<()> {
    if error == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(error))
    }
}
