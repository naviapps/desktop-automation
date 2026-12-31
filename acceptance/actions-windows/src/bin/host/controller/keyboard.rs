use super::{Context, Result, Snapshot, WindowIdentity, require, wait};
use desktop_actions::windows::execute;
use desktop_actions::{ActionExecutionReport, ActionKind, ActionRequest, ActionResult, ErrorCode};
use std::{mem::size_of, sync::atomic::AtomicBool};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
            SendInput, VK_CONTROL, VK_LCONTROL, VK_LSHIFT, VK_LWIN, VK_MENU, VK_NEXT, VK_RWIN,
            VK_SHIFT, VK_Y,
        },
        WindowsAndMessaging::{SMTO_ABORTIFHUNG, SMTO_ERRORONEXIT, SendMessageTimeoutW, WM_APP},
    },
};

const CONTROL_MODIFIER: u8 = 2;
const SHIFT_MODIFIER: u8 = 1;
const FOCUS_EDIT_MESSAGE: u32 = WM_APP + 2;

pub(super) const STEPS: [&str; 3] = [
    "separate-process physical typing and native select all/copy/paste/cut/undo; Control-Y and extended PageDown observed",
    "already-held requested modifiers retained; conflicting modifiers rejected without injection",
    "early cancellation, invalid input and unavailable platform operations produce no success claim",
];

pub(super) fn check(context: &Context, identity: WindowIdentity) -> Result<()> {
    context.focus(identity)?;
    for key in [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN] {
        require(
            !key_is_down(key),
            "A modifier was already pressed in the fixture desktop",
        )?;
    }
    let effect = |kind, input| execute_on_edit(context, identity, kind, input);
    let shortcut = |value| effect("action.keyboard.shortcut", Some(value));

    shortcut("ctrl+a")?;
    wait_selection(context, "Before")?;
    shortcut("shift+a")?;
    wait_text(context, "A")?;
    effect("action.editing.select-all", None)?;
    wait_selection(context, "A")?;
    effect("action.editing.copy", None)?;
    shortcut("b")?;
    wait_text(context, "b")?;
    shortcut("ctrl+a")?;
    effect("action.editing.paste", None)?;
    wait_text(context, "A")?;
    shortcut("ctrl+a")?;
    effect("action.editing.cut", None)?;
    wait_text(context, "")?;
    // Undo a single deletion without assuming how the edit control groups cut and paste.
    effect("action.editing.undo", None)?;
    wait_text(context, "A")?;
    effect("action.editing.redo", None)?;
    wait_snapshot(context, "Control-Y native redo input", |snapshot| {
        snapshot
            .keys
            .iter()
            .any(|key| key.virtual_key == usize::from(VK_Y) && key.modifiers == CONTROL_MODIFIER)
    })?;
    shortcut("ctrl+page-down")?;
    wait_snapshot(context, "extended physical PageDown input", |snapshot| {
        snapshot.keys.iter().any(|key| {
            key.virtual_key == usize::from(VK_NEXT)
                && key.modifiers == CONTROL_MODIFIER
                && key.extended
        })
    })?;

    context.focus(identity)?;
    let control = HeldModifier::press(VK_LCONTROL)?;
    wait(|| key_is_down(VK_CONTROL), "owned held Control")?;
    effect("action.editing.copy", None)?;
    require(
        key_is_down(VK_CONTROL),
        "SDK released an already-held Control key",
    )?;
    control.release()?;
    wait(|| !key_is_down(VK_CONTROL), "owned Control release")?;

    let before_shift = context.snapshot()?.keys.len();
    context.require_foreground(identity)?;
    let shift = HeldModifier::press(VK_LSHIFT)?;
    // A delayed prior Control event can increase the count before this Shift arrives.
    wait_snapshot(
        context,
        "owned target acknowledged held Shift",
        |snapshot| {
            key_is_down(VK_SHIFT)
                && snapshot.keys.iter().skip(before_shift).any(|key| {
                    key.virtual_key == usize::from(VK_SHIFT) && key.modifiers == SHIFT_MODIFIER
                })
        },
    )?;
    let before = context.snapshot()?.keys.len();
    context.focus(identity)?;
    expect_error(
        &context.action("action.editing.copy", None)?,
        ErrorCode::Busy,
        "Unexpected held modifier was ignored",
    )?;
    require(
        context.snapshot()?.keys.len() == before,
        "Rejected input posted a key",
    )?;
    shift.release()?;
    wait(|| !key_is_down(VK_SHIFT), "owned Shift release")?;

    let before = context.snapshot()?.keys.len();
    let copy = ActionRequest::new(ActionKind::Copy, None)?;
    require(
        execute(&copy, &AtomicBool::new(true)).is_none(),
        "Already-cancelled input returned an execution report",
    )?;
    require(
        context.snapshot()?.keys.len() == before,
        "Early cancellation performed input",
    )?;
    expect_error(
        &context.action("action.workspace.open-url", Some("relative/path"))?,
        ErrorCode::InvalidInput,
        "Shared invalid URL did not fail before effects",
    )?;
    expect_error(
        &context.action("action.system.sleep-mac", None)?,
        ErrorCode::UnsupportedAction,
        "Unsupported action reported success",
    )
}

