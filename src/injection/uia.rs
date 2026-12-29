//! UI Automation inspection of the focused element (Windows only).
//!
//! Used by [`crate::injection::focus::query_current`] for windows of *other*
//! processes: it reports the element's runtime id (the control fingerprint
//! that tells two fields of one browser page apart), `IsPassword`, and
//! whether the element is editable (ValuePattern / TextPattern read-only
//! state, enabled, keyboard-focusable).
//!
//! Threading: one `IUIAutomation` client per thread, created lazily after
//! `CoInitializeEx(COINIT_MULTITHREADED)`. A thread that is already STA
//! (`RPC_E_CHANGED_MODE`) keeps its apartment; UI Automation works there
//! too. COM stays initialized for the thread's lifetime. Connection and
//! transaction timeouts (`IUIAutomation2`) keep a hung target application
//! from blocking dictation.
//!
//! Every failure reads as "no UI Automation facts"; callers then fall back
//! to the classic Win32 checks, which refuse unknown controls (fail
//! closed). No element text is ever read.

use std::cell::RefCell;
use std::collections::HashSet;
use std::time::Duration;

use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, SAFEARRAY,
};
use windows::Win32::System::Ole::{
    SafeArrayAccessData, SafeArrayDestroy, SafeArrayGetLBound, SafeArrayGetUBound,
    SafeArrayUnaccessData,
};
use windows::Win32::System::Variant::{VARIANT, VT_BOOL, VariantClear};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationElement,
    IUIAutomationTextPattern, IUIAutomationValuePattern, UIA_IsReadOnlyAttributeId,
    UIA_TextPatternId, UIA_ValuePatternId,
};
use windows::core::Interface;

use crate::injection::UiaFacts;

/// UIA connection timeout (ms): how long to wait for a provider to answer.
const CONNECTION_TIMEOUT_MS: u32 = 1000;
/// UIA transaction timeout (ms): how long one property/pattern call may run.
const TRANSACTION_TIMEOUT_MS: u32 = 1500;
/// Browser engines build their accessibility tree on the first UI
/// Automation contact: the first queries of a process may still report the
/// page instead of the focused field. Retries for a process seen the first
/// time on this thread.
const WARMUP_ATTEMPTS: usize = 4;
/// Pause between warm-up attempts.
const WARMUP_PAUSE: Duration = Duration::from_millis(75);

/// The focused element as UI Automation reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FocusedElement {
    /// Runtime id joined with `.` (empty when unavailable).
    pub element_id: String,
    /// Password / editability facts.
    pub facts: UiaFacts,
}

thread_local! {
    /// `None` = not tried yet; `Some(None)` = unavailable on this thread.
    static CLIENT: RefCell<Option<Option<IUIAutomation>>> = const { RefCell::new(None) };
    /// Processes whose accessibility tree was already warmed up.
    static WARMED: RefCell<HashSet<u32>> = RefCell::new(HashSet::new());
}

fn create_client() -> Option<IUIAutomation> {
    // SAFETY: COM is initialised for this thread (an existing apartment is accepted) before the instance is created; it is then used only on this thread.
    unsafe {
        let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        if hr.is_err() && hr != RPC_E_CHANGED_MODE {
            tracing::warn!(hresult = hr.0, "COM init failed; UI Automation unavailable");
            return None;
        }
        let automation: IUIAutomation =
            match CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) {
                Ok(client) => client,
                Err(_) => match CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) {
                    Ok(client) => client,
                    Err(err) => {
                        tracing::warn!(error = %err, "UI Automation client unavailable");
                        return None;
                    }
                },
            };
        if let Ok(v2) = automation.cast::<IUIAutomation2>() {
            let _ = v2.SetConnectionTimeout(CONNECTION_TIMEOUT_MS);
            let _ = v2.SetTransactionTimeout(TRANSACTION_TIMEOUT_MS);
        }
        Some(automation)
    }
}

fn client() -> Option<IUIAutomation> {
    CLIENT.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            *slot = Some(create_client());
        }
        slot.as_ref().and_then(Clone::clone)
    })
}

/// True for window classes of browser/Chromium/Electron engines whose
/// accessibility tree is built lazily.
fn lazy_tree_class(class: &str) -> bool {
    let lower = class.to_ascii_lowercase();
    lower.starts_with("chrome_") || lower.starts_with("mozilla")
}

/// Read the focused element, if it belongs to `expected_pid` (0 = any).
///
/// `hwnd_class` is the class of the focused HWND; for browser engines the
/// first contact with a process retries briefly until the tree reports an
/// editable or password element.
pub fn focused_element(expected_pid: u32, hwnd_class: &str) -> Option<FocusedElement> {
    let automation = client()?;
    let warm =
        !lazy_tree_class(hwnd_class) || WARMED.with(|set| set.borrow().contains(&expected_pid));
    let attempts = if warm { 1 } else { WARMUP_ATTEMPTS };
    let mut last = None;
    for attempt in 0..attempts {
        if attempt > 0 {
            std::thread::sleep(WARMUP_PAUSE);
        }
        last = read_focused(&automation, expected_pid);
        if last
            .as_ref()
            .is_some_and(|found| found.facts.editable() || found.facts.is_password)
        {
            break;
        }
    }
    if !warm {
        WARMED.with(|set| set.borrow_mut().insert(expected_pid));
    }
    last
}

