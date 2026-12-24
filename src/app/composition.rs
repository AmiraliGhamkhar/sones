//! Composition root for the live dictation path.
//!
//! `ApplicationCore` owns the capture adapter, dictation controller, medical
//! text pipeline, focus/injection adapter and recovery persistence. It is
//! driven by [`ApplicationService`] on a worker thread; the renderer only
//! exchanges bounded actions and snapshots through `UiMailbox`.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::asr::model_assets::ModelCapabilities;
use crate::asr::{AsrEngine, EngineConfig, NullEngine};
use crate::audio::{
    CaptureConfig, CaptureHost, CaptureSession, DeviceSelector, FrontEnd, FrontEndConfig,
    LevelMonitor, ShutdownPolicy,
};
use crate::config::Config;
use crate::dictation::{
    DictationController, DictationSpec, EouPolicy, MonotonicClock, StopPolicy, engine_factory,
};
use crate::error::{AudioError, Error};
use crate::injection::injector::{CommitReport, InjectionPlatform, Injector, InjectorConfig};
use crate::injection::recovery_store::RecoveryStore;
use crate::injection::{
    BindingDecision, FocusTarget, RefuseReason, TargetDescriptor, WindowId, decide_binding,
};

use super::live::{LiveDelivery, compose_segment};
use super::stream::{AppendPlan, Correction, StreamState, StreamedSentence, plan_append};
use crate::processing::{NormalizeOptions, Pipeline, TermStyle, review};
use crate::ui::floating::{
    UiAction, UiMailbox, UiSnapshot, copied_message_fa, diverged_message_fa, error_message_fa,
    untyped_text_message_fa,
};

/// Minimum spacing between focus probes while sentences are pending
/// (`follow_focus`, no new sentence). Two consecutive probes must resolve
/// the same valid field before pending text is typed, so a field that
/// focus only passes through is never written to.
const PENDING_PROBE_INTERVAL: Duration = Duration::from_millis(250);

/// Result of one explicit stop. Text is held for the UI only and never logged.
#[derive(Debug, Clone)]
pub struct StopOutcome {
    /// Final committed transcript after deterministic normalization/rules.
    pub finalized_text: String,
    /// Delivery report, when there was text to deliver or recover. In live
    /// mode this aggregates every segment delivered during the episode.
    pub delivery: Option<CommitReport>,
    /// Segments delivered or parked during the episode (live mode; 1 or 0
    /// in on-stop mode).
    pub segments: usize,
}

/// Owns the application subsystems and enforces one active dictation episode.
pub struct ApplicationCore<H: CaptureHost, P: InjectionPlatform> {
    config: Config,
    host: H,
    controller: DictationController,
    capture: Option<CaptureSession>,
    injector: Injector<P>,
    pipeline: Pipeline,
    recovery_store: RecoveryStore,
    persisted_recovery_count: usize,
    /// Recovery entries already on disk when this core started (earlier
    /// sessions); the badge count adds this session's entries.
    recovery_baseline: usize,
    target: Option<FocusTarget>,
    target_capture_error: Option<RefuseReason>,
    microphone_available: bool,
    microphone_names: Vec<String>,
    last_error_fa: Option<String>,
    last_outcome: Option<StopOutcome>,
    inspection_open: bool,
    recovery_inspection_open: bool,
    recovery_preview: Vec<String>,
    live: LiveDelivery,
    live_active: bool,
    /// follow_focus: composed sentences waiting for a valid text field, in
    /// order. Never typed out of order; parked for recovery at Stop.
    pending: Vec<String>,
    /// follow_focus: focused controls (HWND + UI Automation element) that
    /// already received text this episode (the first text typed into a new
    /// field drops its leading separator space).
    delivered_to: Vec<(WindowId, String)>,
    /// follow_focus: the window + control sentences are bound to. Moves
    /// only at a sentence boundary, to a valid target the user explicitly
    /// chose (see [`crate::injection::binding`]).
    bound: Option<FocusTarget>,
    /// Platform time of the last binding or successful delivery: user
    /// input after it is what makes a focus change an explicit choice.
    bind_mark_ms: u64,
    /// follow_focus: binding of the sentence that is currently being
    /// spoken, fixed when its first word appeared.
    sentence: Option<BindingDecision>,
    /// follow_focus: when the pending queue was last probed and which
    /// valid field (foreground, focus) that probe resolved.
    pending_probe: Option<(Instant, Option<(WindowId, WindowId)>)>,
    /// follow_focus: when the pending queue was first seen non-empty; after
    /// `injection.pending_hold_ms` the held sentences become untyped text.
    pending_since: Option<Instant>,
    /// DC removal + high-pass applied to captured audio before ASR.
    front_end: FrontEnd,
    /// Input level for the overlay meter and quiet/clipping warnings.
    level: LevelMonitor,
    /// streaming: text of the open sentence typed while speaking, and the
    /// window + control it is bound to.
    stream: StreamState,
}

impl<H: CaptureHost, P: InjectionPlatform> ApplicationCore<H, P> {
    /// Build the complete core from validated local configuration and an
    /// already-created platform audio/injection adapter.
    pub fn new(
        config: Config,
        engine_factory: crate::dictation::EngineFactory,
        capabilities: ModelCapabilities,
        host: H,
        platform: P,
        recovery_store: RecoveryStore,
    ) -> Result<Self, Error> {
        config.validate()?;
        let pipeline = Pipeline::new(
            NormalizeOptions {
                digits: config.processing.digit_style(),
            },
            config.processing.enable_context_dependent_terms,
        )?
        .with_remove_fillers(config.processing.remove_fillers)
        .with_term_style(TermStyle::from_config(&config.processing.term_style));
        let spec = DictationSpec {
            engine_factory,
            queue_capacity_frames: (config.audio.queue_capacity_ms as usize)
                .saturating_mul(16)
                .max(1),
            eou_policy: match config.session.eou_policy.as_str() {
                "record" => EouPolicy::Record,
                "auto-stop" => EouPolicy::AutoStop,
                _ => EouPolicy::Signal,
            },
            eou_min_p: config.session.eou_min_p,
            silence_fallback_ms: config.session.silence_fallback_ms,
            force_silence_fallback: config.session.force_silence_fallback,
            capabilities,
            transcript_max_words: config.session.transcript_max_words,
            clock: Arc::new(MonotonicClock::new()),
        };
        let front_end_config = FrontEndConfig::from_audio(&config.audio);
        let injector = Injector::new(
            platform,
            InjectorConfig {
                strategy: config.injection.strategy(),
                clipboard_fallback: config.injection.clipboard_fallback,
                policy: config.injection.target_policy(),
                extra_target_classes: config.injection.extra_target_classes.clone(),
                paced_classes: config.injection.paced_classes.clone(),
                paced_delay_ms: config.injection.paced_delay_ms,
            },
        );
        let mut core = Self {
            config,
            host,
            controller: DictationController::new(spec),
            capture: None,
            injector,
            pipeline,
            recovery_store,
            persisted_recovery_count: 0,
            recovery_baseline: 0,
            target: None,
            target_capture_error: None,
            microphone_available: false,
            microphone_names: Vec::new(),
            last_error_fa: None,
            last_outcome: None,
            inspection_open: false,
            recovery_inspection_open: false,
            recovery_preview: Vec::new(),
            live: LiveDelivery::new(),
            live_active: false,
            pending: Vec::new(),
            delivered_to: Vec::new(),
            bound: None,
            bind_mark_ms: 0,
            sentence: None,
            pending_probe: None,
            pending_since: None,
            front_end: FrontEnd::new(front_end_config),
            level: LevelMonitor::default(),
            stream: StreamState::new(),
        };
        core.refresh_microphone();
        core.recovery_baseline = core
            .recovery_store
            .review()
            .map(|entries| entries.len())
            .unwrap_or(0);
        Ok(core)
    }

