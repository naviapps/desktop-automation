//! Runs the action SDK against a separate owned Win32 fixture on a dedicated desktop.

#[cfg(windows)]
mod capture;
#[cfg(windows)]
#[path = "../../capture_bands.rs"]
mod capture_bands;
#[cfg(windows)]
mod keyboard;
#[cfg(windows)]
mod pipe;
#[cfg(windows)]
mod shell;
#[cfg(windows)]
#[path = "../../target_snapshot.rs"]
mod target_snapshot;
#[cfg(windows)]
mod window;

#[cfg(windows)]
use desktop_actions::{
    ActionExecutionReport, ActionInput, ActionKind, ActionRequest, ActionResult,
};
#[cfg(windows)]
use desktop_actions_windows::{ForegroundTarget, execute};
#[cfg(windows)]
use pipe::Connection;
#[cfg(windows)]
use serde_json::{Value, json};
#[cfg(windows)]
use std::{
    cell::RefCell,
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Child, Command},
    ptr::null_mut,
    sync::atomic::AtomicBool,
    thread,
    time::{Duration, Instant},
};
#[cfg(windows)]
use target_snapshot::Snapshot;
#[cfg(windows)]
use window_management_windows::WindowIdentity;
#[cfg(windows)]
use windows_sys::{
    Wdk::System::SystemServices::RtlGetVersion,
    Win32::{
        Foundation::HWND,
        System::{
            Com::CoCreateGuid, SystemInformation::OSVERSIONINFOW, Threading::GetCurrentProcess,
        },
        UI::WindowsAndMessaging::{
            GetForegroundWindow, GetWindowThreadProcessId, SMTO_ABORTIFHUNG, SMTO_ERRORONEXIT,
            SendMessageTimeoutW, SetForegroundWindow, WM_CLOSE,
        },
    },
    core::GUID,
};

#[cfg(windows)]
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[cfg(not(windows))]
fn main() {
    eprintln!("Desktop acceptance requires an owned Windows desktop.");
    std::process::exit(1);
}

#[cfg(windows)]
fn main() {
    if let Err(error) = entry() {
        eprintln!("Desktop Actions acceptance failed: {error}");
        std::process::exit(1);
    }
}

#[cfg(windows)]
fn entry() -> Result<()> {
    let arguments: Vec<_> = env::args_os().skip(1).collect();
    if let [mode, path, uri] = arguments.as_slice()
        && mode == "--protocol"
    {
        let output = Path::new(path);
        require(
            output.is_absolute(),
            "Owned URI receipt path must be absolute",
        )?;
        let bytes = uri.to_str().ok_or("Fixture URI must be UTF-8")?;
        let id = bytes
            .strip_prefix("navi-actions-test-")
            .and_then(|value| value.strip_suffix(":owned-payload"))
            .ok_or("Invalid owned fixture URI")?;
        require(
            id.len() == 32
                && id
                    .bytes()
                    .all(|value| value.is_ascii_hexdigit() && !value.is_ascii_uppercase())
                && output.file_name().and_then(|value| value.to_str())
                    == Some(format!("protocol-{id}.txt").as_str()),
            "Owned URI and receipt identities differ",
        )?;
        fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(output)?
            .write_all(bytes.as_bytes())?;
        return Ok(());
    }
    let [target, output] = arguments.as_slice() else {
        return Err("Provide the owned sibling target and an output directory".into());
    };
    let target = Path::new(target);
    let output = PathBuf::from(output);
    require(
        output.is_absolute(),
        "Owned output directory must be absolute",
    )?;
    let artifact_root = env::var_os("VM_RUNNER_ARTIFACTS_DIR").filter(|value| !value.is_empty());
    if let Some(root) = artifact_root.as_deref() {
        require(
            Path::new(root).is_absolute(),
            "Owned guest artifact root must be absolute",
        )?;
    }
    let owned_vm_artifacts =
        artifact_root.is_some() && env::var("VM_RUNNER_OWNED_VM").as_deref() == Ok("1");
    let executable = env::current_exe()?;
    let target_exe = executable.with_file_name("desktop-actions-windows-acceptance-target.exe");
    require(
        target.is_absolute()
            && fs::symlink_metadata(&target_exe)?.is_file()
            && fs::canonicalize(target)? == fs::canonicalize(&target_exe)?,
        "The separate owned x64 desktop target is required",
    )?;
    run(output, target_exe, owned_vm_artifacts)
}

