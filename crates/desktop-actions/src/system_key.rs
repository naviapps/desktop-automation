use crate::ActionKind;

/// A media, volume or brightness key. Its codes are not those of ordinary keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemKey {
    /// Raise the volume.
    VolumeUp,
    /// Lower the volume.
    VolumeDown,
    /// Mute or unmute.
    ToggleAudioMute,
    /// Play or pause.
    PlayPause,
    /// Next track.
    Next,
    /// Previous track.
    Previous,
    /// Raise the display brightness.
    BrightnessUp,
    /// Lower the display brightness.
    BrightnessDown,
}
impl SystemKey {
    /// The key for an action, or `None` if the action is not a system key.
    pub fn for_action(kind: ActionKind) -> Option<Self> {
        Some(match kind {
            ActionKind::VolumeUp => Self::VolumeUp,
            ActionKind::VolumeDown => Self::VolumeDown,
            ActionKind::ToggleAudioMute => Self::ToggleAudioMute,
            ActionKind::MediaPlayPause => Self::PlayPause,
            ActionKind::MediaNext => Self::Next,
            ActionKind::MediaPrevious => Self::Previous,
            ActionKind::BrightnessUp => Self::BrightnessUp,
            ActionKind::BrightnessDown => Self::BrightnessDown,
            _ => return None,
        })
    }
    /// The `NX_KEYTYPE_*` value for a system-defined event on macOS. It is not a virtual key code.
    pub fn macos_code(self) -> u16 {
        match self {
            Self::VolumeUp => 0,
            Self::VolumeDown => 1,
            Self::ToggleAudioMute => 7,
            Self::PlayPause => 16,
            Self::Next => 17,
            Self::Previous => 18,
            Self::BrightnessUp => 2,
            Self::BrightnessDown => 3,
        }
    }
    /// The `VK_VOLUME_*` or `VK_MEDIA_*` virtual key on Windows, or `None` for brightness, which
    /// has no virtual key.
    pub fn windows_virtual_key(self) -> Option<u16> {
        Some(match self {
            Self::VolumeUp => 0xaf,
            Self::VolumeDown => 0xae,
            Self::ToggleAudioMute => 0xad,
            Self::PlayPause => 0xb3,
            Self::Next => 0xb0,
            Self::Previous => 0xb1,
            Self::BrightnessUp | Self::BrightnessDown => return None,
        })
    }
}
