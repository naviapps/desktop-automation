use super::names;
use crate::macos::subprocess::{Control, Outcome, Request, Status};
use std::{
    fs, io,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant, SystemTime},
};

const LISTING_TIMEOUT: Duration = Duration::from_secs(5);

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let nonce = SystemTime::UNIX_EPOCH.elapsed().unwrap().as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "desktop-actions-shortcuts-{}-{nonce}-{id}",
            std::process::id()
        ));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        Self(directory)
    }

    fn executable(&self, body: &str) -> PathBuf {
        let executable = self.0.join("fixture");
        fs::write(&executable, format!("#!/bin/sh\nset -eu\n{body}\n")).unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
        executable
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn list(
    control: &Control,
    executable: &Path,
    maximum_output_bytes: usize,
    timeout: Duration,
) -> Outcome {
    control
        .run(Request::list_shortcuts(
            executable.to_str().unwrap(),
            maximum_output_bytes,
            timeout,
        ))
        .unwrap()
}

fn listed(names: &[&str]) -> Outcome {
    Outcome {
        termination_status: Some(0),
        shortcut_names: Some(names.iter().copied().map(str::to_owned).collect()),
        ..Status::Exited.into()
    }
}

#[test]
fn listing_passes_only_list_and_splits_all_foundation_newlines() {
    let fixture = Fixture::new();
    let executable = fixture.executable(
        r#"[ "$#" -eq 1 ] && [ "$1" = list ] || exit 2
printf 'Alpha\rBeta\r\nDelta\013Epsilon\014Gamma\302\205Kappa\342\200\250Zeta\342\200\251Alpha\n'"#,
    );
    assert_eq!(
        list(&Control::new().unwrap(), &executable, 256, LISTING_TIMEOUT,),
        listed(&[
            "Alpha", "Beta", "Delta", "Epsilon", "Gamma", "Kappa", "Zeta"
        ])
    );
}

#[test]
fn names_preserve_byte_spellings_and_order_localized_ties() {
    let composed = "Caf\u{00e9}";
    let decomposed = "Cafe\u{0301}";
    let output =
        format!("Name\n-Work\nbeta\nBeta\n名前\nbeta\n{composed}\n{decomposed}\n{composed}\n\n");
    let actual = names(output.as_bytes()).unwrap();
    let expected = [
        "Name", "-Work", "beta", "Beta", "名前", composed, decomposed,
    ];
    assert_eq!(actual.len(), expected.len());
    for name in expected {
        assert!(actual.iter().any(|actual| actual == name), "missing {name}");
    }
    for (first, second) in [("Beta", "beta"), (decomposed, composed)] {
        let first = actual.iter().position(|name| name == first).unwrap();
        let second = actual.iter().position(|name| name == second).unwrap();
        assert!(first < second);
    }
}

#[test]
fn listing_rejects_invalid_utf8_and_strips_only_the_leading_bom() {
    let fixture = Fixture::new();
    let executable = fixture.executable(r"printf '\377'");
    assert_eq!(
        list(&Control::new().unwrap(), &executable, 256, LISTING_TIMEOUT),
        Outcome::from(Status::InvalidOutput)
    );
    let executable = fixture.executable(r"printf '\357\273\277Alpha\357\273\277\n'");
    assert_eq!(
        list(&Control::new().unwrap(), &executable, 256, LISTING_TIMEOUT),
        listed(&["Alpha\u{feff}"])
    );
}

#[test]
fn listing_failure_omits_output_and_missing_executable_is_unavailable() {
    let fixture = Fixture::new();
    assert_eq!(
        list(
            &Control::new().unwrap(),
            &fixture.0.join("missing"),
            256,
            LISTING_TIMEOUT,
        ),
        Outcome::from(Status::Unavailable)
    );
    let executable =
        fixture.executable("printf 'private-name\\n'\nprintf 'private-diagnostic\\n' >&2\nexit 1");
    assert_eq!(
        list(&Control::new().unwrap(), &executable, 256, LISTING_TIMEOUT),
        Outcome {
            termination_status: Some(1),
            ..Status::Exited.into()
        }
    );
}

#[test]
fn listing_drains_large_stdout_and_discards_large_stderr() {
    let fixture = Fixture::new();
    let executable = fixture.executable(
        r#"/usr/bin/awk 'BEGIN { for (i=0; i<30000; i++) print "ignored"; }' >&2
exec /usr/bin/awk 'BEGIN { for (i=0; i<30000; i++) print "Alpha"; }'"#,
    );
    assert_eq!(
        list(
            &Control::new().unwrap(),
            &executable,
            180_000,
            LISTING_TIMEOUT
        ),
        listed(&["Alpha"])
    );
}

#[test]
fn listing_accepts_exact_output_limit_and_discards_output_on_overflow() {
    let fixture = Fixture::new();
    let executable = fixture.executable(r"printf 'abc\n'");
    assert_eq!(
        list(&Control::new().unwrap(), &executable, 4, LISTING_TIMEOUT),
        listed(&["abc"])
    );
    assert_eq!(
        list(&Control::new().unwrap(), &executable, 3, LISTING_TIMEOUT),
        Outcome::from(Status::OutputLimitExceeded)
    );
}

#[test]
fn cancellation_before_listing_does_not_launch_the_executable() {
    let fixture = Fixture::new();
    let executable = fixture.executable(r#": > "$0.ready""#);
    let control = Control::new().unwrap();
    control.cancel();
    assert_eq!(
        list(&control, &executable, 256, LISTING_TIMEOUT),
        Outcome::from(Status::Cancelled)
    );
    assert!(!fixture.0.join("fixture.ready").exists());
}

#[test]
fn cancelling_listing_reaps_the_owned_child_ignoring_terminate() {
    let fixture = Fixture::new();
    let executable = fixture.executable(
        r#"trap '' TERM
printf '%s\n' "$$" > "$0.ready"
exec /bin/sleep 10"#,
    );
    let control = Control::new().unwrap();
    thread::scope(|scope| {
        let listing = scope.spawn(|| list(&control, &executable, 256, LISTING_TIMEOUT));
        let ready = fixture.0.join("fixture.ready");
        let deadline = Instant::now() + Duration::from_secs(3);
        let pid: libc::pid_t = loop {
            if let Ok(marker) = fs::read_to_string(&ready)
                && let Some(line) = marker.strip_suffix('\n')
            {
                break line.parse().unwrap();
            }
            if Instant::now() >= deadline {
                control.cancel();
                panic!("owned listing never published its PID");
            }
            thread::sleep(Duration::from_millis(10));
        };
        assert!(pid > 0);
        let start = Instant::now();
        control.cancel();
        assert_eq!(listing.join().unwrap(), Outcome::from(Status::Cancelled));
        assert!(start.elapsed() < Duration::from_secs(3));
        // SAFETY: Signal 0 only checks existence of the PID written by the owned fixture.
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
        assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
    });
}
