# Desktop Applications

Find, observe, open and control applications on macOS and Windows.

- **The right process.** An application is identified by its process ID and start time. If the system
  reuses the ID, a command fails instead of reaching another application.
- **Changes as events.** Get launches, quits and focus changes from system notifications on macOS and
  from samples on Windows.
- **Names and icons.** On macOS, read localized names and icons through a cache that follows
  updates.

## Usage

```sh
cargo add desktop-applications --features native
```

Without the `native` feature, the crate has only the data types and the comparison of samples. They
work on any platform.

An `ApplicationSnapshot` records one running application. Comparing two samples gives the changes
between them:

```rust
use desktop_applications::{
    ApplicationIdentifier, ApplicationObservation, ApplicationSnapshot, ApplicationState,
    IdentifierKind, Lifecycle, ProcessIdentity, ValidationError,
};

let editor = ApplicationSnapshot {
    identity: ProcessIdentity { process_id: 42, start_time: 100 },
    identifier: Some(ApplicationIdentifier {
        kind: IdentifierKind::Bundle,
        value: "com.example.editor".into(),
    }),
    display_name: Some("Editor".into()),
    terminated: false,
};

let mut observation = ApplicationObservation::new(ApplicationState::default(), None);
let events = observation.advance(ApplicationState {
    applications: vec![editor],
    frontmost: None,
})?;

assert_eq!(events[0].lifecycle, Lifecycle::Launched);
# Ok::<(), ValidationError>(())
```

## macOS

Needs macOS 15 or later.

```rust,ignore
use desktop_applications::macos::{
    ApplicationResources, MainThreadMarker, NSApplicationActivationPolicy, NSWorkspace,
    running_applications,
};

let main = MainThreadMarker::new().expect("call this on the main thread");
let workspace = NSWorkspace::sharedWorkspace();
for application in running_applications(&workspace, Some(NSApplicationActivationPolicy::Regular)) {
    println!("{:?}", application.display_name);
}

let resources = ApplicationResources::new(main, &workspace);
println!("{:?}", resources.display_name("com.apple.TextEdit"));
```

| To                                    | Use                                                                      |
| ------------------------------------- | ------------------------------------------------------------------------ |
| List or look up running applications  | `running_applications`, `running_application`, `frontmost_application`   |
| Fill an application picker            | `application_labels`, then `picker_labels` to sort and remove duplicates |
| Keep a picker up to date              | `RunningChanges`                                                         |
| Observe launches, quits and focus     | `observe_application_events`                                             |
| Find an installed application         | `installed_application_url`, `installed_application_url_with_name`       |
| Read a name or icon                   | `ApplicationResources`                                                   |
| Open an application                   | `resolve_opening`, then `request_opening`                                |
| Activate, hide or quit an application | `control_application`                                                    |

An `OpeningTarget` is a bundle, a registered bundle identifier, or text from the user: a name, a path
or an identifier. `OpeningRequest` reports one result: AppKit finished or you cancelled, whichever
comes first. AppKit can still open an application after you cancel.

AppKit updates the lists of running applications only while the main run loop runs.

A request succeeds when AppKit accepts it. The application can take time to react or refuse to quit.

## Windows

Needs Windows 11 or later.

```rust,ignore
use desktop_applications::ApplicationObservation;
use desktop_applications::windows::{Error, ObservationSampler};
use std::{thread, time::Duration};

fn watch() -> Result<(), Error> {
    let mut sampler = ObservationSampler::default();
    let mut observation = ApplicationObservation::new(sampler.sample()?, None);
    loop {
        thread::sleep(Duration::from_millis(250));
        for event in observation.advance(sampler.sample()?).expect("a complete sample") {
            println!("{:?}: {:?}", event.lifecycle, event.application.display_name);
        }
    }
}
```

| To                              | Use                                                             |
| ------------------------------- | --------------------------------------------------------------- |
| List applications               | `running_applications`, `application`, `foreground_application` |
| Observe changes                 | `ObservationSampler` with `ApplicationObservation`              |
| Start an executable             | `launch`, or `launch_process` to wait for it                    |
| Activate or quit an application | `activate`, `terminate`                                         |

`normalize_executable_path` and `same_executable_path_key` in the crate root compare executable paths.
They also work on other systems, without looking at the files.

`running_applications` lists only applications that show a window. `ObservationSampler` adds an
application when it first shows a window and keeps it until its process ends. Store applications share
the process `ApplicationFrameHost`.

`terminate` asks each window to close, unless you force it. Windows
can refuse to activate an application while the user works in another one.

## License

[MIT](https://github.com/naviapps/desktop-automation/blob/main/LICENSE)