    /// Local-model constructor used by application startup. TinyASR assets
    /// are loaded once and never fetched from a network.
    pub fn from_local_config(
        config: Config,
        host: H,
        platform: P,
        recovery_store: RecoveryStore,
    ) -> Result<Self, Error> {
        config.validate()?;
        let engine_config = EngineConfig::from_config(&config);
        let (factory, capabilities) = if config.asr.engine == "null" {
            let language = config.app.language.clone();
            let factory: crate::dictation::EngineFactory =
                Arc::new(move || Ok(Box::new(NullEngine::new(&language)) as Box<dyn AsrEngine>));
            (factory, ModelCapabilities { eou_head: false })
        } else {
            let models = crate::asr::tiny::AsrModels::load(&engine_config)?;
            let capabilities = models.capabilities();
            (engine_factory(models, engine_config), capabilities)
        };
        Self::new(
            config,
            factory,
            capabilities,
            host,
            platform,
            recovery_store,
        )
    }

    /// Current microphone availability for UI status.
    pub fn microphone_available(&self) -> bool {
        self.microphone_available
    }

    /// Begin listening. Repeated Start while active is a no-op. The focus
    /// target is captured before the episode; if unsupported/unavailable,
    /// later finalized text is parked for explicit recovery instead.
    pub fn start(&mut self) -> Result<(), Error> {
        if self.capture.is_some() {
            return Ok(());
        }
        let state = self.controller.status().state;
        if state == crate::dictation::DictationState::RecoverableError {
            self.controller.resume()?;
        } else if state.can_start() {
            self.target = None;
            self.target_capture_error = None;
            self.last_outcome = None;
            self.live = LiveDelivery::new();
            self.live_active = self.config.injection.live();
            self.pending.clear();
            self.delivered_to.clear();
            self.pending_probe = None;
            self.pending_since = None;
            self.sentence = None;
            self.front_end.reset();
            self.level.reset();
            self.stream = StreamState::new();
            match self.injector.capture_target() {
                Ok(target) => {
                    tracing::info!(
                        target = %target.fingerprint(),
                        "dictation bound to the focused window"
                    );
                    self.target = Some(target);
                }
                Err(reason) => {
                    tracing::info!(reason = %reason, "no valid target at Start");
                    self.target_capture_error = Some(reason);
                }
            }
            // The field focused at Start is the user's explicit choice.
            self.bound = self.target.clone();
            self.bind_mark_ms = self.injector.now_ms();
            self.controller.start()?;
        } else {
            // Starting/listening/finalizing are idempotent from the UI.
            return Ok(());
        }

        let capture_config = CaptureConfig::from_audio(&self.config.audio);
        match crate::audio::start_capture(&self.host, &capture_config) {
            Ok(capture) => {
                self.capture = Some(capture);
                self.microphone_available = true;
                self.last_error_fa = None;
                self.last_outcome = None;
                Ok(())
            }
            Err(err) => {
                self.microphone_available = false;
                self.last_error_fa = Some(error_message_fa(&err.to_string()).to_string());
                if self.controller.status().state.can_stop() {
                    let _ = self.controller.stop(StopPolicy::Discard);
                }
                Err(Error::Audio(err))
            }
        }
    }

    /// Move queued capture frames into the controller. This is called by the
    /// service thread, never by an audio callback or rendering callback.
    pub fn pump_audio(&mut self) -> Result<usize, Error> {
        let Some(capture) = self.capture.as_ref() else {
            return Ok(0);
        };
        if let Some(err) = capture.poll_error() {
            let message = err.to_string();
            self.controller.note_audio_loss(&message);
            self.last_error_fa = Some(error_message_fa(&message).to_string());
            self.microphone_available = false;
            self.drain_and_close_capture()?;
            return Err(Error::Audio(err));
        }
        let status = self.controller.status();
        if !status.worker_alive
            && matches!(
                status.state,
                crate::dictation::DictationState::Starting
                    | crate::dictation::DictationState::Listening
                    | crate::dictation::DictationState::RecoverableError
                    | crate::dictation::DictationState::FatalError
            )
        {
            let detail = status
                .last_error
                .clone()
                .unwrap_or_else(|| "unexpected ASR worker termination".into());
            if status.state.accepts_audio() {
                self.controller.note_worker_failure(&detail);
            }
            self.last_error_fa = Some(error_message_fa(&detail).into());
            self.drain_and_close_capture()?;
            return Err(Error::Session(crate::error::SessionError::WorkerFailed(
                detail,
            )));
        }
        let queue = capture.queue().clone();
        let mut block = [0.0f32; 2048];
        let mut total = 0;
        loop {
            let count = queue.pop(&mut block);
            if count == 0 {
                break;
            }
            let chunk = self.front_end.process(&mut block[..count]);
            self.level.update(chunk);
            self.controller.push_audio(&block[..count]);
            total += count;
        }
        Ok(total)
    }

