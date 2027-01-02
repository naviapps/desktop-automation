//! Snapshot shared by the owned target and the acceptance controller.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct Key {
    pub virtual_key: usize,
    pub modifiers: u8,
    pub extended: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct Snapshot {
    pub handle: usize,
    pub process: u32,
    pub thread: u32,
    pub text: String,
    pub keys: Vec<Key>,
    pub close_window: usize,
    pub close_requests: u32,
    pub selection_start: u32,
    pub selection_end: u32,
    pub edit_focused: bool,
}

/// What tells a window apart from a later one that gets the same handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowIdentity {
    pub handle: u64,
    pub process: u32,
    pub thread: u32,
}

impl Snapshot {
    pub fn identity(&self) -> WindowIdentity {
        WindowIdentity {
            handle: self.handle as u64,
            process: self.process,
            thread: self.thread,
        }
    }
}
