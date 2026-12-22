//! Phase 6 injection core tests: pure decisions + mock-platform
//! orchestration. Covers the required behaviors on every platform:
//! Persian Unicode, English, mixed RTL/LTR, numbers/punctuation, focus
//! changes during recording, destroyed target HWNDs, clipboard
//! preservation, clipboard race conditions, unsupported input controls and
//! recovery behavior.
//!
//! Windows-only real-API integration lives in `tests/injection_windows.rs`.

use sones::injection::clipboard::{
    ClipboardFormatEntry, ClipboardSnapshot, FormatCapability, RestoreAction, decide_fallback,
    decide_restore,
};
use sones::injection::focus::{SUPPORTED_CLASSES, classify_target, make_current, make_target};
use sones::injection::unicode::{delivered_prefix_bytes, plan_unicode, planned_units};
use sones::injection::{
    CommitReport, CurrentFocus, Delivery, FocusTarget, InjectionPlatform, Injector, InjectorConfig,
    RecoveryBuffer, RefuseReason, Strategy, UnicodeEvent, WindowId,
};

// ---------------------------------------------------------------------------
// Mock platform
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct MockPlatform {
    /// What capture/query return.
    focus_now: Result<CurrentFocus, RefuseReason>,
    /// Optional stale capture result, used to model focus changing between
    /// the capture and verification Win32 calls.
    capture_override: Option<FocusTarget>,
    /// Optional focus value returned after the first live query (e.g. a
    /// foreground switch between clipboard write and Ctrl+V).
    focus_after_first_query: Option<Result<CurrentFocus, RefuseReason>>,
    focus_queries: usize,
    /// Whether captured window handles still exist.
    target_alive: bool,
    /// Units SendInput reports as delivered.
    send_units: usize,
    /// Forced SendInput error.
    send_err: Option<RefuseReason>,
    /// Recorded event streams (one entry per send_unicode call).
    sent: Vec<Vec<UnicodeEvent>>,
    /// Clipboard sequence number.
    sequence: u32,
    /// What clipboard_snapshot returns.
    snapshot: Result<ClipboardSnapshot, RefuseReason>,
    /// Forced failure at write time (race inside the write).
    write_err: Option<RefuseReason>,
    /// Recorded clipboard writes.
    writes: Vec<String>,
    /// Recorded restores.
    restores: Vec<ClipboardSnapshot>,
    /// Forced failure while restoring the clipboard.
    restore_err: Option<RefuseReason>,
    /// Forced failure of the paste keystroke.
    paste_err: Option<RefuseReason>,
    /// Extra sequence bumps during send_paste (user copies during paste).
    bump_on_paste: u32,
    /// Paste keystroke count.
    pastes: usize,
    /// Clock.
    now: u64,
    /// Recorded pauses between paced characters (ms).
    pauses: Vec<u64>,
}

impl MockPlatform {
    fn new(focus_now: Result<CurrentFocus, RefuseReason>) -> Self {
        Self {
            focus_now,
            capture_override: None,
            focus_after_first_query: None,
            focus_queries: 0,
            target_alive: true,
            send_units: usize::MAX,
            send_err: None,
            sent: Vec::new(),
            sequence: 7,
            snapshot: Ok(ClipboardSnapshot {
                sequence: 7,
                formats: vec![ClipboardFormatEntry {
                    format: 13,
                    capability: FormatCapability::PreservedAsMemory,
                }],
                text: Some("user data".into()),
                preserved_data: vec![(13, b"u\0s\0e\0r\0".to_vec())],
            }),
            write_err: None,
            writes: Vec::new(),
            restores: Vec::new(),
            restore_err: None,
            paste_err: None,
            bump_on_paste: 0,
            pastes: 0,
            now: 1000,
            pauses: Vec::new(),
        }
    }
}

impl InjectionPlatform for MockPlatform {
    fn capture_focus(&mut self) -> Result<(FocusTarget, CurrentFocus), RefuseReason> {
        let now = self.query_focus()?;
        let target = self.capture_override.clone().unwrap_or_else(|| {
            make_target(
                now.foreground,
                now.focus,
                42,
                &now.focus_class,
                self.now_ms(),
            )
        });
        Ok((target, now))
    }

    fn query_focus(&mut self) -> Result<CurrentFocus, RefuseReason> {
        self.focus_queries += 1;
        if self.focus_queries > 1 {
            if let Some(focus) = &self.focus_after_first_query {
                return focus.clone();
            }
        }
        self.focus_now.clone()
    }

    fn window_alive(&mut self, _window: WindowId) -> bool {
        self.target_alive
    }

    fn send_unicode(&mut self, events: &[UnicodeEvent]) -> Result<usize, RefuseReason> {
        self.sent.push(events.to_vec());
        if let Some(err) = &self.send_err {
            return Err(err.clone());
        }
        let planned = planned_units(events);
        // Partial delivery is Ok(short count); only hard failures are Err.
        Ok(self.send_units.min(planned))
    }

    fn clipboard_snapshot(&mut self) -> Result<ClipboardSnapshot, RefuseReason> {
        self.snapshot.clone()
    }

    fn clipboard_sequence(&mut self) -> u32 {
        self.sequence
    }

    fn clipboard_write_text(
        &mut self,
        _snapshot: &ClipboardSnapshot,
        text: &str,
    ) -> Result<u32, RefuseReason> {
        if let Some(err) = &self.write_err {
            return Err(err.clone());
        }
        self.writes.push(text.to_string());
        self.sequence += 1;
        Ok(self.sequence)
    }

    fn clipboard_restore(
        &mut self,
        snapshot: &ClipboardSnapshot,
        _sequence_after_our_write: u32,
    ) -> Result<(), RefuseReason> {
        self.restores.push(snapshot.clone());
        if let Some(err) = &self.restore_err {
            return Err(err.clone());
        }
        self.sequence += 1;
        Ok(())
    }

