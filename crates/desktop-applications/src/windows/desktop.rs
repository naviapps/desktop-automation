use crate::windows::{
    Error, WindowOwner, can_request_graceful_close, finish_foreground_sample, keep_running,
    sample_applications,
};
use crate::{
    ApplicationIdentifier, ApplicationSnapshot, ApplicationState, IdentifierKind, ProcessIdentity,
    validate_target,
};
use std::path::Path;
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
    System::Threading::*,
    UI::WindowsAndMessaging::*,
};

const PROCESS_PATH_CAPACITY: usize = 32_768;

struct ProcessCapture<'a> {
    identity: ProcessIdentity,
    path: &'a [u16],
    terminated: bool,
}

impl ProcessCapture<'_> {
    fn snapshot(self) -> Result<ApplicationSnapshot, Error> {
        let path = String::from_utf16(self.path).map_err(|_| Error::InvalidInput)?;
        Ok(ApplicationSnapshot {
            identity: self.identity,
            identifier: Some(ApplicationIdentifier {
                kind: IdentifierKind::Executable,
                value: path,
            }),
            display_name: None,
            terminated: self.terminated,
        })
    }

    fn validated_identity(self) -> Result<ProcessIdentity, Error> {
        // Observation needs the identity, but malformed image paths still reject the sample.
        if char::decode_utf16(self.path.iter().copied()).any(|part| part.is_err()) {
            return Err(Error::InvalidInput);
        }
        Ok(self.identity)
    }
}

struct Process(HANDLE);
impl Drop for Process {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

impl Process {
    fn open(pid: u32, terminate: bool) -> Result<Self, Error> {
        if pid == 0 {
            return Err(Error::InvalidInput);
        }
        let rights = PROCESS_QUERY_LIMITED_INFORMATION
            | PROCESS_SYNCHRONIZE
            | if terminate { PROCESS_TERMINATE } else { 0 };
        let handle = unsafe { OpenProcess(rights, 0, pid) };
        if handle.is_null() {
            let code = unsafe { GetLastError() };
            return Err(if code == ERROR_INVALID_PARAMETER {
                Error::Unavailable
            } else {
                Error::Native(code)
            });
        }
        Ok(Self(handle))
    }

    fn is_terminated(&self) -> Result<bool, Error> {
        match unsafe { WaitForSingleObject(self.0, 0) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            _ => Err(Error::Native(unsafe { GetLastError() })),
        }
    }

    fn validate(&self, target: &ApplicationSnapshot, path: &mut Vec<u16>) -> Result<(), Error> {
        let current = self.snapshot(target.identity.process_id, path)?;
        validate_target(target, &current).map_err(|_| Error::TargetChanged)
    }

    fn snapshot(&self, pid: u32, path: &mut Vec<u16>) -> Result<ApplicationSnapshot, Error> {
        self.capture(pid, path)?.snapshot()
    }

    fn capture<'a>(&self, pid: u32, path: &'a mut Vec<u16>) -> Result<ProcessCapture<'a>, Error> {
        let mut creation = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        if unsafe { GetProcessTimes(self.0, &mut creation, &mut exit, &mut kernel, &mut user) } == 0
        {
            return Err(Error::Native(unsafe { GetLastError() }));
        }
        let terminated = self.is_terminated()?;
        path.resize(PROCESS_PATH_CAPACITY, 0);
        let mut length = path.len() as u32;
        if unsafe { QueryFullProcessImageNameW(self.0, 0, path.as_mut_ptr(), &mut length) } == 0 {
            return Err(Error::Native(unsafe { GetLastError() }));
        }
        Ok(ProcessCapture {
            identity: ProcessIdentity {
                process_id: pid,
                start_time: ((creation.dwHighDateTime as u64) << 32)
                    | creation.dwLowDateTime as u64,
            },
            path: &path[..length as usize],
            terminated,
        })
    }
}

/// Returns the application with a process ID.
pub fn application(pid: u32) -> Result<ApplicationSnapshot, Error> {
    application_with_buffer(pid, &mut Vec::new())
}

fn application_with_buffer(pid: u32, path: &mut Vec<u16>) -> Result<ApplicationSnapshot, Error> {
    Process::open(pid, false)?
        .snapshot(pid, path)
        .map(with_display_name)
}

fn with_display_name(mut snapshot: ApplicationSnapshot) -> ApplicationSnapshot {
    snapshot.display_name = snapshot.identifier.as_ref().and_then(|identifier| {
        Path::new(&identifier.value)
            .file_stem()
            .and_then(|s| s.to_str())
            .map(str::to_owned)
    });
    snapshot
}

struct OwnedWindow {
    hwnd: HWND,
    owner: WindowOwner,
}

fn window_owner(hwnd: HWND) -> Option<WindowOwner> {
    let mut pid = 0;
    let thread = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    (pid != 0 && thread != 0).then_some(WindowOwner {
        process_id: pid,
        thread_id: thread,
    })
}

