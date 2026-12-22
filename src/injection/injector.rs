//! Commit orchestration over a mockable [`InjectionPlatform`].
//!
//! [`Injector::commit`] is the single path that turns text + a captured
//! [`FocusTarget`] into delivered keystrokes:
//!
//! 1. revalidate the target (and re-classify it) immediately before
//!    delivery (requirements 6, 8, 15);
//! 2. Unicode `SendInput` first (requirement 9), tracking exactly how many
//!    UTF-16 units landed;
//! 3. the controlled clipboard fallback for the undelivered remainder only
//!    (requirements 11–14), gated by [`decide_fallback`] and a second
//!    revalidation right before the synthesized Ctrl+V;
//! 4. everything undelivered goes to the [`RecoveryBuffer`] with a visible
//!    [`CommitReport`] (requirement 16) — never silently dropped.
//!
//! No code path calls `SetForegroundWindow` (requirement 7); replaying
//! recovery text happens only through [`Injector::replay_recovered`], which
//! demands an explicit user action and a user-chosen target (requirement 17).

use crate::injection::clipboard::{
    ClipboardSnapshot, RestoreAction, decide_fallback, decide_restore,
};
use crate::injection::focus::{TargetPolicy, classify_target_with, revalidate};
use crate::injection::recovery::{RecoveryBuffer, TargetDescriptor};
use crate::injection::unicode::{
    UnicodeEvent, delivered_prefix_bytes, plan_unicode, planned_units,
};
use crate::injection::{CurrentFocus, FocusTarget, RefuseReason};

/// Delivery strategy (configuration `[injection].strategy`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Strategy {
    /// Unicode SendInput first, controlled clipboard fallback for the
    /// remainder when `clipboard_fallback` allows it.
    Auto,
    /// Unicode SendInput only; failures go to recovery, the clipboard is
    /// never touched.
    SendInputOnly,
    /// Controlled clipboard paste only (still fully revalidated and
    /// sequence-guarded); SendInput is never used.
    ClipboardOnly,
}

/// Which delivery mechanism a commit attempted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    /// Unicode `SendInput` (`KEYEVENTF_UNICODE`).
    SendInput,
    /// Controlled clipboard write + synthesized Ctrl+V.
    ClipboardPaste,
}

/// Maximum `SendInput` events per chunk (64 events = 32 UTF-16 units).
pub const SEND_CHUNK_EVENTS: usize = 64;

/// Why chunked sending stopped early.
#[derive(Debug)]
enum ChunkStop {
    /// Revalidation failed between chunks: focus moved or the target died.
    FocusMoved { units: usize, reason: RefuseReason },
    /// `SendInput` itself failed after `units` complete units.
    Failed { units: usize, reason: RefuseReason },
}

/// End index (exclusive) of the chunk starting at `start`: at most `max`
/// events, never splitting one `char`'s events. A single `char` with more
/// events than `max` still forms one whole chunk.
fn chunk_end(planned: &[UnicodeEvent], start: usize, max: usize) -> usize {
    let limit = (start + max.max(1)).min(planned.len());
    if limit == planned.len() {
        return limit;
    }
    let mut end = limit;
    while end > start && planned[end].source == planned[end - 1].source {
        end -= 1;
    }
    if end == start {
        // One char larger than the chunk: take it whole.
        end = limit;
        while end < planned.len() && planned[end].source == planned[end - 1].source {
            end += 1;
        }
    }
    end
}

