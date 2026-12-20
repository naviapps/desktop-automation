use std::cell::Cell;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use block2::StackBlock;
use desktop_applications::{ApplicationEvent, ApplicationSnapshot, Lifecycle};
use desktop_applications_macos::{
    ApplicationControl, ApplicationControlError, ApplicationEventSubscription,
    ApplicationOpeningSource, ApplicationOpeningTarget, ApplicationResources, NSRunningApplication,
    NSURL, NSWorkspace, NSWorkspaceOpenConfiguration, ResolvedApplicationOpening,
    RunningApplicationInstance, control_running_application,
    native_running_applications_with_bundle_identifier, observe_application_events,
    request_application_opening, resolve_application_opening,
    running_application_for_process_identifier, running_applications_with_bundle_identifier,
};
use desktop_applications_macos_acceptance::TargetReceipt;
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::{Retained, Weak, autoreleasepool},
};
use objc2_app_kit::NSImage;
use objc2_foundation::{NSArray, NSBundle, NSDate, NSRunLoop, NSString, NSTimer};

use super::staging::BUNDLE_IDENTIFIER_PREFIX;

#[path = "opening_cancellation.rs"]
mod opening_cancellation;
#[path = "resource_lifecycle.rs"]
mod resource_lifecycle;
#[path = "running_changes.rs"]
mod running_changes;

pub type AcceptanceResult<T = ()> = Result<T, Box<dyn Error>>;
const WAIT_TIMEOUT: Duration = Duration::from_secs(15);
const POLL_INTERVAL: Duration = Duration::from_millis(50);

pub fn require(condition: bool, message: impl Into<String>) -> AcceptanceResult {
    if condition {
        Ok(())
    } else {
        Err(message.into().into())
    }
}

pub fn run_loop_for(duration: Duration) {
    // Keep the default mode runnable even while AppKit has no other active sources.
    let tick = StackBlock::new(|_| {});
    // SAFETY: The timer runs a sendable block with no captures.
    let timer = unsafe {
        NSTimer::scheduledTimerWithTimeInterval_repeats_block(duration.as_secs_f64(), false, &tick)
    };
    let limit = NSDate::dateWithTimeIntervalSinceNow(duration.as_secs_f64());
    NSRunLoop::currentRunLoop().runUntilDate(&limit);
    timer.invalidate();
}

pub fn wait(
    timeout: Duration,
    message: &str,
    mut condition: impl FnMut() -> bool,
) -> AcceptanceResult {
    wait_for(timeout, message, || condition().then_some(()))
}

fn wait_for<T>(
    timeout: Duration,
    message: &str,
    mut sample: impl FnMut() -> Option<T>,
) -> AcceptanceResult<T> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(value) = sample() {
            return Ok(value);
        }
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or(message)?;
        run_loop_for(remaining.min(POLL_INTERVAL));
    }
}

pub struct Fixture {
    pub mtm: MainThreadMarker,
    pub workspace: Retained<NSWorkspace>,
    pub bundle_identifier: String,
    target: PathBuf,
    url: Retained<NSURL>,
    work: PathBuf,
}

impl Fixture {
    fn new(mtm: MainThreadMarker, target: &Path, work: &Path) -> AcceptanceResult<Self> {
        let target = fs::canonicalize(target)?;
        let work = fs::canonicalize(work)?;
        let url = NSURL::from_directory_path(&target).ok_or("Invalid fixture URL")?;
        let bundle_identifier = NSBundle::bundleWithURL(&url)
            .and_then(|bundle| bundle.bundleIdentifier())
            .ok_or("Missing fixture bundle identifier")?
            .to_string();
        require(
            bundle_identifier.starts_with(BUNDLE_IDENTIFIER_PREFIX)
                && target.parent() == Some(&work),
            "Expected a uniquely owned fixture app inside its work root",
        )?;
        Ok(Self {
            mtm,
            workspace: NSWorkspace::sharedWorkspace(),
            bundle_identifier,
            target,
            url,
            work,
        })
    }

