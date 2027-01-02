use crate::{
    ActionInput, ActionKind, ActionRequest, ModifierFlags, MoveRequest, PlacementRequest,
    SystemKey, macos_key_code,
};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::BTreeSet;

/// The platform that runs a plan. The key codes in a plan are those of its platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Platform {
    /// macOS.
    Macos,
    /// Windows.
    Windows,
}
/// A macOS permission that an instruction can need.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[non_exhaustive]
#[serde(rename_all = "kebab-case")]
pub enum Permission {
    /// Control of other applications and synthetic input.
    Accessibility,
    /// Apple events sent to other applications.
    Automation,
    /// Capture of the screen.
    ScreenRecording,
}
crate::serde_object::object_serde! {
    "Method";
    #[serde(
        tag = "kind",
        rename_all = "kebab-case",
        rename_all_fields = "camelCase",
        deny_unknown_fields
    )]
    /// One thing to do on the desktop. Creating or reading it has no effect.
    #[derive(Debug, Clone, PartialEq, Serialize)]
    #[non_exhaustive]
    pub enum Method {
        /// Presses a key with a virtual key code of the target platform.
        KeyEvent {
            /// The virtual key code.
            key_code: u16,
            /// The modifier keys to hold.
            modifiers: ModifierFlags,
        },
        /// Presses Command with the key that types a letter in the current macOS keyboard layout.
        MacosEditingKey {
            /// The letter, from `b'a'` to `b'z'`.
            letter: u8,
            /// Whether to hold Shift as well as Command.
            shift: bool,
        },
        /// Presses a key by its position on a US keyboard, whatever the Windows keyboard layout.
        WindowsPhysicalKey {
            /// The USB HID usage.
            usage: u16,
            /// The modifier keys to hold.
            modifiers: ModifierFlags,
        },
        /// Presses a media, volume or brightness key.
        SystemKey {
            /// The code of the target platform.
            code: u16,
        },
        /// Presses a key combination. A [`Plan`] replaces it with the key of its platform.
        KeyboardShortcut {
            /// The combination, as accepted by [`parse_shortcut`](crate::parse_shortcut).
            value: String,
        },
        /// Runs AppleScript source.
        AppleScript {
            /// The script.
            source: String,
            /// Whether System Events must be running first.
            launches_system_events: bool,
            /// Whether the script also needs the Accessibility permission.
            uses_accessibility: bool,
        },
        /// Opens a URL.
        OpenUrl {
            /// An absolute URL.
            value: String,
        },
        /// Opens a folder.
        OpenFolder {
            /// The absolute path of the folder. On macOS, it can start with `~`.
            value: String,
        },
        /// Launches an application.
        LaunchApplication {
            /// On macOS, the name, bundle identifier or `.app` path of the application. On Windows,
            /// the absolute path of an `.exe` file.
            value: String,
        },
        /// Runs a shortcut from the macOS Shortcuts app.
        RunShortcut {
            /// The name of the shortcut.
            value: String,
        },
        /// Hides the frontmost application.
        HideFrontmostApplication {},
        /// Asks the frontmost application to quit.
        TerminateFrontmostApplication {},
        /// Locks the Windows session.
        LockSession {},
        /// Shows or restores the Windows desktop.
        ToggleDesktop {},
        /// Runs the macOS `screencapture` tool.
        ScreenCapture {
            /// The arguments for the tool.
            arguments: Vec<String>,
        },
        /// Moves and resizes the focused window.
        WindowPlacement {
            /// Where to place it.
            request: PlacementRequest,
        },
        /// Moves the focused window to another display.
        WindowMove {
            /// Which display to move to.
            request: MoveRequest,
        },
        /// Minimizes the focused window.
        WindowMinimize {},
        /// Asks the focused window to close.
        WindowClose {},
        /// Enters or leaves full screen for the focused window.
        WindowToggleFullScreen {},
        /// Reports invalid input. It has no effect on the desktop.
        InvalidInput {
            /// A diagnostic message.
            message: String,
        },
    }
}
impl Method {
    /// The permissions that this instruction needs on `platform`.
    pub fn permissions(&self, platform: Platform) -> BTreeSet<Permission> {
        self.permission_hints(platform)
            .iter()
            .map(|hint| hint.permission)
            .collect()
    }
    pub(crate) fn permission_hints(&self, platform: Platform) -> &'static [PermissionHint] {
        const ACCESSIBILITY: PermissionHint = PermissionHint {
            permission: Permission::Accessibility,
            reason: PermissionReason::Accessibility,
        };
        const AUTOMATION: PermissionHint = PermissionHint {
            permission: Permission::Automation,
            reason: PermissionReason::AutomationAppleEvents,
        };
        if platform == Platform::Windows {
            return &[];
        }
        match self {
            Self::KeyEvent { .. }
            | Self::MacosEditingKey { .. }
            | Self::SystemKey { .. }
            | Self::KeyboardShortcut { .. } => &[PermissionHint {
                reason: PermissionReason::AccessibilityKeyEvent,
                ..ACCESSIBILITY
            }],
            Self::WindowPlacement { .. }
            | Self::WindowMove { .. }
            | Self::WindowMinimize {}
            | Self::WindowClose {}
            | Self::WindowToggleFullScreen {} => &[PermissionHint {
                reason: PermissionReason::AccessibilityWindowing,
                ..ACCESSIBILITY
            }],
            Self::AppleScript {
                uses_accessibility: true,
                ..
            } => &[ACCESSIBILITY, AUTOMATION],
            Self::AppleScript { .. } => &[AUTOMATION],
            Self::ScreenCapture { .. } => &[PermissionHint {
                permission: Permission::ScreenRecording,
                reason: PermissionReason::ScreenRecordingCapture,
            }],
            _ => &[],
        }
    }
}
crate::serde_object::object_serde! {
    "Step";
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    /// One way to perform the action of a plan.
    #[derive(Debug, Clone, PartialEq, Serialize)]
    pub struct Step {
        /// The instruction.
        pub method: Method,
        /// Whether this is a substitute for the steps before it, and not the usual way.
        #[serde(default)]
        pub is_fallback: bool,
    }
}
impl Step {
    fn primary(method: Method) -> Self {
        Self {
            method,
            is_fallback: false,
        }
    }
    fn fallback(method: Method) -> Self {
        Self {
            method,
            is_fallback: true,
        }
    }
}
crate::serde_object::object_serde! {
    "PermissionSet";
    #[serde(deny_unknown_fields)]
    /// The permissions that a plan needs.
    #[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
    pub struct PermissionSet {
        /// Permissions that the primary steps need.
        pub primary: BTreeSet<Permission>,
        /// Permissions that the fallback steps need.
        pub fallback: BTreeSet<Permission>,
    }
}
/// Why an instruction needs a permission.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
#[serde(rename_all = "kebab-case")]
pub enum PermissionReason {
    /// To use the Accessibility API.
    Accessibility,
    /// To send key events.
    AccessibilityKeyEvent,
    /// To control windows.
    AccessibilityWindowing,
    /// To send Apple events.
    AutomationAppleEvents,
    /// To capture the screen.
    ScreenRecordingCapture,
}
crate::serde_object::object_serde! {
    "PermissionHint";
    #[serde(deny_unknown_fields)]
    /// A permission with the reason for it.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize)]
    pub struct PermissionHint {
        /// The permission.
        pub permission: Permission,
        /// Why it is needed.
        pub reason: PermissionReason,
    }
}
crate::serde_object::object_serde! {
    "PlanMetadata";
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    /// What the steps of a plan need.
    #[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
    pub struct PlanMetadata {
        /// Whether the plan has steps and all of them have valid input.
        pub is_executable: bool,
        /// Every permission that the steps need.
        pub permissions: PermissionSet,
        /// Each needed permission once, with the reason for it.
        pub hints: Vec<PermissionHint>,
    }
}
impl PlanMetadata {
    fn for_steps(steps: &[Step], platform: Platform) -> Self {
        let mut result = Self {
            is_executable: !steps.is_empty()
                && steps
                    .iter()
                    .all(|step| !matches!(step.method, Method::InvalidInput { .. })),
            ..Self::default()
        };
        for step in steps {
            let PermissionSet { primary, fallback } = &mut result.permissions;
            let (current, other) = if step.is_fallback {
                (fallback, primary)
            } else {
                (primary, fallback)
            };
            for hint in step.method.permission_hints(platform) {
                if current.insert(hint.permission) && !other.contains(&hint.permission) {
                    result.hints.push(hint.clone());
                }
            }
        }
        result
    }
}
/// The ways to perform one action on one platform.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Plan {
    /// The platform that the plan is for.
    pub platform: Platform,
    /// The steps to try in order, up to the first one that succeeds. No steps means that the
    /// platform does not support the action.
    pub steps: Vec<Step>,
    /// What the steps need.
    #[serde(flatten)]
    pub metadata: PlanMetadata,
}
impl Plan {
    /// Plans a request for `platform`.
    pub fn for_action(action: &ActionRequest, platform: Platform) -> Self {
        Self::with_metadata(
            Self::action_steps(action.kind(), action.input(), platform),
            platform,
        )
    }