    /// Idempotently stop, finalize, post-process, and attempt one guarded
    /// injection into the target captured at Start. No focus restoration or
    /// background-HWND injection is attempted.
    pub fn stop(&mut self) -> Result<StopOutcome, Error> {
        if let Some(outcome) = self.last_outcome.clone() {
            if self.controller.status().state == crate::dictation::DictationState::Stopped {
                self.persisted_recovery_count = self
                    .recovery_store
                    .append_new(self.injector.recovery(), self.persisted_recovery_count)
                    .map_err(Error::Io)?;
                return Ok(outcome);
            }
        }
        if self.controller.status().state == crate::dictation::DictationState::Idle {
            return Ok(StopOutcome {
                finalized_text: String::new(),
                delivery: None,
                segments: 0,
            });
        }
        self.drain_and_close_capture()?;
        let stop_policy = if self.config.session.shutdown == ShutdownPolicy::Discard {
            StopPolicy::Discard
        } else {
            StopPolicy::Finalize
        };
        self.controller.stop(stop_policy)?;
        let outcome = if self.live_active {
            // Live mode: earlier sentences were typed already; flush only
            // the committed words that were not delivered yet.
            if let Err(err) = self.deliver_live(true) {
                self.last_error_fa = Some(error_message_fa(&err.to_string()).into());
            }
            if self.follows_focus() {
                // Last chance for held sentences; whatever still has no
                // valid field goes to recovery (never typed elsewhere).
                self.flush_pending(true);
            }
            self.live_active = false;
            self.sentence = None;
            self.bound = None;
            self.stream = StreamState::new();
            StopOutcome {
                finalized_text: self.live.text().to_string(),
                delivery: self.live.report().cloned(),
                segments: self.live.segments(),
            }
        } else {
            self.stop_deliver_once()
        };
        // Cache before disk I/O: a persistence error must never make a
        // repeated Stop inject the same finalized text a second time.
        self.last_outcome = Some(outcome.clone());
        self.target = None;
        match self
            .recovery_store
            .append_new(self.injector.recovery(), self.persisted_recovery_count)
        {
            Ok(count) => self.persisted_recovery_count = count,
            Err(err) => {
                self.last_error_fa = Some(error_message_fa(&err.to_string()).into());
                return Err(Error::Io(err));
            }
        }
        Ok(outcome)
    }

    /// Clinical review notice for a finished sentence (text never changed;
    /// only the flag kinds are logged, never the words).
    fn review_sentence(&mut self, text: &str) {
        let processing = &self.config.processing;
        if !processing.enabled || !processing.review_warnings {
            return;
        }
        let flags = review::review_flags(text, processing.review_negations);
        if let Some(notice) = review::notice_fa(&flags) {
            let kinds: Vec<&str> = flags.iter().map(review::ReviewFlag::kind).collect();
            tracing::info!(flags = ?kinds, "sentence flagged for clinical review");
            self.last_error_fa = Some(notice);
        }
    }

    /// On-stop mode: post-process the whole committed transcript and make
    /// one guarded injection into the target captured at Start.
    fn stop_deliver_once(&mut self) -> StopOutcome {
        let transcript = self.controller.transcript();
        let committed = join_words(&transcript.committed);
        let final_text = if self.config.processing.enabled {
            self.pipeline.process(&committed).text
        } else {
            committed
        };
        self.review_sentence(&final_text);

        let delivery = if final_text.is_empty() {
            None
        } else if let Some(target) = self.target.as_ref() {
            Some(self.injector.commit(target, &final_text))
        } else {
            let reason = self
                .target_capture_error
                .clone()
                .unwrap_or(RefuseReason::NoForegroundWindow);
            let now = self.injector.platform_mut().now_ms();
            self.injector.recovery_mut().push(
                &final_text,
                reason,
                &TargetDescriptor {
                    foreground: 0,
                    focus: 0,
                    class: "unavailable".into(),
                },
                now,
            );
            None
        };
        if delivery.as_ref().is_some_and(|report| {
            !report.fully_delivered() || report.clipboard_restore_error.is_some()
        }) {
            self.last_error_fa = Some(error_message_fa("injection failure").into());
        }
        let segments = usize::from(!final_text.is_empty());
        StopOutcome {
            finalized_text: final_text,
            delivery,
            segments,
        }
    }

    /// Live mode: deliver every committed sentence that is ready and not yet
    /// delivered. Called by the service loop after each audio pump; a no-op
    /// in on-stop mode and outside an active episode. Partial text is never
    /// typed (it stays in the overlay snapshot).
    pub fn pump_live(&mut self) -> Result<usize, Error> {
        if !self.live_active || self.capture.is_none() {
            return Ok(0);
        }
        if self.follows_focus() {
            self.open_sentence_if_started();
        }
        let delivered = self.deliver_live(false)?;
        if delivered == 0 && self.follows_focus() && !self.pending.is_empty() {
            self.retry_pending()?;
        }
        if self.config.injection.streaming() {
            self.stream_open_sentence();
        }
        Ok(delivered)
    }

    /// streaming: type the safe, already processed text of the open
    /// sentence (see [`super::stream`]). Only when no earlier text waits
    /// (held sentences, committed words not yet delivered) and delivery has
    /// not failed, so the field always receives text in order.
    ///
    /// Window safety: the sentence goes only to the window + control it is
    /// bound to (follow_focus: the binding fixed when its first word
    /// appeared; locked: the field focused at Start), never to a target
    /// with no binding. The target is revalidated immediately before every
    /// chunk (and again inside the injector); on a mismatch typing stops
    /// for this sentence and the rest goes to recovery at its commit.
    /// Numbers, doses, units and negations are held for the commit
    /// ([`super::stream::hold_clinical`]). Real user input seen between
    /// chunks is recorded so the commit never erases this sentence.
    fn stream_open_sentence(&mut self) {
        if !self.pending.is_empty() || self.live.failure().is_some() {
            return;
        }
        let transcript = self.controller.transcript();
        if self
            .live
            .undelivered(&transcript.committed, transcript.truncated_words)
            > 0
        {
            return;
        }
        let now = self.injector.now_ms();
        self.stream.observe(&transcript.provisional, now);
        let stable_ms = self.config.injection.stream_stable_ms;
        let Some((stable_raw, whole_raw)) = self.stream.raw_to_evaluate(now, stable_ms) else {
            return;
        };
        let target = if self.follows_focus() {
            match self.sentence.as_ref() {
                Some(BindingDecision::Keep(target) | BindingDecision::Rebind(target)) => {
                    target.clone()
                }
                // No valid, explicitly chosen field: the sentence is held
                // at its commit like in live mode; nothing is streamed.
                Some(BindingDecision::Unbound(_)) | None => return,
            }
        } else {
            match self.target.clone() {
                Some(target) => target,
                None => return,
            }
        };
        if let Some(bound) = self.stream.target()
            && !crate::injection::same_target(bound, &target)
        {
            // Never happens by construction (one binding per sentence);
            // refuse rather than split a sentence over two fields.
            self.stream.stop(RefuseReason::ElementChanged);
            return;
        }
        let (stable, whole) = if self.config.processing.enabled {
            (
                self.pipeline.process(&stable_raw).text,
                self.pipeline.process(&whole_raw).text,
            )
        } else {
            (stable_raw, whole_raw)
        };
        let safe = super::stream::hold_clinical(super::stream::safe_prefix(&stable, &whole));
        let key = (target.focus, target.element_id.clone());
        let separator =
            self.live.has_text() && (!self.follows_focus() || self.delivered_to.contains(&key));
        let Some(chunk) = self.stream.next_chunk(safe, separator) else {
            return;
        };
        // Input since our last chunk (GetLastInputInfo only keeps the
        // newest input, so it must be sampled before we type again).
        if let Some(last) = self.stream.last_typed_ms()
            && !self.stream.user_input()
            && self.injector.user_input_since(last)
        {
            tracing::info!("streaming: user input during the sentence; it will not be erased");
            self.stream.note_user_input();
        }
        // Re-check the bound window + control right before typing.
        if let Err(reason) = self.injector.revalidate_now(&target) {
            tracing::warn!(
                reason = %reason,
                bound = %target.fingerprint(),
                typed = self.stream.typed().chars().count(),
                "streaming: focus left the bound field; typing stopped, the rest goes to recovery"
            );
            if !self.stream.typed().is_empty() {
                self.last_error_fa = Some(error_message_fa("target window changed").into());
            }
            self.stream.stop(reason);
            return;
        }
        let recovery_before = self.injector.recovery().len();
        let mut report = self.injector.commit(&target, &chunk);
        // A chunk's undelivered rest is not parked on its own: the whole
        // rest of the sentence is parked once, at its commit.
        let parked: Vec<u64> = self.injector.recovery().entries()[recovery_before..]
            .iter()
            .map(|entry| entry.id)
            .collect();
        for id in parked {
            self.injector.recovery_mut().take(id);
        }
        let failure = if report.fully_delivered() {
            None
        } else {
            Some(
                report
                    .failure
                    .clone()
                    .unwrap_or(RefuseReason::TargetDestroyed),
            )
        };
        let typed_at = self.injector.now_ms();
        self.stream
            .mark_typed(&report.delivered_text, &target, failure.clone(), typed_at);
        if report.delivered_units > 0 {
            self.bind_mark_ms = self.injector.now_ms();
            if !self.delivered_to.contains(&key) {
                self.delivered_to.push(key);
            }
        }
        if let Some(reason) = failure {
            tracing::warn!(
                reason = %reason,
                "streaming chunk not fully delivered; typing stopped for this sentence"
            );
            if is_target_refusal(&reason) {
                self.last_error_fa = Some(error_message_fa("target window changed").into());
            } else {
                self.live.fail(reason);
                self.last_error_fa = Some(error_message_fa("injection failure").into());
            }
        } else if report.clipboard_restore_error.is_some() {
            self.last_error_fa = Some(error_message_fa("injection failure").into());
        }
        report.recovered_text.clear();
        report.failure = None;
        self.live.merge(report);
    }