#[cfg(windows)]
struct Context {
    output: PathBuf,
    target_exe: PathBuf,
    target: Connection,
    steps: RefCell<Vec<&'static str>>,
    shell_transitions: RefCell<Vec<Value>>,
}

#[cfg(windows)]
impl Context {
    fn snapshot(&self) -> Result<Snapshot> {
        self.target.snapshot()
    }

    fn focus(&self, identity: WindowIdentity) -> Result<()> {
        let hwnd = identity.handle as HWND;
        // Never request focus on a handle whose owner changed.
        require(
            matches_window(identity),
            "Owned window identity changed before focus",
        )?;
        unsafe { SetForegroundWindow(hwnd) };
        wait(
            || unsafe { GetForegroundWindow() == hwnd },
            "owned foreground window",
        )?;
        self.require_foreground(identity)
    }

    fn require_foreground(&self, identity: WindowIdentity) -> Result<()> {
        require(
            matches_window(identity) && unsafe { GetForegroundWindow() } == identity.handle as HWND,
            "Owned window is no longer in the foreground",
        )
    }

    fn action_request(kind: &str, input: Option<&str>) -> Result<ActionRequest> {
        let kind = ActionKind::from_identifier(kind)
            .ok_or_else(|| format!("Unknown fixture action: {kind}"))?;
        Ok(ActionRequest::new(
            kind,
            input.map(|text| ActionInput::String(text.into())),
        )?)
    }

    fn request(&self, action: ActionRequest) -> Result<ActionExecutionReport> {
        execute(&action, &AtomicBool::new(false)).ok_or_else(|| "Native run was cancelled".into())
    }

    fn action(&self, kind: &str, input: Option<&str>) -> Result<ActionExecutionReport> {
        self.request(Self::action_request(kind, input)?)
    }

    fn effect(&self, kind: &str, input: Option<&str>) -> Result<ActionExecutionReport> {
        let report = self.action(kind, input)?;
        require(
            matches!(report.final_result(), ActionResult::Success {}),
            &format!("{kind} failed: {:?}", report.final_result()),
        )?;
        Ok(report)
    }

    fn target_action(
        &self,
        target: &ForegroundTarget,
        kind: &str,
        input: Option<&str>,
    ) -> Result<ActionExecutionReport> {
        target
            .execute(&Self::action_request(kind, input)?, &AtomicBool::new(false))
            .ok_or_else(|| "Captured native run was cancelled".into())
    }

    fn step(&self, name: &'static str) {
        self.steps.borrow_mut().push(name);
    }

    fn capture(&self, identity: WindowIdentity, path: &Path) -> Result<()> {
        capture::window(identity, path)
    }
}

#[cfg(windows)]
fn matches_window(identity: WindowIdentity) -> bool {
    let mut process = 0;
    let thread = unsafe { GetWindowThreadProcessId(identity.handle as HWND, &mut process) };
    process == identity.process && thread != 0 && thread == identity.thread
}

#[cfg(windows)]
fn wait(mut check: impl FnMut() -> bool, label: &str) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if check() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(25));
    }
    Err(io::Error::new(io::ErrorKind::TimedOut, label).into())
}

#[cfg(windows)]
fn require(condition: bool, label: &str) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(label.to_owned().into())
    }
}

#[cfg(windows)]
fn nonce() -> Result<String> {
    let mut guid = GUID::default();
    // SAFETY: CoCreateGuid fills this one writable GUID.
    require(
        unsafe { CoCreateGuid(&raw mut guid) } >= 0,
        "Allocate an owned fixture identity",
    )?;
    Ok(format!(
        "{:08x}{:04x}{:04x}{:016x}",
        guid.data1,
        guid.data2,
        guid.data3,
        u64::from_be_bytes(guid.data4),
    ))
}

#[cfg(windows)]
struct OwnedTarget(Child);

#[cfg(windows)]
impl OwnedTarget {
    fn close(&mut self, latest: Option<Snapshot>) {
        if !matches!(self.0.try_wait(), Ok(None)) {
            return;
        }
        if let Some(snapshot) = latest {
            let identity = snapshot.identity();
            if identity.process == self.0.id() && matches_window(identity) {
                unsafe {
                    SendMessageTimeoutW(
                        identity.handle as HWND,
                        WM_CLOSE,
                        0,
                        0,
                        SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
                        200,
                        null_mut(),
                    );
                }
                let deadline = Instant::now() + Duration::from_secs(5);
                while matches!(self.0.try_wait(), Ok(None)) && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(25));
                }
            }
        }
    }
}