    fn send_paste(&mut self) -> Result<(), RefuseReason> {
        self.pastes += 1;
        self.sequence += self.bump_on_paste;
        match &self.paste_err {
            Some(e) => Err(e.clone()),
            None => Ok(()),
        }
    }

    fn now_ms(&mut self) -> u64 {
        self.now += 1;
        self.now
    }

    fn pause_ms(&mut self, ms: u64) {
        self.pauses.push(ms);
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn edit_current(fg: WindowId, focus: WindowId) -> CurrentFocus {
    make_current(fg, focus, "Edit", true, true, 0)
}

fn target_of(current: &CurrentFocus) -> FocusTarget {
    make_target(
        current.foreground,
        current.focus,
        42,
        &current.focus_class,
        0,
    )
}

fn injector(mock: MockPlatform, config: InjectorConfig) -> Injector<MockPlatform> {
    Injector::new(mock, config)
}

fn default_config() -> InjectorConfig {
    InjectorConfig::default()
}

fn assert_recovered(report: &CommitReport, expected_text: &str, injector: &Injector<MockPlatform>) {
    assert!(
        report.failure.is_some(),
        "failure must be visible in the report"
    );
    assert_eq!(
        report.recovered_text, expected_text,
        "undelivered text must be parked in recovery"
    );
    assert!(
        !injector.recovery().is_empty(),
        "recovery buffer must hold the text"
    );
    let entry = &injector.recovery().entries()[injector.recovery().len() - 1];
    assert_eq!(entry.text, expected_text);
    assert_eq!(entry.reason, report.failure.clone().unwrap());
}

// ---------------------------------------------------------------------------
// Text classes: Persian, English, mixed, numbers/punctuation
// ---------------------------------------------------------------------------

#[test]
fn persian_unicode_plans_one_pair_per_utf16_unit() {
    // "سلام" — U+0633 U+0644 U+0627 U+0645.
    let text = "سلام";
    let events = plan_unicode(text);
    assert_eq!(events.len(), 8);
    let units: Vec<u16> = events
        .iter()
        .filter(|e| !e.key_up)
        .map(|e| e.unit)
        .collect();
    assert_eq!(units, vec![0x0633, 0x0644, 0x0627, 0x0645]);
    for pair in events.chunks(2) {
        assert!(!pair[0].key_up && pair[1].key_up);
        assert_eq!(pair[0].unit, pair[1].unit);
    }
}

#[test]
fn persian_injection_reaches_target_via_sendinput() {
    let current = edit_current(1, 2);
    let target = target_of(&current);
    let mut mock = MockPlatform::new(Ok(current));
    mock.send_units = 4;
    let mut inj = injector(mock, default_config());
    let report = inj.commit(&target, "سلام");
    assert!(report.fully_delivered(), "{report:?}");
    assert_eq!(report.delivered_text, "سلام");
    assert_eq!(report.tried, vec![Delivery::SendInput]);
    assert!(inj.recovery().is_empty());
    let sent: Vec<u16> = inj.platform().sent[0]
        .iter()
        .filter(|e| !e.key_up)
        .map(|e| e.unit)
        .collect();
    assert_eq!(sent, vec![0x0633, 0x0644, 0x0627, 0x0645]);
}

#[test]
fn english_injection_reaches_target_via_sendinput() {
    let current = edit_current(1, 2);
    let target = target_of(&current);
    let mut mock = MockPlatform::new(Ok(current));
    mock.send_units = 8;
    let mut inj = injector(mock, default_config());
    let report = inj.commit(&target, "dose 5mg");
    assert!(report.fully_delivered(), "{report:?}");
    assert_eq!(report.delivered_text, "dose 5mg");
    assert!(inj.recovery().is_empty());
}

#[test]
fn mixed_rtl_ltr_plans_exact_units() {
    // "بیمار MI" — Persian, space, Latin.
    let text = "بیمار MI";
    let events = plan_unicode(text);
    let units: Vec<u16> = events
        .iter()
        .filter(|e| !e.key_up)
        .map(|e| e.unit)
        .collect();
    assert_eq!(
        units,
        vec![
            0x0628, 0x06CC, 0x0645, 0x0627, 0x0631, 0x0020, 0x004D, 0x0049
        ]
    );
    // Every unit maps back to a source char range inside the text.
    for event in &events {
        assert!(event.source.start < event.source.end && event.source.end <= text.len());
    }
}

#[test]
fn mixed_text_injection_reaches_target() {
    let current = edit_current(1, 2);
    let target = target_of(&current);
    let mut mock = MockPlatform::new(Ok(current));
    mock.send_units = 8;
    let mut inj = injector(mock, default_config());
    let report = inj.commit(&target, "بیمار MI");
    assert!(report.fully_delivered(), "{report:?}");
    assert_eq!(report.delivered_text, "بیمار MI");
}

#[test]
fn numbers_and_punctuation_plans_exact_units() {
    let text = "120/80 mmHg, 98%.";
    let events = plan_unicode(text);
    let units: Vec<u16> = events
        .iter()
        .filter(|e| !e.key_up)
        .map(|e| e.unit)
        .collect();
    let expected: Vec<u16> = text.encode_utf16().collect();
    assert_eq!(units, expected);
    assert_eq!(planned_units(&events), text.chars().count());
}

#[test]
fn numbers_punctuation_injection_reaches_target() {
    let current = edit_current(1, 2);
    let target = target_of(&current);
    let mut mock = MockPlatform::new(Ok(current));
    let text = "BP 120/80 mmHg, 98%.";
    mock.send_units = text.chars().count();
    let mut inj = injector(mock, default_config());
    let report = inj.commit(&target, text);
    assert!(report.fully_delivered(), "{report:?}");
    assert_eq!(report.delivered_text, text);
}

#[test]
fn non_bmp_surrogate_pair_is_two_units_and_char_atomic() {
    let text = "😀x";
    let events = plan_unicode(text);
    let units: Vec<u16> = events
        .iter()
        .filter(|e| !e.key_up)
        .map(|e| e.unit)
        .collect();
    assert_eq!(units, vec![0xD83D, 0xDE00, 0x0078]);
    // One unit of the pair delivered: nothing counts as delivered.
    assert_eq!(delivered_prefix_bytes(&events, 1, text), 0);
    // The full pair delivered: the emoji is delivered.
    assert_eq!(delivered_prefix_bytes(&events, 2, text), 4);
}

#[test]
fn empty_text_is_trivially_fully_delivered() {
    let current = edit_current(1, 2);
    let target = target_of(&current);
    let mock = MockPlatform::new(Ok(current));
    let mut inj = injector(mock, default_config());
    let report = inj.commit(&target, "");
    assert!(report.fully_delivered());
    assert_eq!(report.planned_units, 0);
    assert!(inj.recovery().is_empty());
}

// ---------------------------------------------------------------------------
// Focus changes during recording / destroyed HWND
// ---------------------------------------------------------------------------

#[test]
fn focus_change_during_recording_is_refused_and_recovered() {
    // Captured before recording...
    let captured = edit_current(1, 2);
    let target = target_of(&captured);
    // ...by commit time the user moved to another control (same window).
    let now = make_current(1, 99, "Edit", true, true, 0);
    let mock = MockPlatform::new(Ok(now));
    let mut inj = injector(mock, default_config());
    let report = inj.commit(&target, "final transcript");
    assert_eq!(
        report.failure,
        Some(RefuseReason::FocusChanged {
            expected: 2,
            actual: 99
        })
    );
    assert_recovered(&report, "final transcript", &inj);
    assert!(inj.platform().sent.is_empty(), "nothing may be typed");
    assert!(inj.platform().writes.is_empty(), "clipboard untouched");
    assert_eq!(inj.platform().pastes, 0);
}

#[test]
fn foreground_change_is_refused_and_recovered() {
    let captured = edit_current(1, 2);
    let target = target_of(&captured);
    let now = edit_current(55, 60);
    let mock = MockPlatform::new(Ok(now));
    let mut inj = injector(mock, default_config());
    let report = inj.commit(&target, "final transcript");
    assert_eq!(
        report.failure,
        Some(RefuseReason::ForegroundChanged {
            expected: 1,
            actual: 55
        })
    );
    assert_recovered(&report, "final transcript", &inj);
    assert!(inj.platform().sent.is_empty());
}

#[test]
fn destroyed_target_hwnd_is_refused_and_recovered() {
    let captured = edit_current(1, 2);
    let target = target_of(&captured);
    let now = make_current(1, 2, "Edit", false, false, 0); // focus_alive = false
    let mut mock = MockPlatform::new(Ok(now));
    mock.target_alive = false; // the captured HWND is gone
    let mut inj = injector(mock, default_config());
    let report = inj.commit(&target, "final transcript");
    assert_eq!(report.failure, Some(RefuseReason::TargetDestroyed));
    assert_recovered(&report, "final transcript", &inj);
    assert!(inj.platform().sent.is_empty());
}

#[test]
fn class_change_hwnd_reuse_is_refused() {
    let captured = edit_current(1, 2);
    let target = target_of(&captured);
    let now = make_current(1, 2, "Notepad", true, true, 0);
    let mock = MockPlatform::new(Ok(now));
    let mut inj = injector(mock, default_config());
    let report = inj.commit(&target, "text");
    assert_eq!(
        report.failure,
        Some(RefuseReason::ClassChanged {
            expected: "Edit".into(),
            actual: "Notepad".into()
        })
    );
    assert_recovered(&report, "text", &inj);
}

// ---------------------------------------------------------------------------
// Unsupported input controls
// ---------------------------------------------------------------------------

#[test]
fn supported_and_unsupported_classes() {
    for class in SUPPORTED_CLASSES {
        let now = make_current(1, 2, class, true, true, 0);
        assert!(
            classify_target(&now, &[]).is_ok(),
            "{class} must be supported"
        );
    }
    let now = make_current(1, 2, "Static", true, true, 0);
    assert_eq!(
        classify_target(&now, &[]),
        Err(RefuseReason::UnsupportedControl {
            class: "Static".into()
        })
    );
    // Case-insensitive matching.
    let now = make_current(1, 2, "EDIT", true, true, 0);
    assert!(classify_target(&now, &[]).is_ok());
    // Extra classes are configurable.
    let now = make_current(1, 2, "MyCustomEdit", true, true, 0);
    assert!(classify_target(&now, &[]).is_err());
    assert!(classify_target(&now, &["MyCustomEdit".into()]).is_ok());
}

#[test]
fn read_only_and_disabled_controls_are_refused() {
    let readonly = make_current(1, 2, "Edit", true, true, 0x0800);
    assert_eq!(
        classify_target(&readonly, &[]),
        Err(RefuseReason::ReadOnlyControl)
    );
    let disabled = make_current(1, 2, "Edit", true, true, 0x0800_0000);
    assert_eq!(
        classify_target(&disabled, &[]),
        Err(RefuseReason::ControlDisabled)
    );
    let disabled2 = make_current(1, 2, "Edit", true, false, 0);
    assert_eq!(
        classify_target(&disabled2, &[]),
        Err(RefuseReason::ControlDisabled)
    );
}

#[test]
fn auto_scrolling_edits_are_writable_and_read_only_uses_the_real_bit() {
    // ES_AUTOHSCROLL (0x0080) is an ordinary single-line edit, not read-only.
    let autoscroll = make_current(1, 2, "Edit", true, true, 0x0080);
    assert!(classify_target(&autoscroll, &[]).is_ok());
    assert_eq!(sones::injection::focus::ES_READONLY, 0x0800);
}

#[test]
fn password_fields_are_refused_by_style_bit_or_platform_signal() {
    let bit = make_current(
        1,
        2,
        "Edit",
        true,
        true,
        sones::injection::focus::ES_PASSWORD,
    );
    assert_eq!(classify_target(&bit, &[]), Err(RefuseReason::PasswordField));
    let signal = make_current(1, 2, "RichEdit50W", true, true, 0).with_password(true);
    assert_eq!(
        classify_target(&signal, &[]),
        Err(RefuseReason::PasswordField)
    );
    // Fail-closed for allowed extra classes too.
    let extra = make_current(1, 2, "MyCustomEdit", true, true, 0).with_password(true);
    assert_eq!(
        classify_target(&extra, &["MyCustomEdit".into()]),
        Err(RefuseReason::PasswordField)
    );
}

#[test]
fn sones_own_windows_are_refused() {
    let own = make_current(1, 2, "Edit", true, true, 0).with_own_window(true);
    assert_eq!(classify_target(&own, &[]), Err(RefuseReason::OwnWindow));
    let overlay = make_current(1, 1, "sones_overlay", true, true, 0);
    assert_eq!(
        classify_target(&overlay, &["sones_overlay".into()]),
        Err(RefuseReason::OwnWindow)
    );
}

#[test]
fn capture_refuses_unsupported_control() {
    let current = make_current(1, 2, "Static", true, true, 0);
    let mock = MockPlatform::new(Ok(current));
    let mut inj = injector(mock, default_config());
    assert_eq!(
        inj.capture_target(),
        Err(RefuseReason::UnsupportedControl {
            class: "Static".into()
        })
    );
}

#[test]
fn capture_rejects_focus_moving_between_capture_and_verification() {
    let current = edit_current(1, 2);
    let mut mock = MockPlatform::new(Ok(current));
    mock.capture_override = Some(make_target(1, 3, 42, "Edit", 0));
    let mut inj = injector(mock, default_config());

    assert_eq!(
        inj.capture_target(),
        Err(RefuseReason::FocusChanged {
            expected: 3,
            actual: 2,
        })
    );
}

#[test]
fn target_becoming_read_only_is_refused_at_commit() {
    let captured = edit_current(1, 2);
    let target = target_of(&captured);
    let now = make_current(1, 2, "Edit", true, true, 0x0800);
    let mock = MockPlatform::new(Ok(now));
    let mut inj = injector(mock, default_config());
    let report = inj.commit(&target, "text");
    assert_eq!(report.failure, Some(RefuseReason::ReadOnlyControl));
    assert_recovered(&report, "text", &inj);
    assert!(inj.platform().sent.is_empty());
}

// ---------------------------------------------------------------------------
// Clipboard preservation + fallback policy
// ---------------------------------------------------------------------------

fn fallback_config() -> InjectorConfig {
    InjectorConfig {
        strategy: Strategy::Auto,
        clipboard_fallback: true,
        ..InjectorConfig::default()
    }
}

#[test]
fn foreign_clipboard_formats_refuse_destructive_replacement() {
    let snapshot = ClipboardSnapshot {
        sequence: 7,
        formats: vec![
            ClipboardFormatEntry {
                format: 13,
                capability: FormatCapability::PreservedAsMemory,
            },
            ClipboardFormatEntry {
                format: 2, // CF_BITMAP
                capability: FormatCapability::CannotPreserve,
            },
        ],
        text: Some("user data".into()),
        preserved_data: vec![(13, vec![117, 0])],
    };
    assert_eq!(
        decide_fallback(&snapshot, 7),
        Err(RefuseReason::ForeignClipboardFormats { formats: vec![2] })
    );
}

#[test]
fn preservable_snapshot_passes_fallback_gate() {
    let snapshot = ClipboardSnapshot {
        sequence: 7,
        formats: vec![ClipboardFormatEntry {
            format: 13,
            capability: FormatCapability::PreservedAsMemory,
        }],
        text: Some("user data".into()),
        preserved_data: vec![(13, vec![117, 0])],
    };
    assert_eq!(decide_fallback(&snapshot, 7), Ok(()));
}

#[test]
fn clipboard_snapshot_with_missing_preserved_bytes_is_refused() {
    let snapshot = ClipboardSnapshot {
        sequence: 7,
        formats: vec![ClipboardFormatEntry {
            format: 13,
            capability: FormatCapability::PreservedAsMemory,
        }],
        text: Some("user data".into()),
        preserved_data: vec![],
    };
    assert_eq!(
        decide_fallback(&snapshot, 7),
        Err(RefuseReason::ForeignClipboardFormats { formats: vec![13] })
    );
}

#[test]
fn clipboard_restore_decision_never_clobbers_newer_content() {
    assert_eq!(decide_restore(8, 8), RestoreAction::Restore);
    assert_eq!(decide_restore(8, 9), RestoreAction::Skip);
}

#[test]
fn fallback_preserves_and_restores_existing_text() {
    let current = edit_current(1, 2);
    let target = target_of(&current);
    let mut mock = MockPlatform::new(Ok(current));
    mock.send_err = Some(RefuseReason::SendInputFailed {
        delivered_units: 0,
        planned_units: 2,
    });
    let mut inj = injector(mock, fallback_config());
    let report = inj.commit(&target, "ok");
    assert!(report.fully_delivered(), "{report:?}");
    assert_eq!(
        report.tried,
        vec![Delivery::SendInput, Delivery::ClipboardPaste]
    );
    assert_eq!(inj.platform().writes, vec!["ok".to_string()]);
    assert_eq!(inj.platform().pastes, 1);
    assert_eq!(report.clipboard_restore, Some(RestoreAction::Restore));
    assert_eq!(
        inj.platform().restores[0].text,
        Some("user data".to_string()),
        "the user's clipboard text must be restored"
    );
}

#[test]
fn focus_change_after_clipboard_write_refuses_paste_and_restores_clipboard() {
    let current = edit_current(1, 2);
    let target = target_of(&current);
    let mut mock = MockPlatform::new(Ok(current));
    mock.send_err = Some(RefuseReason::SendInputFailed {
        delivered_units: 0,
        planned_units: 4,
    });
    mock.focus_after_first_query = Some(Ok(edit_current(1, 3)));
    let mut inj = injector(mock, fallback_config());

    let report = inj.commit(&target, "safe");

    assert_eq!(
        report.failure,
        Some(RefuseReason::FocusChanged {
            expected: 2,
            actual: 3,
        })
    );
    assert_eq!(report.recovered_text, "safe");
    assert_eq!(inj.platform().pastes, 0, "Ctrl+V must not be sent");
    assert_eq!(report.clipboard_restore, Some(RestoreAction::Restore));
    assert_eq!(inj.platform().restores.len(), 1);
}

#[test]
fn clipboard_restore_failure_is_reported_even_after_successful_paste() {
    let current = edit_current(1, 2);
    let target = target_of(&current);
    let mut mock = MockPlatform::new(Ok(current));
    mock.send_err = Some(RefuseReason::SendInputFailed {
        delivered_units: 0,
        planned_units: 4,
    });
    mock.restore_err = Some(RefuseReason::ClipboardWriteFailed {
        detail: "simulated restore failure".into(),
    });
    let mut inj = injector(mock, fallback_config());

    let report = inj.commit(&target, "safe");

    assert!(report.fully_delivered(), "text was pasted: {report:?}");
    assert_eq!(report.recovered_text, "");
    assert_eq!(report.clipboard_restore, Some(RestoreAction::Failed));
    assert_eq!(
        report.clipboard_restore_error,
        Some(RefuseReason::ClipboardRestoreFailed {
            detail: "clipboard write failed: simulated restore failure".into(),
        })
    );
}

#[test]
fn fallback_refused_for_foreign_formats_recovers_text() {
    let current = edit_current(1, 2);
    let target = target_of(&current);
    let mut mock = MockPlatform::new(Ok(current));
    mock.send_err = Some(RefuseReason::SendInputFailed {
        delivered_units: 0,
        planned_units: 3,
    });
    mock.snapshot = Ok(ClipboardSnapshot {
        sequence: 7,
        formats: vec![ClipboardFormatEntry {
            format: 2,
            capability: FormatCapability::CannotPreserve,
        }],
        text: None,
        preserved_data: vec![],
    });
    let mut inj = injector(mock, fallback_config());
    let report = inj.commit(&target, "abc");
    assert_eq!(
        report.failure,
        Some(RefuseReason::ForeignClipboardFormats { formats: vec![2] })
    );
    assert_recovered(&report, "abc", &inj);
    assert!(
        inj.platform().writes.is_empty(),
        "clipboard must not be replaced"
    );
    assert_eq!(inj.platform().pastes, 0);
}

#[test]
fn sendinput_only_never_touches_clipboard() {
    let current = edit_current(1, 2);
    let target = target_of(&current);
    let mut mock = MockPlatform::new(Ok(current));
    mock.send_err = Some(RefuseReason::SendInputFailed {
        delivered_units: 0,
        planned_units: 1,
    });
    let config = InjectorConfig {
        strategy: Strategy::SendInputOnly,
        clipboard_fallback: true,
        ..InjectorConfig::default()
    };
    let mut inj = injector(mock, config);
    let report = inj.commit(&target, "x");
    assert_eq!(report.tried, vec![Delivery::SendInput]);
    assert_recovered(&report, "x", &inj);
    assert!(inj.platform().writes.is_empty());
    assert_eq!(inj.platform().pastes, 0);
}

#[test]
fn clipboard_only_strategy_skips_sendinput() {
    let current = edit_current(1, 2);
    let target = target_of(&current);
    let mock = MockPlatform::new(Ok(current));
    let config = InjectorConfig {
        strategy: Strategy::ClipboardOnly,
        clipboard_fallback: true,
        ..InjectorConfig::default()
    };
    let mut inj = injector(mock, config);
    let report = inj.commit(&target, "سلام");
    assert!(report.fully_delivered(), "{report:?}");
    assert_eq!(report.tried, vec![Delivery::ClipboardPaste]);
    assert!(inj.platform().sent.is_empty());
    assert_eq!(inj.platform().writes, vec!["سلام".to_string()]);
}

#[test]
fn clipboard_fallback_disabled_recovers_after_sendinput_failure() {
    let current = edit_current(1, 2);
    let target = target_of(&current);
    let mut mock = MockPlatform::new(Ok(current));
    mock.send_err = Some(RefuseReason::SendInputFailed {
        delivered_units: 0,
        planned_units: 2,
    });
    let config = InjectorConfig {
        strategy: Strategy::Auto,
        clipboard_fallback: false,
        ..InjectorConfig::default()
    };
    let mut inj = injector(mock, config);
    let report = inj.commit(&target, "ok");
    assert_recovered(&report, "ok", &inj);
    assert!(inj.platform().writes.is_empty());
}

// ---------------------------------------------------------------------------
// Clipboard race conditions (requirement 14)
// ---------------------------------------------------------------------------

#[test]
fn clipboard_race_before_write_recovers_and_leaves_new_content() {
    let current = edit_current(1, 2);
    let target = target_of(&current);
    let mut mock = MockPlatform::new(Ok(current));
    mock.send_err = Some(RefuseReason::SendInputFailed {
        delivered_units: 0,
        planned_units: 2,
    });
    // The user copied something between snapshot and our write.
    mock.sequence = 9; // snapshot says 7
    let mut inj = injector(mock, fallback_config());
    let report = inj.commit(&target, "ok");
    assert_eq!(
        report.failure,
        Some(RefuseReason::ClipboardChangedSinceCapture)
    );
    assert_recovered(&report, "ok", &inj);
    assert!(
        inj.platform().writes.is_empty(),
        "newer content must survive"
    );
    assert_eq!(inj.platform().pastes, 0);
}

#[test]
fn clipboard_race_at_write_recovers() {
    let current = edit_current(1, 2);
    let target = target_of(&current);
    let mut mock = MockPlatform::new(Ok(current));
    mock.send_err = Some(RefuseReason::SendInputFailed {
        delivered_units: 0,
        planned_units: 2,
    });
    mock.write_err = Some(RefuseReason::ClipboardChangedSinceCapture);
    let mut inj = injector(mock, fallback_config());
    let report = inj.commit(&target, "ok");
    assert_eq!(
        report.failure,
        Some(RefuseReason::ClipboardChangedSinceCapture)
    );
    assert_recovered(&report, "ok", &inj);
    assert_eq!(inj.platform().pastes, 0);
}

#[test]
fn clipboard_race_after_write_skips_restore() {
    let current = edit_current(1, 2);
    let target = target_of(&current);
    let mut mock = MockPlatform::new(Ok(current));
    mock.send_err = Some(RefuseReason::SendInputFailed {
        delivered_units: 0,
        planned_units: 2,
    });
    // The user copies something during the paste: the mock bumps the
    // clipboard sequence inside send_paste (7 -> 8 on our write, -> 9 on
    // the user's copy), so the restore decision must skip.
    mock.bump_on_paste = 1;
    let mut inj = injector(mock, fallback_config());
    let report = inj.commit(&target, "ok");
    assert!(report.fully_delivered(), "{report:?}");
    assert_eq!(report.clipboard_restore, Some(RestoreAction::Skip));
    assert!(
        inj.platform().restores.is_empty(),
        "newer user clipboard content must never be clobbered"
    );
}

#[test]
fn paste_failure_after_clipboard_write_restores_and_recovers() {
    let current = edit_current(1, 2);
    let target = target_of(&current);
    let mut mock = MockPlatform::new(Ok(current));
    mock.send_err = Some(RefuseReason::SendInputFailed {
        delivered_units: 0,
        planned_units: 2,
    });
    mock.paste_err = Some(RefuseReason::ClipboardUnavailable {
        detail: "Ctrl+V failed".into(),
    });
    let mut inj = injector(mock, fallback_config());
    let report = inj.commit(&target, "ok");
    assert!(report.failure.is_some());
    assert_recovered(&report, "ok", &inj);
    // The user's clipboard must be put back after the failed paste attempt.
    assert_eq!(
        inj.platform().restores[0].text,
        Some("user data".to_string()),
        "snapshot must be restored after a failed paste"
    );
}

// ---------------------------------------------------------------------------
// Partial delivery + recovery
// ---------------------------------------------------------------------------

#[test]
fn partial_sendinput_recovers_exact_undelivered_tail() {
    let current = edit_current(1, 2);
    let target = target_of(&current);
    let mut mock = MockPlatform::new(Ok(current));
    mock.send_units = 2; // of 4
    let config = InjectorConfig {
        strategy: Strategy::SendInputOnly,
        ..InjectorConfig::default()
    };
    let mut inj = injector(mock, config);
    let report = inj.commit(&target, "سلام");
    assert_eq!(report.delivered_text, "سل");
    assert_recovered(&report, "ام", &inj);
    assert_eq!(inj.platform().sent.len(), 1);
}

#[test]
fn partial_sendinput_does_not_automatically_retry_an_uncertain_tail() {
    let current = edit_current(1, 2);
    let target = target_of(&current);
    let mut mock = MockPlatform::new(Ok(current));
    mock.send_units = 2; // short result of 4 UTF-16 units
    let mut inj = injector(mock, fallback_config());
    let report = inj.commit(&target, "سلام");
    assert_eq!(report.delivered_text, "سل");
    assert_recovered(&report, "ام", &inj);
    assert_eq!(report.tried, vec![Delivery::SendInput]);
    assert!(
        inj.platform().writes.is_empty(),
        "must not auto-paste after partial OS insertion"
    );
}

#[test]
fn partial_sendinput_inside_surrogate_pair_is_not_automatically_replayed() {
    let current = edit_current(1, 2);
    let target = target_of(&current);
    let mut mock = MockPlatform::new(Ok(current));
    mock.send_units = 2; // A and the high surrogate of the following emoji
    let mut inj = injector(mock, fallback_config());
    let report = inj.commit(&target, "A😀B");
    assert_eq!(report.delivered_text, "A");
    assert_recovered(&report, "😀B", &inj);
    assert_eq!(report.tried, vec![Delivery::SendInput]);
    assert!(inj.platform().writes.is_empty());
}

// ---------------------------------------------------------------------------
// Recovery behavior (requirements 16, 17)
// ---------------------------------------------------------------------------

#[test]
fn recovery_buffer_semantics() {
    let mut buffer = RecoveryBuffer::new();
    assert!(buffer.is_empty());
    let target = make_target(1, 2, 42, "Edit", 0);
    let id0 = buffer.push(
        "abc",
        RefuseReason::TargetDestroyed,
        &sones::injection::TargetDescriptor::from_target(&target),
        1,
    );
    let id1 = buffer.push(
        "def",
        RefuseReason::TargetDestroyed,
        &sones::injection::TargetDescriptor::from_target(&target),
        2,
    );
    assert_eq!(buffer.len(), 2);
    assert_ne!(id0, id1);
    let taken = buffer.take(id0).expect("entry exists");
    assert_eq!(taken.text, "abc");
    assert_eq!(buffer.len(), 1);
    assert!(buffer.take(id0).is_none(), "second take must fail");
    let all = buffer.take_all();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].text, "def");
    assert!(buffer.is_empty());
}