    /// streaming: the open sentence was committed as `segment` (processed,
    /// composed). Complete it in its bound field:
    ///
    /// * the final text continues what was typed: type only the rest;
    /// * it does not ([`super::stream::plan_correction`]): with
    ///   `stream_correction = "replace"`, erase with Backspace only the
    ///   diverged tail of the text Sones typed in this sentence and type
    ///   the final rest, when every precondition holds (same window +
    ///   control focused and valid, no user input since the sentence's
    ///   first chunk, tail within `stream_max_backspace`, no number or
    ///   negation in it, unambiguous Backspace count); otherwise nothing is
    ///   erased and nothing more is typed: appending the final words after
    ///   the wrong ones left both versions in the field (duplicated text in
    ///   the first real Windows test), so the final sentence is kept as
    ///   untyped text and the user is asked to review the last sentence.
    ///
    /// Recovery is only for real safety refusals: typing stopped (the bound
    /// target changed or delivery failed), the bound field is not focused
    /// or no longer valid (password, denied, elevated), or injection
    /// failed. Returns false when nothing was streamed (the caller
    /// delivers the segment the usual way).
    fn finish_streamed(&mut self, segment: &str) -> bool {
        let Some(done) = self.stream.finish() else {
            return false;
        };
        let target = done.target.clone();
        let plan = plan_append(&done.typed, segment);
        let blocked = done
            .stopped
            .clone()
            .or_else(|| self.live.failure().cloned())
            .map(Err)
            .unwrap_or_else(|| self.injector.revalidate_now(&target));
        let correction = match plan {
            AppendPlan::Append(rest) => {
                if rest.trim().is_empty() {
                    return true;
                }
                if let Err(reason) = blocked {
                    self.refuse_rest(rest.trim_start(), reason, &target);
                    return true;
                }
                self.type_rest(&target, &rest);
                return true;
            }
            AppendPlan::Diverged(correction) => correction,
        };
        if let Err(reason) = blocked {
            // Typed words are wrong and the field cannot be fixed safely:
            // the full final sentence is kept for recovery.
            self.refuse_rest(&correction.full, reason, &target);
            return true;
        }
        match self.correction_erase_count(&done, &correction) {
            Ok(count) => match self.injector.erase(&target, count) {
                Ok(_) => {
                    tracing::info!(
                        erased = count,
                        typed = correction.replace_rest.chars().count(),
                        streamed = done.typed.chars().count(),
                        final_chars = segment.chars().count(),
                        "streamed sentence corrected: own diverged tail erased"
                    );
                    self.type_rest(&target, &correction.replace_rest);
                }
                Err(RefuseReason::SendInputFailed {
                    delivered_units: 0, ..
                }) => {
                    // Nothing was erased (e.g. a modifier key is held):
                    // appending would duplicate the changed words.
                    self.hold_diverged(&correction, "Backspace not sent", &done, segment, &target);
                }
                Err(reason) => {
                    tracing::warn!(
                        reason = %reason,
                        "streamed sentence: correction failed; final sentence held in recovery"
                    );
                    self.refuse_rest(&correction.full, reason, &target);
                }
            },
            Err(why) => self.hold_diverged(&correction, why, &done, segment, &target),
        }
        true
    }

    /// A streamed sentence whose typed words are wrong and cannot be
    /// erased safely: type nothing more (never both versions), keep the
    /// final sentence as untyped text and ask for a review.
    fn hold_diverged(
        &mut self,
        correction: &Correction,
        why: &'static str,
        done: &StreamedSentence,
        segment: &str,
        target: &FocusTarget,
    ) {
        tracing::warn!(
            why,
            kept = correction.keep,
            streamed = done.typed.chars().count(),
            final_chars = segment.chars().count(),
            "streamed text diverged and cannot be corrected safely; nothing appended, final sentence kept as untyped text"
        );
        self.park_text(&correction.full, RefuseReason::StreamedTextDiverged, target);
        self.last_error_fa = Some(diverged_message_fa().into());
    }

