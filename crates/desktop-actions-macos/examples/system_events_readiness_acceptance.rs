#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    match macos::run() {
        Ok(result) => {
            println!("DESKTOP_ACTIONS_NATIVE_SYSTEM_EVENTS_{result}");
            std::process::ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("System Events readiness acceptance failed: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {
    println!("DESKTOP_ACTIONS_NATIVE_SYSTEM_EVENTS_UNSUPPORTED_PLATFORM");
}

#[cfg(target_os = "macos")]
mod macos {
    use desktop_actions_macos::system_events_readiness::{begin, is_running};
    use objc2::MainThreadMarker;
    use objc2::rc::autoreleasepool;
    use objc2_app_kit::NSWorkspace;
    use objc2_core_foundation::{CFRunLoop, kCFRunLoopDefaultMode};
    use serde_json::{Value, json};
    use std::error::Error;
    use std::ffi::OsStr;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::mpsc::{self, TryRecvError};
    use std::time::{Duration, Instant};
    use std::{env, fs};

    pub fn run() -> Result<&'static str, Box<dyn Error>> {
        let Some(lease) = env::var_os("NAVI_DESKTOP_ACTIONS_OWNED_SYSTEM_EVENTS") else {
            return Ok("NOT_SELECTED");
        };
        require_owned_vm(lease.to_str().ok_or("Invalid lease identifier")?)?;
        let main = MainThreadMarker::new().ok_or("The probe requires the main thread")?;
        autoreleasepool(|_| check_readiness(main))
    }

    fn require_owned_vm(lease: &str) -> Result<(), Box<dyn Error>> {
        let valid_lease = lease.len() == 36
            && lease.bytes().enumerate().all(|(index, byte)| match index {
                8 | 13 | 18 | 23 => byte == b'-',
                _ => byte.is_ascii_hexdigit(),
            });
        if !valid_lease || unsafe { libc::getuid() == 0 || libc::getuid() != libc::geteuid() } {
            return Err("The probe requires its owned non-root lease".into());
        }

        let selection = PathBuf::from(
            env::var_os("VM_JOB_RUNNER_SOURCE_FILES")
                .ok_or("Missing VM Job Runner source selection")?,
        )
        .canonicalize()?;
        let source = selection.parent().ok_or("Missing source directory")?;
        let workspace = source.parent().ok_or("Missing lease workspace")?;
        let expected_workspace = Path::new("/tmp")
            .canonicalize()?
            .join(format!("workspace-{lease}"));
        if selection.file_name() != Some(OsStr::new(".vm-job-runner-source-files.json"))
            || source.file_name() != Some(OsStr::new("source"))
            || workspace != expected_workspace
        {
            return Err("The probe requires a captured lease workspace".into());
        }
        let marker: Value = serde_json::from_slice(&fs::read(workspace.join("lease.json"))?)?;
        if marker != json!({"lease": lease}) {
            return Err("The workspace lease must match the requested lease".into());
        }

        let model = Command::new("/usr/sbin/sysctl")
            .args(["-n", "hw.model"])
            .output()?;
        if !model.status.success() || !model.stdout.starts_with(b"VirtualMac") {
            return Err("The probe requires a virtual Mac".into());
        }
        Ok(())
    }

    fn check_readiness(main: MainThreadMarker) -> Result<&'static str, Box<dyn Error>> {
        if is_running(main) {
            return Ok("ALREADY_RUNNING");
        }
        let workspace = NSWorkspace::sharedWorkspace();
        if workspace.frontmostApplication().is_none() {
            return Ok("NO_FOREGROUND");
        }

        // Exercise launch preparation on the process main thread with two admitted callers.
        let (send, receive) = mpsc::channel();
        let waiters = [0, 1].map(|index| {
            let send = send.clone();
            begin(main, move |running| {
                let _ = send.send((index, running));
            })
        });
        drop(send);
        if waiters.contains(&0) || waiters[0] == waiters[1] {
            return Err("Two distinct readiness callers must be admitted".into());
        }

        let deadline = Instant::now() + Duration::from_secs(8);
        let mut ready = [false; 2];
        loop {
            match receive.try_recv() {
                Ok((index, true)) if !ready[index] => ready[index] = true,
                Ok(_) => return Err("A readiness caller failed or completed twice".into()),
                Err(TryRecvError::Disconnected) => break,
                Err(TryRecvError::Empty) if Instant::now() < deadline => {
                    CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, 0.01, false);
                }
                Err(TryRecvError::Empty) => return Err("Timed out waiting for readiness".into()),
            }
        }
        if ready != [true; 2] || !is_running(main) {
            return Err("Two readiness callers must complete with System Events running".into());
        }
        let foreground = workspace
            .frontmostApplication()
            .ok_or("The graphical foreground application disappeared")?;
        if foreground
            .bundleIdentifier()
            .is_some_and(|bundle| bundle.to_string() == "com.apple.systemevents")
        {
            return Err("System Events unexpectedly became the foreground application".into());
        }
        Ok("COLD_START_CHECKED")
    }
}