#[test]
fn replay_requires_explicit_action_and_revalidates() {
    let current = edit_current(1, 2);
    let target = target_of(&current);
    let now = make_current(1, 99, "Edit", true, true, 0); // focus moved
    let mock = MockPlatform::new(Ok(now));
    let mut inj = injector(mock, default_config());
    let report = inj.commit(&target, "text");
    assert!(report.failure.is_some());
    assert_eq!(inj.recovery().len(), 1);
    let id = inj.recovery().entries()[0].id;
    let sent_before = inj.platform().sent.len();

    // Missing id: no replay.
    assert!(inj.replay_recovered(999, &target).is_err());

    // Explicit replay into the same (now invalid) target: refused again,
    // text re-recovered — never typed into whatever is focused.
    let report = inj.replay_recovered(id, &target).expect("entry exists");
    assert_eq!(
        report.failure,
        Some(RefuseReason::FocusChanged {
            expected: 2,
            actual: 99
        })
    );
    assert_eq!(report.recovered_text, "text");
    assert_eq!(inj.recovery().len(), 1);
    assert_eq!(
        inj.platform().sent.len(),
        sent_before,
        "refused replay types nothing"
    );
}

#[test]
fn replay_into_valid_target_delivers() {
    let current = edit_current(1, 2);
    let target = target_of(&current);
    let moved = make_current(1, 99, "Edit", true, true, 0);
    let mock = MockPlatform::new(Ok(moved));
    let mut inj = injector(mock, default_config());
    let report = inj.commit(&target, "سلام");
    assert!(report.failure.is_some());
    let id = inj.recovery().entries()[0].id;

    // The user fixes focus and explicitly replays.
    inj.platform_mut().focus_now = Ok(edit_current(1, 2));
    inj.platform_mut().send_units = usize::MAX;
    let report = inj.replay_recovered(id, &target).expect("entry exists");
    assert!(report.fully_delivered(), "{report:?}");
    assert_eq!(report.delivered_text, "سلام");
    assert!(inj.recovery().is_empty());
}

