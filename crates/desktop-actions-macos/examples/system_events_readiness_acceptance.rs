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
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;
    use std::process::Command;
    use std::sync::mpsc::{self, TryRecvError};
    use std::time::{Duration, Instant};
    use std::{env, fs};

    pub fn run() -> Result<&'static str, Box<dyn Error>> {
        let arguments: Vec<_> = env::args_os().skip(1).collect();
        let (lease, marker, selection) = match arguments.as_slice() {
            [] => return Ok("NOT_SELECTED"),
            [
                lease_flag,
                lease,
                marker_flag,
                marker,
                selection_flag,
                selection,
            ] if lease_flag == "--owned-lease"
                && marker_flag == "--lease-marker"
                && selection_flag == "--source-selection" =>
            {
                (lease, marker, selection)
            }
            _ => {
                return Err(
                    "Provide --owned-lease UUID --lease-marker PATH --source-selection PATH".into(),
                );
            }
        };
        require_owned_vm(
            lease.to_str().ok_or("Invalid lease identifier")?,
            Path::new(marker),
            Path::new(selection),
        )?;
        let main = MainThreadMarker::new().ok_or("The probe requires the main thread")?;
        autoreleasepool(|_| check_readiness(main))
    }

    fn require_owned_vm(
        lease: &str,
        marker: &Path,
        selection: &Path,
    ) -> Result<(), Box<dyn Error>> {
        let valid_lease = lease.len() == 36
            && lease.bytes().enumerate().all(|(index, byte)| match index {
                8 | 13 | 18 | 23 => byte == b'-',
                _ => byte.is_ascii_hexdigit(),
            });
        let uid = unsafe { libc::getuid() };
        if !valid_lease || uid == 0 || uid != unsafe { libc::geteuid() } {
            return Err("The probe requires its owned non-root lease".into());
        }
        if !marker.is_absolute() || !selection.is_absolute() {
            return Err("The probe requires absolute lease and source file paths".into());
        }

        let marker_metadata = fs::symlink_metadata(marker)?;
        let selection_metadata = fs::symlink_metadata(selection)?;
        if !marker_metadata.is_file()
            || marker_metadata.uid() != uid
            || marker_metadata.mode() & 0o077 != 0
            || !selection_metadata.is_file()
            || selection_metadata.uid() != uid
        {
            return Err("The probe requires owned lease and source files".into());
        }

        let marker = marker.canonicalize()?;
        let selection = selection.canonicalize()?;
        let workspace = marker.parent().ok_or("Missing lease workspace")?;
        let source = selection.parent().ok_or("Missing source directory")?;
        let workspace_metadata = workspace.metadata()?;
        if source.parent() != Some(workspace)
            || source.metadata()?.uid() != uid
            || workspace_metadata.uid() != uid
            || workspace_metadata.mode() & 0o077 != 0
        {
            return Err("The probe requires a captured, private lease workspace".into());
        }
        let marker: Value = serde_json::from_slice(&fs::read(marker)?)?;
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
