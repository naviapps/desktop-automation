use crate::CodecError;
use serde::{Deserialize, Deserializer, Serialize, de::Error as _};
use std::ops::{BitOr, BitOrAssign};

/// A set of modifier keys with the same meaning on each platform.
///
/// Saved as a number, the sum of the values in the descriptions of the constants.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct ModifierFlags(u16);

impl ModifierFlags {
    /// No modifier keys.
    pub const NONE: Self = Self(0);
    /// Command on macOS and the Windows key on Windows, saved as 1.
    pub const META: Self = Self(1);
    /// Shift, saved as 2.
    pub const SHIFT: Self = Self(2);
    /// Option on macOS and Alt on Windows, saved as 4.
    pub const ALT: Self = Self(4);
    /// Control, saved as 8.
    pub const CONTROL: Self = Self(8);
    /// The function key of a Mac keyboard, saved as 16. Windows has no such modifier.
    pub const FUNCTION: Self = Self(16);

    /// Reads the saved number. It is `None` if the number has an unknown modifier.
    pub const fn from_bits(bits: u16) -> Option<Self> {
        if bits < 32 { Some(Self(bits)) } else { None }
    }

    /// The saved number.
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// Whether the set has every modifier of `other`.
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

impl BitOr for ModifierFlags {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl BitOrAssign for ModifierFlags {
    fn bitor_assign(&mut self, other: Self) {
        *self = *self | other;
    }
}

impl<'de> Deserialize<'de> for ModifierFlags {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_bits(u16::deserialize(deserializer)?)
            .ok_or_else(|| D::Error::custom(CodecError::invalid("Unknown modifier keys.")))
    }
}

/// A key by its position on a US keyboard, not by the character it types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct KeyStroke {
    /// The USB HID usage of the key.
    pub usage: u16,
    /// The modifier keys to hold.
    pub modifiers: ModifierFlags,
}

fn modifier(value: &str) -> Option<ModifierFlags> {
    Some(match value {
        "⌘" | "cmd" | "command" | "meta" | "super" | "win" => ModifierFlags::META,
        "⇧" | "shift" => ModifierFlags::SHIFT,
        "⌥" | "opt" | "option" | "alt" => ModifierFlags::ALT,
        "⌃" | "ctrl" | "control" => ModifierFlags::CONTROL,
        "fn" | "function" => ModifierFlags::FUNCTION,
        _ => return None,
    })
}
fn insert_modifier(flags: &mut ModifierFlags, flag: ModifierFlags) -> Option<()> {
    if flags.contains(flag) {
        return None;
    }
    *flags |= flag;
    Some(())
}

fn key(value: &str) -> Option<(u16, ModifierFlags)> {
    const NONE: ModifierFlags = ModifierFlags::NONE;
    const SHIFT: ModifierFlags = ModifierFlags::SHIFT;

    if value.len() == 1 {
        let c = value.as_bytes()[0];
        if c.is_ascii_lowercase() {
            return Some((u16::from(c - b'a') + 4, NONE));
        }
        if (b'1'..=b'9').contains(&c) {
            return Some((u16::from(c - b'1') + 0x1e, NONE));
        }
    }
    Some(match value {
        "0" => (0x27, NONE),
        "return" | "enter" | "\u{21a9}" | "\u{21a9}\u{fe0e}" => (0x28, NONE),
        "escape" | "esc" | "⎋" => (0x29, NONE),
        "delete" | "backspace" | "⌫" => (0x2a, NONE),
        "tab" | "⇥" => (0x2b, NONE),
        "space" | "spacebar" => (0x2c, NONE),
        "-" | "minus" => (0x2d, NONE),
        "_" => (0x2d, SHIFT),
        "=" | "equal" | "equals" => (0x2e, NONE),
        "plus" => (0x2e, SHIFT),
        "[" => (0x2f, NONE),
        "{" => (0x2f, SHIFT),
        "]" => (0x30, NONE),
        "}" => (0x30, SHIFT),
        "\\" => (0x31, NONE),
        "|" => (0x31, SHIFT),
        ";" => (0x33, NONE),
        ":" => (0x33, SHIFT),
        "'" => (0x34, NONE),
        "\"" => (0x34, SHIFT),
        "`" => (0x35, NONE),
        "~" => (0x35, SHIFT),
        "," => (0x36, NONE),
        "<" => (0x36, SHIFT),
        "." => (0x37, NONE),
        ">" => (0x37, SHIFT),
        "/" => (0x38, NONE),
        "?" => (0x38, SHIFT),
        "!" => (0x1e, SHIFT),
        "@" => (0x1f, SHIFT),
        "#" => (0x20, SHIFT),
        "$" => (0x21, SHIFT),
        "%" => (0x22, SHIFT),
        "^" => (0x23, SHIFT),
        "&" => (0x24, SHIFT),
        "*" => (0x25, SHIFT),
        "(" => (0x26, SHIFT),
        ")" => (0x27, SHIFT),
        "home" | "↖" => (0x4a, NONE),
        "page-up" | "pageup" | "⇞" => (0x4b, NONE),
        "forward-delete" | "forwarddelete" | "⌦" => (0x4c, NONE),
        "end" | "↘" => (0x4d, NONE),
        "page-down" | "pagedown" | "⇟" => (0x4e, NONE),
        "right" | "→" => (0x4f, NONE),
        "left" | "←" => (0x50, NONE),
        "down" | "↓" => (0x51, NONE),
        "up" | "↑" => (0x52, NONE),
        _ => {
            let f = value.strip_prefix('f')?.parse::<u16>().ok()?;
            if (1..=12).contains(&f) {
                (0x39 + f, NONE)
            } else if (13..=24).contains(&f) {
                (0x68 + f - 13, NONE)
            } else {
                return None;
            }
        }
    })
}