    fn matches_url(&self, url: &NSURL) -> bool {
        url.to_file_path()
            .and_then(|path| fs::canonicalize(path).ok())
            .is_some_and(|path| path == self.target)
    }

    fn owns(&self, application: &NSRunningApplication) -> bool {
        application
            .bundleIdentifier()
            .is_some_and(|identifier| identifier.to_string() == self.bundle_identifier)
            && application
                .bundleURL()
                .is_some_and(|url| self.matches_url(&url))
    }

    pub fn owned_application(&self, pid: i32) -> Option<Retained<NSRunningApplication>> {
        running_application_for_process_identifier(pid)
            .filter(|application| !application.isTerminated() && self.owns(application))
    }

    fn owned_applications(&self) -> Vec<Retained<NSRunningApplication>> {
        native_running_applications_with_bundle_identifier(&self.bundle_identifier)
            .into_iter()
            .filter(|application| self.owns(application))
            .collect()
    }

    fn stop_owned_applications(&self) -> AcceptanceResult {
        let applications = self.owned_applications();
        for application in &applications {
            require(
                application.isTerminated()
                    || application.forceTerminate()
                    || application.isTerminated(),
                "Fixture cleanup could not terminate its target",
            )?;
        }
        wait(
            WAIT_TIMEOUT,
            "Fixture cleanup left a target process running",
            || {
                applications
                    .iter()
                    .all(|application| application.isTerminated())
                    && self.owned_applications().is_empty()
            },
        )
    }

    fn resolve(
        &self,
        workspace: &NSWorkspace,
        target: ApplicationOpeningTarget<'_>,
        source: ApplicationOpeningSource,
    ) -> AcceptanceResult<ResolvedApplicationOpening> {
        let opening = resolve_application_opening(self.mtm, workspace, target, || false)
            .map_err(|error| format!("Fixture opening failed to resolve: {error:?}"))?;
        require(
            self.matches_url(opening.url()) && opening.source() == source,
            "Opening did not resolve the owned bundle through the expected lookup",
        )?;
        Ok(opening)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for application in self.owned_applications() {
            if !application.isTerminated() {
                application.forceTerminate();
            }
        }
    }
}

struct Registration {
    identifier: Retained<NSString>,
    url: Retained<NSURL>,
    icon_lookup: Cell<Option<(String, Weak<NSImage>)>>,
}

define_class!(
    // SAFETY: The class uses the NSWorkspace initializer and matches its lookup selectors.
    #[unsafe(super(NSWorkspace))]
    #[name = "NAVDesktopApplicationsAcceptanceRegistration"]
    #[thread_kind = objc2::MainThreadOnly]
    #[ivars = Registration]
    struct OwnedApplicationRegistration;

    impl OwnedApplicationRegistration {
        #[unsafe(method_id(URLForApplicationWithBundleIdentifier:))]
        fn preferred(&self, identifier: &NSString) -> Option<Retained<NSURL>> {
            (identifier == &*self.ivars().identifier).then(|| self.ivars().url.clone())
        }

        #[unsafe(method_id(URLsForApplicationsWithBundleIdentifier:))]
        fn all(&self, _identifier: &NSString) -> Retained<NSArray<NSURL>> {
            NSArray::new()
        }

        #[unsafe(method_id(iconForFile:))]
        fn icon(&self, path: &NSString) -> Retained<NSImage> {
            let icon = NSWorkspace::sharedWorkspace().iconForFile(path);
            self.ivars()
                .icon_lookup
                .set(Some((path.to_string(), Weak::from_retained(&icon))));
            icon
        }
    }
);

impl OwnedApplicationRegistration {
    fn new(fixture: &Fixture) -> Retained<Self> {
        let this = Self::alloc(fixture.mtm).set_ivars(Registration {
            identifier: NSString::from_str(&fixture.bundle_identifier),
            url: fixture.url.clone(),
            icon_lookup: Cell::new(None),
        });
        // SAFETY: This calls the supported superclass initializer once on the allocation.
        unsafe { msg_send![super(this), init] }
    }
}