#[test]
fn acceptance_no_silent_insertion_or_discard() {
    // Script a gauntlet of failures; every one must be visible in the
    // report and the text must always be in recovery, while nothing is
    // typed or copied.
    let scenarios: Vec<(MockPlatform, FocusTarget, &str)> = vec![
        (
            MockPlatform::new(Ok(make_current(1, 99, "Edit", true, true, 0))),
            make_target(1, 2, 42, "Edit", 0),
            "focus changed",
        ),
        (
            {
                let mut m = MockPlatform::new(Ok(make_current(1, 2, "Edit", false, false, 0)));
                m.target_alive = false;
                m
            },
            make_target(1, 2, 42, "Edit", 0),
            "destroyed",
        ),
        (
            MockPlatform::new(Ok(make_current(55, 60, "Edit", true, true, 0))),
            make_target(1, 2, 42, "Edit", 0),
            "foreground changed",
        ),
        (
            MockPlatform::new(Ok(make_current(1, 2, "Edit", true, true, 0x0800))),
            make_target(1, 2, 42, "Edit", 0),
            "read-only",
        ),
        (
            MockPlatform::new(Ok(make_current(1, 2, "Static", true, true, 0))),
            make_target(1, 2, 42, "Static", 0),
            "unsupported",
        ),
    ];
    for (mut mock, target, label) in scenarios {
        mock.send_err = None;
        mock.writes.clear();
        let mut inj = injector(mock, default_config());
        let report = inj.commit(&target, "sentinel text");
        assert!(report.failure.is_some(), "{label}: failure must be visible");
        assert_eq!(
            report.recovered_text, "sentinel text",
            "{label}: text recovered"
        );
        assert!(inj.platform().sent.is_empty(), "{label}: nothing typed");
        assert!(
            inj.platform().writes.is_empty(),
            "{label}: clipboard untouched"
        );
        assert_eq!(inj.platform().pastes, 0, "{label}: no paste");
    }
}

