use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use desktop_applications_macos::{
    ApplicationOpeningError, ApplicationOpeningRequest, ApplicationOpeningSource,
    ApplicationOpeningTarget, NSWorkspaceOpenConfiguration, ResolvedApplicationOpening,
    request_application_opening,
};
use desktop_applications_macos_acceptance::TargetReceipt;

use super::{AcceptanceResult, Fixture, WAIT_TIMEOUT, configure, require, wait, wait_for};

#[derive(Default)]
struct Callbacks {
    arrivals: Vec<bool>,
    forwarded: usize,
}

type Completion = (Result<bool, ApplicationOpeningError>, usize);

struct DispatchedOpening {
    callbacks: Arc<Mutex<Callbacks>>,
    results: mpsc::Receiver<Completion>,
}

impl DispatchedOpening {
    fn dispatch(
        fixture: &Fixture,
        opening: &ResolvedApplicationOpening,
        cancel_before_native_dispatch: bool,
    ) -> AcceptanceResult<Self> {
        let callbacks = Arc::new(Mutex::new(Callbacks::default()));
        let (sent, results) = mpsc::channel();
        let request = Arc::new(ApplicationOpeningRequest::new());
        let state = callbacks.clone();
        require(
            request.begin(move |result| {
                let arrivals = state.lock().unwrap().arrivals.len();
                let _ = sent.send((result, arrivals));
            }),
            "Opening did not begin",
        )?;
        if cancel_before_native_dispatch {
            // The request already owns its result callback. Cancellation wins
            // here, and the committed AppKit request still goes out once.
            request.cancel();
        }
        let state = callbacks.clone();
        request_application_opening(
            fixture.mtm,
            &fixture.workspace,
            opening.url(),
            opening.configuration(),
            move |accepted| {
                state.lock().unwrap().arrivals.push(accepted);
                request.complete(accepted);
                state.lock().unwrap().forwarded += 1;
            },
        );
        Ok(Self { callbacks, results })
    }

    fn result(&self, timeout: Duration, message: &str) -> AcceptanceResult<Completion> {
        wait_for(timeout, message, || self.results.try_recv().ok())
    }

    fn forwarded(&self) -> bool {
        self.callbacks.lock().unwrap().forwarded > 0
    }

    fn check_single_callback(&self) -> AcceptanceResult {
        let callbacks = self.callbacks.lock().unwrap();
        require(
            callbacks.forwarded == 1 && callbacks.arrivals == [true],
            "Expected one successful forwarded AppKit callback",
        )?;
        require(
            self.results.try_recv() == Err(mpsc::TryRecvError::Disconnected),
            "The AppKit callback produced another opening result",
        )
    }
}

fn prepare(configuration: &NSWorkspaceOpenConfiguration, receipt: &Path) -> AcceptanceResult {
    configure(configuration, receipt, "accept", None)?;
    configuration.setActivates(false);
    Ok(())
}

pub fn accept_opening_cancellation(fixture: &Fixture) -> AcceptanceResult {
    let root = fixture.work.join("opening-cancellation");
    fs::create_dir(&root)?;
    let first_receipt = root.join("cancelled.json");
    let next_receipt = root.join("next.json");
    let mut dispatched = Vec::with_capacity(2);
    let acceptance = (|| {
        let configuration = NSWorkspaceOpenConfiguration::configuration();
        prepare(&configuration, &first_receipt)?;
        let first = fixture.resolve(
            &fixture.workspace,
            ApplicationOpeningTarget::Bundle {
                url: &fixture.url,
                expected_identifier: Some(&fixture.bundle_identifier),
                configuration: &configuration,
            },
            ApplicationOpeningSource::Bundle,
        )?;
        dispatched.push(DispatchedOpening::dispatch(fixture, &first, true)?);
        require(
            dispatched[0].result(
                Duration::from_secs(2),
                "Cancelled launch wait did not finish",
            )? == (Err(ApplicationOpeningError::Cancelled), 0),
            "Opening did not cancel before its real callback",
        )?;

        let name = fixture
            .target
            .file_stem()
            .and_then(|name| name.to_str())
            .ok_or("Invalid fixture name")?;
        let directory = fixture.work.to_str().ok_or("Invalid fixture directory")?;
        let next = fixture.resolve(
            &fixture.workspace,
            ApplicationOpeningTarget::Launch {
                target: name,
                search_directories: &[directory],
            },
            ApplicationOpeningSource::Named,
        )?;
        require(
            next.configuration().activates()
                && next.configuration().allowsRunningApplicationSubstitution(),
            "Named opening did not supply its default activation and substitution policy",
        )?;
        prepare(next.configuration(), &next_receipt)?;
        dispatched.push(DispatchedOpening::dispatch(fixture, &next, false)?);
        require(
            dispatched[1].result(WAIT_TIMEOUT, "The independent launch did not complete")?
                == (Ok(true), 1),
            "Independent next launch did not complete from its own accepted AppKit callback",
        )?;
        wait(
            WAIT_TIMEOUT,
            "Native callbacks and owned targets did not complete",
            || {
                dispatched.iter().all(DispatchedOpening::forwarded)
                    && first_receipt.is_file()
                    && next_receipt.is_file()
            },
        )?;
        for opening in &dispatched {
            opening.check_single_callback()?;
        }
        let mut process_identifiers = HashSet::new();
        for receipt in [&first_receipt, &next_receipt] {
            let record =
                TargetReceipt::read(receipt).ok_or("Could not read the fixture receipt")?;
            require(
                fixture.owned_application(record.process_id).is_some(),
                "Fixture receipt did not identify its owned running target",
            )?;
            require(
                process_identifiers.insert(record.process_id),
                "Fixture launches reused a target process",
            )?;
        }
        Ok::<_, Box<dyn std::error::Error>>(())
    })();

    let callbacks = wait(
        WAIT_TIMEOUT,
        "Fixture cleanup did not receive all dispatched AppKit callbacks",
        || dispatched.iter().all(DispatchedOpening::forwarded),
    );
    let stopped = fixture.stop_owned_applications();
    let removed = fs::remove_dir_all(&root);
    let errors: Vec<_> = [acceptance, callbacks, stopped, removed.map_err(Into::into)]
        .into_iter()
        .filter_map(Result::err)
        .map(|error| error.to_string())
        .collect();
    require(errors.is_empty(), errors.join("\n"))?;
    println!(
        "Native macOS cancellation before a real late AppKit callback and independent next launch passed."
    );
    Ok(())
}
