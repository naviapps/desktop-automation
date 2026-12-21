# Desktop Applications

Use Desktop Applications to identify applications, list running applications,
observe lifecycle changes and request native application operations.

Use [Window Management](../window-management/README.md) for individual window operations
and [Desktop Actions](../actions/README.md) for actions such as opening URLs,
sending shortcuts and running macOS Shortcuts.

## Installation

Use the same full published commit in every Desktop Automation Git dependency.
Replace `<FULL_PUBLISHED_COMMIT_SHA>` and keep the adapters your application uses.
See the workspace
[installation requirements](../../README.md#installation) for the Rust version
and linker.

```toml
[package]
name = "applications-example"
version = "0.1.0"
edition = "2024"

[dependencies]
desktop-applications = { git = "https://github.com/naviapps/desktop-automation.git", rev = "<FULL_PUBLISHED_COMMIT_SHA>" }

[target.'cfg(target_os = "macos")'.dependencies]
desktop-applications-macos = { git = "https://github.com/naviapps/desktop-automation.git", rev = "<FULL_PUBLISHED_COMMIT_SHA>" }

[target.'cfg(windows)'.dependencies]
desktop-applications-windows = { git = "https://github.com/naviapps/desktop-automation.git", rev = "<FULL_PUBLISHED_COMMIT_SHA>" }
```

From outside any Cargo workspace, run `cargo new --edition 2024 applications-example`.
Enter the new directory and replace its `Cargo.toml` with the manifest above.
On the indicated platform, save an example with `fn main()` as `src/main.rs`
and run `cargo run`. To check the macOS opening helper on its own, save it as
`src/lib.rs` and run `cargo check --lib`.
The macOS adapter exports `MainThreadMarker` for its main-thread APIs.
The shared and native error types implement `std::error::Error` for standard
Rust error propagation.

## Shared application identity and observation

An `ApplicationSnapshot` records a `ProcessIdentity`, an optional application
identifier and display name, and whether the process has terminated. A bundle
identifier can identify multiple running copies of an app. Use both the PID and
the nonzero `start_time` token to identify one process instance. Treat these
tokens and the application identifiers as local OS values. The normalizer trims
surrounding Unicode whitespace from bundle identifiers, preserves the spelling
of executable paths and AppUserModel IDs, and rejects empty values and control
characters. Comparisons are case-sensitive.

This example uses recorded snapshots to demonstrate PID reuse and the resulting
lifecycle events. In a host, obtain the snapshots from the platform adapter.

```rust
use desktop_applications::{
    ApplicationIdentifier, ApplicationObservation, ApplicationSnapshot, ApplicationState,
    IdentifierKind, Lifecycle, ProcessIdentity, ValidationError, validate_target,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let identifier = ApplicationIdentifier {
        kind: IdentifierKind::Bundle,
        value: " com.example.Editor ".into(),
    }
    .into_normalized()?;
    let recorded = ApplicationSnapshot {
        identity: ProcessIdentity {
            process_id: 42,
            start_time: 100,
        },
        identifier: Some(identifier),
        display_name: Some("Editor".into()),
        terminated: false,
    };
    let current = ApplicationSnapshot {
        identity: ProcessIdentity {
            start_time: 200,
            ..recorded.identity
        },
        ..recorded.clone()
    };
    assert_eq!(
        validate_target(&recorded, &current),
        Err(ValidationError::TargetChanged)
    );

    let mut observation = ApplicationObservation::new(
        ApplicationState {
            applications: vec![recorded],
            frontmost: None,
        },
        None,
    );
    let events = observation
        .advance(ApplicationState {
            applications: vec![current],
            frontmost: None,
        })?;
    assert_eq!(events[0].lifecycle, Lifecycle::Terminated);
    assert_eq!(events[1].lifecycle, Lifecycle::Launched);
    Ok(())
}
```

- Use `validate_target` or the borrowed `ApplicationTarget::validate_against`
  to compare snapshots, then use the adapter for the native effect and its
  native identity checks. A recorded identifier, when present, must also match.
- Use `ApplicationObservation` for successive samples or
  `ApplicationState::reconcile` to compare two complete samples. Include one
  live snapshot per PID and include the foreground identity in the same sample
  when available. The observer emits events after its baseline and keeps its
  last accepted baseline when a new sample is rejected.
- Use `ApplicationEventSelector::new` to select lifecycle kinds and optionally
  one normalized application identifier across instances. Compare
  `event.application.identity` when you need events for one process instance.

### Caching adapter-backed resources

Use `ApplicationResourceCache<T>` if you load your own application resources.
Use the identifier and installation location to distinguish copies, the revision
to distinguish changes, and the variant to distinguish representations such as
a localized label. On macOS, `ApplicationResources` handles display names and
icons for you.

```rust
use desktop_applications::{ApplicationResourceCache, ApplicationResourceIdentity, IdentifierKind};

fn main() {
    let resource = ApplicationResourceIdentity {
        identifier: (IdentifierKind::Bundle, "com.example.Editor"),
        location: "/Applications/Editor.app",
        revision: "1",
        variant: "display-name:en",
    };
    let mut cache = ApplicationResourceCache::default();
    let resolved = cache.resolve(resource).expect("valid resource identity");
    let generation = resolved.generation;
    if cache.get(generation).is_none() {
        cache
            .admit(generation, String::from("Editor"))
            .expect("current generation");
    }
    assert_eq!(cache.get(generation).map(String::as_str), Some("Editor"));
    cache
        .invalidate(Some(resource.identifier))
        .expect("valid identifier");
    assert!(cache.get(generation).is_none());
}
```

A ready hit reuses its generation. Resolving a pending load again, changing its
revision, eviction or invalidation can retire a generation. Keep the generation
from `resolve` with the load and handle a rejected `admit`, which returns the
value to you. Release retired or rejected values after leaving any cache lock
or borrow. Use `invalidate(None)` to clear the cache.

## macOS

The adapter supports macOS 26 or newer. This example lists regular running
applications and reads the name and icon availability of a registered bundle.
Pass a bundle identifier as an argument to look up a different application.

```rust
use desktop_applications_macos::{
    ApplicationResources, MainThreadMarker, NSApplicationActivationPolicy, NSWorkspace,
    frontmost_application, running_applications,
};

fn main() {
    let main = MainThreadMarker::new().expect("run on the main thread");
    let workspace = NSWorkspace::sharedWorkspace();
    for app in running_applications(&workspace, Some(NSApplicationActivationPolicy::Regular)) {
        println!("{}: {:?}", app.identity.process_id, app.display_name);
    }
    if let Some(app) = frontmost_application(&workspace) {
        println!("Frontmost: {:?}", app.identifier);
    }

    let bundle_id = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "com.apple.TextEdit".into());
    let resources = ApplicationResources::new(main, &workspace);
    println!("Display name: {:?}", resources.display_name(&bundle_id));
    println!("Has icon: {}", resources.icon(&bundle_id).is_some());
}
```

| Use case                    | API and behavior                                                                                                                                                                                                                                                                                                                                            |
| --------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| List running apps           | `running_applications` returns live snapshots in workspace order. Pass `None` to include all activation policies.                                                                                                                                                                                                                                           |
| Build an application picker | `regular_application_labels` supplies the bundle identifier and display name in workspace order. Pass the rows to `ordered_unique_regular_application_labels` for one entry per bundle in localized picker order.                                                                                                                                           |
| Look up a process           | `current_application`, `running_application(pid)` and `running_applications_with_bundle_identifier` return snapshots. AppKit can omit a command-line process from PID lookup.                                                                                                                                                                               |
| Read one field              | `frontmost_application_bundle_identifier` gives the frontmost app's bundle ID. `running_display_name_with_bundle_identifier` takes a maximum UTF-8 byte length and returns the first usable running name that fits.                                                                                                                                         |
| Find an installation        | `installed_application_url` returns the preferred registration. `installed_application_urls` lists registrations in workspace order. `installed_application_url_by_name` checks supplied directories. Use `bundle_metadata::selected_bundle_at_url` to read a user-selected bundle and `bundle_metadata::installed_name_at_url` to read installed metadata. |
| Recheck a native instance   | Use `RunningApplicationInstance::capture` or `capture_frontmost` and recheck with `is_current` or `is_current_frontmost`.                                                                                                                                                                                                                                   |
| Work with AppKit objects    | `current_running_application`, `running_application_for_process_identifier`, `native_running_applications`, `native_running_applications_with_bundle_identifier` and `frontmost_running_application` return retained AppKit objects. Use `snapshot` to read an owned record or `start_time` to read its launch token.                                       |
| Control a running app       | On the main thread call `control_running_application(main, (&snapshot).into(), request)` with a captured snapshot and an `ApplicationControl` of `Activate(options)`, `Hide`, `Terminate` or `ForceTerminate`. Use `activate_current_application` for your own app. Activation takes raw AppKit option bits. Success means AppKit accepted the request.     |

Keep one `ApplicationResources` per owner on the main thread. `display_name`
first looks for a usable running name, then reads the registered installation.
`icon` returns an independently retained AppKit image. Launch and termination
invalidate matching resources when the bundle identifier is known. Locale
changes and events without an identifier invalidate the whole cache. To
invalidate explicitly, use `invalidate(Some(bundle_id))` or `invalidate(None)`.

### Observe changes

Use `observe_application_events(main, workspace, lifecycles, callback)` in an
AppKit host for launch, termination, activation and deactivation notifications.
Keep the returned `ApplicationEventSubscription` alive while the event loop is
running. The callback receives an owned `ApplicationEvent` on the main
operation queue. Read an initial snapshot separately after subscribing.
Dropping the subscription removes the observation and lets an in-flight
callback finish.

For a live picker, use
`RunningApplicationChanges::observe(workspace, signal, main)` before reading
the first list. The invalidation callback can run on any thread, so use it to
schedule a refresh. Call `regular_application_labels()` on the observer on the
main thread for the initial list and after signals. That method reconciles the
workspace membership and activation-policy observations before reading labels.
Keep and drop the observer on the main thread.

The picker helper accepts rows from the workspace or the observer. It groups
canonically equivalent bundle identifiers case-sensitively, favors nonblank
display names and keeps the original identifier and name on the selected row.

Use `observe_resource_changes` if you maintain a separate cache and need
workspace or locale invalidation notifications.

### Open an application

Resolve the application on the main thread before submitting its URL and
configuration to AppKit. Choose the target according to the information you
already have.

| `ApplicationOpeningTarget`                           | When to use it                                                                                                        |
| ---------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------- |
| `Bundle { url, expected_identifier, configuration }` | You have a file URL for a specific application bundle and optionally know the expected bundle identifier.             |
| `Registered { identifier, configuration }`           | You have a bundle identifier. The resolver checks the preferred installation and can try other registrations.         |
| `Launch { target, search_directories }`              | You have a path, name or identifier. Supply `DEFAULT_APPLICATION_SEARCH_DIRECTORIES` or your own ordered directories. |

For `Launch`, strings beginning with `~` or containing `/` take the path
route. Other strings containing a dot try registration first. Names without
dots try installed bundle names first. An unresolved registration can fall
through to name lookup. The default launch configuration requests activation
and disables substitution by a running copy for explicit paths.

Add this function to a host that already runs an AppKit event loop. Pass the
bundle identifier to open, a cancellation check for resolution and a request
handle for this opening.

```rust
use desktop_applications_macos::{
    ApplicationOpeningError, ApplicationOpeningRequest, ApplicationOpeningTarget, MainThreadMarker,
    NSWorkspace, NSWorkspaceOpenConfiguration, request_application_opening,
    resolve_application_opening,
};
use std::sync::Arc;

pub fn open_registered(
    main: MainThreadMarker,
    workspace: &NSWorkspace,
    bundle_id: &str,
    is_cancelled: impl Fn() -> bool,
    request: Arc<ApplicationOpeningRequest>,
    finished: impl FnOnce(Result<bool, ApplicationOpeningError>) + Send + 'static,
) -> Result<(), ApplicationOpeningError> {
    let configuration = NSWorkspaceOpenConfiguration::configuration();
    configuration.setActivates(true);
    let opening = resolve_application_opening(
        main,
        workspace,
        ApplicationOpeningTarget::Registered {
            identifier: bundle_id,
            configuration: &configuration,
        },
        is_cancelled,
    )?;
    if request.begin(finished) {
        request_application_opening(
            main,
            workspace,
            opening.url(),
            opening.configuration(),
            move |accepted| request.complete(accepted),
        );
    }
    Ok(())
}
```

Create one `ApplicationOpeningRequest::new()` per request. Resolution errors
return synchronously. The first cancellation or AppKit completion recorded by
the request wins. Calling `cancel` on a retained handle ends the wait, while a
committed AppKit request can still open the application. AppKit can call its
completion on a concurrent queue. Schedule UI work on the main thread.
`Ok(true)` in the completion means AppKit returned an application without an
error.

## Windows

Run this example in an interactive Windows desktop session. Open or close an
application with a visible window during the ten-second sampling period.

```rust
use desktop_applications::{ApplicationEventSelector, ApplicationObservation, Lifecycle};
use desktop_applications_windows::ObservationSampler;
use std::{thread, time::Duration};

fn main() {
    let mut sampler = ObservationSampler::default();
    let baseline = sampler.sample().expect("sample running applications");
    for app in &baseline.applications {
        println!("{}: {:?}", app.identity.process_id, app.display_name);
    }

    let selector =
        ApplicationEventSelector::new(&[Lifecycle::Launched, Lifecycle::Terminated], None)
            .expect("select lifecycle events");
    let mut observation = ApplicationObservation::new(baseline, Some(selector));
    for _ in 0..40 {
        thread::sleep(Duration::from_millis(250));
        let sample = sampler.sample().expect("sample running applications");
        for event in observation.advance(sample).expect("compare samples") {
            println!(
                "{:?}: {}",
                event.lifecycle, event.application.identity.process_id
            );
        }
    }
}
```

`ObservationSampler` samples live, readable processes with visible unowned
top-level windows. It includes a foreground identity when capture succeeds and
that process appears in the same sample. An app entering or leaving the sample
produces `Launched` or `Terminated`, including when an existing process shows
its first window or loses its last one. Polling can miss changes between
samples. Choose the interval and event selection to match your host.

To match a saved application rule against a running executable, normalize both
paths with `normalize_executable_path`. It resolves existing aliases on Windows
and keeps a normalized absolute path for an executable that does not exist yet.
Store the normalized UTF-16 code units for repeated comparisons with
`same_executable_path_key`, which uses Windows ordinal case-insensitive comparison
without accessing the filesystem. On other platforms the helpers normalize
lexically and compare code units exactly.

| Use case               | API and behavior                                                                                                                                                                                                                                                                                                                |
| ---------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Get a fresh snapshot   | `running_applications()` follows the sampler's visibility rules. `foreground_application()` queries the live foreground process. `application(pid)` can look up a known background process. The adapter reports executable paths as identifiers and uses the file stem for display names.                                       |
| Launch an executable   | `launch(executable, arguments)` starts an existing absolute `.exe` directly and returns its PID. `launch_process(executable, arguments)` returns an owned `std::process::Child` for waiting or checking exit. Both pass arguments to the executable and can return before the UI is ready.                                      |
| Activate a running app | `activate(&snapshot)` requests foreground activation for the first eligible window. Windows foreground policy can cause `Error::RequestRejected`.                                                                                                                                                                               |
| Close or terminate     | `terminate(&snapshot, false)` queues close requests to eligible windows. The app may keep running, refuse or prompt to save. `terminate(&snapshot, true)` requests process termination with Windows terminate access. Both modes reject the caller's own process. To confirm exit for an owned child, use `wait` or `try_wait`. |

Pass the captured snapshot to activation and termination. The adapter
revalidates process creation and any recorded identifier using a retained
process handle and checks window ownership before each window request. A
graceful close can reach some windows before a later window request fails.

## License

See the workspace [license and third-party notices](../../README.md#license).
