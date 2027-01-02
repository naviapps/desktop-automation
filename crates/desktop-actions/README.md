# Desktop Actions

Validate, save and run desktop actions on macOS and Windows, such as pressing a shortcut, opening a
URL, launching an application or placing a window.

- **One catalog.** 39 actions, each with a stable identifier, the input it takes, examples and
  whether it is destructive. Build a picker from it, or pass it to an automation tool.
- **Checked before it runs.** A plan shows the steps, permissions and problems of an action without
  touching the desktop. Its steps are alternatives, tried in order until one succeeds.
- **Your rules.** The crate never asks for a permission or decides on its own to act. Your
  application approves each step and gets a report of every attempt.

## Usage

```sh
cargo add desktop-actions --features native
```

Without the `native` feature, the crate has only the catalog, requests and plans. They work on any
platform.

```rust
use desktop_actions::{ActionInput, ActionKind, ActionRequest, CodecError, Plan, Platform};

let action = ActionRequest::new(
    ActionKind::OpenURL,
    Some(ActionInput::String("https://example.com/".into())),
)?;

let plan = Plan::for_action(&action, Platform::Macos);
assert!(plan.metadata.is_executable);
assert!(plan.metadata.permissions.primary.is_empty());

let saved = action.encode_envelope();
assert_eq!(ActionRequest::decode_envelope(&saved)?, action);
# Ok::<(), CodecError>(())
```

| To                                  | Use                                                                |
| ----------------------------------- | ------------------------------------------------------------------ |
| List actions                        | `catalog`, `ActionKind::supported_platforms`                       |
| Check text while the user types     | `evaluate_text_input`                                              |
| Read a key combination              | `parse_shortcut`                                                   |
| Preview steps and permissions       | `Plan`                                                             |
| Save and load                       | `ActionRequest::encode_envelope`, `ActionRequest::decode_envelope` |
| Run actions in order                | `ActionSequence`                                                   |
| Limit time and parallel work        | `ExecutionPool`                                                    |
| Run the steps with your own adapter | `ActionExecution`                                                  |

## Windows

Needs Windows 11 or later.

`execute` runs an action on the current thread and returns a report. Use a worker thread, because
Windows can wait for other applications:

```rust,ignore
use desktop_actions::windows::ForegroundTarget;
use desktop_actions::{ActionExecutionReport, ActionRequest};
use std::sync::atomic::AtomicBool;

fn run(action: &ActionRequest, cancelled: &AtomicBool) -> Option<ActionExecutionReport> {
    let target = ForegroundTarget::capture()?;
    target.execute(action, cancelled)
}
```

`ForegroundTarget` stops the action if another window has come to the front in the meantime. Capture
it as soon as the user triggers the action. The result is `None` if you cancel.

## macOS

Needs macOS 15 or later.

Some actions need the main thread, a worker or a permission, so your application drives an
`ActionRun` step by step:

```rust,ignore
use desktop_actions::macos::{ActionRun, AdvanceOutcome, Dispatch, subprocess::Control};
use desktop_actions::{ActionRequest, ExecutionError};

/// Call this on the main thread, after the user has granted the permissions of the plan.
fn run(action: &ActionRequest) -> Result<(), ExecutionError> {
    let run = ActionRun::for_action(action);
    let mut next = run.advance(0, AdvanceOutcome::Begin)?;
    while let Some(step) = next {
        let started = match step.dispatch {
            Dispatch::Native | Dispatch::MainThread | Dispatch::Editing => {
                run.perform_step(step.id, &|| true)
            }
            // Use a worker thread in an application with a user interface.
            Dispatch::Subprocess => {
                run.perform_subprocess(step.id, Control::new().ok().as_ref())
            }
            // Call `launch_application` and advance when it completes.
            Dispatch::ApplicationLaunch => todo!(),
        };
        let outcome = match started {
            Ok(()) => AdvanceOutcome::Commit,
            Err(_) => AdvanceOutcome::DispatchFailed,
        };
        next = run.advance(step.id, outcome)?;
    }
    println!("{:?}", run.outcome()?.final_result);
    Ok(())
}
```

`StepInfo::prerequisites` lists what a step needs. If the user denies a permission, advance with
`AdvanceOutcome::Denied` and the run tries a fallback, if there is one. To cancel an action, drop its
run. `system_events::begin` starts System Events for the steps that need it.

The macOS module also has `GlobalHotKey` for a system-wide shortcut, `key_display_text` for the label
of a key in the current layout, and `subprocess::Request::shortcuts` for the names of the user's
shortcuts.

## What success means

An action succeeds when the system or application accepts the request. The effect can follow later,
and an application can ask to save before it closes a window. `Capabilities` in the catalog says
which actions can change or interrupt the user's work and which are safe to repeat.

## Saved requests

An envelope has a version and an action:

```json
{
  "version": 1,
  "action": { "kind": "action.workspace.open-url", "input": "https://example.com/" }
}
```

Unknown actions, unknown fields and inputs of the wrong form are errors. `ActionRequest` also
implements the Serde traits, to be part of a larger saved value.

## License

[MIT](https://github.com/naviapps/desktop-automation/blob/main/LICENSE)
