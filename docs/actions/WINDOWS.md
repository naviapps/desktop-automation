# Windows action execution

Add `desktop-actions-windows` under the Windows target in
[Desktop Actions installation](README.md#installation). Use
`Plan::for_action(&action, Platform::Windows)` to inspect a concrete request
and see [the catalog](README.md#discover-and-plan-actions) for available actions.

## Run a request

Call [`desktop_actions_windows::execute`](../../crates/desktop-actions-windows/src/desktop.rs)
from a worker with your `ActionRequest` and an `AtomicBool` cancellation
signal. It selects the foreground window at execution time. The returned
`ActionExecutionReport` contains the final result and attempts. A return of
`None` means cancellation. Set the flag before or during work to signal
cancellation. An OS request already accepted may still complete.

Place the following in `src/main.rs` on Windows. `cargo run -- --open` opens
the example URL in the default browser. The default run passes an already-set
cancellation flag and checks the cancellation result.

```rust
use desktop_actions::{ActionInput, ActionKind, ActionRequest};
use desktop_actions_windows::execute;
use std::{ffi::OsStr, sync::atomic::AtomicBool};

fn main() {
    let approved = std::env::args_os().nth(1).as_deref() == Some(OsStr::new("--open"));
    let action = ActionRequest::new(
        ActionKind::OpenURL,
        Some(ActionInput::String("https://example.com/".into())),
    )
    .expect("URL input shape");
    let cancelled = AtomicBool::new(!approved);

    if approved {
        let worker = std::thread::spawn(move || execute(&action, &cancelled));
        let report = worker.join().expect("worker").expect("completed report");
        println!("{:?}", report.final_result());
    } else {
        assert!(execute(&action, &cancelled).is_none());
    }
}
```

## Bind execution to a foreground target

Capture a `ForegroundTarget` before queuing an action that must apply to the
current application and window. Use `capture_for_process(pid)` when a preceding
event already identifies the expected foreground process. Capture verifies a
live executable identity and a stable foreground HWND, process and thread.
Read `target.executable()` for rule selection and move the target to the
worker. Call `target.execute(&action, &cancelled)` there.

If you already have snapshots, use
`execute_for_target(&action, &cancelled, &application, window)` with a
[Desktop Applications](../applications/README.md) snapshot and a
[Window Management](../window-management/README.md) `WindowIdentity`. Supply the
snapshot's nonzero process creation token and executable identifier. The
snapshot PID must match the window PID.

Both target-bound paths recheck the exact foreground HWND, PID, thread,
creation token and executable before native effects, including after input or
shell worker waits. A changed or incomplete target yields a `NativeFailed`
result. The host decides when to capture a new target between actions, for
example after a launch, URL open or minimize. Rechecks are best effort because
focus can change between validation and Windows input insertion.

## Effects and completion

| Action                                                              | Windows behavior                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| ------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Explicit keyboard shortcut                                          | The plan carries a prepared HID usage and modifier bits. The executor maps the usage to a scan code and marks extended keys.                                                                                                                                                                                                                                                                                                                                                    |
| Editing and media                                                   | Editing actions use Windows virtual keys. Ctrl+A and Ctrl+F request Select All and Find in the target app. The system key mapping determines which media controls are available.                                                                                                                                                                                                                                                                                                |
| Open or launch                                                      | URL and folder opening run on an SDK-owned STA thread. Launch accepts an absolute `.exe` path and opens the executable directly. Shell acknowledgement may wait for a foreign window or shell extension.                                                                                                                                                                                                                                                                        |
| Window control                                                      | Placement, movement and minimize use Window Management. Close posts an ordinary request to the captured window and may lead to a prompt, refusal or asynchronous closure. Full-screen toggle and application-wide quit have no Windows plan.                                                                                                                                                                                                                                    |
| Show Desktop                                                        | An owned STA worker requests [`IShellDispatch4::ToggleDesktop`](https://learn.microsoft.com/en-us/windows/win32/shell/ishelldispatch4-toggledesktop). The shell owns the transition and an accepted request can precede the visible result. A minimized flag is insufficient to establish completion. A retry can reverse the accepted toggle.                                                                                                                                  |
| Window overview, virtual desktop navigation and Notification Center | [Windows shortcuts](https://support.microsoft.com/en-us/accessibility/windows/keyboard-shortcuts-in-windows) request Task View, move between existing desktops or open notifications and calendar. The app-specific Mission Control overview is macOS-only.                                                                                                                                                                                                                     |
| Screen capture                                                      | Full-screen capture requests [Win+PrintScreen](https://support.microsoft.com/en-us/windows/keyboard-shortcut-for-print-screen-601210c0-b3a9-7b58-bc40-bae4dcf5f108) using the configured Screenshots folder. Selection capture requests the [Snipping Tool picker](https://support.microsoft.com/en-us/windows/apps/use-snipping-tool-to-capture-screenshots), where the user completes or cancels the selection. Interactive capture of a specific window has no Windows plan. |
| Session lock                                                        | Uses [`LockWorkStation`](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-lockworkstation) from an interactive caller. Success means Windows accepted the asynchronous request.                                                                                                                                                                                                                                                                           |

Keyboard transactions reject held-key conflicts before insertion and keep
modifiers that were already down. After partial insertion, recovery tries to
release only keys pressed by the accepted prefix and reports a failed release.
Windows input and shell acknowledgements report acceptance. Read resulting
desktop or application state separately when the caller needs confirmation
that an effect happened.

See [shared result and scheduling APIs](README.md#custom-execution-and-scheduling)
and the [workspace license and notices](../../README.md#license).