    pub(crate) fn action_steps(
        kind: ActionKind,
        input: Option<&ActionInput>,
        platform: Platform,
    ) -> Vec<Step> {
        match resolve_action(kind, input, platform) {
            Ok(Instruction::Native(method)) => vec![Step::primary(method)],
            Ok(Instruction::Text(kind, value)) => {
                vec![Step::primary(kind.method(value.into_owned()))]
            }
            Ok(Instruction::Deferred(build)) => build(),
            Err(ActionRejection::Unsupported) => Vec::new(),
            Err(ActionRejection::Invalid(message)) => vec![Step::primary(invalid(message))],
        }
    }

    /// Whether `platform` supports the action and its input. This does not build a plan.
    pub fn is_action_executable(action: &ActionRequest, platform: Platform) -> bool {
        resolve_action(action.kind(), action.input(), platform).is_ok()
    }
    /// Plans an action with an example input, to show its steps and permissions before the user
    /// has entered one.
    pub fn for_kind(kind: ActionKind, platform: Platform) -> Self {
        let windows_path = match (kind, platform) {
            (ActionKind::LaunchApplication, Platform::Windows) => Some(r"C:\Windows\notepad.exe"),
            (ActionKind::OpenFolder, Platform::Windows) => Some(r"C:\Windows"),
            _ => None,
        }
        .map(|path| ActionInput::String(path.into()));
        let input = windows_path.as_ref().or(kind.sample_input());
        Self::with_metadata(Self::action_steps(kind, input, platform), platform)
    }
    /// Creates a plan from your own steps. The steps are alternatives, as in [`Plan::steps`].
    ///
    /// Text is trimmed and a [`Method::KeyboardShortcut`] is resolved. Invalid input becomes
    /// [`Method::InvalidInput`]. A plan with a method of another platform has no steps.
    pub fn from_steps(steps: Vec<Step>, platform: Platform) -> Self {
        Self::with_metadata(Self::normalize_steps(steps, platform), platform)
    }
    pub(crate) fn normalize_steps(mut steps: Vec<Step>, platform: Platform) -> Vec<Step> {
        for step in &mut steps {
            let (kind, value) = match &mut step.method {
                Method::KeyboardShortcut { value } => {
                    step.method = match resolve_keyboard_shortcut(value, platform) {
                        Ok(method) => method,
                        Err(ActionRejection::Invalid(message)) => invalid(message),
                        Err(ActionRejection::Unsupported) => return Vec::new(),
                    };
                    continue;
                }
                // Reject a wrong target or a Windows Function chord before any earlier step runs.
                Method::WindowsPhysicalKey { modifiers, .. }
                    if platform != Platform::Windows
                        || modifiers.contains(ModifierFlags::FUNCTION) =>
                {
                    return Vec::new();
                }
                Method::LockSession {} | Method::ToggleDesktop {}
                    if platform != Platform::Windows =>
                {
                    return Vec::new();
                }
                Method::MacosEditingKey { .. }
                | Method::AppleScript { .. }
                | Method::RunShortcut { .. }
                | Method::HideFrontmostApplication {}
                | Method::TerminateFrontmostApplication {}
                | Method::ScreenCapture { .. }
                | Method::WindowToggleFullScreen {}
                    if platform != Platform::Macos =>
                {
                    return Vec::new();
                }
                Method::MacosEditingKey { letter, .. } if !letter.is_ascii_lowercase() => {
                    step.method = invalid("Invalid lowercase macOS editing key");
                    continue;
                }
                Method::WindowPlacement { request } => {
                    *request = request.normalized();
                    continue;
                }
                Method::OpenUrl { value } => (TextMethod::OpenUrl, value),
                Method::OpenFolder { value } => (TextMethod::OpenFolder, value),
                Method::LaunchApplication { value } => (TextMethod::LaunchApplication, value),
                Method::RunShortcut { value } => (TextMethod::RunShortcut, value),
                _ => continue,
            };
            match kind.normalized(value, platform) {
                Ok(Cow::Borrowed(trimmed)) => {
                    if trimmed.len() != value.len() {
                        *value = trimmed.to_owned();
                    }
                }
                Ok(Cow::Owned(normalized)) => *value = normalized,
                Err(message) => step.method = invalid(message),
            }
        }
        steps
    }

