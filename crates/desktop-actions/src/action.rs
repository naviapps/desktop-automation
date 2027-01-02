use crate::serde_object::present;
use crate::{ActionKind, InputShape, MoveRequest, PlacementRequest};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};
use serde_json::value::RawValue;

/// Version written by [`ActionRequest::encode_envelope`].
pub const ENVELOPE_VERSION: i64 = 1;

crate::serde_object::object_serde! {
    "ActionInput";
    #[serde(
        tag = "shape",
        content = "value",
        rename_all = "kebab-case",
        deny_unknown_fields
    )]
    /// The input of an action.
    ///
    /// Serde writes it with its shape, as in the catalog. A saved request has only the value,
    /// because its action determines the shape. See [`ActionInput::encode_value`].
    #[derive(Debug, Clone, PartialEq, Serialize)]
    pub enum ActionInput {
        /// Text, such as a URL, path, application, shortcut name or key combination.
        String(String),
        /// Where to place the focused window.
        WindowPlacement(PlacementRequest),
        /// How to move the focused window to another display.
        WindowMove(MoveRequest),
    }
}
impl ActionInput {
    /// Reads and normalizes JSON that has the shape and the value.
    pub fn decode(data: &[u8]) -> Result<Self, CodecError> {
        serde_json::from_slice::<Self>(data)
            .map_err(CodecError::json)?
            .normalized()
    }

    /// Reads and normalizes the JSON value that an action stores as its `input`.
    pub fn decode_value(shape: InputShape, data: &str) -> Result<Self, CodecError> {
        match shape {
            InputShape::None => return Err(CodecError::invalid("The action takes no input.")),
            InputShape::String => serde_json::from_str(data).map(Self::String),
            InputShape::WindowPlacement => serde_json::from_str(data).map(Self::WindowPlacement),
            InputShape::WindowMove => serde_json::from_str(data).map(Self::WindowMove),
        }
        .map_err(CodecError::json)?
        .normalized()
    }

    /// Writes the JSON value that an action stores as its `input`.
    pub fn encode_value(&self) -> String {
        serde_json::to_string(&Value(self)).expect("finite input")
    }

    /// The shape of this input.
    pub fn shape(&self) -> InputShape {
        match self {
            Self::String(_) => InputShape::String,
            Self::WindowPlacement(_) => InputShape::WindowPlacement,
            Self::WindowMove(_) => InputShape::WindowMove,
        }
    }

    /// Trims whitespace around text. Empty text is an error.
    pub fn normalized_text(value: &str) -> Result<&str, CodecError> {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return Err(CodecError::invalid("String input must not be empty."));
        }
        Ok(trimmed)
    }

    /// Trims text and normalizes window values. Empty text is an error.
    pub fn normalized(self) -> Result<Self, CodecError> {
        match self {
            Self::String(value) => Self::normalize_owned_text(value).map(Self::String),
            Self::WindowPlacement(value) => Ok(Self::WindowPlacement(value.normalized())),
            _ => Ok(self),
        }
    }

    pub(crate) fn normalize_owned_text(value: String) -> Result<String, CodecError> {
        let trimmed = Self::normalized_text(&value)?;
        if trimmed.len() == value.len() {
            Ok(value)
        } else {
            // Release the allocation containing the discarded padding.
            Ok(trimmed.to_owned())
        }
    }
}