fn separated_key<'a>(
    mut tokens: impl DoubleEndedIterator<Item = &'a str>,
    flags: &mut ModifierFlags,
) -> Option<(u16, ModifierFlags)> {
    let stroke = key(tokens.next_back()?)?;
    for token in tokens {
        insert_modifier(flags, modifier(token)?)?;
    }
    Some(stroke)
}

/// Reads a key combination such as `cmd+shift+k`, `ctrl-page-down` or `⌘⇧K`.
///
/// The key stands for its position on a US keyboard. A symbol that needs Shift there, such as
/// `?`, adds it. Repeated modifiers, unknown names and empty parts give `None`.
pub fn parse_shortcut(value: &str) -> Option<KeyStroke> {
    let normalized = value.trim().to_lowercase();
    let mut rest = normalized.as_str();
    let mut flags = ModifierFlags::NONE;
    loop {
        let (token, remaining) = rest.split_at(rest.chars().next()?.len_utf8());
        let Some(flag) = modifier(token) else {
            break;
        };
        insert_modifier(&mut flags, flag)?;
        rest = remaining;
    }
    rest = rest.trim();
    if flags != ModifierFlags::NONE
        && (rest.starts_with('+')
            || (rest.starts_with('-') && rest != "-" && !rest.starts_with("--")))
    {
        rest = rest[1..].trim();
    }
    let (usage, implied) = if rest.contains('+') {
        separated_key(rest.split('+').map(str::trim), &mut flags)?
    } else if rest.contains(char::is_whitespace) {
        separated_key(rest.split_whitespace(), &mut flags)?
    } else {
        loop {
            if let Some(stroke) = key(rest) {
                break stroke;
            }
            // Try the whole suffix before splitting aliases such as page-down.
            let (token, suffix) = rest.split_once('-')?;
            if suffix == "-" {
                return None; // A doubled delimiter has an empty component.
            }
            insert_modifier(&mut flags, modifier(token)?)?;
            rest = suffix;
        }
    };
    Some(KeyStroke {
        usage,
        modifiers: flags | implied,
    })
}

/// The macOS virtual key code for a USB HID usage, or `None` if macOS has none.
///
/// Both stand for a position on a US keyboard, whatever the current layout types there.
pub fn macos_key_code(usage: u16) -> Option<u16> {
    const LETTERS: [u16; 26] = [
        0x00, 0x0b, 0x08, 0x02, 0x0e, 0x03, 0x05, 0x04, 0x22, 0x26, 0x28, 0x25, 0x2e, 0x2d, 0x1f,
        0x23, 0x0c, 0x0f, 0x01, 0x11, 0x20, 0x09, 0x0d, 0x07, 0x10, 0x06,
    ];
    const DIGITS: [u16; 10] = [0x12, 0x13, 0x14, 0x15, 0x17, 0x16, 0x1a, 0x1c, 0x19, 0x1d];
    const FUNCTIONS: [u16; 20] = [
        0x7a, 0x78, 0x63, 0x76, 0x60, 0x61, 0x62, 0x64, 0x65, 0x6d, 0x67, 0x6f, 0x69, 0x6b, 0x71,
        0x6a, 0x40, 0x4f, 0x50, 0x5a,
    ];
    Some(match usage {
        0x04..=0x1d => LETTERS[(usage - 4) as usize],
        0x1e..=0x27 => DIGITS[(usage - 0x1e) as usize],
        0x3a..=0x45 => FUNCTIONS[(usage - 0x3a) as usize],
        0x68..=0x6f => FUNCTIONS[(usage - 0x68 + 12) as usize],
        0x28 => 0x24,
        0x29 => 0x35,
        0x2a => 0x33,
        0x2b => 0x30,
        0x2c => 0x31,
        0x2d => 0x1b,
        0x2e => 0x18,
        0x2f => 0x21,
        0x30 => 0x1e,
        0x31 => 0x2a,
        0x33 => 0x29,
        0x34 => 0x27,
        0x35 => 0x32,
        0x36 => 0x2b,
        0x37 => 0x2f,
        0x38 => 0x2c,
        0x4a => 0x73,
        0x4b => 0x74,
        0x4c => 0x75,
        0x4d => 0x77,
        0x4e => 0x79,
        0x4f => 0x7c,
        0x50 => 0x7b,
        0x51 => 0x7d,
        0x52 => 0x7e,
        _ => return None,
    })
}