#[test]
fn recovery_never_replays_without_a_commit_call() {
    // Push text through a failed commit; verify no delivery happens until
    // replay_recovered (explicit) is called.
    let current = make_current(1, 99, "Edit", true, true, 0);
    let target = make_target(1, 2, 42, "Edit", 0);
    let mock = MockPlatform::new(Ok(current));
    let mut inj = injector(mock, default_config());
    let _ = inj.commit(&target, "quiet text");
    assert!(inj.platform().sent.is_empty());
    // ...time passes; still nothing:
    assert!(inj.platform().sent.is_empty());
    assert!(inj.platform().writes.is_empty());
}

#[test]
fn clipboard_snapshot_budget_is_enforced_without_overflow() {
    use sones::injection::clipboard::{MAX_SNAPSHOT_BYTES, fits_snapshot_budget};
    assert!(fits_snapshot_budget(0, MAX_SNAPSHOT_BYTES));
    assert!(!fits_snapshot_budget(1, MAX_SNAPSHOT_BYTES));
    assert!(!fits_snapshot_budget(usize::MAX, 1));
    assert!(fits_snapshot_budget(10, 20));
}

#[test]
fn long_text_is_sent_in_char_aligned_chunks_and_stops_when_focus_moves() {
    use sones::injection::injector::SEND_CHUNK_EVENTS;
    // 40 Persian letters + 10 non-BMP emoji (surrogate pairs) = 60 units.
    let text = format!("{}{}", "س".repeat(40), "😀".repeat(10));
    let current = edit_current(10, 11);
    let target = target_of(&current);

    // Focus stays put: everything is delivered, chunk by chunk, and no
    // chunk splits a character's events.
    let mut inj = injector(MockPlatform::new(Ok(current.clone())), default_config());
    let report = inj.commit(&target, &text);
    assert!(report.fully_delivered());
    let sent = &inj.platform_mut().sent;
    assert!(sent.len() > 1, "long text must be chunked");
    for chunk in sent {
        assert!(chunk.len() <= SEND_CHUNK_EVENTS);
        assert!(!chunk.last().unwrap().key_up || chunk.len() % 2 == 0);
    }
    let all: Vec<_> = sent.iter().flatten().cloned().collect();
    assert_eq!(all, sones::injection::unicode::plan_unicode(&text));

    // Focus moves after the first chunk: typing stops and the exact
    // remainder is parked; nothing is pasted anywhere.
    let mut mock = MockPlatform::new(Ok(current.clone()));
    mock.focus_after_first_query = Some(Ok(edit_current(20, 21)));
    let mut inj = injector(mock, fallback_config());
    let report = inj.commit(&target, &text);
    assert_eq!(
        inj.platform_mut().sent.len(),
        1,
        "stop after the first chunk"
    );
    assert_eq!(
        inj.platform_mut().pastes,
        0,
        "never paste into the new focus"
    );
    assert!(inj.platform_mut().writes.is_empty());
    let delivered = report.delivered_text.clone();
    assert!(!delivered.is_empty());
    assert_eq!(format!("{delivered}{}", report.recovered_text), text);
    assert_recovered(&report, &report.recovered_text.clone(), &inj);
}