fn configure(
    configuration: &NSWorkspaceOpenConfiguration,
    receipt: &Path,
    mode: &str,
    command: Option<&Path>,
) -> AcceptanceResult {
    let path_arg = |path: &Path| {
        path.to_str()
            .map(NSString::from_str)
            .ok_or("Fixture path is not UTF-8")
    };
    let mut arguments = vec![
        path_arg(receipt)?,
        NSString::from_str(mode),
        NSString::from_str(&std::process::id().to_string()),
    ];
    if let Some(command) = command {
        arguments.push(path_arg(command)?);
    }
    configuration.setArguments(&NSArray::from_retained_slice(&arguments));
    configuration.setCreatesNewApplicationInstance(true);
    configuration.setPromptsUserIfNeeded(false);
    configuration.setAddsToRecentItems(false);
    Ok(())
}

fn start_target(
    fixture: &Fixture,
    receipt: &Path,
    policy_command: Option<&Path>,
) -> AcceptanceResult<(ApplicationSnapshot, Retained<NSRunningApplication>)> {
    let configuration = NSWorkspaceOpenConfiguration::configuration();
    let refuses_close = policy_command.is_none();
    let mode = if refuses_close { "refuse" } else { "accept" };
    configure(&configuration, receipt, mode, policy_command)?;
    let opening = if refuses_close {
        let registration = OwnedApplicationRegistration::new(fixture);
        fixture.resolve(
            &registration,
            ApplicationOpeningTarget::Registered {
                identifier: &format!(" {}\n", fixture.bundle_identifier),
                configuration: &configuration,
            },
            ApplicationOpeningSource::Registered,
        )?
    } else {
        fixture.resolve(
            &fixture.workspace,
            ApplicationOpeningTarget::Bundle {
                url: &fixture.url,
                expected_identifier: Some(&fixture.bundle_identifier),
                configuration: &configuration,
            },
            ApplicationOpeningSource::Bundle,
        )?
    };
    let (sent, received) = mpsc::channel();
    request_application_opening(
        fixture.mtm,
        &fixture.workspace,
        opening.url(),
        opening.configuration(),
        move |accepted| {
            let _ = sent.send(accepted);
        },
    );
    let accepted = wait_for(
        WAIT_TIMEOUT,
        "Native launch callback did not arrive",
        || received.try_recv().ok(),
    )?;
    require(accepted, "Native launch was rejected")?;
    wait_for(
        WAIT_TIMEOUT,
        "Expected the fixture-owned running application",
        || {
            let record = TargetReceipt::read(receipt)?;
            let application = fixture.owned_application(record.process_id)?;
            let pid = u32::try_from(record.process_id).ok()?;
            let snapshot = running_applications_with_bundle_identifier(&fixture.bundle_identifier)
                .into_iter()
                .find(|snapshot| snapshot.identity.process_id == pid)?;
            (record.refuses_close == refuses_close).then_some((snapshot, application))
        },
    )
}

type Events = Arc<Mutex<Vec<ApplicationEvent>>>;

fn observe(
    fixture: &Fixture,
    lifecycles: &[Lifecycle],
) -> AcceptanceResult<(Events, ApplicationEventSubscription)> {
    let events = Events::default();
    let output = events.clone();
    let bundle_identifier = fixture.bundle_identifier.clone();
    let observation =
        observe_application_events(fixture.mtm, &fixture.workspace, lifecycles, move |event| {
            if event
                .application
                .identifier
                .as_ref()
                .is_some_and(|identifier| identifier.value == bundle_identifier)
            {
                output.lock().unwrap().push(event);
            }
        })
        .ok_or("The lifecycle observer did not subscribe")?;
    Ok((events, observation))
}