/// Injector behavior knobs (built from the `[injection]` config section).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InjectorConfig {
    /// Delivery strategy ([`Strategy::Auto`] is the default).
    pub strategy: Strategy,
    /// Allow the controlled clipboard fallback after SendInput failures.
    pub clipboard_fallback: bool,
    /// Additional window classes accepted as targets, besides the built-in
    /// edit/RichEdit list.
    pub extra_target_classes: Vec<String>,
    /// Which applications may receive text (`injection.allow_apps` /
    /// `injection.deny_apps`).
    pub policy: TargetPolicy,
    /// Window classes (case-insensitive) that receive text one character
    /// per `SendInput` call, with [`InjectorConfig::paced_delay_ms`] between
    /// characters (`injection.paced_classes`). For editors that read a
    /// batch of `VK_PACKET` key events late and then type the batch's last
    /// character for every key (seen in the Windows 11 Notepad editor,
    /// `RichEditD2DPT`: «می‌کنم» arrived as «مممممم»).
    pub paced_classes: Vec<String>,
    /// Pause between characters for a paced class (ms; 0 = no pacing).
    pub paced_delay_ms: u64,
}

impl InjectorConfig {
    /// Whether text for `target` is sent one character at a time.
    pub fn is_paced(&self, target: &FocusTarget) -> bool {
        self.paced_delay_ms > 0
            && self
                .paced_classes
                .iter()
                .any(|c| c.eq_ignore_ascii_case(&target.focus_class))
    }
}

impl Default for InjectorConfig {
    fn default() -> Self {
        Self {
            strategy: Strategy::Auto,
            clipboard_fallback: true,
            extra_target_classes: Vec::new(),
            policy: TargetPolicy::default(),
            paced_classes: Vec::new(),
            paced_delay_ms: 0,
        }
    }
}

/// What one [`Injector::commit`] did (visible delivery and clipboard status).
/// Callers must surface `clipboard_restore_error` even when the dictated text
/// itself was successfully delivered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitReport {
    /// UTF-16 units planned for the whole text.
    pub planned_units: usize,
    /// UTF-16 units delivered (SendInput + clipboard paste together).
    pub delivered_units: usize,
    /// Exact delivered text prefix (may be empty).
    pub delivered_text: String,
    /// Text parked in the recovery buffer (may be empty).
    pub recovered_text: String,
    /// Delivery mechanisms attempted, in order.
    pub tried: Vec<Delivery>,
    /// Present when delivery did not fully succeed.
    pub failure: Option<RefuseReason>,
    /// Clipboard restoration outcome (only when the clipboard path ran).
    pub clipboard_restore: Option<RestoreAction>,
    /// Restoration error, if the clipboard path could not put the original
    /// formats back. Never suppress this: callers should show it to the user.
    pub clipboard_restore_error: Option<RefuseReason>,
}

impl CommitReport {
    fn new(planned_units: usize) -> Self {
        Self {
            planned_units,
            delivered_units: 0,
            delivered_text: String::new(),
            recovered_text: String::new(),
            tried: Vec::new(),
            failure: None,
            clipboard_restore: None,
            clipboard_restore_error: None,
        }
    }

    /// True when every planned unit was delivered and nothing was recovered.
    pub fn fully_delivered(&self) -> bool {
        self.failure.is_none() && self.recovered_text.is_empty()
    }
}

/// Why [`Injector::replay_recovered`] could not start a replay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplayError {
    /// No recovery entry with this id.
    MissingEntry(u64),
}

impl core::fmt::Display for ReplayError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::MissingEntry(id) => write!(f, "no recovery entry {id}"),
        }
    }
}

impl std::error::Error for ReplayError {}

/// Everything the injector needs from the OS (or a test double).
///
/// The Windows implementation is [`crate::injection::platform::Win32Platform`].
pub trait InjectionPlatform {
    /// Capture the current injection target (foreground window + focused
    /// control) together with its live control state (requirements 1, 2).
    fn capture_focus(&mut self) -> Result<(FocusTarget, CurrentFocus), RefuseReason>;

    /// Snapshot the current focus state for revalidation (requirement 6).
    fn query_focus(&mut self) -> Result<CurrentFocus, RefuseReason>;

    /// Whether a captured window handle is still alive (requirement 6:
    /// destroyed-HWND detection).
    fn window_alive(&mut self, window: crate::injection::WindowId) -> bool;