fn read_focused(automation: &IUIAutomation, expected_pid: u32) -> Option<FocusedElement> {
    // SAFETY: plain COM call on a live IUIAutomation owned by this thread.
    let element = unsafe { automation.GetFocusedElement() }.ok()?;
    // SAFETY: plain COM property read on a live element.
    let pid = unsafe { element.CurrentProcessId() }.ok()? as u32;
    if expected_pid != 0 && pid != expected_pid {
        // UI Automation focus is in another process than the focused HWND
        // (a transition is in progress): no trustworthy facts.
        return None;
    }
    Some(FocusedElement {
        element_id: runtime_id(&element).unwrap_or_default(),
        facts: facts_of(&element),
    })
}

fn facts_of(element: &IUIAutomationElement) -> UiaFacts {
    // SAFETY: plain COM property reads on a live element; returned VARIANTs are owned here.
    unsafe {
        let value_read_only = element
            .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            .ok()
            .map(|pattern| {
                pattern
                    .CurrentIsReadOnly()
                    .map(|b| b.as_bool())
                    .unwrap_or(true)
            });
        let text_read_only = element
            .GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
            .ok()
            .map(|pattern| {
                pattern.DocumentRange().ok().and_then(|range| {
                    let mut value = range.GetAttributeValue(UIA_IsReadOnlyAttributeId).ok()?;
                    let read_only = variant_bool(&value);
                    let _ = VariantClear(&mut value);
                    read_only
                })
            });
        UiaFacts {
            control_type: element.CurrentControlType().map(|c| c.0).unwrap_or(0),
            is_password: element
                .CurrentIsPassword()
                .map(|b| b.as_bool())
                .unwrap_or(false),
            enabled: element
                .CurrentIsEnabled()
                .map(|b| b.as_bool())
                .unwrap_or(false),
            keyboard_focusable: element
                .CurrentIsKeyboardFocusable()
                .map(|b| b.as_bool())
                .unwrap_or(false),
            value_read_only,
            text_read_only,
        }
    }
}

/// `Some(bool)` for a `VT_BOOL` variant; `None` for anything else (a mixed
/// attribute value, empty, or an error object).
fn variant_bool(value: &VARIANT) -> Option<bool> {
    // SAFETY: reads the VARIANT's tag first and only then the union field that tag says is initialised.
    unsafe {
        let inner = &value.Anonymous.Anonymous;
        if inner.vt == VT_BOOL {
            Some(inner.Anonymous.boolVal.0 != 0)
        } else {
            None
        }
    }
}

/// The element's runtime id as `a.b.c` (stable while the element lives).
fn runtime_id(element: &IUIAutomationElement) -> Option<String> {
    // SAFETY: plain COM call; the returned SAFEARRAY is owned here and destroyed below.
    let array: *mut SAFEARRAY = unsafe { element.GetRuntimeId() }.ok()?;
    if array.is_null() {
        return None;
    }
    // SAFETY: `array` is the non-null SAFEARRAY of i32 GetRuntimeId just returned (the function's contract).
    let joined = unsafe { join_i32_array(array) };
    // SAFETY: destroys the SAFEARRAY we own, once.
    unsafe {
        let _ = SafeArrayDestroy(array);
    }
    joined
}

/// Join a one-dimensional `VT_I4` SAFEARRAY.
///
/// # Safety
/// `array` must be a valid SAFEARRAY of 32-bit integers.
unsafe fn join_i32_array(array: *mut SAFEARRAY) -> Option<String> {
    // SAFETY: `array` is a valid one-dimensional SAFEARRAY of i32 (caller contract); data is accessed only between SafeArrayAccessData and SafeArrayUnaccessData, within the bounds read here.
    unsafe {
        let lower = SafeArrayGetLBound(array, 1).ok()?;
        let upper = SafeArrayGetUBound(array, 1).ok()?;
        if upper < lower {
            return Some(String::new());
        }
        let count = (upper - lower + 1) as usize;
        let mut data: *mut core::ffi::c_void = core::ptr::null_mut();
        SafeArrayAccessData(array, &mut data).ok()?;
        let values = std::slice::from_raw_parts(data as *const i32, count);
        let joined = values
            .iter()
            .map(i32::to_string)
            .collect::<Vec<_>>()
            .join(".");
        let _ = SafeArrayUnaccessData(array);
        Some(joined)
    }
}
