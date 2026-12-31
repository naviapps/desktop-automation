use crate::{ActionInput, CodecError, plan::supports_action, serde_object::present};
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

/// Typed action names. Persistence uses each descriptor's canonical identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ActionKind {
    /// Copy the selection.
    Copy,
    /// Paste the clipboard.
    Paste,
    /// Cut the selection.
    Cut,
    /// Undo the last edit.
    Undo,
    /// Redo the last undone edit.
    Redo,
    /// Select everything.
    SelectAll,
    /// Open the application's find command.
    FindInApp,
    /// Hide the frontmost application.
    HideFrontmostApplication,
    /// Quit the frontmost application.
    QuitFrontmostApplication,
    /// Raise the volume.
    VolumeUp,
    /// Lower the volume.
    VolumeDown,
    /// Mute or unmute audio.
    ToggleAudioMute,
    /// Play or pause media.
    MediaPlayPause,
    /// Skip to the next track.
    MediaNext,
    /// Return to the previous track.
    MediaPrevious,
    /// Press a key combination.
    KeyboardShortcut,
    /// Open a URL.
    #[serde(rename = "openURL")]
    OpenURL,
    /// Launch an application.
    LaunchApplication,
    /// Run a shortcut from the macOS Shortcuts app.
    RunShortcut,
    /// Open a folder.
    OpenFolder,
    /// Show all windows, with Mission Control or Task View.
    ShowWindowOverview,
    /// Show the desktop.
    ShowDesktop,
    /// Lock the screen.
    LockScreen,
    /// Put the computer to sleep.
    SleepSystem,
    /// Switch to the next virtual desktop.
    SwitchToNextVirtualDesktop,
    /// Switch to the previous virtual desktop.
    SwitchToPreviousVirtualDesktop,
    /// Show the windows of the frontmost application.
    MissionControlAppExpose,
    /// Raise the display brightness.
    BrightnessUp,
    /// Lower the display brightness.
    BrightnessDown,
    /// Switch between the light and dark appearance.
    ToggleAppearance,
    /// Show Notification Center.
    ShowNotificationCenter,
    /// Capture the whole screen.
    CaptureScreenFull,
    /// Capture a region that the user selects.
    CaptureScreenSelection,
    /// Capture a window that the user selects.
    CaptureScreenWindow,
    /// Move and resize the focused window.
    WindowPlacement,
    /// Move the focused window to another display.
    WindowMove,
    /// Minimize the focused window.
    MinimizeFocusedWindow,
    /// Enter or leave full screen for the focused window.
    ToggleFocusedWindowFullScreen,
    /// Close the foreground window.
    CloseForegroundWindow,
}

/// The type of value that an action takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InputShape {
    /// No input.
    None,
    /// A string.
    String,
    /// A [`PlacementRequest`](crate::PlacementRequest).
    WindowPlacement,
    /// A [`MoveRequest`](crate::MoveRequest).
    WindowMove,
}

/// The semantic input form, independent of a host's control layout or localized copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InputForm {
    /// No input.
    None,
    /// A URL.
    Url,
    /// An application name, path or identifier.
    Application,
    /// The name of a shortcut.
    Shortcut,
    /// A key combination.
    KeyboardShortcut,
    /// The path of a folder.
    Folder,
    /// A window placement.
    WindowPlacement,
    /// A move between displays.
    WindowMove,
}

crate::serde_object::object_serde! {
    "InputDescriptor";
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    /// The input that an action takes.
    #[derive(Debug, Clone, PartialEq, Serialize)]
    pub struct InputDescriptor {
        /// The type of the value.
        pub shape: InputShape,
        /// A description and example. Present whenever the action takes an input.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub parameter: Option<InputParameter>,
    }
}

impl InputDescriptor {
    /// Decode metadata and require an example with the declared shape when input is required.
    pub fn decode(data: &[u8]) -> Result<Self, CodecError> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct RawDescriptor {
            shape: InputShape,
            #[serde(default, deserialize_with = "present")]
            parameter: Option<InputParameter>,
        }
        let raw: RawDescriptor = crate::serde_object::from_slice(data).map_err(CodecError::json)?;
        Self {
            shape: raw.shape,
            parameter: raw.parameter,
        }
        .normalized()
    }

    fn normalized(self) -> Result<Self, CodecError> {
        if self
            .parameter
            .as_ref()
            .map_or(InputShape::None, |parameter| {
                parameter.example_input.shape()
            })
            != self.shape
        {
            return Err(CodecError::invalid(
                "Descriptor metadata must be complete and shape-matched.",
            ));
        }
        Ok(Self {
            shape: self.shape,
            parameter: self.parameter.map(InputParameter::normalized).transpose()?,
        })
    }
}