fn accept_installed_resources(fixture: &Fixture) -> AcceptanceResult {
    require(
        fixture
            .owned_applications()
            .iter()
            .all(|app| app.isTerminated()),
        "The installed name probe requires the owned application to be stopped",
    )?;
    let name_query = format!(" {}\n", fixture.bundle_identifier);
    let (name, icon, lookup) = autoreleasepool(|_| -> AcceptanceResult<_> {
        let registration = OwnedApplicationRegistration::new(fixture);
        let resources = ApplicationResources::new(fixture.mtm, &registration);
        let name = resources.display_name(&name_query);
        let icon = resources
            .icon(&fixture.bundle_identifier)
            .ok_or("No installed icon for the owned bundle")?;
        Ok((name, icon, registration.ivars().icon_lookup.take()))
    })?;
    require(
        name.as_deref() == Some("Desktop Applications Acceptance Display Name"),
        format!("Unexpected installed display name: {name:?}"),
    )?;
    let (path, native_icon) = lookup.ok_or("AppKit did not read the installed icon")?;
    require(
        fixture
            .url
            .path()
            .is_some_and(|url| url.to_string() == path),
        "AppKit did not read the owned bundle's icon",
    )?;
    require(
        native_icon
            .load()
            .is_some_and(|native| std::ptr::eq(&*native, &*icon)),
        "The retained image differs from the icon returned by AppKit",
    )?;
    require(
        icon.TIFFRepresentation()
            .is_some_and(|data| !data.is_empty()),
        "Could not render the retained icon",
    )?;
    println!("Native macOS installed display name and retained icon passed.");
    Ok(())
}

