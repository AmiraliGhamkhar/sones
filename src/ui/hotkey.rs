//! Global start/stop hotkey description.
//!
//! The hotkey is configured as text (`ui.hotkey = "Ctrl+Alt+Space"`) and
//! parsed here into modifier flags plus a Win32 virtual-key code. Parsing
//! is platform independent so it is unit-tested on every target; only the
//! registration (`RegisterHotKey`) is Windows specific.

use std::fmt;

/// Default global hotkey: Ctrl+Alt+Space.
pub const DEFAULT_HOTKEY: &str = "Ctrl+Alt+Space";

/// A parsed global hotkey.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hotkey {
    /// Control modifier.
    pub ctrl: bool,
    /// Alt modifier.
    pub alt: bool,
    /// Shift modifier.
    pub shift: bool,
    /// Windows-logo modifier.
    pub win: bool,
    /// Win32 virtual-key code of the non-modifier key.
    pub vk: u16,
}

/// Why a hotkey string was rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotkeyError {
    /// The string was empty.
    Empty,
    /// A token is not a known modifier or key name.
    UnknownKey(String),
    /// No non-modifier key, or more than one.
    NeedsExactlyOneKey,
    /// At least one of Ctrl, Alt or Win is required so that plain typing
    /// can never trigger dictation.
    NeedsModifier,
}

impl fmt::Display for HotkeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HotkeyError::Empty => write!(f, "hotkey is empty"),
            HotkeyError::UnknownKey(k) => write!(f, "unknown hotkey key: {k}"),
            HotkeyError::NeedsExactlyOneKey => {
                write!(f, "hotkey needs exactly one non-modifier key")
            }
            HotkeyError::NeedsModifier => {
                write!(f, "hotkey needs at least one of Ctrl, Alt or Win")
            }
        }
    }
}

impl std::error::Error for HotkeyError {}

fn key_code(token: &str) -> Option<u16> {
    let upper = token.to_ascii_uppercase();
    let bytes = upper.as_bytes();
    if bytes.len() == 1 && (bytes[0].is_ascii_uppercase() || bytes[0].is_ascii_digit()) {
        return Some(u16::from(bytes[0]));
    }
    if let Some(n) = upper.strip_prefix('F') {
        if let Ok(n) = n.parse::<u16>() {
            if (1..=24).contains(&n) {
                return Some(0x70 + n - 1);
            }
        }
    }
    Some(match upper.as_str() {
        "SPACE" => 0x20,
        "ENTER" | "RETURN" => 0x0D,
        "TAB" => 0x09,
        "ESC" | "ESCAPE" => 0x1B,
        "INSERT" | "INS" => 0x2D,
        "HOME" => 0x24,
        "END" => 0x23,
        "PAUSE" => 0x13,
        "SCROLLLOCK" => 0x91,
        _ => return None,
    })
}

impl Hotkey {
    /// Parse `"Ctrl+Alt+Space"`-style text. Case-insensitive; `Control`,
    /// `Win`/`Super`/`Meta` are accepted aliases.
    pub fn parse(text: &str) -> Result<Self, HotkeyError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(HotkeyError::Empty);
        }
        let mut hotkey = Hotkey {
            ctrl: false,
            alt: false,
            shift: false,
            win: false,
            vk: 0,
        };
        let mut keys = 0;
        for raw in text.split('+') {
            let token = raw.trim();
            match token.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => hotkey.ctrl = true,
                "alt" => hotkey.alt = true,
                "shift" => hotkey.shift = true,
                "win" | "super" | "meta" => hotkey.win = true,
                "" => return Err(HotkeyError::UnknownKey(String::new())),
                _ => {
                    hotkey.vk = key_code(token)
                        .ok_or_else(|| HotkeyError::UnknownKey(token.to_string()))?;
                    keys += 1;
                }
            }
        }
        if keys != 1 {
            return Err(HotkeyError::NeedsExactlyOneKey);
        }
        if !(hotkey.ctrl || hotkey.alt || hotkey.win) {
            return Err(HotkeyError::NeedsModifier);
        }
        Ok(hotkey)
    }

    /// `RegisterHotKey` modifier flags (`MOD_ALT`=1, `MOD_CONTROL`=2,
    /// `MOD_SHIFT`=4, `MOD_WIN`=8) plus `MOD_NOREPEAT`=0x4000 so that a
    /// held key does not toggle dictation repeatedly.
    pub fn win32_modifiers(&self) -> u32 {
        let mut m = 0x4000;
        if self.alt {
            m |= 0x1;
        }
        if self.ctrl {
            m |= 0x2;
        }
        if self.shift {
            m |= 0x4;
        }
        if self.win {
            m |= 0x8;
        }
        m
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_parses_to_ctrl_alt_space() {
        let h = Hotkey::parse(DEFAULT_HOTKEY).unwrap();
        assert!(h.ctrl && h.alt && !h.shift && !h.win);
        assert_eq!(h.vk, 0x20);
        assert_eq!(h.win32_modifiers(), 0x4000 | 0x1 | 0x2);
    }

    #[test]
    fn letters_digits_and_function_keys() {
        assert_eq!(Hotkey::parse("ctrl+shift+d").unwrap().vk, u16::from(b'D'));
        assert_eq!(Hotkey::parse("Alt+7").unwrap().vk, u16::from(b'7'));
        assert_eq!(Hotkey::parse("Win+F9").unwrap().vk, 0x78);
        assert_eq!(Hotkey::parse(" Control + F24 ").unwrap().vk, 0x87);
    }

    #[test]
    fn rejects_unsafe_or_malformed_hotkeys() {
        assert_eq!(Hotkey::parse(""), Err(HotkeyError::Empty));
        assert_eq!(Hotkey::parse("Shift+A"), Err(HotkeyError::NeedsModifier));
        assert_eq!(Hotkey::parse("A"), Err(HotkeyError::NeedsModifier));
        assert_eq!(
            Hotkey::parse("Ctrl+Alt"),
            Err(HotkeyError::NeedsExactlyOneKey)
        );
        assert_eq!(
            Hotkey::parse("Ctrl+A+B"),
            Err(HotkeyError::NeedsExactlyOneKey)
        );
        assert!(matches!(
            Hotkey::parse("Ctrl+Banana"),
            Err(HotkeyError::UnknownKey(_))
        ));
        assert!(matches!(
            Hotkey::parse("Ctrl++A"),
            Err(HotkeyError::UnknownKey(_))
        ));
        assert!(matches!(
            Hotkey::parse("Ctrl+F25"),
            Err(HotkeyError::UnknownKey(_))
        ));
    }
}