    /// Deliver Unicode events (`KEYEVENTF_UNICODE`); the returned count is
    /// the number of complete UTF-16 units delivered (requirement 9).
    fn send_unicode(&mut self, events: &[UnicodeEvent]) -> Result<usize, RefuseReason>;

    /// Snapshot the clipboard (sequence + formats + preserved bytes).
    fn clipboard_snapshot(&mut self) -> Result<ClipboardSnapshot, RefuseReason>;

    /// Current clipboard sequence number (requirement 14).
    fn clipboard_sequence(&mut self) -> u32;

    /// Controlled `CF_UNICODETEXT` write guarded by `snapshot`'s sequence
    /// number (requirement 14); returns the sequence number after the
    /// write.
    fn clipboard_write_text(
        &mut self,
        snapshot: &ClipboardSnapshot,
        text: &str,
    ) -> Result<u32, RefuseReason>;

    /// Re-offer a preserved snapshot (requirement 12), guarded by the
    /// sequence number our write produced.
    fn clipboard_restore(
        &mut self,
        snapshot: &ClipboardSnapshot,
        sequence_after_our_write: u32,
    ) -> Result<(), RefuseReason>;

    /// Synthesize Ctrl+V (goes to the current input destination).
    fn send_paste(&mut self) -> Result<(), RefuseReason>;

    /// Monotonic milliseconds for report/recovery timestamps.
    fn now_ms(&mut self) -> u64;

    /// Wait `ms` milliseconds between paced characters
    /// ([`InjectorConfig::paced_classes`]). Test doubles may record instead.
    fn pause_ms(&mut self, ms: u64) {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }

    /// True when real user input (a mouse click or a key press, not Sones'
    /// own synthesized keystrokes) happened after `since_ms` (the
    /// [`InjectionPlatform::now_ms`] clock). `follow_focus` re-binds to a
    /// newly focused field only with this evidence of an explicit choice.
    ///
    /// The default reports no input, so a platform that cannot tell never
    /// moves dictated text to another window on its own.
    fn user_input_since(&mut self, since_ms: u64) -> bool {
        let _ = since_ms;
        false
    }

    /// Synthesize `count` Backspace key presses (goes to the current input
    /// destination); returns how many were delivered. Used only by
    /// streaming delivery to correct text Sones itself typed moments
    /// earlier into the same, revalidated field ([`Injector::erase`]).
    ///
    /// The default refuses without sending anything, so a platform that
    /// cannot synthesize keys never erases (streaming then appends).
    fn send_backspaces(&mut self, count: usize) -> Result<usize, RefuseReason> {
        Err(RefuseReason::SendInputFailed {
            delivered_units: 0,
            planned_units: count,
        })
    }
}

/// Orchestrates capture, validation, delivery and recovery.
pub struct Injector<P: InjectionPlatform> {
    platform: P,
    config: InjectorConfig,
    recovery: RecoveryBuffer,
}

impl<P: InjectionPlatform> Injector<P> {
    /// Wrap a platform with behavior configuration.
    pub fn new(platform: P, config: InjectorConfig) -> Self {
        Self {
            platform,
            config,
            recovery: RecoveryBuffer::new(),
        }
    }

    /// The underlying platform (e.g. the lab's window helpers).
    pub fn platform(&self) -> &P {
        &self.platform
    }

    /// Mutable platform access (e.g. to reposition the lab overlay).
    pub fn platform_mut(&mut self) -> &mut P {
        &mut self.platform
    }

    /// The recovery buffer (requirements 16, 17).
    pub fn recovery(&self) -> &RecoveryBuffer {
        &self.recovery
    }

    /// Copy recovery text to the OS clipboard after an explicit user action.
    /// This intentionally replaces clipboard contents; it never pastes or
    /// injects the text into a focused application.
    pub fn copy_text_to_clipboard(&mut self, text: &str) -> Result<(), RefuseReason> {
        if text.is_empty() {
            return Ok(());
        }
        let snapshot = self.platform.clipboard_snapshot()?;
        self.platform.clipboard_write_text(&snapshot, text)?;
        Ok(())
    }

