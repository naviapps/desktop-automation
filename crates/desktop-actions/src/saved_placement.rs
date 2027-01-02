//! The saved form of a placement request, which calls the display `screen`.

use crate::serde_object::Object;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use window_management::{DisplayArea, DisplayTarget, Placement, PlacementRequest};

#[derive(Serialize, Deserialize)]
#[serde(
    remote = "PlacementRequest",
    rename_all = "camelCase",
    deny_unknown_fields
)]
struct Form {
    placement: Placement,
    #[serde(default, rename = "screen")]
    display: DisplayTarget,
    #[serde(default)]
    area: DisplayArea,
    #[serde(default)]
    inset: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    gap: f64,
}

fn is_zero(value: &f64) -> bool {
    *value == 0.0
}

#[derive(Deserialize)]
struct Saved(#[serde(deserialize_with = "deserialize")] PlacementRequest);

pub(crate) fn from_str(data: &str) -> serde_json::Result<PlacementRequest> {
    serde_json::from_str(data).map(|Saved(request)| request)
}

pub(crate) fn serialize<S: Serializer>(
    request: &PlacementRequest,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    Form::serialize(request, serializer)
}

pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<PlacementRequest, D::Error> {
    Form::deserialize(Object(deserializer))
}
