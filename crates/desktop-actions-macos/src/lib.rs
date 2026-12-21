//! Native macOS desktop-action workers for Rust hosts.

#[cfg(target_os = "macos")]
mod global_hot_key;
mod launch;
#[cfg(target_os = "macos")]
mod macos_keys;
mod native;
mod run;
pub mod subprocess;
#[cfg(any(target_os = "macos", test))]
pub mod system_events_readiness;

#[cfg(target_os = "macos")]
pub use global_hot_key::{GlobalHotKey, GlobalHotKeyError};
#[cfg(target_os = "macos")]
pub use macos_keys::key_display_text;
pub use run::{
    ActionRun, AdvanceOutcome, Dispatch, DispatchError, RunOutcome, RunReport, StepInfo,
};

use desktop_actions::{ActionError, ActionResult, ErrorCode, ErrorSpec, Permission};

fn failure(
    code: ErrorCode,
    message: impl Into<String>,
    permission: Option<Permission>,
) -> ActionResult {
    ActionResult::failure(
        ActionError::new(ErrorSpec {
            code,
            diagnostic_message: message.into(),
            permission,
            apple_script_error_number: None,
            native_code: None,
        })
        .expect("valid native action error"),
    )
}