    /// Mutable recovery buffer access (explicit user take/replay actions).
    pub fn recovery_mut(&mut self) -> &mut RecoveryBuffer {
        &mut self.recovery
    }

    /// Change the delivery strategy in place (keeps the recovery buffer;
    /// used by the lab's strategy buttons).
    pub fn set_strategy(&mut self, strategy: Strategy) {
        self.config.strategy = strategy;
    }

    /// Capture the injection target *before* any overlay is shown
    /// (requirements 1, 2). Unsupported controls are refused here already
    /// (requirement 15).
    pub fn capture_target(&mut self) -> Result<FocusTarget, RefuseReason> {
        let (target, current) = self.platform.capture_focus()?;
        // Capture and query are separate Win32 calls. If focus moved between
        // them, do not hand out a target assembled from mismatched snapshots.
        revalidate(&target, &current)?;
        classify_target_with(
            &current,
            &self.config.extra_target_classes,
            &self.config.policy,
        )?;
        Ok(target)
    }

    /// Platform clock (ms), for binding marks.
    pub fn now_ms(&mut self) -> u64 {
        self.platform.now_ms()
    }

    /// Whether real user input happened after `since_ms` (see
    /// [`InjectionPlatform::user_input_since`]).
    pub fn user_input_since(&mut self, since_ms: u64) -> bool {
        self.platform.user_input_since(since_ms)
    }

    /// Revalidate the captured target against the live focus state and its
    /// support class (requirements 6, 8, 15).
    ///
    /// Target liveness is checked first: when the captured control was
    /// destroyed (even if the parent window survives and holds focus now),
    /// the refusal is [`RefuseReason::TargetDestroyed`], not a focus change.
    pub fn revalidate_now(&mut self, target: &FocusTarget) -> Result<(), RefuseReason> {
        if !self.platform.window_alive(target.focus)
            || !self.platform.window_alive(target.foreground)
        {
            return Err(RefuseReason::TargetDestroyed);
        }
        let now = self.platform.query_focus()?;
        revalidate(target, &now)?;
        classify_target_with(&now, &self.config.extra_target_classes, &self.config.policy)
    }

    /// Erase the last `count` characters Sones itself typed into `target`
    /// (streaming correction). The target is revalidated (window, control,
    /// password/deny/elevation policy) immediately before the key presses,
    /// exactly like [`Injector::commit`]; nothing is erased when it fails.
    /// Returns the number of Backspaces delivered; a short count is an
    /// error carrying the delivered number.
    pub fn erase(&mut self, target: &FocusTarget, count: usize) -> Result<usize, RefuseReason> {
        if count == 0 {
            return Ok(0);
        }
        self.revalidate_now(target)?;
        let sent = self.platform.send_backspaces(count)?;
        if sent < count {
            return Err(RefuseReason::SendInputFailed {
                delivered_units: sent,
                planned_units: count,
            });
        }
        Ok(sent)
    }

