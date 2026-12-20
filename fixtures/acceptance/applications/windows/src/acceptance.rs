use desktop_applications::{
    ApplicationEventSelector, ApplicationObservation, ApplicationSnapshot, IdentifierKind,
    Lifecycle,
};
use desktop_applications_windows as native;
use serde_json::Value;
use std::fmt::Debug;
use std::path::{Path, PathBuf};
use std::process::{self, Child};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::{env, fs, io, thread};

const TIMEOUT: Duration = Duration::from_secs(15);
const POLL_INTERVAL: Duration = Duration::from_millis(50);

fn require(condition: bool, message: &str) -> io::Result<()> {
    if condition {
        Ok(())
    } else {
        Err(io::Error::other(message))
    }
}

fn checked<T>(operation: &str, result: Result<T, impl Debug>) -> io::Result<T> {
    result.map_err(|error| io::Error::other(format!("{operation}: {error:?}")))
}

fn wait_for<T>(stage: &str, mut sample: impl FnMut() -> io::Result<Option<T>>) -> io::Result<T> {
    let start = Instant::now();
    loop {
        if let Some(value) = sample()? {
            return Ok(value);
        }
        if start.elapsed() >= TIMEOUT {
            return Err(io::Error::new(io::ErrorKind::TimedOut, stage));
        }
        thread::sleep(POLL_INTERVAL);
    }
}

struct OwnedChild(Child);

impl Drop for OwnedChild {
    fn drop(&mut self) {
        // Retain the launch handle so cleanup never follows a reused PID.
        if !matches!(self.0.try_wait(), Ok(Some(_)))
            && let Err(error) = self.0.kill().and_then(|()| self.0.wait())
        {
            eprintln!("Owned target cleanup failed: {error}");
        }
    }
}

struct OwnedDirectory(PathBuf);

impl OwnedDirectory {
    fn create() -> io::Result<Self> {
        let nonce = checked(
            "read current time",
            SystemTime::now().duration_since(UNIX_EPOCH),
        )?;
        let path = env::temp_dir().join(format!(
            "desktop-applications-{}-{}",
            process::id(),
            nonce.as_nanos()
        ));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for OwnedDirectory {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            eprintln!("Owned receipt cleanup failed: {error}");
        }
    }
}

fn path_text(path: &Path) -> io::Result<&str> {
    path.to_str()
        .ok_or_else(|| io::Error::other("Owned fixture path must be Unicode"))
}

fn receipt(path: &Path, pid: u32) -> Option<Value> {
    // A read can race the UI thread rewriting the receipt. Retry partial reads.
    let value: Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    (value["processId"].as_u64() == Some(pid.into())).then_some(value)
}

fn observe(
    sampler: &mut native::ObservationSampler,
    lifecycles: &[Lifecycle],
    target: Option<&ApplicationSnapshot>,
) -> io::Result<ApplicationObservation> {
    let selector = checked(
        "configure observation",
        ApplicationEventSelector::new(lifecycles, target.and_then(|app| app.identifier.as_ref())),
    )?;
    Ok(ApplicationObservation::new(
        checked("capture observation baseline", sampler.sample())?,
        Some(selector),
    ))
}