// ---------------------------------------------------------------------------
// Paced classes (Windows 11 Notepad repeated the last character of a batch)
// ---------------------------------------------------------------------------

fn notepad_current() -> CurrentFocus {
    make_current(1, 2, "RichEditD2DPT", true, true, 0)
}

fn paced_config(delay: u64) -> InjectorConfig {
    InjectorConfig {
        paced_classes: vec!["richeditd2dpt".into()],
        paced_delay_ms: delay,
        ..InjectorConfig::default()
    }
}

#[test]
fn paced_class_gets_one_character_per_sendinput_call() {
    let current = notepad_current();
    let target = target_of(&current);
    let mock = MockPlatform::new(Ok(current));
    let mut inj = injector(mock, paced_config(10));
    let text = "می\u{200c}کنم یک";
    let report = inj.commit(&target, text);
    assert!(report.fully_delivered(), "{report:?}");
    assert_eq!(report.delivered_text, text);
    let calls = &inj.platform().sent;
    let chars = text.chars().count();
    assert_eq!(calls.len(), chars, "one SendInput call per character");
    for (call, ch) in calls.iter().zip(text.chars()) {
        let units: Vec<u16> = call.iter().filter(|e| !e.key_up).map(|e| e.unit).collect();
        let mut buf = [0u16; 2];
        assert_eq!(units, ch.encode_utf16(&mut buf).to_vec());
        assert_eq!(call.len(), units.len() * 2, "down and up of the same unit");
    }
    assert_eq!(inj.platform().pauses, vec![10; chars - 1]);
}