    /// Commit `text` to the captured `target` (requirements 6–16).
    ///
    /// Every failure ends in a visible [`CommitReport`] and, for undelivered
    /// text, a [`RecoveryBuffer`] entry — never a silent drop.
    pub fn commit(&mut self, target: &FocusTarget, text: &str) -> CommitReport {
        let planned = plan_unicode(text);
        let planned_count = planned_units(&planned);
        let mut report = CommitReport::new(planned_count);
        if text.is_empty() {
            return report;
        }

        // (6, 8, 15) — refuse before anything is typed or copied.
        if let Err(reason) = self.revalidate_now(target) {
            return self.finish_refusal(target, text, report, reason);
        }

        let mut delivered_units = 0usize;
        let mut partial_send = false;
        let mut last_failure: Option<RefuseReason> = None;
        if self.config.strategy != Strategy::ClipboardOnly {
            // (9) Unicode SendInput is the primary strategy.
            report.tried.push(Delivery::SendInput);
            match self.send_chunked(target, &planned) {
                Ok(units) if units >= planned_count => {
                    report.delivered_units = planned_count;
                    report.delivered_text = text.to_string();
                    return report;
                }
                Err(ChunkStop::FocusMoved { units, reason }) => {
                    // Focus left the target between chunks. Stop typing;
                    // the exact delivered prefix is known, and the rest must
                    // not be pasted anywhere (that would be the wrong window).
                    partial_send = true;
                    delivered_units = units;
                    last_failure = Some(reason);
                }
                Err(ChunkStop::Failed { units: 0, reason }) => {
                    last_failure = Some(reason);
                }
                Err(ChunkStop::Failed { units, .. }) | Ok(units) => {
                    // A short SendInput result may have emitted an event
                    // inside a UTF-16 character (or left a key-up uncertain).
                    // Do not automatically paste/replay after any partial OS
                    // insertion: the actual delivered suffix is ambiguous.
                    partial_send = true;
                    delivered_units = units;
                    last_failure = Some(RefuseReason::SendInputFailed {
                        delivered_units: units,
                        planned_units: planned_count,
                    });
                }
            }
        } else if !self.config.clipboard_fallback {
            // Contradictory configuration: neither strategy may run.
            let reason = RefuseReason::ClipboardUnavailable {
                detail: "strategy=clipboard with clipboard_fallback=false".into(),
            };
            return self.finish_refusal(target, text, report, reason);
        }

        let delivered_bytes = delivered_prefix_bytes(&planned, delivered_units, text);
        let remaining = &text[delivered_bytes..];

        // (11) Clipboard paste only as a controlled fallback.
        if !partial_send
            && self.config.strategy != Strategy::SendInputOnly
            && self.config.clipboard_fallback
        {
            report.tried.push(Delivery::ClipboardPaste);
            match self.clipboard_fallback(target, remaining, &mut report) {
                Ok(()) => {
                    // The remainder was pasted: everything landed.
                    report.delivered_units = planned_count;
                    report.delivered_text = text.to_string();
                    return report;
                }
                Err(reason) => {
                    last_failure = Some(reason);
                }
            }
        }

        // (16) Park the undelivered tail with a visible failure.
        let reason = last_failure.unwrap_or(RefuseReason::SendInputFailed {
            delivered_units,
            planned_units: planned_count,
        });
        report.delivered_units = delivered_units;
        report.delivered_text = text[..delivered_bytes].to_string();
        self.finish_refusal(target, remaining, report, reason)
    }

    /// Explicit-user-action replay of one recovery entry into a target the
    /// user chose (requirement 17).
    ///
    /// The target goes through the full revalidation path; undelivered text
    /// is re-buffered by [`Injector::commit`] itself. Nothing replays
    /// automatically into whatever happens to be focused.
    pub fn replay_recovered(
        &mut self,
        id: u64,
        target: &FocusTarget,
    ) -> Result<CommitReport, ReplayError> {
        let entry = self
            .recovery
            .take(id)
            .ok_or(ReplayError::MissingEntry(id))?;
        Ok(self.commit(target, &entry.text))
    }

    /// Controlled clipboard fallback for `remaining` (requirements 11–14).
    ///
    /// Sequence checks guard the write and the restore; the target is
    /// revalidated once more before the synthesized Ctrl+V (requirement 8).
    fn clipboard_fallback(
        &mut self,
        target: &FocusTarget,
        remaining: &str,
        report: &mut CommitReport,
    ) -> Result<(), RefuseReason> {
        let snapshot = self.platform.clipboard_snapshot()?;
        // (13, 14) — refuse non-preservable formats and raced copies.
        decide_fallback(&snapshot, self.platform.clipboard_sequence())?;
        // (14) — the write adapter re-checks the sequence immediately before
        // EmptyClipboard; the return value is the sequence after our write.
        let seq_after = self.platform.clipboard_write_text(&snapshot, remaining)?;
        // (8) — one more revalidation before the paste keystrokes land.
        if let Err(reason) = self.revalidate_now(target) {
            self.restore_if_untouched(&snapshot, seq_after, report);
            return Err(reason);
        }
        if let Err(reason) = self.platform.send_paste() {
            // The paste failed: restore when still safe, and surface any
            // restoration failure independently from the text-delivery error.
            self.restore_if_untouched(&snapshot, seq_after, report);
            return Err(reason);
        }
        self.restore_if_untouched(&snapshot, seq_after, report);
        Ok(())
    }