fn verify_lifecycle(
    target: &Path,
    path: &Path,
    mode: &str,
    owned: &mut Child,
    sampler: &mut native::ObservationSampler,
    mut lifecycle: ApplicationObservation,
) -> io::Result<()> {
    let pid = owned.id();
    let captured = wait_for("wait for the owned visible application", || {
        require(
            owned.try_wait()?.is_none(),
            "Owned target exited before readiness",
        )?;
        let Some(ready) = receipt(path, pid).filter(|value| value["ready"] == true) else {
            return Ok(None);
        };
        let state = checked("capture running applications", sampler.sample())?;
        let Some(running) = state
            .applications
            .iter()
            .map(|app| app.identity)
            .find(|identity| identity.process_id == pid)
        else {
            return Ok(None);
        };
        let captured = checked("query owned application", native::application(pid))?;
        let events = checked("observe launch", lifecycle.advance(state))?;
        require(
            running == captured.identity
                && events.iter().any(|event| {
                    event.lifecycle == Lifecycle::Launched
                        && event.application.identity == captured.identity
                }),
            "Observation did not report the visible owned launch",
        )?;
        println!("Owned target ready: {ready}");
        Ok(Some(captured))
    })?;
    let Some(identifier) = captured.identifier.as_ref() else {
        return Err(io::Error::other("Owned executable identifier is missing"));
    };
    require(
        captured.identity.start_time != 0
            && !captured.terminated
            && identifier.kind == IdentifierKind::Executable
            && fs::canonicalize(&identifier.value)? == target,
        "Owned target identity differs from the staged executable",
    )?;

    let mut stale = captured.clone();
    stale.identity.start_time ^= 1;
    require(
        native::terminate(&stale, false) == Err(native::Error::TargetChanged),
        "Graceful close failed to reject a stale process creation token",
    )?;
    require(
        owned.try_wait()?.is_none(),
        "Stale close affected the owned target",
    )?;
    match native::activate(&captured) {
        Err(native::Error::RequestRejected) => {
            println!("Windows foreground policy rejected activation.");
        }
        result => checked("activate the owned target", result)?,
    }

    let mut filtered = observe(sampler, &[Lifecycle::Terminated], Some(&captured))?;
    checked(
        "request graceful close",
        native::terminate(&captured, false),
    )?;
    let refuses_close = mode == "refuse";
    if refuses_close {
        wait_for("wait for both owned windows to refuse close", || {
            require(
                owned.try_wait()?.is_none(),
                "Graceful close bypassed refusal",
            )?;
            let acknowledged = receipt(path, pid)
                .and_then(|value| value["closeRequests"].as_u64())
                .is_some_and(|requests| requests >= 2);
            Ok(acknowledged.then_some(()))
        })?;
        checked(
            "force close the owned target",
            native::terminate(&captured, true),
        )?;
    }
    let exit = wait_for("wait for the owned target to exit", || owned.try_wait())?;
    require(
        exit.success() != refuses_close,
        "The owned target exit status disagrees with its close mode",
    )?;

    let state = checked("capture the desktop after exit", sampler.sample())?;
    for (observer, sample) in [(&mut lifecycle, state.clone()), (&mut filtered, state)] {
        let events = checked("observe termination", observer.advance(sample))?;
        require(
            events.iter().any(|event| {
                event.lifecycle == Lifecycle::Terminated
                    && event.application.identity == captured.identity
                    && event.application.terminated
            }),
            "Observation did not report the owned termination",
        )?;
    }
    Ok(())
}

pub fn run() -> io::Result<()> {
    let mut args = env::args_os().skip(1);
    let (Some(target), None) = (args.next(), args.next()) else {
        return Err(io::Error::other(
            "Select one owned Windows test executable.",
        ));
    };
    let target = fs::canonicalize(target)?;
    let work = OwnedDirectory::create()?;
    for mode in ["accept", "refuse"] {
        let path = work.0.join(format!("{mode}.json"));
        let mut sampler = native::ObservationSampler::default();
        let lifecycle = observe(
            &mut sampler,
            &[Lifecycle::Launched, Lifecycle::Terminated],
            None,
        )?;
        let mut owned = OwnedChild(checked(
            "launch the owned target",
            native::launch_process(
                path_text(&target)?,
                &[path_text(&path)?.into(), mode.into()],
            ),
        )?);
        let result = verify_lifecycle(&target, &path, mode, &mut owned.0, &mut sampler, lifecycle);
        if result.is_err() {
            let pid = owned.0.id();
            eprintln!(
                "Owned target diagnostics: mode={mode}, pid={pid}, exit={:?}, receipt={:?}, snapshot={:?}",
                owned.0.try_wait(),
                receipt(&path, pid),
                native::application(pid),
            );
        }
        result?;
    }
    println!(
        "Owned separate-process launch, enumeration, stale identity, multi-window refusal and termination passed."
    );
    Ok(())
}