crate::serde_object::object_serde! {
    "InputParameter";
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    /// A description of an input, for forms and generated documentation.
    #[derive(Debug, Clone, PartialEq, Serialize)]
    pub struct InputParameter {
        /// A short name for the input.
        pub name: String,
        /// What the input means.
        pub description: String,
        /// A valid example.
        pub example_input: ActionInput,
    }
}
impl InputParameter {
    /// Decode parameter metadata, including the normalized representative input.
    pub fn decode(data: &[u8]) -> Result<Self, CodecError> {
        serde_json::from_slice::<Self>(data)
            .map_err(CodecError::json)?
            .normalized()
    }

    fn normalized(self) -> Result<Self, CodecError> {
        Ok(Self {
            name: metadata_label(&self.name)?,
            description: metadata_label(&self.description)?,
            example_input: self.example_input.normalized()?,
        })
    }
}

fn metadata_label(value: &str) -> Result<String, CodecError> {
    // Preserve the Swift metadata contract, which treated U+200B as whitespace in
    // descriptive labels. Actual action text retains U+200B.
    let trimmed = value.trim_matches(|c: char| c.is_whitespace() || c == '\u{200b}');
    if trimmed.is_empty() {
        return Err(CodecError::invalid(
            "Parameter metadata must be complete and valid.",
        ));
    }
    Ok(trimmed.to_owned())
}
/// Whether repeating an action after an uncertain result is harmless.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RetryBehavior {
    /// Repeating the action has no further effect.
    Safe,
    /// Repeating the action can have a further effect.
    Unsafe,
    /// It depends on the input or the state of the desktop.
    ContextDependent,
}

crate::serde_object::object_serde! {
    "Capabilities";
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    /// What an action needs and how it behaves.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
    pub struct Capabilities {
        /// The action applies to the frontmost application.
        pub requires_frontmost_application: bool,
        /// The action applies to the focused window.
        pub requires_focused_window: bool,
        /// The user must select something before the action can finish.
        pub requires_interactive_selection: bool,
        /// The action can close windows, quit applications or lose data.
        pub is_destructive: bool,
        /// Whether the action can be repeated.
        pub retry_behavior: RetryBehavior,
    }
}

crate::serde_object::object_serde! {
    "ActionDescriptor";
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    /// Shared catalog metadata. OS availability is determined separately by runtime planning.
    #[derive(Debug, Clone, PartialEq, Serialize)]
    pub struct ActionDescriptor {
        /// The typed name of the action.
        pub name: ActionKind,
        /// The identifier used in stored requests.
        pub identifier: String,
        /// The group to list the action under.
        pub category: String,
        /// The input that the action takes.
        pub input_descriptor: InputDescriptor,
        /// The kind of control that suits the input.
        pub input_form: InputForm,
        /// What the action needs and how it behaves.
        pub capabilities: Capabilities,
    }
}

/// Single maintained source for identifiers, input forms, examples and conservative policy hints.
pub fn catalog() -> &'static [ActionDescriptor] {
    static CATALOG: OnceLock<Vec<ActionDescriptor>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let entries: Vec<ActionDescriptor> =
            serde_json::from_str(include_str!("catalog.json")).expect("valid embedded catalog");
        entries
            .into_iter()
            .map(|mut entry| {
                entry.input_descriptor = entry
                    .input_descriptor
                    .normalized()
                    .expect("valid embedded input descriptor");
                entry
            })
            .collect()
    })
}
impl ActionKind {
    /// Platforms with a plan for this kind's input form. This is not a permission,
    /// installed-target or executor-success check for a caller's actual request.
    pub fn supported_platforms(self) -> Vec<crate::Platform> {
        let input = self.sample_input();
        [crate::Platform::Macos, crate::Platform::Windows]
            .into_iter()
            .filter(|&platform| supports_action(self, input, platform))
            .collect()
    }
    pub(crate) fn sample_input(self) -> Option<&'static ActionInput> {
        self.descriptor()
            .input_descriptor
            .parameter
            .as_ref()
            .map(|parameter| &parameter.example_input)
    }
    /// The catalog entry for this action.
    pub fn descriptor(self) -> &'static ActionDescriptor {
        catalog()
            .iter()
            .find(|entry| entry.name == self)
            .expect("complete catalog")
    }
    /// Finds an action by its stored identifier.
    pub fn from_identifier(identifier: &str) -> Option<Self> {
        Self::descriptor_for_identifier(identifier).map(|entry| entry.name)
    }
    pub(crate) fn descriptor_for_identifier(identifier: &str) -> Option<&'static ActionDescriptor> {
        catalog()
            .iter()
            .find(|entry| entry.identifier == identifier)
    }
}
