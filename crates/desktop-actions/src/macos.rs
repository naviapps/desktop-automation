//! Runs actions on macOS and has other tools for shortcuts.

mod global_hot_key;
mod keys;
mod launch;
mod native;
mod run;
pub mod subprocess;
pub mod system_events;

pub use global_hot_key::{GlobalHotKey, GlobalHotKeyError};
pub use keys::key_display_text;
pub use run::{
    ActionRun, AdvanceOutcome, Dispatch, DispatchError, RunOutcome, RunReport, StepInfo,
};

use crate::{ActionError, ActionResult, ErrorCode, ErrorSpec, Permission};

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
