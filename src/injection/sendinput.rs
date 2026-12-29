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
    let inputs: Vec<INPUT> = events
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
    // SAFETY: the INPUT slice is fully initialised and `cbSize` is size_of::<INPUT>(), as the API requires.
    let inserted = unsafe { SendInput(&inputs, core::mem::size_of::<INPUT>() as i32) };
    if inserted == 0 {
        return Err(RefuseReason::SendInputFailed {
            delivered_units: 0,
            planned_units: planned_units(events),
        });
    }
    // SendInput reports event records, not characters. If it stopped after a
    // key-down, best-effort the matching key-up before returning; otherwise a
    // partial call could leave VK_PACKET logically held. This key-up carries
    // no text, and failure remains visible through the short-delivery report.
    let inserted_count = (inserted as usize).min(inputs.len());
    if inserted_count % 2 == 1 {
        // SAFETY: every element of `inputs` was built as a keyboard INPUT, so the `ki` union field is the initialised one.
        let dangling = unsafe { inputs[inserted_count - 1].Anonymous.ki };
        let release = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0),
                    wScan: dangling.wScan,
                    dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        // SAFETY: the INPUT slice is fully initialised and `cbSize` is size_of::<INPUT>(), as the API requires.
        let _ = unsafe { SendInput(&[release], core::mem::size_of::<INPUT>() as i32) };
    }
    // Partial insertion is reported as a short count (the caller parks the
    // undelivered remainder); complete down/up pairs are counted atomically.
    let units = (inserted_count / 2).min(planned_units(events));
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
    let inputs = vec![
        key(KEYBD_EVENT_FLAGS(0), VK_CONTROL, 0),
        key(KEYBD_EVENT_FLAGS(0), VIRTUAL_KEY(0x56), 0), // 'V'
        key(KEYEVENTF_KEYUP, VIRTUAL_KEY(0x56), 0),
        key(KEYEVENTF_KEYUP, VK_CONTROL, 0),
    ];
    // SAFETY: the INPUT slice is fully initialised and `cbSize` is size_of::<INPUT>(), as the API requires.
    let inserted = unsafe { SendInput(&inputs, core::mem::size_of::<INPUT>() as i32) };
    if inserted as usize != inputs.len() {
        return Err(RefuseReason::ClipboardUnavailable {
            detail: format!("Ctrl+V SendInput inserted {inserted} of 4 events"),
        });
    }
    Ok(())
}

/// Synthesize `count` Backspace presses (streaming correction of text
/// Sones itself just typed). Returns the number of complete presses.
///
/// Refuses without sending anything while a modifier key (Shift, Ctrl,
/// Alt, Win) is physically held: Ctrl+Backspace would delete whole words
/// and Alt/Win combinations can trigger shortcuts.
pub fn send_backspaces(count: usize) -> Result<usize, RefuseReason> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_BACK, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
    };

    if count == 0 {
        return Ok(0);
    }
    let held = [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN]
        .iter()
        // SAFETY: plain query of a virtual-key code; no preconditions.
        .any(|vk| (unsafe { GetAsyncKeyState(i32::from(vk.0)) } as u16) & 0x8000 != 0);
    if held {
        return Err(RefuseReason::SendInputFailed {
            delivered_units: 0,
            planned_units: count,
        });
    }
    let key = |flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VK_BACK,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let mut inputs = Vec::with_capacity(count * 2);
    for _ in 0..count {
        inputs.push(key(KEYBD_EVENT_FLAGS(0)));
        inputs.push(key(KEYEVENTF_KEYUP));
    }
    // SAFETY: the INPUT slice is fully initialised and `cbSize` is size_of::<INPUT>(), as the API requires.
    let inserted = unsafe { SendInput(&inputs, core::mem::size_of::<INPUT>() as i32) } as usize;
    if inserted % 2 == 1 {
        // Never leave Backspace logically held.
        // SAFETY: the INPUT slice is fully initialised and `cbSize` is size_of::<INPUT>(), as the API requires.
        let _ = unsafe {
            SendInput(
                &[key(KEYEVENTF_KEYUP)],
                core::mem::size_of::<INPUT>() as i32,
            )
        };
    }
    if inserted == 0 {
        return Err(RefuseReason::SendInputFailed {
            delivered_units: 0,
            planned_units: count,
        });
    }
    Ok((inserted / 2).min(count))
}