pub(super) fn execute_on_edit(
    context: &Context,
    identity: WindowIdentity,
    kind: &str,
    input: Option<&str>,
) -> Result<()> {
    context.focus(identity)?;
    if !context.snapshot()?.edit_focused {
        let mut focused = 0;
        // The fixture target handles this message synchronously and publishes a new snapshot.
        let sent = unsafe {
            SendMessageTimeoutW(
                identity.handle as HWND,
                FOCUS_EDIT_MESSAGE,
                0,
                0,
                SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
                1_000,
                &mut focused,
            )
        };
        require(
            sent != 0 && focused == 1,
            "The restored owned window could not focus its native edit control",
        )?;
    }
    wait_snapshot(context, "owned native edit focus", |snapshot| {
        snapshot.edit_focused
    })?;
    context.require_foreground(identity)?;
    let report = context.effect(kind, input)?;
    let [attempt] = report.attempts() else {
        return require(false, "Native action did not record exactly one attempt");
    };
    let attempt = serde_json::to_value(attempt)?;
    require(
        attempt["requiredPermissions"]
            .as_array()
            .is_some_and(Vec::is_empty)
            && attempt["durationSeconds"]
                .as_f64()
                .is_some_and(|seconds| seconds >= 0.0),
        "Native result metadata is inconsistent",
    )
}

fn expect_error(report: &ActionExecutionReport, expected: ErrorCode, label: &str) -> Result<()> {
    require(
        matches!(report.final_result(), ActionResult::Failure { error } if error.spec().code == expected),
        label,
    )
}

fn wait_text(context: &Context, expected: &str) -> Result<()> {
    wait_snapshot(context, &format!("target text {expected}"), |snapshot| {
        snapshot.text == expected
    })
}

fn wait_selection(context: &Context, expected: &str) -> Result<()> {
    let length = expected.encode_utf16().count();
    wait_snapshot(context, "owned full edit selection", |snapshot| {
        snapshot.text == expected
            && snapshot.selection_start == 0
            && snapshot.selection_end as usize == length
    })
}

fn wait_snapshot(
    context: &Context,
    label: &str,
    mut ready: impl FnMut(&Snapshot) -> bool,
) -> Result<()> {
    let mut failure = None;
    wait(
        || match context.snapshot() {
            Ok(snapshot) => ready(&snapshot),
            Err(error) => {
                failure = Some(error);
                true
            }
        },
        label,
    )?;
    failure.map_or(Ok(()), Err)
}

fn key_is_down(key: u16) -> bool {
    (unsafe { GetAsyncKeyState(i32::from(key)) }) < 0
}

fn send_modifier(key: u16, release: bool) -> Result<()> {
    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                dwFlags: if release { KEYEVENTF_KEYUP } else { 0 },
                ..Default::default()
            },
        },
    };
    require(
        unsafe { SendInput(1, &input, size_of::<INPUT>() as i32) } == 1,
        "Fixture-owned key state injection failed",
    )
}

struct HeldModifier {
    key: u16,
    pressed: bool,
}

impl HeldModifier {
    fn press(key: u16) -> Result<Self> {
        send_modifier(key, false)?;
        Ok(Self { key, pressed: true })
    }

    fn release(mut self) -> Result<()> {
        send_modifier(self.key, true)?;
        self.pressed = false;
        Ok(())
    }
}

impl Drop for HeldModifier {
    fn drop(&mut self) {
        if self.pressed {
            let _ = send_modifier(self.key, true);
        }
    }
}
