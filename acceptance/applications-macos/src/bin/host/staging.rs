use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use std::{env, thread};

use objc2_foundation::NSUUID;

pub(super) const BUNDLE_IDENTIFIER_PREFIX: &str = "com.naviapps.desktop-applications.acceptance.";
const TARGET_NAME: &str = "DesktopApplications Target";
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

extern "C" fn interrupt(_: libc::c_int) {
    INTERRUPTED.store(true, Ordering::Relaxed);
}

struct Stage {
    root: PathBuf,
    id: String,
}

impl Stage {
    fn new() -> io::Result<Self> {
        let id = NSUUID::UUID()
            .UUIDString()
            .to_string()
            .replace('-', "")
            .to_ascii_lowercase();
        let root = env::temp_dir().join(format!("desktop-applications-macos-{id}"));
        fs::DirBuilder::new().mode(0o700).create(&root)?;
        Ok(Self { root, id })
    }

    fn prepare_app(&self, target: &Path) -> io::Result<PathBuf> {
        if !fs::metadata(target)
            .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
        {
            return Err(io::Error::other(format!(
                "Missing executable: {}",
                target.display()
            )));
        }
        let app = self.root.join(format!("{TARGET_NAME}.app"));
        let contents = app.join("Contents");
        let macos = contents.join("MacOS");
        fs::create_dir_all(&macos)?;
        fs::copy(target, macos.join("Target"))?;
        fs::write(
            contents.join("Info.plist"),
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key><string>{BUNDLE_IDENTIFIER_PREFIX}{}</string>
    <key>CFBundleExecutable</key><string>Target</string>
    <key>CFBundleDisplayName</key><string>Desktop Applications Acceptance Display Name</string>
    <key>CFBundleName</key><string>{TARGET_NAME}</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>LSMinimumSystemVersion</key><string>26.0</string>
</dict>
</plist>
"#,
                self.id
            ),
        )?;
        let signed = Command::new("/usr/bin/codesign")
            .args(["--force", "--sign", "-"])
            .arg(&app)
            .status()?;
        if !signed.success() {
            return Err(io::Error::other(format!("codesign failed: {signed}")));
        }
        Ok(app)
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.root) {
            eprintln!("Could not remove fixture {}: {error}", self.root.display());
        }
    }
}

fn wait_for_host(host: &mut Child, timeout: Duration) -> io::Result<()> {
    let deadline = Instant::now() + timeout;
    while !INTERRUPTED.load(Ordering::Relaxed) && Instant::now() < deadline {
        if let Some(status) = host.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                Err(io::Error::other(format!(
                    "Acceptance Host failed: {status}"
                )))
            };
        }
        thread::sleep(Duration::from_millis(50));
    }
    host.kill()?;
    host.wait()?;
    if INTERRUPTED.load(Ordering::Relaxed) {
        return Err(interrupted());
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "Acceptance Host timed out",
    ))
}

fn interrupted() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "Acceptance Host interrupted")
}

pub(super) fn run() -> io::Result<()> {
    // SAFETY: The handler only stores a flag. The exec'd Host has the default disposition.
    let previous =
        unsafe { libc::signal(libc::SIGINT, interrupt as *const () as libc::sighandler_t) };
    if previous == libc::SIG_ERR {
        return Err(io::Error::last_os_error());
    }
    let host = env::current_exe()?.canonicalize()?;
    let stage = Stage::new()?;
    let app = stage.prepare_app(&host.with_file_name("desktop-applications-macos-target"))?;
    if INTERRUPTED.load(Ordering::Relaxed) {
        return Err(interrupted());
    }
    let mut child = Command::new(host).arg(app).arg(&stage.root).spawn()?;
    wait_for_host(&mut child, Duration::from_secs(90))
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::ExitStatusExt;

    use super::*;

    #[test]
    fn deadline_kills_and_reaps_the_host() {
        let mut host = Command::new("/bin/sleep").arg("1").spawn().unwrap();
        let error = wait_for_host(&mut host, Duration::ZERO).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(
            host.try_wait().unwrap().unwrap().signal(),
            Some(libc::SIGKILL)
        );
    }
}
