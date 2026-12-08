//! Unicode `SendInput` delivery (requirement 9; Windows only).
//!
//! Each planned [`UnicodeEvent`] becomes one `KEYBDINPUT` with
//! `KEYEVENTF_UNICODE` (down) or `KEYEVENTF_UNICODE | KEYEVENTF_KEYUP`
//! (up). Surrogate halves are sent as plain code units, so Persian text and
//! non-BMP characters take exactly the same path as ASCII.
//!
//! `SendInput` delivers to the *current* input destination — callers must
//! revalidate the captured target first (the [`Injector`] does).

use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, SendInput, VIRTUAL_KEY,
};

use crate::injection::RefuseReason;
use crate::injection::unicode::{UnicodeEvent, planned_units};

/// Deliver Unicode events; returns the number of complete UTF-16 units
/// delivered (each unit is one down+up pair).
///
/// `SendInput` reports how many *events* were inserted; a shortfall is
/// surfaced as [`RefuseReason::SendInputFailed`] with the partial count so
/// the caller can park the undelivered remainder (requirement 16).
pub fn send_unicode_events(events: &[UnicodeEvent]) -> Result<usize, RefuseReason> {
    let mut inputs: Vec<INPUT> = events
        .iter()
        .map(|event| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0),
                    wScan: event.unit,
                    dwFlags: if event.key_up {
                        KEYEVENTF_UNICODE | KEYEVENTF_KEYUP
                    } else {
                        KEYEVENTF_UNICODE
                    },
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        })
        .collect();
    if inputs.is_empty() {
        return Ok(0);
    }
    let planned = inputs.len();
    let inserted = unsafe { SendInput(&mut inputs, core::mem::size_of::<INPUT>() as i32) };
    if inserted == 0 {
        return Err(RefuseReason::SendInputFailed {
            delivered_units: 0,
            planned_units: planned_units(events),
        });
    }
    // Partial insertion is reported as a short count (the caller parks the
    // undelivered remainder); pairs are kept atomic by rounding down.
    let units = (inserted as usize / 2).min(planned_units(events));
    debug_assert!(inserted as usize <= planned);
    Ok(units)
}

/// Synthesize Ctrl+V for the controlled clipboard fallback (requirement 11).
///
/// Virtual-key events (not Unicode) so the focused edit control treats them
/// as a real paste shortcut.
pub fn send_ctrl_v() -> Result<(), RefuseReason> {
    use windows::Win32::UI::Input::KeyboardAndMouse::VK_CONTROL;

    let key = |flags: KEYBD_EVENT_FLAGS, vk: VIRTUAL_KEY, scan: u16| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let mut inputs = vec![
        key(KEYBD_EVENT_FLAGS(0), VK_CONTROL, 0),
        key(KEYBD_EVENT_FLAGS(0), VIRTUAL_KEY(0x56), 0), // 'V'
        key(KEYEVENTF_KEYUP, VIRTUAL_KEY(0x56), 0),
        key(KEYEVENTF_KEYUP, VK_CONTROL, 0),
    ];
    let inserted = unsafe { SendInput(&mut inputs, core::mem::size_of::<INPUT>() as i32) };
    if inserted as usize != inputs.len() {
        return Err(RefuseReason::ClipboardUnavailable {
            detail: format!("Ctrl+V SendInput inserted {inserted} of 4 events"),
        });
    }
    Ok(())
}
