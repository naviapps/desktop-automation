//! Snapshot shared by the owned target and the acceptance controller.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase")]
pub(super) struct Key {
    pub(super) virtual_key: usize,
    pub(super) modifiers: u8,
    pub(super) extended: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase")]
pub(super) struct Snapshot {
    pub(super) handle: usize,
    pub(super) process: u32,
    pub(super) thread: u32,
    pub(super) text: String,
    pub(super) keys: Vec<Key>,
    pub(super) close_window: usize,
    pub(super) close_requests: u32,
    pub(super) selection_start: u32,
    pub(super) selection_end: u32,
    pub(super) edit_focused: bool,
}