fn accept_lifecycle(fixture: &Fixture) -> AcceptanceResult {
    let (events, _observation) = observe(
        fixture,
        &[
            Lifecycle::Launched,
            Lifecycle::Terminated,
            Lifecycle::Activated,
            Lifecycle::Deactivated,
        ],
    )?;
    let (filtered, filtered_observation) = observe(fixture, &[Lifecycle::Terminated])?;
    let mut filtered_observation = Some(filtered_observation);
    let mut cancelled_event_count = 0;
    let command = fixture.work.join("activation-policy");

    for mode in ["accept", "refuse"] {
        let receipt = fixture.work.join(format!("{mode}.json"));
        let accepts_close = mode == "accept";
        let (snapshot, owned) = start_target(fixture, &receipt, accepts_close.then_some(&command))?;
        require(
            snapshot.identity.start_time != 0,
            "Native creation metadata unavailable",
        )?;
        let pid = owned.processIdentifier();
        let instance = thread::spawn(move || RunningApplicationInstance::capture(pid))
            .join()
            .map_err(|_| "Instance capture panicked")?
            .ok_or("Could not record the owned application off the main thread")?;
        require(
            instance.bundle_identifier() == Some(&fixture.bundle_identifier),
            "Captured another bundle",
        )?;
        let (instance, current) = thread::spawn(move || {
            let current = instance.is_current();
            (instance, current)
        })
        .join()
        .map_err(|_| "Instance revalidation panicked")?;
        require(current, "Owned application changed")?;

        let mut stale = snapshot.clone();
        stale.identity.start_time = stale.identity.start_time.wrapping_add(1).max(1);
        let control =
            |request| control_running_application(fixture.mtm, (&snapshot).into(), request);
        require(
            control_running_application(
                fixture.mtm,
                (&stale).into(),
                ApplicationControl::Terminate,
            ) == Err(ApplicationControlError::ProcessIdentityMismatch),
            "Stale target accepted",
        )?;
        require(
            !owned.isTerminated(),
            "Stale operation changed the owned process",
        )?;
        wait(
            WAIT_TIMEOUT,
            "Fixture did not finish launching visibly before hiding",
            || owned.isFinishedLaunching() && !owned.isHidden(),
        )?;
        match control(ApplicationControl::Hide) {
            Ok(()) => wait(
                WAIT_TIMEOUT,
                "Owned application did not become hidden",
                || owned.isHidden(),
            )?,
            Err(ApplicationControlError::RequestRejected) => {
                require(
                    !owned.isTerminated(),
                    "Owned application exited before the AppKit comparison",
                )?;
                require(
                    !owned.hide(),
                    "AppKit accepted the hide request the SDK rejected",
                )?;
                require(
                    !owned.isHidden(),
                    "Rejected hide request changed the owned application",
                )?;
                println!("AppKit also refused to hide the owned application.");
            }
            Err(error) => return Err(format!("Owned hide request failed: {error:?}").into()),
        }
        let _ = control(ApplicationControl::Activate(0));
        if accepts_close {
            running_changes::accept_running_application_changes(
                fixture, &owned, &command, &receipt,
            )?;
        }

        let requested = control(ApplicationControl::Terminate);
        if accepts_close {
            require(
                requested.is_ok(),
                format!("Graceful termination request failed: {requested:?}"),
            )?;
        } else {
            wait(
                WAIT_TIMEOUT,
                "Target did not refuse the graceful termination request",
                || TargetReceipt::read(&receipt).is_some_and(|record| record.close_requests > 0),
            )?;
            require(
                !owned.isTerminated(),
                "Graceful termination bypassed application refusal",
            )?;
            let forced = control(ApplicationControl::ForceTerminate);
            require(
                forced.is_ok(),
                format!("Owned force termination failed: {forced:?}"),
            )?;
        }
        wait(WAIT_TIMEOUT, "Owned application did not terminate", || {
            owned.isTerminated()
        })?;
        let current = thread::spawn(move || instance.is_current())
            .join()
            .map_err(|_| "Terminated instance revalidation panicked")?;
        require(!current, "Terminated application passed revalidation")?;

        let process_id = snapshot.identity.process_id;
        wait(
            WAIT_TIMEOUT,
            "Owned launch and termination events did not arrive",
            || {
                let events = events.lock().unwrap();
                [Lifecycle::Launched, Lifecycle::Terminated]
                    .into_iter()
                    .all(|lifecycle| {
                        events.iter().any(|event| {
                            event.application.identity.process_id == process_id
                                && event.lifecycle == lifecycle
                        })
                    })
            },
        )?;
        if accepts_close {
            let filtered_lifecycles = || {
                filtered
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|event| event.application.identity.process_id == process_id)
                    .map(|event| event.lifecycle)
                    .collect::<Vec<_>>()
            };
            wait(
                WAIT_TIMEOUT,
                "Filtered observer did not receive the owned termination",
                || filtered_lifecycles().contains(&Lifecycle::Terminated),
            )?;
            require(
                filtered_lifecycles() == [Lifecycle::Terminated],
                "Filtered observer delivered another lifecycle",
            )?;
            drop(filtered_observation.take());
            cancelled_event_count = filtered.lock().unwrap().len();
        } else {
            require(
                filtered.lock().unwrap().len() == cancelled_event_count,
                "Cancelled lifecycle observer delivered events for the next target",
            )?;
        }
    }
    println!(
        "Native macOS launch, lifecycle events, process identity, hide and owned termination passed."
    );
    Ok(())
}

pub fn run(target: &Path, work: &Path) -> AcceptanceResult {
    let mtm = MainThreadMarker::new().ok_or("Host requires the AppKit main thread")?;
    let fixture = Fixture::new(mtm, target, work)?;
    let case =
        std::env::var("DESKTOP_APPLICATIONS_ACCEPTANCE_CASE").unwrap_or_else(|_| "all".into());
    require(
        matches!(case.as_str(), "all" | "opening-cancellation"),
        format!("Unknown native acceptance case: {case}"),
    )?;
    opening_cancellation::accept_opening_cancellation(&fixture)?;
    if case == "all" {
        accept_lifecycle(&fixture)?;
        accept_installed_resources(&fixture)?;
        resource_lifecycle::run(&fixture)?;
    }
    Ok(())
}
