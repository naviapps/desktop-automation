use super::*;
use serde_json::json;
use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    fs, io,
    mem::size_of,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use window_management::on_screen_windows;
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, HWND, LPARAM, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::{
        Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_CREATED_NEW_KEY, REG_OPTION_NON_VOLATILE,
            REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegSetValueExW,
        },
        Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess,
            WaitForSingleObject,
        },
    },
    UI::WindowsAndMessaging::{
        EnumChildWindows, EnumWindows, FindWindowExW, GetClassNameW, GetForegroundWindow,
        GetWindowTextW, IsWindowVisible,
    },
};

const FIXTURE_PIPE: &str = "NAVI_ACTION_FIXTURE_PIPE";
const CLOSE_RETRY: Duration = Duration::from_secs(2);

pub(super) fn check(context: &Context, identity: WindowIdentity, child_id: u32) -> Result<()> {
    check_protocol(context)?;
    context.step("owned URI handler receives the exact URL through an owned STA shell worker; registration removed");
    check_launch(context, child_id)?;
    context.step("explicit .exe launched without shell arguments; exact owned process identity checked and closed");
    context.focus(identity)?;
    check_folder(context)?;
    context.step("owned absolute folder opened and its unique new folder view closed");
    context.focus(identity)
}

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain([0]).collect()
}

fn path_text(path: &Path) -> Result<&str> {
    path.to_str().ok_or_else(|| {
        io::Error::other("The owned fixture path is not representable in UTF-8").into()
    })
}

fn registry_result(status: u32) -> io::Result<()> {
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(status as i32))
    }
}

struct RegistryKey(HKEY);

impl RegistryKey {
    fn create(parent: HKEY, path: &[u16]) -> Result<(Self, bool)> {
        let mut key = null_mut();
        let mut disposition = 0;
        registry_result(unsafe {
            RegCreateKeyExW(
                parent,
                path.as_ptr(),
                0,
                null(),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                null(),
                &raw mut key,
                &raw mut disposition,
            )
        })?;
        Ok((Self(key), disposition == REG_CREATED_NEW_KEY))
    }

    fn set(&self, name: Option<&str>, value: &OsStr) -> Result<()> {
        let name = name.map(|name| wide(OsStr::new(name)));
        let value = wide(value);
        registry_result(unsafe {
            RegSetValueExW(
                self.0,
                name.as_ref().map_or(null(), |name| name.as_ptr()),
                0,
                REG_SZ,
                value.as_ptr().cast(),
                u32::try_from(value.len() * size_of::<u16>())?,
            )
        })?;
        Ok(())
    }
}

impl Drop for RegistryKey {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

struct ProtocolRegistration {
    path: Vec<u16>,
    removed: bool,
}

impl ProtocolRegistration {
    fn new(scheme: &str, response: &Path) -> Result<Self> {
        let path = wide(OsStr::new(&format!(r"Software\Classes\{scheme}")));
        let (key, created) = RegistryKey::create(HKEY_CURRENT_USER, &path)?;
        require(created, "Fixture protocol registration already exists")?;
        let registration = Self {
            path,
            removed: false,
        };
        key.set(None, OsStr::new("Owned SDK acceptance protocol"))?;
        key.set(Some("URL Protocol"), OsStr::new(""))?;
        let command_path = wide(OsStr::new(r"shell\open\command"));
        let (command, _) = RegistryKey::create(key.0, &command_path)?;
        let executable = std::env::current_exe()?;
        let value = format!(
            "\"{}\" --protocol \"{}\" \"%1\"",
            path_text(&executable)?,
            path_text(response)?,
        );
        command.set(None, OsStr::new(&value))?;
        Ok(registration)
    }

    fn remove(&mut self) -> Result<()> {
        registry_result(unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, self.path.as_ptr()) })?;
        self.removed = true;
        Ok(())
    }
}

impl Drop for ProtocolRegistration {
    fn drop(&mut self) {
        if !self.removed {
            let _ = self.remove();
        }
    }
}