#[test]
fn paced_class_keeps_a_surrogate_pair_in_one_call() {
    let current = notepad_current();
    let target = target_of(&current);
    let mock = MockPlatform::new(Ok(current));
    let mut inj = injector(mock, paced_config(5));
    let report = inj.commit(&target, "a\u{1F600}b");
    assert!(report.fully_delivered(), "{report:?}");
    let sizes: Vec<usize> = inj.platform().sent.iter().map(Vec::len).collect();
    assert_eq!(sizes, vec![2, 4, 2]);
    assert_eq!(inj.platform().pauses, vec![5, 5]);
}

#[test]
fn paced_class_still_stops_when_focus_moves() {
    let current = notepad_current();
    let target = target_of(&current);
    let mut mock = MockPlatform::new(Ok(current));
    mock.focus_after_first_query = Some(Ok(edit_current(1, 3)));
    let mut inj = injector(mock, paced_config(10));
    let text: String = std::iter::repeat_n('ک', 80).collect();
    let report = inj.commit(&target, &text);
    assert!(!report.fully_delivered(), "{report:?}");
    assert!(report.failure.is_some());
    let delivered = report.delivered_text.chars().count();
    assert!(
        delivered <= 32,
        "revalidated within one 64-event window: {delivered}"
    );
}

#[test]
fn other_classes_and_zero_delay_are_not_paced() {
    let current = edit_current(1, 2);
    let target = target_of(&current);
    let mock = MockPlatform::new(Ok(current));
    let mut inj = injector(mock, paced_config(10));
    assert!(inj.commit(&target, "سلام").fully_delivered());
    assert_eq!(inj.platform().sent.len(), 1);
    assert!(inj.platform().pauses.is_empty());

    let current = notepad_current();
    let target = target_of(&current);
    let mock = MockPlatform::new(Ok(current));
    let mut inj = injector(mock, paced_config(0));
    assert!(inj.commit(&target, "سلام").fully_delivered());
    assert_eq!(inj.platform().sent.len(), 1);
    assert!(inj.platform().pauses.is_empty());
}