/// An action with its input, trimmed and with the right shape.
///
/// It can be part of a larger saved value. To find duplicate fields and to get exact errors, read
/// JSON with [`ActionRequest::decode`] or [`ActionRequest::decode_envelope`].
#[derive(Debug, Clone, PartialEq)]
pub struct ActionRequest {
    kind: ActionKind,
    input: Option<ActionInput>,
}
impl ActionRequest {
    /// Creates a request. The input must have the shape that `kind` declares.
    pub fn new(kind: ActionKind, input: Option<ActionInput>) -> Result<Self, CodecError> {
        let shape = kind.descriptor().input_descriptor.shape;
        if input.as_ref().map_or(InputShape::None, ActionInput::shape) != shape {
            return Err(CodecError::invalid("The input does not match the action."));
        }
        Ok(Self {
            kind,
            input: input.map(ActionInput::normalized).transpose()?,
        })
    }
    /// The action to run.
    pub fn kind(&self) -> ActionKind {
        self.kind
    }
    /// The normalized input, if the action takes one.
    pub fn input(&self) -> Option<&ActionInput> {
        self.input.as_ref()
    }
    /// Reads a request from JSON without a version envelope.
    pub fn decode(data: &[u8]) -> Result<Self, CodecError> {
        let raw: RawAction<&RawValue> =
            crate::serde_object::from_slice(data).map_err(CodecError::json)?;
        Self::from_raw(raw, |shape, value| {
            ActionInput::decode_value(shape, value.get())
        })
    }
    fn from_raw<T>(
        raw: RawAction<T>,
        read: impl FnOnce(InputShape, T) -> Result<ActionInput, CodecError>,
    ) -> Result<Self, CodecError> {
        let descriptor =
            ActionKind::descriptor_for_identifier(&raw.kind).ok_or_else(|| CodecError {
                code: CodecErrorCode::UnknownAction,
                version: None,
                message: format!("Unknown action identifier: {}", raw.kind),
            })?;
        let input = match (descriptor.input_descriptor.shape, raw.input) {
            (InputShape::None, None) => None,
            (shape, Some(value)) if shape != InputShape::None => Some(read(shape, value)?),
            _ => {
                return Err(CodecError::invalid(
                    "Required input is missing or unexpected input is present.",
                ));
            }
        };
        Ok(Self {
            kind: descriptor.name,
            input,
        })
    }
    /// Writes the request as JSON without a version envelope.
    pub fn encode(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("finite normalized action")
    }
    /// Reads a request from a versioned JSON envelope.
    pub fn decode_envelope(data: &[u8]) -> Result<Self, CodecError> {
        let raw: RawEnvelope<'_> =
            crate::serde_object::from_slice(data).map_err(CodecError::json)?;
        if raw.version != ENVELOPE_VERSION {
            return Err(CodecError {
                code: CodecErrorCode::UnsupportedVersion,
                version: Some(raw.version),
                message: format!("Unsupported action envelope version: {}.", raw.version),
            });
        }
        match raw.action {
            Some(action) => Self::decode(action.get().as_bytes()),
            None => Err(CodecError::invalid("Missing action.")),
        }
    }
    /// Writes the request as a versioned JSON envelope, the form to store.
    pub fn encode_envelope(&self) -> Vec<u8> {
        #[derive(Serialize)]
        struct Envelope<'a> {
            version: i64,
            action: &'a ActionRequest,
        }
        serde_json::to_vec(&Envelope {
            version: ENVELOPE_VERSION,
            action: self,
        })
        .expect("finite normalized action")
    }
}
impl Serialize for ActionRequest {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut s = serializer
            .serialize_struct("ActionRequest", if self.input.is_some() { 2 } else { 1 })?;
        s.serialize_field("kind", &self.kind.descriptor().identifier)?;
        if let Some(input) = &self.input {
            s.serialize_field("input", &Value(input))?;
        }
        s.end()
    }
}

/// An input without its shape.
struct Value<'a>(&'a ActionInput);

impl Serialize for Value<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            ActionInput::String(value) => value.serialize(serializer),
            ActionInput::WindowPlacement(value) => value.serialize(serializer),
            ActionInput::WindowMove(value) => value.serialize(serializer),
        }
    }
}
impl<'de> Deserialize<'de> for ActionRequest {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // A request in a flattened or untagged value has no JSON text to read later, so the
        // shape of the input comes from its fields here.
        let raw = RawAction::<AnyInput>::deserialize(crate::serde_object::Object(deserializer))?;
        Self::from_raw(raw, |shape, input| {
            let input = match input {
                AnyInput::String(value) => ActionInput::String(value),
                AnyInput::WindowPlacement(value) => ActionInput::WindowPlacement(value),
                AnyInput::WindowMove(value) => ActionInput::WindowMove(value),
            };
            if input.shape() != shape {
                return Err(CodecError::invalid("The input does not match the action."));
            }
            input.normalized()
        })
        .map_err(D::Error::custom)
    }
}

/// The values that an action can store. They have no fields in common.
#[derive(Deserialize)]
#[serde(
    untagged,
    expecting = "the input is not text, a window placement or a window move"
)]
enum AnyInput {
    String(String),
    WindowPlacement(PlacementRequest),
    WindowMove(MoveRequest),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, bound(deserialize = "R: Deserialize<'de>"))]
struct RawAction<R> {
    kind: String,
    #[serde(default, deserialize_with = "present")]
    input: Option<R>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEnvelope<'a> {
    version: i64,
    #[serde(borrow, default, deserialize_with = "present")]
    action: Option<&'a RawValue>,
}

/// Why a value could not be read or created.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CodecErrorCode {
    /// The data is malformed, or its parts do not fit together.
    InvalidData,
    /// The envelope version is not [`ENVELOPE_VERSION`].
    UnsupportedVersion,
    /// The action identifier is not in the catalog.
    UnknownAction,
}
/// A failure to read or create a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodecError {
    /// The category of the failure.
    pub code: CodecErrorCode,
    /// The unsupported version, for [`CodecErrorCode::UnsupportedVersion`].
    pub version: Option<i64>,
    /// A diagnostic message in English.
    pub message: String,
}
impl CodecError {
    pub(crate) fn invalid(message: &str) -> Self {
        Self {
            code: CodecErrorCode::InvalidData,
            version: None,
            message: message.into(),
        }
    }
    pub(crate) fn json(error: serde_json::Error) -> Self {
        Self::invalid(&error.to_string())
    }
}
impl std::fmt::Display for CodecError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for CodecError {}
