# Desktop Actions

Discover desktop actions, validate and save requests, and execute them on macOS
or Windows. The shared crate builds deterministic plans for either platform.
The native adapter runs those plans after the host checks approval and
permissions.

## Installation

Create a [standalone Cargo project](../../README.md#installation) and choose a
published revision. Add the shared crate under `[dependencies]` in `Cargo.toml`
for portable planning and storage.

```toml
desktop-actions = { git = "https://github.com/naviapps/desktop-automation.git", rev = "<FULL_PUBLISHED_COMMIT_SHA>" }
```

Run the [planning example](#discover-and-plan-actions) with this dependency.
For native execution, add the adapter for your target platform at the same
revision.

```toml
[target.'cfg(target_os = "macos")'.dependencies]
desktop-actions-macos = { git = "https://github.com/naviapps/desktop-automation.git", rev = "<FULL_PUBLISHED_COMMIT_SHA>" }

[target.'cfg(windows)'.dependencies]
desktop-actions-windows = { git = "https://github.com/naviapps/desktop-automation.git", rev = "<FULL_PUBLISHED_COMMIT_SHA>" }
```

## Discover and plan actions

[`catalog()`](../../crates/desktop-actions/src/catalog.rs) lists every action
with its stable identifier, category, input form, example input and capabilities.
Read the [catalog data](../../crates/desktop-actions/src/catalog.json) for the
full list of editing, keyboard, workspace, application, window and system
actions. Call `ActionKind::from_identifier` to look up a saved identifier and
`ActionKind::supported_platforms` to see which platforms can plan
the catalog example.

Create an `ActionRequest` with `ActionRequest::new`. Pass `None` for an
input-free action, `ActionInput::String` for text, or the matching window
placement or move input. Import the window input and request types from
`desktop_actions`. Use [Window Management](../window-management/README.md) for direct
window queries and geometry and [Desktop Applications](../applications/README.md)
for direct application discovery and lifecycle.

Run this as `src/main.rs` with `cargo run` to list the catalog and inspect a
concrete URL request on both platforms.

```rust
use desktop_actions::{ActionInput, ActionKind, ActionRequest, Plan, Platform, catalog};

fn main() {
    for entry in catalog() {
        println!(
            "{} {:?} {:?}",
            entry.identifier,
            entry.input_form,
            entry.name.supported_platforms(),
        );
    }

    let action = ActionRequest::new(
        ActionKind::OpenURL,
        Some(ActionInput::String("https://example.com/".into())),
    )
    .expect("URL input shape");

    for platform in [Platform::Macos, Platform::Windows] {
        let plan = Plan::for_action(&action, platform);
        assert!(plan.metadata.is_executable);
        println!("{platform:?}: {:?}, {:?}", plan.steps, plan.metadata);
    }
}
```

Use `Plan::for_kind` to preview the example's permissions and
`Plan::for_action` to inspect the actual input, executable status, ordered steps,
fallback roles and permission hints. Treat the plan as preflight. The adapter,
permissions, installed targets and current desktop state determine the outcome.
Use `Capabilities` to decide whether to ask for confirmation or allow retries.

## Validate draft input

Use [`evaluate_text_input`](../../crates/desktop-actions/src/text_input.rs) for
text fields. It borrows the draft text and any known Shortcut names. The result
provides normalized and confirmed values, a typed issue and `can_confirm`.
Keep the host's draft until the user confirms. For a valid folder field, the
evaluator can call your directory resolver once with the normalized path.
An empty Shortcut list or a resolver that returns `None` leaves that observation
unavailable to the evaluator.

```rust
use desktop_actions::{ActionKind, Platform, evaluate_text_input};

let shortcuts = [String::from("Morning routine")];
let evaluation = evaluate_text_input(
    ActionKind::RunShortcut,
    "  MORNING ROUTINE  ",
    Platform::Macos,
    shortcuts.iter().map(String::as_str),
    |_| None,
).expect("a text action");
assert!(evaluation.can_confirm);
assert_eq!(evaluation.confirmed_value, "Morning routine");
```

For explicit keyboard shortcuts, [`parse_shortcut`](../../crates/desktop-actions/src/keyboard.rs)
parses physical US-ANSI positions into USB HID usages. Meta means Command on
macOS and the Windows key on Windows. Control stays Control. The parser accepts
F1–F24 and Return aliases `return`, `enter`, `↩` and `↩︎`. Platform mapping
determines availability. Windows supports F1–F24 and rejects Fn combinations.
macOS uses ANSI codes for explicit shortcuts and the active input layout for
dedicated editing actions. Windows uses Ctrl+A for Select All and Ctrl+F for
Find. [`SystemKey`](../../crates/desktop-actions/src/system_key.rs) maps media
and other consumer controls to each platform's available codes.

## Save and load action requests

Use [`ActionRequest::encode_envelope` and `decode_envelope`](../../crates/desktop-actions/src/action.rs)
for stored requests. The version 1 envelope contains the version and a bare
action with its catalog identifier. For example, a saved URL request uses this envelope.

```json
{
  "version": 1,
  "action": { "kind": "action.workspace.open-url", "input": "https://example.com/" }
}
```

Use `encode` and `decode` for bare requests. Omit `input` for input-free
actions. The other actions use the input shape of their catalog entry.
Standalone inputs use the tagged `shape` and `value` form accepted by
`ActionInput::decode`. See the [saved action examples](../../crates/desktop-actions/tests/fixtures/saved-actions-v1.json)
for strings and window request shapes.

Give the decoder the original UTF-8 bytes so it can reject malformed UTF-8,
duplicate fields, unknown fields or identifiers, incompatible versions, and
missing, null or mismatched inputs. Object-shaped values must use JSON objects.
Text inputs trim surrounding Unicode
whitespace and reject empty results. Preserve the host's unconfirmed draft
separately. Planning validates executable URLs and rejects NUL in folder,
application or Shortcut inputs. URL execution uses a canonical representation
across platforms. HTTP URLs require explicit authority and reject embedded
control characters and backslash repair. Native adapters handle filesystem
checks and supported path expansion. Window coordinates round-trip with their
finite values intact.

### Migrate previously saved identifiers

Migrate these identifiers before passing the saved bytes to the current codec.
They have the same input-free shape and v1 envelope.

| Previous identifier                            | Current identifier                                 |
| ---------------------------------------------- | -------------------------------------------------- |
| `action.system.mission-control`                | `action.system.show-window-overview`               |
| `action.system.mission-control-next-space`     | `action.system.switch-to-next-virtual-desktop`     |
| `action.system.mission-control-previous-space` | `action.system.switch-to-previous-virtual-desktop` |

Migrate a saved Windows `action.frontmost-application.quit` to
`action.window.close` to preserve its prior one-window effect. Keep the
macOS identifier for application-wide quit. Preserve the request for host
resolution when its saved platform is unknown.

## macOS execution

The native [`ActionRun`](../../crates/desktop-actions-macos/src/run.rs) owns
attempt state and fallback selection. Construct it with `for_action` for a
validated request, `from_draft` for bare bytes that should yield a typed report
on invalid input, or `from_steps` for caller-supplied native instructions. A custom
plan containing instructions for a different platform yields an unsupported-action
result before any step executes.

This program runs on the main thread and opens a URL in the default browser.
`cargo run -- --open` approves the effect. Running it without the flag
executes the draft-validation path and prints the typed invalid-input result.

```rust
use desktop_actions::Platform;
use desktop_actions_macos::{ActionRun, AdvanceOutcome, Dispatch};
use std::ffi::OsStr;

fn main() {
    let approved = std::env::args_os().nth(1).as_deref() == Some(OsStr::new("--open"));
    let draft: &[u8] = if approved {
        br#"{"kind":"action.workspace.open-url","input":"https://example.com/"}"#
    } else {
        br#"{"kind":"action.workspace.open-url","input":"invalid URL"}"#
    };
    let run = ActionRun::from_draft(draft, Platform::Macos);

    let mut next = run.advance(0, AdvanceOutcome::Begin).expect("start the run");
    while let Some(step) = next {
        assert_eq!(step.prerequisites, [None; 3]);
        match step.dispatch {
            Dispatch::Host => {}
            Dispatch::MainThread => {
                run.perform_step(step.id, Some(&|| approved))
                    .expect("dispatch URL opening");
            }
            dispatch => panic!("unexpected route for this URL action: {dispatch:?}"),
        }
        next = run.advance(step.id, AdvanceOutcome::Commit).expect("commit the step");
    }
    println!("{:?}", run.outcome().expect("completed run").final_result);
}
```

For other actions, process each `StepInfo::prerequisites` in order after host
approval. Use the [System Permissions SDK](https://github.com/naviapps/system-permissions/blob/main/README.md#rust)
for platform permission queries and let the host own prompts. Recheck approval
after asynchronous waits and immediately before effects. Select the handler
from `StepInfo::dispatch`.

| Dispatch            | Host integration                                                                                                                                                                                                                                                                                     |
| ------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `Host`              | Advance with `Commit` so the SDK classifies the instruction.                                                                                                                                                                                                                                         |
| `Native`            | Use `perform_step` for physical keyboard and system key effects. Provide a synchronous approval check.                                                                                                                                                                                               |
| `Editing`           | Use `perform_step` on the main thread with a synchronous approval check. The active layout must have a usable mapping.                                                                                                                                                                               |
| `MainThread`        | Use `perform_step` for window, workspace and frontmost application effects. Workspace and application effects require a synchronous approval check. Use `perform_step_with_window_placement` to validate a host-selected window or choose an explicit display fallback and return an `ActionResult`. |
| `ApplicationLaunch` | Call `begin_application_launch` on the main thread with an `is_cancelled` check. Completion may run inline or on another thread after staging the result.                                                                                                                                            |
| `Subprocess`        | Use `perform_subprocess` on a blocking worker with a fresh `subprocess::Control` for AppleScript and screen capture. Keep the control alive until the call reaps the child.                                                                                                                          |

For `StartSystemEvents`, call `system_events_readiness::begin` on the main
thread. It shares a nonactivating launch and bounded readiness polling.
`is_running` reads the process state and `cancel(waiter_id)` cancels a pending
waiter from any thread. Completion can run on the calling thread during
cancellation. For a Shortcuts picker, use a fresh `subprocess::Control` to run
`subprocess::Request::shortcuts("/usr/bin/shortcuts", output_limit, timeout)`
on a blocking worker. A successful listing returns sorted names in
`Outcome::shortcut_names`.

Advance with the step ID and `Commit` after dispatch stages a result. Choose
`Denied(permission)`, `SystemEventsUnavailable` or `DispatchFailed` for the
corresponding host-side failure. A dispatch error leaves an outstanding step
available when dispatch did not consume it. When the caller cancels, stop
advancing and cancel pending readiness or subprocess work. An OS request
already accepted may still complete.

When `advance` returns `Ok(None)`, read `outcome` for the final result and
Automation denial metadata or `report` for the ordered attempt history.
Both return `ExecutionError::NotFinished` until completion. AppleScript
failures preserve the native error number with sanitized diagnostics.
Use `ErrorCode::as_str` to read the stable diagnostic identifier from an action
error, such as `permission-denied`.

macOS application launch accepts a name, bundle identifier or explicit
`.app` path. An explicit path targets that installation and can reuse its
running process. Explicit `DisplayTarget::Main` targets the primary display.
Window close, minimize and full-screen use Accessibility and target one
window. Close may prompt or be refused, and a second close or minimize can
affect a different window after focus changes. A second full-screen toggle
can reverse the first transition.

See the native source references for
[foreground and keyboard dispatch](../../crates/desktop-actions-macos/src/native.rs),
[application launch](../../crates/desktop-actions-macos/src/launch.rs),
[readiness](../../crates/desktop-actions-macos/src/system_events_readiness.rs)
and [subprocess work](../../crates/desktop-actions-macos/src/subprocess.rs).

## macOS global hotkeys

A host such as a menu bar app can use
[`GlobalHotKey`](../../crates/desktop-actions-macos/src/global_hot_key.rs) from
`desktop-actions-macos` to register a physical key and receive a callback when
the key is released. Register and keep the handle on the main thread while the
application runs its AppKit event loop. Dropping the handle unregisters the
hotkey. The callback also runs on the main thread.

For example, call this from your app's main thread after initializing AppKit
and store the returned handle in the app's state. This binds Control-Command-F18.

```rust
use desktop_actions_macos::{GlobalHotKey, GlobalHotKeyError};

fn install_status_hotkey() -> Result<GlobalHotKey, GlobalHotKeyError> {
    let f18 = 0x4f; // kVK_F18
    let control_command = 0x1000 | 0x0100; // controlKey | cmdKey
    GlobalHotKey::register(f18, control_command, || {
        println!("Status hotkey released");
    })
}
```

The arguments are a macOS virtual key code and Carbon modifier flags. The
binding stays on the physical key across input-source changes. The host chooses
the binding, displays its label, and owns recording, persistence, and handling
of keys in its own menu-tracking loop.

Use `desktop_actions_macos::key_display_text(key)` on the main thread to
display an unmodified key. It tries the current keyboard layout and then the
system's ASCII-capable layout. If neither supplies display text, use a label
chosen by your application. The returned string can contain multiple characters.

A combination can be registered once per process. Other applications can
register the same combination. Keep the current handle if the requested binding
is unchanged. To change the binding, register the new combination before
replacing the old handle. If macOS rejects the new registration, keep the old
handle. Drop the handle to clear the binding or to suspend it while recording.

## Windows execution

See [Windows execution](WINDOWS.md) for a runnable example, foreground
targeting, cancellation and the platform's input and shell contracts.

## Custom execution and scheduling

| Use                                               | Reference                                                                                                                                                                                                                                                                                                                                                                     |
| ------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Execute custom steps through a host-owned adapter | Build a `Plan::from_steps` or an [`ActionExecution`](../../crates/desktop-actions/src/result.rs). Claim each step with `next_step`, process its prerequisites, and `record` one result with the same ID and optional duration in seconds. Read `report` after completion. The reducer selects fallbacks and aggregates permission information.                                |
| Read or exchange reports                          | `ActionExecutionReport` provides `final_result`, ordered `attempts` and `did_attempt_fallback`. Its Serde codec validates report history and finite, nonnegative attempt durations below 2⁶³ seconds. Use `ActionError::new` to validate an error specification and `apple_script_failure` to retain a sanitized native error number.                                         |
| Bound concurrent work                             | [`ExecutionPool`](../../crates/desktop-actions/src/execution.rs) uses a host monotonic clock in nanoseconds. Call `reserve`, track its deadline and activity, and arbitrate `cancel`, `timeout` or `finish`. Interactive operations can opt out of the default timeout. Call `finish` on worker acknowledgement to release capacity, including after cancellation or timeout. |
| Run a sequence                                    | [`ActionSequence`](../../crates/desktop-actions/src/sequence.rs) yields one-based IDs with `next_action`. Record each result with `record` before requesting the next ID. `SequenceFailureBehavior` sets whether a completed failure or skip stops the sequence. Cancellation, timeout and capacity rejection always stop it. Empty sequences succeed.                        |

See the [workspace license and notices](../../README.md#license).
