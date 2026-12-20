#![cfg(target_os = "macos")]

use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io,
    path::Path,
    process,
};

#[derive(Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetReceipt {
    pub process_id: i32,
    pub close_requests: u32,
    pub refuses_close: bool,
    pub activation_policy: isize,
    pub requested_policy: isize,
    pub policy_request_accepted: bool,
}

impl TargetReceipt {
    pub fn read(path: &Path) -> Option<Self> {
        serde_json::from_slice(&fs::read(path).ok()?).ok()
    }

    pub fn write(&self, path: &Path) -> io::Result<()> {
        let temporary = path.with_extension(format!("{}.tmp", process::id()));
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)?;
        let result = serde_json::to_writer(&mut file, self).map_err(io::Error::from);
        drop(file);
        let result = result.and_then(|()| fs::rename(&temporary, path));
        if result.is_err() {
            let _ = fs::remove_file(temporary);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_receipt_matches_the_fixture_json_contract() {
        let json = serde_json::json!({
            "processId": 123,
            "closeRequests": 2,
            "refusesClose": true,
            "activationPolicy": 0,
            "requestedPolicy": -1,
            "policyRequestAccepted": false,
        });
        let receipt = TargetReceipt {
            process_id: 123,
            close_requests: 2,
            refuses_close: true,
            activation_policy: 0,
            requested_policy: -1,
            policy_request_accepted: false,
        };
        assert_eq!(serde_json::to_value(&receipt).unwrap(), json);
        assert_eq!(
            serde_json::from_value::<TargetReceipt>(json).unwrap(),
            receipt
        );
    }
}