    /// Backspaces needed to erase the diverged tail of a streamed sentence,
    /// or why it must not be erased (then the final words are appended).
    fn correction_erase_count(
        &mut self,
        done: &StreamedSentence,
        correction: &Correction,
    ) -> Result<usize, &'static str> {
        let injection = &self.config.injection;
        if !injection.stream_replace() {
            return Err("stream_correction = append");
        }
        let max = injection.stream_max_backspace;
        let Some(count) = super::stream::backspace_count(&correction.erase_text) else {
            return Err("tail has characters editors erase differently");
        };
        if count > max {
            return Err("tail longer than stream_max_backspace");
        }
        if super::stream::is_clinical(&correction.erase_text) {
            return Err("tail holds a number or negation");
        }
        if done.user_input || self.injector.user_input_since(done.last_typed_ms) {
            return Err("user input since the sentence was typed");
        }
        Ok(count)
    }

    /// Type the rest of a streamed sentence into its bound field.
    fn type_rest(&mut self, target: &FocusTarget, rest: &str) {
        if rest.trim().is_empty() {
            return;
        }
        let report = self.injector.commit(target, rest);
        if report.fully_delivered() {
            self.bind_mark_ms = self.injector.now_ms();
            if report.clipboard_restore_error.is_some() {
                self.last_error_fa = Some(error_message_fa("injection failure").into());
            }
        } else {
            let reason = report
                .failure
                .clone()
                .unwrap_or(RefuseReason::TargetDestroyed);
            if is_target_refusal(&reason) {
                self.last_error_fa = Some(error_message_fa("target window changed").into());
            } else {
                self.live.fail(reason);
                self.last_error_fa = Some(error_message_fa("injection failure").into());
            }
        }
        self.live.merge(report);
    }

    /// A streamed sentence cannot be completed in its field (safety
    /// refusal): park `text` for recovery and tell the user.
    fn refuse_rest(&mut self, text: &str, reason: RefuseReason, target: &FocusTarget) {
        tracing::warn!(
            reason = %reason,
            bound = %target.fingerprint(),
            "streamed sentence: bound field not available; the rest goes to recovery"
        );
        let message = if is_target_refusal(&reason) {
            "target window changed"
        } else {
            "injection failure"
        };
        self.park_text(text, reason, target);
        self.last_error_fa = Some(error_message_fa(message).into());
    }

    /// Park `text` (never typed) in the recovery buffer for `target`.
    fn park_text(&mut self, text: &str, reason: RefuseReason, target: &FocusTarget) {
        if text.trim().is_empty() {
            return;
        }
        let now = self.injector.now_ms();
        self.injector.recovery_mut().push(
            text,
            reason,
            &TargetDescriptor::from_target(target),
            now,
        );
        self.live.note_parked(text);
    }

    /// True when live sentences follow the focused field this episode.
    fn follows_focus(&self) -> bool {
        self.live_active && self.config.injection.follow_focus()
    }

    /// follow_focus, no new sentence: re-probe focus at a bounded rate and
    /// type the pending sentences once the same valid field was seen on two
    /// consecutive probes. Sentences that waited longer than
    /// `injection.pending_hold_ms` are typed into a bound field that is
    /// focused now, or else kept as untyped text (never typed elsewhere)
    /// with a notice, so dictation never looks stuck.
    fn retry_pending(&mut self) -> Result<(), Error> {
        let now = Instant::now();
        let since = *self.pending_since.get_or_insert(now);
        let hold = self.config.injection.pending_hold_ms;
        if hold > 0 && now.duration_since(since) >= Duration::from_millis(hold) {
            match self.resolve_binding() {
                BindingDecision::Keep(target) | BindingDecision::Rebind(target) => {
                    self.deliver_pending_to(&target);
                }
                BindingDecision::Unbound(reason) => {
                    tracing::warn!(
                        pending = self.pending.len(),
                        reason = %reason,
                        hold_ms = hold,
                        "no valid text field in time; sentences kept as untyped text"
                    );
                    self.park_pending(reason, None);
                    self.last_error_fa = Some(untyped_text_message_fa().into());
                }
            }
            return self.persist_recovery();
        }
        if let Some((at, _)) = self.pending_probe {
            if now.duration_since(at) < PENDING_PROBE_INTERVAL {
                return Ok(());
            }
        }
        let seen = self
            .injector
            .capture_target()
            .ok()
            .map(|target| (target.foreground, target.focus));
        let previous = self.pending_probe.and_then(|(_, seen)| seen);
        self.pending_probe = Some((now, seen));
        if seen.is_some() && seen == previous {
            self.flush_pending(false);
            self.persist_recovery()?;
        }
        Ok(())
    }

    fn persist_recovery(&mut self) -> Result<(), Error> {
        let count = self
            .recovery_store
            .append_new(self.injector.recovery(), self.persisted_recovery_count)
            .map_err(Error::Io)?;
        self.persisted_recovery_count = count;
        Ok(())
    }

    /// follow_focus: fix the binding of a sentence the moment its first
    /// (provisional or committed) word appears. The binding never changes
    /// while the sentence is being spoken.
    fn open_sentence_if_started(&mut self) {
        if self.sentence.is_some() {
            return;
        }
        let transcript = self.controller.transcript();
        let started = transcript
            .provisional
            .iter()
            .any(|word| !super::live::is_layout_break(word))
            || self
                .live
                .undelivered(&transcript.committed, transcript.truncated_words)
                > 0;
        if started {
            let decision = self.resolve_binding();
            self.sentence = Some(decision);
        }
    }

    /// Decide where the next sentence goes (sentence boundary only): the
    /// current binding, or a newly focused valid target when the user
    /// explicitly chose it (real input after the last delivery).
    fn resolve_binding(&mut self) -> BindingDecision {
        let probe = self.injector.capture_target();
        let user_input = probe.is_ok() && self.injector.user_input_since(self.bind_mark_ms);
        let decision = decide_binding(self.bound.as_ref(), probe.as_ref(), user_input);
        match &decision {
            BindingDecision::Rebind(target) => {
                tracing::info!(
                    target = %target.fingerprint(),
                    "sentence boundary: re-bound to the field the user chose"
                );
                self.bound = Some(target.clone());
                self.bind_mark_ms = self.injector.now_ms();
            }
            BindingDecision::Keep(_) => {
                if let Ok(now) = probe.as_ref() {
                    if self
                        .bound
                        .as_ref()
                        .is_some_and(|bound| !crate::injection::same_target(bound, now))
                    {
                        tracing::warn!(
                            focused = %now.fingerprint(),
                            "focus moved without a user click; sentence stays bound"
                        );
                    }
                }
            }
            BindingDecision::Unbound(reason) => {
                tracing::debug!(reason = %reason, "no valid target; sentence will be held");
            }
        }
        decision
    }

    /// follow_focus: deliver one composed sentence according to its
    /// binding. Bound sentences go (after any held ones) to their bound
    /// target only; unbound ones are held in the pending queue.
    fn deliver_bound(&mut self, segment: String, decision: BindingDecision, at_stop: bool) {
        self.pending.push(segment);
        match decision {
            BindingDecision::Keep(target) | BindingDecision::Rebind(target) => {
                self.deliver_pending_to(&target);
            }
            BindingDecision::Unbound(reason) => {
                if at_stop {
                    self.flush_pending(true);
                } else {
                    tracing::debug!(
                        pending = self.pending.len(),
                        reason = %reason,
                        "no valid text field; sentence held"
                    );
                }
            }
        }
    }

    /// follow_focus, held sentences: resolve the target focused now and,
    /// when it is valid and explicitly chosen, type every held sentence
    /// there in order. Otherwise keep holding them, or, at Stop, move them
    /// to recovery. Password fields, Sones' own windows, non-text,
    /// read-only, disabled, denied and elevated targets are never valid.
    fn flush_pending(&mut self, at_stop: bool) {
        if self.pending.is_empty() {
            return;
        }
        if let Some(reason) = self.live.failure().cloned() {
            // An earlier delivery failed in a way that is not about focus
            // (SendInput/clipboard): keep the old sticky rule.
            self.park_pending(reason, None);
            return;
        }
        match self.resolve_binding() {
            BindingDecision::Keep(target) | BindingDecision::Rebind(target) => {
                self.deliver_pending_to(&target);
            }
            BindingDecision::Unbound(reason) => {
                if at_stop {
                    tracing::warn!(
                        pending = self.pending.len(),
                        reason = %reason,
                        "no valid text field at Stop; pending sentences go to recovery"
                    );
                    self.park_pending(reason, None);
                }
            }
        }
    }

    /// Type every pending sentence into `target`, which must still be the
    /// focused window + control. When it is not (the user switched windows
    /// or fields since the sentence started), nothing is typed anywhere:
    /// the text is held in the recovery store and the refusal is shown.
    fn deliver_pending_to(&mut self, target: &FocusTarget) {
        if self.pending.is_empty() {
            return;
        }
        if let Some(reason) = self.live.failure().cloned() {
            self.park_pending(reason, Some(target));
            return;
        }
        if let Err(reason) = self.injector.revalidate_now(target) {
            tracing::warn!(
                reason = %reason,
                bound = %target.fingerprint(),
                "focus is not on the window bound at sentence start; sentence held in recovery"
            );
            self.park_pending(reason, Some(target));
            self.last_error_fa = Some(error_message_fa("target window changed").into());
            return;
        }
        let key = (target.focus, target.element_id.clone());
        let mut text: String = self.pending.concat();
        if !self.delivered_to.contains(&key) {
            // First text in this field: no separator before it.
            text = text.trim_start().to_string();
        }
        self.pending.clear();
        self.pending_probe = None;
        self.pending_since = None;
        let report = self.injector.commit(target, &text);
        if report.fully_delivered() {
            self.bind_mark_ms = self.injector.now_ms();
            self.delivered_to.push(key);
            if report.clipboard_restore_error.is_some() {
                self.last_error_fa = Some(error_message_fa("injection failure").into());
            }
            self.live.merge(report);
            return;
        }
        let reason = report
            .failure
            .clone()
            .unwrap_or(RefuseReason::TargetDestroyed);
        // The undelivered rest is already in recovery. Later sentences may
        // still be delivered, unless delivery itself is failing.
        tracing::warn!(
            segment = self.live.segments(),
            reason = %reason,
            "follow-focus delivery failed; the undelivered rest went to recovery"
        );
        if report.delivered_units > 0 {
            self.delivered_to.push(key);
        }
        if !is_target_refusal(&reason) {
            self.live.fail(reason);
        }
        self.last_error_fa = Some(error_message_fa("injection failure").into());
        self.live.merge(report);
    }

    /// Move every pending sentence to the recovery buffer.
    fn park_pending(&mut self, reason: RefuseReason, target: Option<&FocusTarget>) {
        if self.pending.is_empty() {
            return;
        }
        let text = self.pending.concat();
        let parked = text.trim_start();
        let descriptor = match target {
            Some(target) => TargetDescriptor::from_target(target),
            None => TargetDescriptor {
                foreground: 0,
                focus: 0,
                class: "unavailable".into(),
            },
        };
        let now = self.injector.platform_mut().now_ms();
        self.injector
            .recovery_mut()
            .push(parked, reason, &descriptor, now);
        self.live.note_parked(parked);
        self.pending.clear();
        self.pending_probe = None;
        self.pending_since = None;
        if self.last_error_fa.is_none() {
            self.last_error_fa = Some(error_message_fa("injection failure").into());
        }
    }

    /// Run the ready (or, with `flush`, all remaining) committed words
    /// through the pipeline and deliver them append-only. Returns the
    /// number of segments delivered or parked.
    fn deliver_live(&mut self, flush: bool) -> Result<usize, Error> {
        let boundaries = self.controller.status().utterance_boundaries;
        let transcript = self.controller.transcript();
        let words = self.live.take_ready(
            &transcript.committed,
            transcript.truncated_words,
            transcript.provisional.is_empty(),
            boundaries,
            flush,
        );
        if words.is_empty() {
            return Ok(0);
        }
        let raw = join_words(&words);
        let processed = if self.config.processing.enabled {
            self.pipeline.process(&raw).text
        } else {
            raw
        };
        let Some(segment) = compose_segment(&processed, self.live.has_text()) else {
            return Ok(0);
        };
        self.live.record(&segment);
        self.review_sentence(&segment);

        if self.config.injection.streaming() && self.finish_streamed(&segment) {
            if self.follows_focus() {
                // This sentence's binding is used up; the next sentence may
                // already be under way: bind it now.
                self.sentence = None;
                if !flush {
                    self.open_sentence_if_started();
                }
            }
            if !flush {
                self.persist_recovery()?;
            }
            return Ok(1);
        }

        if self.follows_focus() {
            // The sentence goes where it was bound when it started; a
            // sentence with no binding yet is resolved now.
            let decision = match self.sentence.take() {
                Some(decision) => decision,
                None => self.resolve_binding(),
            };
            self.deliver_bound(segment, decision, flush);
            if !flush {
                // The next sentence may already be under way (provisional
                // words): bind it now, before any later focus change.
                self.open_sentence_if_started();
                self.persist_recovery()?;
            }
            return Ok(1);
        }

        let sticky = self.live.failure().cloned();
        match (self.target.as_ref(), sticky) {
            (Some(target), None) => {
                let report = self.injector.commit(target, &segment);
                if !report.fully_delivered() {
                    let reason = report
                        .failure
                        .clone()
                        .unwrap_or(RefuseReason::TargetDestroyed);
                    tracing::warn!(
                        segment = self.live.segments(),
                        "live delivery failed; later segments go to recovery"
                    );
                    self.live.fail(reason);
                    self.last_error_fa = Some(error_message_fa("injection failure").into());
                } else if report.clipboard_restore_error.is_some() {
                    self.last_error_fa = Some(error_message_fa("injection failure").into());
                }
                self.live.merge(report);
            }
            (target, sticky) => {
                // No target was captured at Start, or an earlier segment
                // failed: park this one for explicit recovery, never type it.
                let reason = sticky.unwrap_or_else(|| {
                    self.target_capture_error
                        .clone()
                        .unwrap_or(RefuseReason::NoForegroundWindow)
                });
                let descriptor = match target {
                    Some(target) => TargetDescriptor::from_target(target),
                    None => TargetDescriptor {
                        foreground: 0,
                        focus: 0,
                        class: "unavailable".into(),
                    },
                };
                let parked = segment.trim_start();
                let now = self.injector.platform_mut().now_ms();
                self.injector
                    .recovery_mut()
                    .push(parked, reason.clone(), &descriptor, now);
                self.live.note_parked(parked);
                self.live.fail(reason);
            }
        }
        if !flush {
            // Persist promptly so a crash mid-dictation keeps parked text.
            // Stop persists after its own flush.
            let count = self
                .recovery_store
                .append_new(self.injector.recovery(), self.persisted_recovery_count)
                .map_err(Error::Io)?;
            self.persisted_recovery_count = count;
        }
        Ok(1)
    }

    /// Snapshot for UI: transcript strings remain separate, and the view
    /// never blocks on session activity.
    pub fn ui_snapshot(&self) -> UiSnapshot {
        let transcript = self.controller.transcript();
        let status = self.controller.status();
        let mut error_fa = self.last_error_fa.clone();
        if error_fa.is_none() {
            if let Some(detail) = status.last_error {
                error_fa = Some(error_message_fa(&detail).to_string());
            }
        }
        let listening = self.capture.is_some();
        UiSnapshot {
            state: status.state,
            microphone_available: self.microphone_available,
            microphone_name: self.config.audio.device.clone(),
            overlay_position: (
                self.config.ui.position_x.unwrap_or(24),
                self.config.ui.position_y.unwrap_or(24),
            ),
            high_contrast: self.config.ui.high_contrast,
            available_microphones: self.microphone_names.clone(),
            finalized_text: join_words(&transcript.committed),
            provisional_text: join_words(&transcript.provisional),
            error_fa,
            pending_segments: self.pending.len(),
            input_level_db: listening.then(|| self.level.display_dbfs().round() as i16),
            input_warning: if listening {
                self.level.warning()
            } else {
                None
            },
            inspect_text: self.inspection_open,
            inspect_recovery: self.recovery_inspection_open,
            recovery_text: if self.recovery_inspection_open {
                self.recovery_preview.join("\n\n")
            } else {
                String::new()
            },
            recovery_count: self.recovery_baseline + self.injector.recovery().len(),
            caret_preview: self.config.ui.caret_preview,
        }
    }

    /// Explicit recovery review; never replays text.
    pub fn review_recovery(&self) -> std::io::Result<Vec<String>> {
        let mut persisted = self.recovery_store.review()?;
        // In-memory recovery is authoritative and may include a failure that
        // occurred before persistence completed. Avoid duplicating matching
        // entries already on disk.
        for entry in self
            .injector
            .recovery()
            .entries()
            .iter()
            .skip(self.persisted_recovery_count)
        {
            persisted.push(entry.text.clone());
        }
        Ok(persisted)
    }

    /// Open/refresh the recovery review panel after an explicit user action.
    pub fn open_recovery_review(&mut self) -> std::io::Result<()> {
        self.recovery_preview = self.review_recovery()?;
        self.recovery_inspection_open = true;
        Ok(())
    }

    /// Close the recovery review panel and drop the in-memory preview copy.
    /// Stored recovery entries are left untouched.
    pub fn close_recovery_review(&mut self) {
        self.recovery_inspection_open = false;
        self.recovery_preview.clear();
    }

    /// Copy reviewed recovery text to the clipboard. This is an explicit
    /// user-requested copy and intentionally replaces clipboard contents;
    /// it does not paste or inject into any application.
    pub fn copy_recovery_to_clipboard(&mut self) -> Result<(), Error> {
        let entries = self.review_recovery()?;
        let text = entries.join("\n");
        self.injector
            .copy_text_to_clipboard(&text)
            .map_err(|err| Error::Platform(format!("recovery clipboard copy failed: {err}")))?;
        // Tell the user it worked (shown next to the cursor).
        self.last_error_fa = Some(copied_message_fa().into());
        Ok(())
    }

    /// Explicit clear action removes both local recovery text and memory.
    pub fn clear_recovery(&mut self) -> std::io::Result<()> {
        self.injector.recovery_mut().take_all();
        self.persisted_recovery_count = 0;
        self.recovery_baseline = 0;
        self.recovery_preview.clear();
        self.recovery_store.clear()
    }

    /// Update the inspection-panel state from a UI action.
    pub fn toggle_inspection(&mut self) {
        self.inspection_open = !self.inspection_open;
    }

    /// Save the floating-window position to the local TOML preferences.
    pub fn persist_overlay_position(&mut self, x: i32, y: i32) -> Result<(), Error> {
        if !(-100_000..=100_000).contains(&x) || !(-100_000..=100_000).contains(&y) {
            return Err(Error::Platform(
                "overlay position outside validated range".into(),
            ));
        }
        self.config.ui.position_x = Some(x);
        self.config.ui.position_y = Some(y);
        self.save_preferences()
    }

    /// Select the default device or a currently enumerated microphone and
    /// persist that preference locally.
    pub fn select_microphone(&mut self, name: &str) -> Result<(), Error> {
        if self.capture.is_some() {
            return Err(Error::Platform(
                "stop dictation before changing the microphone".into(),
            ));
        }
        if !name.eq_ignore_ascii_case("default") {
            let devices = self.host.devices()?;
            if !devices.iter().any(|device| device.name == name) {
                return Err(Error::Audio(AudioError::DeviceNotFound(name.to_string())));
            }
        }
        self.config.audio.device = if name.eq_ignore_ascii_case("default") {
            "default".into()
        } else {
            name.into()
        };
        self.refresh_microphone();
        self.save_preferences()
    }

    /// Save the high-contrast preference locally.
    pub fn set_high_contrast(&mut self, enabled: bool) -> Result<(), Error> {
        self.config.ui.high_contrast = enabled;
        self.save_preferences()
    }

    fn save_preferences(&self) -> Result<(), Error> {
        let path = std::env::var_os("SONES_CONFIG")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(crate::config::default_config_path);
        self.config.save_to(&path)
    }

    /// Available input devices for a settings panel.
    pub fn microphones(&self) -> Result<Vec<crate::audio::DeviceInfo>, AudioError> {
        self.host.devices()
    }

    fn refresh_microphone(&mut self) {
        let selector = DeviceSelector::from_config(&self.config.audio.device);
        match self.host.devices() {
            Ok(devices) => {
                self.microphone_names = devices.iter().map(|device| device.name.clone()).collect();
                self.microphone_available = match selector {
                    DeviceSelector::Default => devices.iter().any(|device| device.is_default),
                    DeviceSelector::Name(ref name) => devices
                        .iter()
                        .any(|device| device.name.eq_ignore_ascii_case(name)),
                };
            }
            Err(_) => {
                self.microphone_names.clear();
                self.microphone_available = false;
            }
        }
    }

    fn drain_and_close_capture(&mut self) -> Result<(), Error> {
        let Some(capture) = self.capture.take() else {
            return Ok(());
        };
        let queue = capture.queue().clone();
        let stopped = capture.stop();
        let mut block = [0.0f32; 2048];
        loop {
            let count = queue.pop(&mut block);
            if count == 0 {
                break;
            }
            let chunk = self.front_end.process(&mut block[..count]);
            self.level.update(chunk);
            self.controller.push_audio(&block[..count]);
        }
        // Never let a capture-teardown failure abort finalization: the
        // frames already captured were drained above and the transcript must
        // still be finalized, delivered or parked for recovery. The failure is
        // surfaced to the user and the log instead.
        if let Err(err) = stopped {
            tracing::warn!(error = %err, "audio capture did not stop cleanly");
            self.microphone_available = false;
            self.last_error_fa = Some(error_message_fa(&err.to_string()).to_string());
        }
        Ok(())
    }
}