#[cfg(windows)]
impl Drop for OwnedTarget {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

#[cfg(windows)]
impl Snapshot {
    fn identity(&self) -> WindowIdentity {
        WindowIdentity {
            handle: self.handle as u64,
            process: self.process,
            thread: self.thread,
        }
    }
}

#[cfg(windows)]
fn run(output: PathBuf, target_exe: PathBuf, owned_vm_artifacts: bool) -> Result<()> {
    fs::create_dir(&output)?;
    let context = Context {
        output,
        target_exe,
        target: Connection::new()?,
        steps: RefCell::new(Vec::new()),
        shell_transitions: RefCell::new(Vec::new()),
    };
    let mut target = OwnedTarget(
        Command::new(&context.target_exe)
            .args(["--target", context.target.name()])
            .spawn()?,
    );
    let result = check(&context, &mut target.0, owned_vm_artifacts);
    if let Err(error) = &result {
        record_failure(&context, error.as_ref(), owned_vm_artifacts);
    }
    target.close(context.target.latest());
    result
}

#[cfg(windows)]
fn check(context: &Context, child: &mut Child, owned_vm_artifacts: bool) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let target = loop {
        require(
            child.try_wait()?.is_none(),
            "Owned target exited before readiness",
        )?;
        if let Some(target) = context.target.poll()? {
            break target;
        }
        require(Instant::now() < deadline, "Owned target startup timed out")?;
        thread::sleep(Duration::from_millis(25));
    };
    require(target.process == child.id(), "Wrong owned target PID")?;
    let identity = target.identity();
    context.focus(identity)?;
    if owned_vm_artifacts {
        capture::verify_owned_target(identity)?;
        context.require_foreground(identity)?;
        context.step(
            "window and desktop capture preserved the owned target's opaque RGBA color bands",
        );
    }
    keyboard::check(context, identity)?;
    context.steps.borrow_mut().extend(keyboard::STEPS);
    let screen_count = window::desktop_and_placement(context, identity)?;
    shell::check(context, identity, child.id())?;
    window::close_windows(context, identity, child)?;
    write_json(
        &context.output.join("result.json"),
        &json!({
            "status": "passed",
            "architecture": native_architecture()?,
            "os": native_os()?,
            "targetProcess": target.process,
            "steps": &*context.steps.borrow(),
            "screenCount": screen_count,
        }),
    )?;
    println!("DesktopActions owned native cross-process acceptance passed.");
    Ok(())
}

#[cfg(windows)]
fn write_json(path: &Path, value: &Value) -> Result<()> {
    let mut stream = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)?;
    serde_json::to_writer_pretty(&mut stream, value)?;
    stream.write_all(b"\n")?;
    Ok(())
}

#[cfg(windows)]
fn record_failure(context: &Context, error: &dyn std::error::Error, capture_desktop: bool) {
    let target = context.target.latest();
    let current = target
        .as_ref()
        .map(|target| window::observe(target.identity(), "failure", None, None, None));
    let result = write_json(
        &context.output.join("failure.json"),
        &json!({
            "error": "DesktopAcceptance",
            "message": error.to_string(),
            "target": target,
            "shellTransitions": &*context.shell_transitions.borrow(),
            "current": current,
        }),
    );
    if let Err(diagnostic) = result {
        eprintln!("Could not retain acceptance failure: {diagnostic}");
    }
    if capture_desktop
        && let Err(diagnostic) = capture::desktop(&context.output.join("failure-desktop.png"))
    {
        let _ = fs::write(
            context.output.join("capture-error.txt"),
            diagnostic.to_string(),
        );
    }
}

#[cfg(windows)]
fn native_architecture() -> Result<&'static str> {
    use windows_sys::Win32::System::Threading::IsWow64Process2;
    let (mut process, mut native) = (0, 0);
    if unsafe { IsWow64Process2(GetCurrentProcess(), &mut process, &mut native) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    match native {
        0x8664 => Ok("X64"),
        0xaa64 => Ok("Arm64"),
        _ => Err(format!("Unexpected native Windows architecture: {native}").into()),
    }
}

#[cfg(windows)]
fn native_os() -> Result<String> {
    let mut version = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    require(
        unsafe { RtlGetVersion(&mut version) } == 0,
        "Cannot read native Windows version",
    )?;
    Ok(format!(
        "Microsoft Windows NT {}.{}.{}.0",
        version.dwMajorVersion, version.dwMinorVersion, version.dwBuildNumber
    ))
}