    fn with_metadata(steps: Vec<Step>, platform: Platform) -> Self {
        let metadata = PlanMetadata::for_steps(&steps, platform);
        Self {
            platform,
            steps,
            metadata,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ActionRejection {
    Unsupported,
    Invalid(&'static str),
}

pub(crate) fn supports_action(
    kind: ActionKind,
    input: Option<&ActionInput>,
    platform: Platform,
) -> bool {
    !matches!(
        resolve_action(kind, input, platform),
        Err(ActionRejection::Unsupported)
    )
}

pub(crate) fn check_text_action(
    kind: ActionKind,
    value: &str,
    platform: Platform,
) -> Result<(), ActionRejection> {
    resolve_text_action(kind, value, platform).map(|_| ())
}

#[derive(Clone, Copy)]
enum TextMethod {
    OpenUrl,
    OpenFolder,
    LaunchApplication,
    RunShortcut,
}

impl TextMethod {
    fn normalized(self, value: &str, platform: Platform) -> Result<Cow<'_, str>, &'static str> {
        if let Self::OpenUrl = self {
            return executable_url(value)
                .map(|url| Cow::Owned(url.into()))
                .ok_or("Invalid absolute URL");
        }
        let value = value.trim();
        if value.is_empty() || value.contains('\0') {
            return Err("Invalid workspace or shortcut input");
        }
        match (self, platform) {
            (Self::OpenFolder, Platform::Macos) if !value.starts_with(['/', '~']) => {
                Err("A folder needs an absolute path")
            }
            (Self::OpenFolder, Platform::Windows) if !is_absolute_windows_path(value) => {
                Err("A folder needs an absolute path")
            }
            (Self::LaunchApplication, Platform::Windows)
                if !is_absolute_windows_path(value)
                    || !value.to_ascii_lowercase().ends_with(".exe") =>
            {
                Err("An application needs the absolute path of an .exe file")
            }
            _ => Ok(Cow::Borrowed(value)),
        }
    }

    fn method(self, value: String) -> Method {
        match self {
            Self::OpenUrl => Method::OpenUrl { value },
            Self::OpenFolder => Method::OpenFolder { value },
            Self::LaunchApplication => Method::LaunchApplication { value },
            Self::RunShortcut => Method::RunShortcut { value },
        }
    }
}

/// Plans are also made on other platforms, so this cannot use `std::path`.
fn is_absolute_windows_path(value: &str) -> bool {
    match value.as_bytes() {
        [b'\\' | b'/', b'\\' | b'/', ..] => true,
        [drive, b':', b'\\' | b'/', ..] => drive.is_ascii_alphabetic(),
        _ => false,
    }
}

fn invalid(message: &'static str) -> Method {
    Method::InvalidInput {
        message: message.into(),
    }
}

fn key(code: u16, modifiers: ModifierFlags) -> Method {
    Method::KeyEvent {
        key_code: code,
        modifiers,
    }
}

fn resolve_keyboard_shortcut(value: &str, platform: Platform) -> Result<Method, ActionRejection> {
    const INVALID: ActionRejection =
        ActionRejection::Invalid("Invalid keyboard shortcut for the target platform");
    let stroke = crate::parse_shortcut(value).ok_or(INVALID)?;
    match platform {
        Platform::Macos => macos_key_code(stroke.usage)
            .map(|code| key(code, stroke.modifiers))
            .ok_or(INVALID),
        Platform::Windows if stroke.modifiers.contains(ModifierFlags::FUNCTION) => {
            Err(ActionRejection::Unsupported)
        }
        Platform::Windows => Ok(Method::WindowsPhysicalKey {
            usage: stroke.usage,
            modifiers: stroke.modifiers,
        }),
    }
}

fn editing_letter(kind: ActionKind) -> Option<u8> {
    Some(match kind {
        ActionKind::Copy => b'c',
        ActionKind::Paste => b'v',
        ActionKind::Cut => b'x',
        ActionKind::Undo | ActionKind::Redo => b'z',
        ActionKind::SelectAll => b'a',
        ActionKind::FindInApp => b'f',
        _ => return None,
    })
}

fn script(source: impl Into<String>, uses_accessibility: bool) -> Method {
    Method::AppleScript {
        source: source.into(),
        launches_system_events: true,
        uses_accessibility,
    }
}
fn pair(source: &str, fallback: Method) -> Vec<Step> {
    vec![
        Step::primary(script(source, true)),
        Step::fallback(fallback),
    ]
}

enum Instruction<'a> {
    Native(Method),
    Text(TextMethod, Cow<'a, str>),
    // Constant, executable steps that only need to be allocated to build a plan.
    Deferred(fn() -> Vec<Step>),
}

fn resolve_action(
    kind: ActionKind,
    input: Option<&ActionInput>,
    platform: Platform,
) -> Result<Instruction<'_>, ActionRejection> {
    use Platform::{Macos, Windows};
    const META: ModifierFlags = ModifierFlags::META;
    const SHIFT: ModifierFlags = ModifierFlags::SHIFT;
    const CONTROL: ModifierFlags = ModifierFlags::CONTROL;
    const FUNCTION: ModifierFlags = ModifierFlags::FUNCTION;

    let one = |method| Ok(Instruction::Native(method));
    let deferred = |build| Ok(Instruction::Deferred(build));
    let mac = platform == Macos;
    if let Some(control) = SystemKey::for_action(kind) {
        let code = if mac {
            Some(control.macos_code())
        } else {
            control.windows_virtual_key()
        };
        return code
            .map(|code| Instruction::Native(Method::SystemKey { code }))
            .ok_or(ActionRejection::Unsupported);
    }
    if let Some(letter) = editing_letter(kind) {
        let redo = kind == ActionKind::Redo;
        return one(if mac {
            Method::MacosEditingKey {
                letter,
                shift: redo,
            }
        } else {
            let virtual_key = if redo {
                b'Y'
            } else {
                letter.to_ascii_uppercase()
            };
            key(u16::from(virtual_key), CONTROL)
        });
    }
    if let Some(input) = input {
        return match input {
            ActionInput::WindowPlacement(request) => {
                one(Method::WindowPlacement { request: *request })
            }
            ActionInput::WindowMove(request) => one(Method::WindowMove { request: *request }),
            ActionInput::String(value) => resolve_text_action(kind, value, platform),
        };
    }
    match (kind, platform) {
        (ActionKind::CloseForegroundWindow, _) => one(Method::WindowClose {}),
        (ActionKind::MinimizeFocusedWindow, _) => one(Method::WindowMinimize {}),
        (ActionKind::ToggleFocusedWindowFullScreen, Macos) => {
            one(Method::WindowToggleFullScreen {})
        }
        (ActionKind::HideFrontmostApplication, Macos) => one(Method::HideFrontmostApplication {}),
        (ActionKind::QuitFrontmostApplication, Macos) => {
            one(Method::TerminateFrontmostApplication {})
        }
        (ActionKind::ShowWindowOverview, Windows) => one(key(0x09, META)),
        (ActionKind::ShowWindowOverview, Macos) => deferred(|| {
            vec![
                Step::primary(Method::LaunchApplication {
                    value: "com.apple.exposelauncher".into(),
                }),
                Step::fallback(key(126, CONTROL)),
            ]
        }),
        (ActionKind::ShowDesktop, Windows) => one(Method::ToggleDesktop {}),
        (ActionKind::ShowDesktop, Macos) => deferred(|| {
            pair(
                "tell application \"System Events\" to key code 103",
                key(103, FUNCTION),
            )
        }),
        (ActionKind::LockScreen, Windows) => one(Method::LockSession {}),
        (ActionKind::LockScreen, Macos) => deferred(|| {
            pair(
                "tell application \"System Events\" to keystroke \"q\" using {control down, command down}",
                key(12, META | CONTROL),
            )
        }),
        (ActionKind::SwitchToNextVirtualDesktop, Windows) => one(key(0x27, META | CONTROL)),
        (ActionKind::SwitchToNextVirtualDesktop, Macos) => deferred(|| {
            pair(
                "tell application \"System Events\" to key code 124 using control down",
                key(124, CONTROL),
            )
        }),
        (ActionKind::SwitchToPreviousVirtualDesktop, Windows) => one(key(0x25, META | CONTROL)),
        (ActionKind::SwitchToPreviousVirtualDesktop, Macos) => deferred(|| {
            pair(
                "tell application \"System Events\" to key code 123 using control down",
                key(123, CONTROL),
            )
        }),
        (ActionKind::MissionControlAppExpose, Macos) => deferred(|| {
            pair(
                "tell application \"System Events\" to key code 125 using control down",
                key(125, CONTROL),
            )
        }),
        (ActionKind::SleepSystem, Macos) => deferred(|| {
            vec![Step::primary(script(
                "tell application \"System Events\" to sleep",
                false,
            ))]
        }),
        (ActionKind::ToggleAppearance, Macos) => deferred(|| {
            vec![Step::primary(script(
                "tell application \"System Events\"\n    tell appearance preferences\n        set dark mode to not dark mode\n    end tell\nend tell",
                false,
            ))]
        }),
        (ActionKind::ShowNotificationCenter, Windows) => one(key(0x4e, META)),
        // An ordinary F8 key event can trigger an unrelated shortcut in the frontmost app.
        (ActionKind::ShowNotificationCenter, Macos) => deferred(|| {
            vec![Step::primary(script(
                "tell application \"System Events\"\n    try\n        click menu bar item 1 of menu bar 1 of application process \"NotificationCenter\"\n    on error\n        try\n            click menu bar item 1 of menu bar 1 of application process \"ControlCenter\"\n        on error\n            key code 160\n        end try\n    end try\nend tell",
                true,
            ))]
        }),
        (ActionKind::CaptureScreenFull, Windows) => one(key(0x2c, META)),
        (ActionKind::CaptureScreenFull, Macos) => deferred(|| {
            vec![Step::primary(Method::ScreenCapture {
                arguments: vec!["-p".into(), "-x".into()],
            })]
        }),
        (ActionKind::CaptureScreenSelection, Windows) => one(key(0x53, META | SHIFT)),
        (ActionKind::CaptureScreenSelection, Macos) => deferred(|| {
            vec![Step::primary(Method::ScreenCapture {
                arguments: vec!["-p".into(), "-i".into()],
            })]
        }),
        (ActionKind::CaptureScreenWindow, Macos) => deferred(|| {
            vec![Step::primary(Method::ScreenCapture {
                arguments: vec!["-p".into(), "-i".into(), "-W".into()],
            })]
        }),
        _ => Err(ActionRejection::Unsupported),
    }
}

fn resolve_text_action(
    kind: ActionKind,
    value: &str,
    platform: Platform,
) -> Result<Instruction<'_>, ActionRejection> {
    let method = match kind {
        ActionKind::KeyboardShortcut => {
            return resolve_keyboard_shortcut(value, platform).map(Instruction::Native);
        }
        ActionKind::OpenURL => TextMethod::OpenUrl,
        ActionKind::OpenFolder => TextMethod::OpenFolder,
        ActionKind::LaunchApplication => TextMethod::LaunchApplication,
        ActionKind::RunShortcut if platform == Platform::Macos => TextMethod::RunShortcut,
        _ => return Err(ActionRejection::Unsupported),
    };
    let value = method
        .normalized(value, platform)
        .map_err(ActionRejection::Invalid)?;
    Ok(Instruction::Text(method, value))
}

fn executable_url(value: &str) -> Option<url::Url> {
    let value = value.trim();
    if value.chars().any(char::is_control) {
        return None;
    }
    let parsed = url::Url::parse(value).ok()?;
    if matches!(parsed.scheme(), "http" | "https") {
        // Reject repaired hostless/backslash HTTP forms before OS-specific URL bridges.
        let authority = value.split_once(':')?.1.strip_prefix("//")?;
        if authority.is_empty()
            || authority.starts_with('/')
            || value.contains('\\')
            || !parsed.has_host()
        {
            return None;
        }
    }
    Some(parsed)
}