    fn restore_if_untouched(
        &mut self,
        snapshot: &ClipboardSnapshot,
        seq_after: u32,
        report: &mut CommitReport,
    ) {
        match decide_restore(seq_after, self.platform.clipboard_sequence()) {
            RestoreAction::Restore => match self.platform.clipboard_restore(snapshot, seq_after) {
                Ok(()) => report.clipboard_restore = Some(RestoreAction::Restore),
                Err(reason) => {
                    let visible = RefuseReason::ClipboardRestoreFailed {
                        detail: reason.to_string(),
                    };
                    report.clipboard_restore = Some(RestoreAction::Failed);
                    report.clipboard_restore_error = Some(visible);
                }
            },
            RestoreAction::Skip => report.clipboard_restore = Some(RestoreAction::Skip),
            RestoreAction::Failed => unreachable!("decide_restore never returns Failed"),
        }
    }

    /// Send `planned` in chunks of at most [`SEND_CHUNK_EVENTS`] events,
    /// split only at `char` boundaries, revalidating the target before every
    /// chunk after the first. This narrows the unavoidable Win32 window
    /// between "focus checked" and "keys delivered" from the whole text to
    /// one short chunk, and stops typing as soon as focus moves.
    ///
    /// A paced target ([`InjectorConfig::is_paced`]) gets one `char` per
    /// `SendInput` call with a pause in between; it is still revalidated at
    /// least every [`SEND_CHUNK_EVENTS`] events.
    ///
    /// Returns the number of complete UTF-16 units delivered.
    fn send_chunked(
        &mut self,
        target: &FocusTarget,
        planned: &[UnicodeEvent],
    ) -> Result<usize, ChunkStop> {
        let paced = self.config.is_paced(target);
        let max = if paced { 1 } else { SEND_CHUNK_EVENTS };
        let mut delivered = 0usize;
        let mut start = 0usize;
        let mut since_check = 0usize;
        while start < planned.len() {
            let end = chunk_end(planned, start, max);
            if start > 0 {
                if paced {
                    self.platform.pause_ms(self.config.paced_delay_ms);
                }
                if !paced || since_check + (end - start) > SEND_CHUNK_EVENTS {
                    if let Err(reason) = self.revalidate_now(target) {
                        return Err(ChunkStop::FocusMoved {
                            units: delivered,
                            reason,
                        });
                    }
                    since_check = 0;
                }
            }
            since_check += end - start;
            let chunk = &planned[start..end];
            let want = planned_units(chunk);
            match self.platform.send_unicode(chunk) {
                Ok(units) if units >= want => delivered += want,
                Ok(units) => return Ok(delivered + units),
                Err(reason) => {
                    return Err(ChunkStop::Failed {
                        units: delivered,
                        reason,
                    });
                }
            }
            start = end;
        }
        Ok(delivered)
    }

    /// Record the refusal visibly: recovery entry + report fields.
    fn finish_refusal(
        &mut self,
        target: &FocusTarget,
        undelivered: &str,
        mut report: CommitReport,
        reason: RefuseReason,
    ) -> CommitReport {
        if !undelivered.is_empty() {
            let now = self.platform.now_ms();
            self.recovery.push(
                undelivered,
                reason.clone(),
                &TargetDescriptor::from_target(target),
                now,
            );
            report.recovered_text = undelivered.to_string();
        }
        report.failure = Some(reason);
        report
    }
}