fn check_protocol(context: &Context) -> Result<()> {
    let id = nonce()?;
    let scheme = format!("navi-actions-test-{id}");
    let response = context.output.join(format!("protocol-{id}.txt"));
    match fs::symlink_metadata(&response) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
        Ok(_) => require(false, "Owned protocol acknowledgement already exists")?,
    }
    let mut registration = ProtocolRegistration::new(&scheme, &response)?;
    let uri = format!("{scheme}:owned-payload");
    let result = context
        .effect("action.workspace.open-url", Some(&uri))
        .and_then(|_| {
            wait(
                || fs::read(&response).is_ok_and(|bytes| bytes == uri.as_bytes()),
                "owned protocol acknowledgement",
            )
        });
    let registration_cleanup = registration.remove();
    let response_cleanup = fs::remove_file(&response);
    result?;
    registration_cleanup?;
    response_cleanup?;
    Ok(())
}

struct LaunchEnvironment(Option<OsString>);

impl LaunchEnvironment {
    fn set(pipe: &str) -> Self {
        let old = std::env::var_os(FIXTURE_PIPE);
        // Windows permits environment updates while the pipe reader is running.
        unsafe { std::env::set_var(FIXTURE_PIPE, pipe) };
        Self(old)
    }
}

impl Drop for LaunchEnvironment {
    fn drop(&mut self) {
        // Give any following fixture launch the original environment.
        unsafe {
            match &self.0 {
                Some(value) => std::env::set_var(FIXTURE_PIPE, value),
                None => std::env::remove_var(FIXTURE_PIPE),
            }
        }
    }
}

struct LaunchedProcess {
    handle: HANDLE,
    owned: bool,
}

impl LaunchedProcess {
    fn open(process_id: u32) -> io::Result<Self> {
        let handle = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE,
                0,
                process_id,
            )
        };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            handle,
            owned: false,
        })
    }

    fn path(&self) -> io::Result<PathBuf> {
        let mut path = vec![0; 32_768];
        let mut length = path.len() as u32;
        if unsafe { QueryFullProcessImageNameW(self.handle, 0, path.as_mut_ptr(), &raw mut length) }
            == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(PathBuf::from(OsString::from_wide(&path[..length as usize])))
    }
}

impl Drop for LaunchedProcess {
    fn drop(&mut self) {
        unsafe {
            // Only the verified process handle authorizes forced cleanup.
            if self.owned && WaitForSingleObject(self.handle, 0) == WAIT_TIMEOUT {
                let _ = TerminateProcess(self.handle, 1);
                let _ = WaitForSingleObject(self.handle, 5_000);
            }
            CloseHandle(self.handle);
        }
    }
}

fn check_launch(context: &Context, child_id: u32) -> Result<()> {
    let target = fs::canonicalize(&context.target_exe)?;
    let receiver = Connection::new()?;
    let environment = LaunchEnvironment::set(receiver.name());
    context.effect(
        "action.workspace.launch-application",
        Some(path_text(&context.target_exe)?),
    )?;
    drop(environment);
    let mut observed = None;
    wait(
        || {
            observed = receiver.poll().transpose();
            observed.is_some()
        },
        "launched owned application",
    )?;
    let window = observed
        .ok_or("The launched target did not report an identity")??
        .identity();
    require(
        window.process != child_id,
        "Executable launch reused the primary fixture process",
    )?;
    let mut process = LaunchedProcess::open(window.process)?;
    require(
        fs::canonicalize(process.path()?)? == target && matches_window(window),
        "Launched process is not the exact owned executable and window",
    )?;
    process.owned = true;
    owned_window(window)?.close()?;
    require(
        unsafe { WaitForSingleObject(process.handle, 10_000) } == WAIT_OBJECT_0,
        "Owned launched application did not close",
    )?;
    let mut code = 0;
    require(
        unsafe { GetExitCodeProcess(process.handle, &raw mut code) } != 0 && code == 0,
        "Owned launched application did not exit cleanly",
    )
}

// Windows 11 can activate a preloaded Explorer frame instead of creating
// another HWND. Track the folder view separately; never close a tabbed frame.
#[derive(Clone, Copy, PartialEq, Eq)]
struct FolderView {
    tab: HWND,
    view: HWND,
}

fn has_class(window: HWND, expected: &str) -> bool {
    let mut class = [0; 256];
    let n = unsafe { GetClassNameW(window, class.as_mut_ptr(), class.len() as i32) };
    n > 0
        && class[..n as usize]
            .iter()
            .copied()
            .eq(expected.encode_utf16())
}