fn belongs_to_application(hwnd: HWND) -> bool {
    let mut class = [0; 32];
    let length = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) };
    match String::from_utf16_lossy(&class[..length.max(0) as usize]).as_str() {
        // The desktop and the taskbar.
        "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" => false,
        // A suspended Store application keeps a hidden window. Other windows that
        // Windows hides this way are on another virtual desktop.
        "ApplicationFrameWindow" | "Windows.UI.Core.CoreWindow" => !is_cloaked(hwnd),
        _ => true,
    }
}

fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked = 0_u32;
    let result = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        )
    };
    result >= 0 && cloaked != 0
}

fn visit_windows<F>(process_id: Option<u32>, visit: F) -> Result<(), Error>
where
    F: FnMut(OwnedWindow),
{
    unsafe extern "system" fn collect<F: FnMut(OwnedWindow)>(hwnd: HWND, context: LPARAM) -> i32 {
        let (process_id, visit) = unsafe { &mut *(context as *mut (Option<u32>, F)) };
        if unsafe { IsWindowVisible(hwnd) } != 0
            && unsafe { GetWindow(hwnd, GW_OWNER) }.is_null()
            && let Some(owner) = window_owner(hwnd)
            && process_id.is_none_or(|pid| pid == owner.process_id)
            && belongs_to_application(hwnd)
        {
            visit(OwnedWindow { hwnd, owner });
        }
        1
    }

    let mut context = (process_id, visit);
    // Finish enumeration before reading process metadata or requesting an effect.
    if unsafe {
        EnumWindows(
            Some(collect::<F>),
            std::ptr::from_mut(&mut context) as LPARAM,
        )
    } == 0
    {
        return Err(Error::Native(unsafe { GetLastError() }));
    }
    Ok(())
}

/// Returns the applications that show a window, including minimized ones and
/// those on other virtual desktops. Processes that cannot be read are left out.
///
/// The display name is the name of the executable. Store applications share the
/// process `ApplicationFrameHost`.
pub fn running_applications() -> Result<Vec<ApplicationSnapshot>, Error> {
    running_applications_with_buffer(&mut Vec::new())
}

fn running_applications_with_buffer(
    path: &mut Vec<u16>,
) -> Result<Vec<ApplicationSnapshot>, Error> {
    sample_applications(
        |record| visit_windows(None, |window| record(window.owner.process_id)),
        |pid| application_with_buffer(pid, path),
    )
}

fn foreground_process_id() -> Option<u32> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() {
        return None;
    }
    window_owner(hwnd).map(|owner| owner.process_id)
}

/// Sample the foreground app while the same live process owns the foreground.
pub fn foreground_application() -> Result<ApplicationSnapshot, Error> {
    foreground_sample(&mut Vec::new(), ProcessCapture::snapshot).map(with_display_name)
}

fn foreground_sample<'a, T>(
    path: &'a mut Vec<u16>,
    project: impl FnOnce(ProcessCapture<'a>) -> Result<T, Error>,
) -> Result<T, Error> {
    let pid = foreground_process_id().ok_or(Error::Unavailable)?;
    let process = Process::open(pid, false)?;
    let capture = process.capture(pid, path)?;
    // The retained handle distinguishes an exited process from later PID reuse.
    finish_foreground_sample(
        pid,
        capture.terminated,
        project(capture),
        foreground_process_id,
        || process.is_terminated(),
    )
}

/// Takes the samples for an [`ApplicationObservation`](crate::ApplicationObservation).
///
/// An application is in the sample from when it first shows a window until its
/// process ends, even if it closes or hides the window.
#[derive(Default)]
pub struct ObservationSampler {
    applications: Vec<ApplicationSnapshot>,
    path: Vec<u16>,
}

impl ObservationSampler {
    /// Records the running applications and the frontmost one.
    pub fn sample(&mut self) -> Result<ApplicationState, Error> {
        let mut applications = running_applications_with_buffer(&mut self.path)?;
        keep_running(&self.applications, &mut applications, |pid| {
            application_with_buffer(pid, &mut self.path)
        });
        self.applications.clone_from(&applications);
        let frontmost = foreground_sample(&mut self.path, ProcessCapture::validated_identity)
            .ok()
            .filter(|identity| applications.iter().any(|app| app.identity == *identity));
        Ok(ApplicationState {
            applications,
            frontmost,
        })
    }
}

/// The process handle is retained for validation and the requested operation.
fn checked(
    target: &ApplicationSnapshot,
    terminate: bool,
    path: &mut Vec<u16>,
) -> Result<Process, Error> {
    let process = Process::open(target.identity.process_id, terminate)?;
    process.validate(target, path)?;
    Ok(process)
}

