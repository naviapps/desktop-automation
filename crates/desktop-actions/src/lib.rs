#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![warn(missing_docs)]

mod action;
mod catalog;
mod execution;
mod keyboard;
#[cfg(all(feature = "native", target_os = "macos"))]
pub mod macos;
mod plan;
mod result;
mod saved_placement;
mod sequence;
mod serde_object;
mod system_key;
mod text_input;
#[cfg(all(feature = "native", windows))]
pub mod windows;
#[cfg(all(feature = "native", test, not(windows)))]
mod windows;
pub use action::{ActionInput, ActionRequest, CodecError, CodecErrorCode, ENVELOPE_VERSION};
pub use catalog::{
    ActionDescriptor, ActionKind, Capabilities, InputDescriptor, InputForm, InputParameter,
    InputShape, RetryBehavior, catalog,
};
pub use execution::{ExecutionId, ExecutionOutcome, ExecutionPool};
pub use keyboard::{KeyStroke, ModifierFlags, macos_key_code, parse_shortcut};
pub use plan::{
    Method, Permission, PermissionHint, PermissionReason, PermissionSet, Plan, PlanMetadata,
    Platform, Step,
};
pub use result::{
    ActionError, ActionExecution, ActionExecutionReport, ActionResult, Attempt, ErrorCode,
    ErrorSpec, ExecutionError, MacosPrerequisite, SkipReason,
};
pub use sequence::{ActionSequence, SequenceActionResult, SequenceFailureBehavior, SequenceStatus};
pub use system_key::SystemKey;

pub use text_input::{TextInputEvaluation, TextInputIssue, evaluate_text_input};

/// Values of `window-management` used by action inputs and plans.
pub use window_management::{
    Direction, DisplayArea, DisplayTarget, MoveRequest, Placement, PlacementRequest,
};