/// Refusals that only mean "this is not a valid field right now" (focus
/// moved, wrong or protected control), as opposed to a failing delivery
/// mechanism.
fn is_target_refusal(reason: &RefuseReason) -> bool {
    matches!(
        reason,
        RefuseReason::NoForegroundWindow
            | RefuseReason::TargetDestroyed
            | RefuseReason::ForegroundChanged { .. }
            | RefuseReason::FocusChanged { .. }
            | RefuseReason::ClassChanged { .. }
            | RefuseReason::UnsupportedControl { .. }
            | RefuseReason::ReadOnlyControl
            | RefuseReason::ControlDisabled
            | RefuseReason::PasswordField
            | RefuseReason::OwnWindow
            | RefuseReason::ElementChanged
            | RefuseReason::ProcessChanged { .. }
            | RefuseReason::AppNotAllowed { .. }
            | RefuseReason::ElevatedTarget
            | RefuseReason::UnconfirmedFocusChange
    )
}

/// Join words for display and delivery. Paragraph-break pseudo-words
/// (tinypar) are dropped: typing a bare line feed through Unicode
/// `SendInput` is not a verified way to start a new line in every target.
fn join_words(words: &[crate::asr::Word]) -> String {
    let mut text = String::new();
    for word in words.iter().filter(|w| !super::live::is_layout_break(w)) {
        if !text.is_empty() && !word.join {
            text.push(' ');
        }
        text.push_str(&word.text);
    }
    text
}