/// Asks Windows to bring the application's first window to the front. A minimized
/// window is restored.
pub fn activate(target: &ApplicationSnapshot) -> Result<(), Error> {
    let mut path = Vec::new();
    let process = checked(target, false, &mut path)?;
    let mut first = None;
    visit_windows(Some(target.identity.process_id), |window| {
        first.get_or_insert(window);
    })?;
    let window = first.ok_or(Error::Unavailable)?;
    process.validate(target, &mut path)?;
    window.owner.request(
        || window_owner(window.hwnd),
        || {
            if unsafe { IsIconic(window.hwnd) } != 0 {
                unsafe { ShowWindowAsync(window.hwnd, SW_RESTORE) };
            }
            if unsafe { SetForegroundWindow(window.hwnd) } == 0 {
                return Err(Error::RequestRejected);
            }
            Ok(())
        },
    )
}

/// Asks each window to close, or ends the process if `force` is set. An application
/// that is asked can refuse, offer to save, or keep running.
pub fn terminate(target: &ApplicationSnapshot, force: bool) -> Result<(), Error> {
    if target.identity.process_id == unsafe { GetCurrentProcessId() } {
        return Err(Error::InvalidInput);
    }
    let mut path = Vec::new();
    let process = checked(target, force, &mut path)?;
    if force {
        if unsafe { TerminateProcess(process.0, 1) } == 0 {
            return Err(Error::Native(unsafe { GetLastError() }));
        }
    } else {
        let mut targets = Vec::new();
        visit_windows(Some(target.identity.process_id), |window| {
            targets.push(window)
        })?;
        if targets.is_empty() {
            return Err(Error::Unavailable);
        }
        for window in targets {
            if !can_request_graceful_close(
                target,
                process.snapshot(target.identity.process_id, &mut path),
                || process.is_terminated(),
            )? {
                return Ok(());
            }
            window.owner.request(
                || window_owner(window.hwnd),
                || {
                    if unsafe { PostMessageW(window.hwnd, WM_CLOSE, 0, 0) } == 0 {
                        return Err(Error::Native(unsafe { GetLastError() }));
                    }
                    Ok(())
                },
            )?;
        }
    }
    Ok(())
}

/// Launches an explicit executable directly without a shell or PATH lookup.
pub fn launch(executable: &str, arguments: &[String]) -> Result<u32, Error> {
    launch_process(executable, arguments).map(|child| child.id())
}

/// Launches an explicit executable and returns its owned process handle.
pub fn launch_process(
    executable: &str,
    arguments: &[String],
) -> Result<std::process::Child, Error> {
    launch_process_guarded(executable, arguments, || Ok(()))
}

/// Validates the executable and prepares its command before calling the host's
/// guard. A rejected guard prevents process creation.
pub fn launch_process_guarded<E: From<Error>>(
    executable: &str,
    arguments: &[String],
    guard: impl FnOnce() -> Result<(), E>,
) -> Result<std::process::Child, E> {
    let path = Path::new(executable);
    if !path.is_absolute()
        || !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
        || executable.encode_utf16().any(|c| c == 0)
        || arguments.iter().any(|s| s.contains('\0'))
    {
        return Err(Error::InvalidInput.into());
    }
    match path.metadata() {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Err(Error::InvalidInput.into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(Error::Unavailable.into());
        }
        Err(error) => return Err(Error::Native(error.raw_os_error().unwrap_or(0) as u32).into()),
    }
    let mut command = std::process::Command::new(path);
    command.args(arguments);
    guard()?;
    command
        .spawn()
        .map_err(|e| Error::Native(e.raw_os_error().unwrap_or(0) as u32).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_distinguishes_invalid_input_from_missing_executable() {
        assert_eq!(launch("relative.exe", &[]), Err(Error::InvalidInput));
        let missing = std::env::temp_dir()
            .join(format!("desktop-applications-{}-missing.exe", unsafe {
                GetCurrentProcessId()
            }));
        assert!(!missing.exists());
        assert_eq!(
            launch(missing.to_str().unwrap(), &[]),
            Err(Error::Unavailable)
        );
    }

    #[test]
    fn rejected_prelaunch_guard_prevents_process_creation() {
        let executable = std::env::current_exe().unwrap();
        let result =
            launch_process_guarded(executable.to_str().unwrap(), &["--list".into()], || {
                Err(Error::RequestRejected)
            });
        assert_eq!(result.err(), Some(Error::RequestRejected));
        assert_eq!(
            launch_process_guarded("relative.exe", &[], || -> Result<(), Error> {
                panic!("Invalid executable must reject before the launch guard")
            })
            .err(),
            Some(Error::InvalidInput)
        );
    }

    #[test]
    fn process_query_can_inspect_creation_and_exit_state_of_the_current_process() {
        let process_id = unsafe { GetCurrentProcessId() };
        let snapshot = application(process_id).expect("query the owned test process");
        assert_eq!(snapshot.identity.process_id, process_id);
        assert!(snapshot.identity.start_time > 0);
        assert!(!snapshot.terminated);
        assert_eq!(
            snapshot.identifier.unwrap().kind,
            IdentifierKind::Executable
        );
    }
}