fn folder_view(frame: HWND) -> Option<FolderView> {
    unsafe extern "system" fn collect(child: HWND, data: LPARAM) -> i32 {
        let found = unsafe { &mut *(data as *mut HWND) };
        if has_class(child, "SHELLDLL_DefView") {
            if !(*found).is_null() {
                *found = null_mut();
                return 0;
            }
            *found = child;
        }
        1
    }
    let tab_class = windows_sys::w!("ShellTabWindowClass");
    let tab = unsafe { FindWindowExW(frame, null_mut(), tab_class, null()) };
    if tab.is_null() || !unsafe { FindWindowExW(frame, tab, tab_class, null()) }.is_null() {
        return None;
    }
    let mut view: HWND = null_mut();
    unsafe { EnumChildWindows(tab, Some(collect), &raw mut view as LPARAM) };
    (!view.is_null()).then_some(FolderView { tab, view })
}

type ExistingFrames = HashMap<u64, Option<(WindowIdentity, FolderView)>>;

fn initial_frames() -> io::Result<ExistingFrames> {
    unsafe extern "system" fn record(window: HWND, data: LPARAM) -> i32 {
        let frames = unsafe { &mut *(data as *mut ExistingFrames) };
        let handle = window as usize as u64;
        let standby =
            if unsafe { IsWindowVisible(window) } == 0 && has_class(window, "CabinetWClass") {
                let mut process = 0;
                let thread = unsafe { GetWindowThreadProcessId(window, &mut process) };
                folder_view(window).map(|view| {
                    (
                        WindowIdentity {
                            handle,
                            process,
                            thread,
                        },
                        view,
                    )
                })
            } else {
                None
            };
        frames.insert(handle, standby);
        1
    }
    let mut frames = ExistingFrames::new();
    if unsafe { EnumWindows(Some(record), &raw mut frames as LPARAM) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(frames)
}

fn fresh_view(before: &ExistingFrames, owner: WindowIdentity, now: FolderView) -> bool {
    match before.get(&owner.handle) {
        None => true,
        Some(None) => false,
        Some(Some((old, prior))) => *old == owner && prior.tab == now.tab && prior.view != now.view,
    }
}

struct FolderWindow {
    identity: WindowIdentity,
    title: String,
}

fn folder_windows() -> std::result::Result<Vec<FolderWindow>, WindowError> {
    let windows = on_screen_windows()?.into_iter().filter_map(|info| {
        let window = info.window().ok()?;
        Some(FolderWindow {
            identity: WindowIdentity {
                handle: info.id,
                process: window.process_id(),
                thread: window.thread_id(),
            },
            title: info.title?,
        })
    });
    Ok(windows.collect())
}

fn is_folder_window(window: &FolderWindow) -> bool {
    if !matches_window(window.identity) {
        return false;
    }
    let handle = window.identity.handle as usize as HWND;
    let mut title = [0; 1024];
    let title_length = unsafe { GetWindowTextW(handle, title.as_mut_ptr(), title.len() as i32) };
    title_length > 0
        && has_class(handle, "CabinetWClass")
        && unsafe { IsWindowVisible(handle) != 0 }
        && String::from_utf16_lossy(&title[..title_length as usize]) == window.title
        && matches_window(window.identity)
}

struct OwnedFolder {
    path: PathBuf,
    selected: Option<(FolderWindow, FolderView)>,
    started: Instant,
    last_request: Option<Instant>,
    attempts: Vec<serde_json::Value>,
}

impl OwnedFolder {
    fn request_close(&mut self) -> Result<bool> {
        let Some((window, view)) = &self.selected else {
            return Ok(false);
        };
        if self.attempts.len() == 2
            || self
                .last_request
                .is_some_and(|last| last.elapsed() < CLOSE_RETRY)
            || unsafe { GetForegroundWindow() } != window.identity.handle as HWND
            || folder_view(window.identity.handle as HWND) != Some(*view)
            || !is_folder_window(window)
        {
            return Ok(false);
        }
        let now = Instant::now();
        self.last_request = Some(now);
        let result = owned_window(window.identity).and_then(|window| window.close());
        self.attempts.push(json!({
            "elapsedMilliseconds": now.duration_since(self.started).as_millis(),
            "outcome": result.as_ref().map_or_else(|error| error.to_string(), |_| "queued".into()),
        }));
        match result {
            Ok(()) => Ok(true),
            Err(_) if self.attempts.len() == 2 && !matches_window(window.identity) => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    fn observe(&self) -> serde_json::Value {
        let window = self.selected.as_ref().map(|(window, _)| window);
        let same_owner = window.is_some_and(|window| matches_window(window.identity));
        let handle = window.map_or(null_mut(), |window| window.identity.handle as usize as HWND);
        json!({
            "stage": "owned-folder-close",
            "selected": window.map(|window| json!({
                "handle": window.identity.handle,
                "process": window.identity.process,
                "thread": window.identity.thread,
            })),
            "selectedTitle": window.map(|window| &window.title),
            "sameOwner": same_owner,
            "sameFolder": window.is_some_and(is_folder_window),
            "isForeground": same_owner && unsafe { GetForegroundWindow() } == handle,
            "visible": same_owner && unsafe { IsWindowVisible(handle) } != 0,
            "attempts": self.attempts,
        })
    }
}

impl Drop for OwnedFolder {
    fn drop(&mut self) {
        let _ = self.request_close();
        let _ = fs::remove_dir(&self.path);
    }
}

fn check_folder(context: &Context) -> Result<()> {
    let name = format!("owned-folder-{}", nonce()?);
    let path = context.output.join(&name);
    let existing = initial_frames()?;
    fs::create_dir(&path)?;
    let mut folder = OwnedFolder {
        path,
        selected: None,
        started: Instant::now(),
        last_request: None,
        attempts: Vec::new(),
    };
    let result = (|| -> Result<()> {
        context.effect(
            "action.workspace.open-folder",
            Some(path_text(&folder.path)?),
        )?;
        let title_prefix = format!("{name} - ");
        let mut enumeration_error = None;
        wait(
            || {
                let windows = match folder_windows() {
                    Ok(windows) => windows,
                    Err(error) => {
                        enumeration_error = Some(error);
                        return true;
                    }
                };
                let mut candidates = windows.into_iter().filter(|window| {
                    (window.title == name || window.title.starts_with(&title_prefix))
                        && is_folder_window(window)
                });
                let Some(window) = candidates.next() else {
                    return false;
                };
                let handle = window.identity.handle as HWND;
                if candidates.next().is_some() || unsafe { GetForegroundWindow() } != handle {
                    return false;
                }
                let Some(view) = folder_view(handle) else {
                    return false;
                };
                if !fresh_view(&existing, window.identity, view) {
                    return false;
                }
                folder.selected = Some((window, view));
                true
            },
            "owned folder window",
        )?;
        if let Some(error) = enumeration_error {
            return Err(error.into());
        }
        let identity = folder
            .selected
            .as_ref()
            .expect("selected folder window")
            .0
            .identity;
        require(
            folder.request_close()?,
            "Owned folder changed before the first close request",
        )?;
        let mut failure = None;
        wait(
            || {
                if !matches_window(identity) {
                    return true;
                }
                if let Err(error) = folder.request_close() {
                    failure = Some(error);
                }
                failure.is_some()
            },
            "owned folder close",
        )?;
        if let Some(error) = failure {
            return Err(error);
        }
        fs::remove_dir(&folder.path)?;
        Ok(())
    })();
    context
        .shell_transitions
        .borrow_mut()
        .push(folder.observe());
    result
}

#[test]
fn reuse_requires_a_new_view_in_the_same_standby_tab() {
    let owner = WindowIdentity {
        handle: 1,
        process: 2,
        thread: 3,
    };
    let prior = FolderView {
        tab: 4 as HWND,
        view: 5 as HWND,
    };
    let next = FolderView {
        view: 6 as HWND,
        ..prior
    };
    let mut frames = ExistingFrames::new();
    assert!(fresh_view(&frames, owner, next));
    frames.insert(owner.handle, None);
    assert!(!fresh_view(&frames, owner, next));
    frames.insert(owner.handle, Some((owner, prior)));
    assert!(fresh_view(&frames, owner, next));
    assert!(!fresh_view(&frames, owner, prior));
    assert!(!fresh_view(
        &frames,
        WindowIdentity {
            process: 7,
            ..owner
        },
        next
    ));
    assert!(!fresh_view(
        &frames,
        owner,
        FolderView {
            tab: 8 as HWND,
            ..next
        }
    ));
}