/// Compose the concrete Windows host from validated local settings and
/// installed model files. This remains behind the existing `cpal` feature.
#[cfg(all(windows, feature = "cpal"))]
pub fn build_windows_core(
    config: Config,
) -> Result<
    ApplicationCore<crate::audio::cpal_host::CpalHost, crate::injection::platform::Win32Platform>,
    Error,
> {
    // Pending text is DPAPI-sealed under the machine-local profile; earlier
    // builds wrote plaintext into the roaming config dir, which is migrated
    // and scrubbed on first use.
    let recovery = RecoveryStore::in_dir(crate::config::local_data_dir())
        .with_legacy_dir(crate::config::config_dir());
    ApplicationCore::from_local_config(
        config,
        crate::audio::cpal_host::CpalHost::new(),
        crate::injection::platform::Win32Platform::new(),
        recovery,
    )
}

/// Owns the non-rendering application loop on a dedicated thread. Audio
/// draining, ASR commands, text processing and injection never run on the UI
/// thread. The renderer remains free to repaint while Stop finalizes.
pub struct ApplicationService {
    mailbox: UiMailbox,
    worker: Option<JoinHandle<()>>,
}

impl ApplicationService {
    /// Launch the core behind the bounded floating-UI mailbox.
    pub fn spawn<H, P>(
        mut core: ApplicationCore<H, P>,
        mailbox: UiMailbox,
        actions: Receiver<UiAction>,
    ) -> Result<Self, Error>
    where
        H: CaptureHost + Send + 'static,
        P: InjectionPlatform + Send + 'static,
    {
        let worker_mailbox = mailbox.clone();
        let shutdown = super::shutdown::Shutdown::new();
        super::install_os_shutdown(shutdown.handle())?;
        let worker = thread::Builder::new()
            .name("sones-app-runtime".into())
            .spawn(move || {
                let mut closing = false;
                while !closing {
                    match actions.try_recv() {
                        Ok(UiAction::Start) => {
                            if let Err(err) = core.start() {
                                core.last_error_fa =
                                    Some(error_message_fa(&err.to_string()).into());
                            }
                        }
                        Ok(UiAction::Stop) => {
                            if let Err(err) = core.stop() {
                                core.last_error_fa =
                                    Some(error_message_fa(&err.to_string()).into());
                            }
                        }
                        Ok(UiAction::ToggleInspection) => core.toggle_inspection(),
                        Ok(UiAction::SetOverlayPosition { x, y }) => {
                            if let Err(err) = core.persist_overlay_position(x, y) {
                                core.last_error_fa =
                                    Some(error_message_fa(&err.to_string()).into());
                            }
                        }
                        Ok(UiAction::SelectMicrophone(name)) => {
                            if let Err(err) = core.select_microphone(&name) {
                                core.last_error_fa =
                                    Some(error_message_fa(&err.to_string()).into());
                            }
                        }
                        Ok(UiAction::SetHighContrast(enabled)) => {
                            if let Err(err) = core.set_high_contrast(enabled) {
                                core.last_error_fa =
                                    Some(error_message_fa(&err.to_string()).into());
                            }
                        }
                        Ok(UiAction::ReviewRecovery) => {
                            if let Err(err) = core.open_recovery_review() {
                                core.last_error_fa =
                                    Some(error_message_fa(&err.to_string()).into());
                            }
                        }
                        Ok(UiAction::CloseRecoveryReview) => core.close_recovery_review(),
                        Ok(UiAction::CopyRecovery) => {
                            if let Err(err) = core.copy_recovery_to_clipboard() {
                                core.last_error_fa =
                                    Some(error_message_fa(&err.to_string()).into());
                            }
                        }
                        Ok(UiAction::ClearRecovery) => {
                            if let Err(err) = core.clear_recovery() {
                                core.last_error_fa =
                                    Some(error_message_fa(&err.to_string()).into());
                            }
                        }
                        Ok(UiAction::Close) => closing = true,
                        Err(TryRecvError::Empty) => {}
                        Err(TryRecvError::Disconnected) => closing = true,
                    }
                    if shutdown.requested() || crate::windows::os_shutdown_requested() {
                        closing = true;
                    }
                    if !closing {
                        if let Err(err) = core.pump_audio() {
                            core.last_error_fa = Some(error_message_fa(&err.to_string()).into());
                        }
                        if let Err(err) = core.pump_live() {
                            core.last_error_fa = Some(error_message_fa(&err.to_string()).into());
                        }
                    }
                    let _ = worker_mailbox.publish(core.ui_snapshot());
                    if !closing {
                        thread::sleep(Duration::from_millis(16));
                    }
                }
                let _ = core.stop();
                let _ = worker_mailbox.publish(core.ui_snapshot());
            })?;
        Ok(Self {
            mailbox,
            worker: Some(worker),
        })
    }

    /// Request orderly shutdown and join the application service.
    pub fn shutdown(mut self) {
        let _ = self.mailbox.post(UiAction::Close);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for ApplicationService {
    fn drop(&mut self) {
        let _ = self.mailbox.post(UiAction::Close);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
