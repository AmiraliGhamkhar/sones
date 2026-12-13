//! Dictation session orchestration.
//!
//! [`DictationController`] glues the Phase 2 capture layer (bounded
//! lock-free [`AudioQueue`]) to a TinyASR streaming session (Phase 3) and
//! owns the full dictation lifecycle through the explicit state machine
//! in [`state`]:
//!
//! ```text
//! capture thread ──push_frames──▶ AudioQueue ──▶ ASR worker thread
//! (AudioProducer)      (SPSC,         │        owns: AsrEngine session
//!                  bounded, RT-safe)  │        owns: Transcript (bounded)
//!                                     │        applies: Partial/Commit/
//!                                     ▼        Replace/Language/Eou
//!                          Mutex<StatusCore>  (short locks only)
//! ```
//!
//! # Ownership
//!
//! * **Audio capture** — the controller owns the queue and the audio gate
//!   (an atomic state mirror); capture holds an [`AudioProducer`] handle
//!   and pushes frames from its real-time callback. The push path is
//!   lock-free and allocation-free (Phase 2 callback contract).
//! * **Audio queue** — one bounded SPSC [`AudioQueue`] per episode,
//!   created by the controller; overflow drops the newest frames and is
//!   counted ([`SessionStatus::dropped_frames`]).
//! * **TinyASR session** — created **on the ASR worker thread** (engines
//!   are `!Send` by design) from the [`EngineFactory`], and only ever
//!   used there.
//! * **Transcript accumulator** — owned by the worker; snapshots are
//!   published under the status lock. The buffer is bounded
//!   (`transcript_max_words`) with truncation flagged.
//! * **Session shutdown** — [`DictationController::stop`] sends the stop
//!   command and **joins the worker deterministically**; the worker
//!   drains or discards the pending audio per [`StopPolicy`], finalizes
//!   the engine, seals the transcript and stores a
//!   [`SessionShutdownReport`].
//!
//! # Deadlock / leak / memory guarantees
//!
//! * Only one mutex exists (`StatusCore`); it is never held while
//!   blocking, joining, pushing audio, or running the engine.
//! * The worker loop always terminates on a stop command or on producer
//!   close (bounded finalize), so `stop()` always joins — no thread
//!   leaks. `stop()` blocks on nothing else.
//! * All buffers are bounded: the queue (capacity), the transcript
//!   (max words, oldest dropped + flagged), the recent-event recovery
//!   ring (fixed 64), and the worker's pop buffer (fixed).
//!
//! # Endpointing (requirements: prefer VAD/EOU, no arbitrary delays)
//!
//! The engine's `Eou` event is an **endpointing signal, not a guarantee
//! that the utterance is complete** — it never commits or discards text.
//! [`EouPolicy`] decides what the *controller* does with the signal:
//! `Record` (diagnostics only), `Signal` (also surface a boundary in
//! [`SessionStatus`]), `AutoStop` (end the episode when
//! `P(finished) >= eou_min_p`). A configurable **silence fallback**
//! exists only for models with **no end-of-turn head** (auto-detected
//! from the model's tensor names — [`crate::asr::model_assets`]). It
//! fires after `silence_fallback_ms` (default 1200 ms) without new audio
//! frames reaching the engine; TinyASR's own sentence finalization for
//! such models (1.6 s of silence) is independent of it.

pub mod fixtures;
pub mod state;

pub use state::DictationState;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::asr::model_assets::ModelCapabilities;
use crate::asr::transcript::Transcript;
use crate::asr::{AsrEngine, AsrEvent, Word};
use crate::audio::AudioQueue;
use crate::error::{AsrError, SessionError};

/// Creates a fresh streaming engine session per dictation episode.
///
/// Called **on the ASR worker thread** (engines are `!Send`); the
/// factory itself crosses threads and must be `Send + Sync`. Use
/// [`engine_factory`] for TinyASR sessions or
/// [`fixtures::ScriptedEngine`] for deterministic tests.
pub type EngineFactory =
    Arc<dyn Fn() -> Result<Box<dyn AsrEngine>, AsrError> + Send + Sync + 'static>;

/// A monotonic millisecond clock; injectable so endpointing timers are
/// testable without real sleeps ([`fixtures::ManualClock`]).
pub trait Clock: Send + Sync {
    /// Monotonic milliseconds since an arbitrary epoch.
    fn now_ms(&self) -> u64;
}

/// Wall-clock-free monotonic clock ([`std::time::Instant`]-based).
pub struct MonotonicClock {
    start: Instant,
}

impl MonotonicClock {
    /// A clock starting now.
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
        }
    }
}

impl Default for MonotonicClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for MonotonicClock {
    fn now_ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
}

/// What [`DictationController::stop`] does with queued-but-unprocessed
/// audio. The engine is finalized gracefully either way (its pending
/// final events are kept); the policy governs the *pending queue*.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopPolicy {
    /// Feed the remaining queued audio to the engine, then finish
    /// (nothing spoken is lost; stop may take as long as the backlog).
    Finalize,
    /// Drop the remaining queued audio (counted in
    /// [`SessionShutdownReport::discarded_frames`]), then finish.
    Discard,
}

/// Reaction to end-of-utterance signals (engine `Eou`, or the silence
/// fallback). An `Eou` never modifies the transcript by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EouPolicy {
    /// Keep the signal as diagnostics only (transcript end-of-turn list).
    Record,
    /// Also surface a session-level utterance-boundary signal
    /// ([`SessionStatus::utterance_boundaries`]) for e.g. a UI cue.
    Signal,
    /// Like `Signal`, and end the episode when the engine reports
    /// `P(finished) >= eou_min_p`.
    AutoStop,
}

/// What produced the last utterance-boundary signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoundaryKind {
    /// The engine's `Eou` event.
    EndOfUtterance,
    /// The silence fallback fired (model without an end-of-turn head).
    SilenceFallback,
}

/// Everything the controller needs for one dictation setup.
#[derive(Clone)]
pub struct DictationSpec {
    /// Fresh engine session per episode (created on the worker thread).
    pub engine_factory: EngineFactory,
    /// Bounded capture queue in mono frames (rounded up to a power of 2).
    pub queue_capacity_frames: usize,
    /// Endpointing reaction (see the module docs).
    pub eou_policy: EouPolicy,
    /// `AutoStop`: minimum P(finished) that ends the episode.
    pub eou_min_p: f32,
    /// Silence fallback in ms (active per `force_silence_fallback` and
    /// [`ModelCapabilities::eou_head`]).
    pub silence_fallback_ms: u64,
    /// Apply the silence fallback even when the model has an EOU head.
    pub force_silence_fallback: bool,
    /// Verified model capabilities (auto-detected from the model file).
    pub capabilities: ModelCapabilities,
    /// Bound of the committed-word buffer (oldest dropped, flagged).
    pub transcript_max_words: usize,
    /// Injectable clock (endpointing timers).
    pub clock: Arc<dyn Clock>,
}

/// Build a TinyASR [`EngineFactory`] over models loaded once.
pub fn engine_factory(
    models: crate::asr::tiny::AsrModels,
    cfg: crate::asr::EngineConfig,
) -> EngineFactory {
    Arc::new(move || Ok(Box::new(models.new_session(&cfg)?)))
}

/// Text-free counters and state of a session (UI-independent status).
#[derive(Debug, Clone, PartialEq)]
pub struct SessionStatus {
    /// Current state-machine state.
    pub state: DictationState,
    /// Completed + current episodes started on this controller.
    pub episodes: u32,
    /// Frames accepted from the capture side this episode.
    pub pushed_frames: u64,
    /// Frames consumed by the engine this episode.
    pub processed_frames: u64,
    /// Frames rejected or dropped (state gate + queue overflow).
    pub dropped_frames: u64,
    /// Frames dropped by a `StopPolicy::Discard` shutdown.
    pub discarded_frames: u64,
    /// Engine events applied this episode.
    pub events: u64,
    /// Committed words in the (bounded) transcript.
    pub committed_words: usize,
    /// Provisional words of the open hypothesis.
    pub provisional_words: usize,
    /// Committed words dropped by the transcript bound.
    pub truncated_words: usize,
    /// Utterance-boundary signals (per [`EouPolicy::Signal`]/`AutoStop`).
    pub utterance_boundaries: usize,
    /// What produced the last boundary signal.
    pub last_boundary: Option<BoundaryKind>,
    /// Last error (recoverable or fatal), text-only.
    pub last_error: Option<String>,
    /// True while the worker thread is running.
    pub worker_alive: bool,
    /// Report of the last shutdown (also returned by `stop()`).
    pub shutdown: Option<SessionShutdownReport>,
}

/// Accounting returned by [`DictationController::stop`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionShutdownReport {
    /// Final state (`Stopped`, or `FatalError` if the engine failed).
    pub state: DictationState,
    /// Policy that was applied to the pending audio.
    pub policy: StopPolicy,
    /// Frames the capture side pushed this episode.
    pub pushed_frames: u64,
    /// Frames the engine consumed this episode.
    pub processed_frames: u64,
    /// Frames dropped by the state gate or queue overflow.
    pub dropped_frames: u64,
    /// Frames discarded by `StopPolicy::Discard`.
    pub discarded_frames: u64,
    /// Engine events applied this episode.
    pub events: u64,
    /// Committed words at shutdown.
    pub committed_words: usize,
    /// Words dropped by the bounded transcript buffer.
    pub truncated_words: usize,
}

/// Snapshot of the transcript accumulator (words keep engine order and
/// timestamps).
#[derive(Debug, Clone, PartialEq)]
pub struct TranscriptSnapshot {
    /// Final words, in order, with timestamps.
    pub committed: Vec<Word>,
    /// Provisional hypothesis words (empty after finish).
    pub provisional: Vec<Word>,
    /// Last language code reported by the engine.
    pub language: Option<String>,
    /// End-of-turn diagnostics `(at_s, p_finished)` in order.
    pub end_of_turns: Vec<(f32, f32)>,
    /// Words dropped by the bounded buffer.
    pub truncated_words: usize,
    /// True after the episode sealed the transcript.
    pub finished: bool,
}

const RECENT_EVENTS_CAP: usize = 64;

struct StatusCore {
    state: DictationState,
    episodes: u32,
    events: u64,
    discarded: u64,
    utterance_boundaries: usize,
    last_boundary: Option<BoundaryKind>,
    last_error: Option<String>,
    transcript: Transcript,
    recent: VecDeque<AsrEvent>,
    shutdown: Option<SessionShutdownReport>,
}

struct Shared {
    /// RT-safe state mirror (the push path reads only this + atomics).
    state_code: AtomicU8,
    pushed: AtomicU64,
    dropped: AtomicU64,
    processed: AtomicU64,
    core: Mutex<StatusCore>,
}

enum WorkerCmd {
    /// Finish the episode (the worker owns the finalize sequence).
    Stop(StopPolicy),
}

/// The session controller. See the module docs for ownership and
/// shutdown guarantees.
pub struct DictationController {
    spec: DictationSpec,
    shared: Arc<Shared>,
    queue: Arc<AudioQueue>,
    cmd_tx: Option<mpsc::Sender<WorkerCmd>>,
    worker: Option<JoinHandle<()>>,
}

impl DictationController {
    /// Create a controller in [`DictationState::Idle`].
    pub fn new(spec: DictationSpec) -> Self {
        let queue = AudioQueue::new(spec.queue_capacity_frames);
        let shared = Arc::new(Shared {
            state_code: AtomicU8::new(DictationState::Idle.code()),
            pushed: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            processed: AtomicU64::new(0),
            core: Mutex::new(StatusCore {
                state: DictationState::Idle,
                episodes: 0,
                events: 0,
                discarded: 0,
                utterance_boundaries: 0,
                last_boundary: None,
                last_error: None,
                transcript: Transcript::with_max_words(spec.transcript_max_words),
                recent: VecDeque::new(),
                shutdown: None,
            }),
        });
        Self {
            spec,
            shared,
            queue,
            cmd_tx: None,
            worker: None,
        }
    }

    fn set_state(&self, state: DictationState) {
        self.shared
            .state_code
            .store(state.code(), Ordering::Release);
        if let Ok(mut core) = self.shared.core.lock() {
            core.state = state;
        }
    }

    fn state(&self) -> DictationState {
        DictationState::from_code(self.shared.state_code.load(Ordering::Acquire))
    }

    /// A producer handle for the capture side (single producer thread).
    pub fn producer(&self) -> AudioProducer {
        AudioProducer {
            queue: Arc::clone(&self.queue),
            shared: Arc::clone(&self.shared),
        }
    }

    /// Capture-side push (real-time safe: lock-free, allocation-free).
    /// Returns the number of frames dropped (state gate or full queue).
    pub fn push_audio(&self, samples: &[f32]) -> u64 {
        self.producer().push_frames(samples)
    }

    /// Capture-side signal: audio was lost (device error). Turns a live
    /// episode into [`DictationState::RecoverableError`]; `resume()`
    /// continues it.
    pub fn note_audio_loss(&self, reason: &str) {
        let mut core = match self.shared.core.lock() {
            Ok(core) => core,
            Err(_) => return, // poisoned: never panic in the error path
        };
        if matches!(
            core.state,
            DictationState::Starting | DictationState::Listening
        ) {
            core.last_error = Some(reason.to_string());
            drop(core);
            self.set_state(DictationState::RecoverableError);
        }
    }

    /// Mark an exited ASR worker as fatal. Unlike an audio-device error,
    /// this cannot be resumed because no worker remains to consume frames.
    pub fn note_worker_failure(&self, reason: &str) {
        if let Ok(mut core) = self.shared.core.lock() {
            core.last_error = Some(reason.to_string());
            core.state = DictationState::FatalError;
        }
        self.shared
            .state_code
            .store(DictationState::FatalError.code(), Ordering::Release);
    }

    /// Leave [`DictationState::RecoverableError`] and continue listening.
    pub fn resume(&mut self) -> Result<(), SessionError> {
        let state = self.state();
        if !state.can_resume() {
            return Err(SessionError::InvalidTransition {
                operation: "resume",
                state: state.name(),
            });
        }
        self.set_state(DictationState::Listening);
        Ok(())
    }

    /// Begin a dictation episode: spawn the ASR worker (which creates
    /// the engine session and flips [`DictationState::Starting`] to
    /// [`DictationState::Listening`]). Legal from `Idle`, `Stopped` and
    /// `FatalError` (a fresh engine per episode).
    pub fn start(&mut self) -> Result<(), SessionError> {
        let state = self.state();
        if !state.can_start() {
            return Err(SessionError::InvalidTransition {
                operation: "start",
                state: state.name(),
            });
        }
        // Fresh episode: bounded buffers are rebuilt, counters reset.
        self.queue.close(); // old queue cannot be reused safely
        self.queue = AudioQueue::new(self.spec.queue_capacity_frames);
        self.shared.pushed.store(0, Ordering::Relaxed);
        self.shared.dropped.store(0, Ordering::Relaxed);
        self.shared.processed.store(0, Ordering::Relaxed);
        {
            let mut core = self.shared.core.lock().expect("status lock");
            core.episodes += 1;
            core.events = 0;
            core.discarded = 0;
            core.utterance_boundaries = 0;
            core.last_boundary = None;
            core.last_error = None;
            core.transcript = Transcript::with_max_words(self.spec.transcript_max_words);
            core.recent.clear();
            core.shutdown = None;
        }
        self.set_state(DictationState::Starting);

        let (cmd_tx, cmd_rx) = mpsc::channel();
        self.cmd_tx = Some(cmd_tx);
        let worker = Worker {
            spec: self.spec.clone(),
            shared: Arc::clone(&self.shared),
            queue: Arc::clone(&self.queue),
            cmd_rx,
        };
        self.worker = match std::thread::Builder::new()
            .name("sones-asr".into())
            .spawn(move || worker.run())
        {
            Ok(worker) => Some(worker),
            Err(err) => {
                let reason = format!("spawn: {err}");
                if let Ok(mut core) = self.shared.core.lock() {
                    core.last_error = Some(reason.clone());
                    core.state = DictationState::FatalError;
                }
                self.shared
                    .state_code
                    .store(DictationState::FatalError.code(), Ordering::Release);
                return Err(SessionError::WorkerFailed(reason));
            }
        };
        Ok(())
    }

    /// End the episode: stop accepting audio, drain or discard the
    /// pending queue per `policy`, finalize the engine, seal the
    /// transcript, and **join the worker** (deterministic — no thread
    /// leaks). Idempotent from [`DictationState::Stopped`] (returns the
    /// stored report); from [`DictationState::FatalError`] it only joins.
    pub fn stop(&mut self, policy: StopPolicy) -> Result<SessionShutdownReport, SessionError> {
        let state = self.state();
        if !state.can_stop() {
            return Err(SessionError::InvalidTransition {
                operation: "stop",
                state: state.name(),
            });
        }
        if !matches!(state, DictationState::Stopped | DictationState::FatalError) {
            if let Some(tx) = self.cmd_tx.take() {
                let _ = tx.send(WorkerCmd::Stop(policy));
            }
            self.queue.close();
        }
        // Deterministic shutdown: the worker always terminates (stop
        // command or closed producer) and is joined here.
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        let core = self.shared.core.lock().expect("status lock");
        Ok(core.shutdown.clone().unwrap_or(SessionShutdownReport {
            state: self.state(),
            policy,
            pushed_frames: self.shared.pushed.load(Ordering::Relaxed),
            processed_frames: self.shared.processed.load(Ordering::Relaxed),
            dropped_frames: self.shared.dropped.load(Ordering::Relaxed),
            discarded_frames: core.discarded,
            events: core.events,
            committed_words: core.transcript.committed_words().len(),
            truncated_words: core.transcript.truncated_words(),
        }))
    }

    /// UI-independent status snapshot.
    pub fn status(&self) -> SessionStatus {
        let core = self.shared.core.lock().expect("status lock");
        SessionStatus {
            state: core.state,
            episodes: core.episodes,
            pushed_frames: self.shared.pushed.load(Ordering::Relaxed),
            processed_frames: self.shared.processed.load(Ordering::Relaxed),
            dropped_frames: self.shared.dropped.load(Ordering::Relaxed),
            discarded_frames: core.discarded,
            events: core.events,
            committed_words: core.transcript.committed_words().len(),
            provisional_words: core.transcript.provisional_words().len(),
            truncated_words: core.transcript.truncated_words(),
            utterance_boundaries: core.utterance_boundaries,
            last_boundary: core.last_boundary,
            last_error: core.last_error.clone(),
            worker_alive: self
                .worker
                .as_ref()
                .map(|w| !w.is_finished())
                .unwrap_or(false),
            shutdown: core.shutdown.clone(),
        }
    }

    /// Snapshot of the transcript (words keep engine order/timestamps).
    pub fn transcript(&self) -> TranscriptSnapshot {
        let core = self.shared.core.lock().expect("status lock");
        TranscriptSnapshot {
            committed: core.transcript.committed_words().to_vec(),
            provisional: core.transcript.provisional_words().to_vec(),
            language: core.transcript.language().map(str::to_string),
            end_of_turns: core.transcript.end_of_turns().to_vec(),
            truncated_words: core.transcript.truncated_words(),
            finished: core.transcript.is_finished(),
        }
    }

    /// Recent engine events (bounded recovery ring, newest last).
    pub fn recent_events(&self) -> Vec<AsrEvent> {
        let core = self.shared.core.lock().expect("status lock");
        core.recent.iter().cloned().collect()
    }

    /// Poll until `state` is reached or `timeout` elapses (test/UX aid).
    pub fn wait_until(&self, want: DictationState, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if self.state() == want {
                return true;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        self.state() == want
    }
}

/// Capture-side handle: pushes mono 16 kHz frames into the episode's
/// bounded queue. Real-time safe (lock-free). One producer thread only.
#[derive(Clone)]
pub struct AudioProducer {
    queue: Arc<AudioQueue>,
    shared: Arc<Shared>,
}

impl AudioProducer {
    /// Push interleaved mono frames; returns frames dropped.
    pub fn push_frames(&self, samples: &[f32]) -> u64 {
        let state = DictationState::from_code(self.shared.state_code.load(Ordering::Acquire));
        let len = samples.len() as u64;
        if !state.accepts_audio() {
            self.shared.dropped.fetch_add(len, Ordering::Relaxed);
            return len;
        }
        let dropped = self.queue.try_push(samples) as u64;
        if dropped > 0 {
            self.shared.dropped.fetch_add(dropped, Ordering::Relaxed);
        }
        self.shared
            .pushed
            .fetch_add(len - dropped, Ordering::Relaxed);
        dropped
    }
}

// --- ASR worker -------------------------------------------------------

struct Worker {
    spec: DictationSpec,
    shared: Arc<Shared>,
    queue: Arc<AudioQueue>,
    cmd_rx: mpsc::Receiver<WorkerCmd>,
}

impl Worker {
    fn run(self) {
        // The engine session is created HERE (engines are !Send).
        let mut engine = match (self.spec.engine_factory)() {
            Ok(engine) => engine,
            Err(err) => {
                let mut core = self.shared.core.lock().expect("status lock");
                core.last_error = Some(err.to_string());
                drop(core);
                self.shared
                    .state_code
                    .store(DictationState::FatalError.code(), Ordering::Release);
                if let Ok(mut core) = self.shared.core.lock() {
                    core.state = DictationState::FatalError;
                }
                return;
            }
        };
        self.shared
            .state_code
            .store(DictationState::Listening.code(), Ordering::Release);
        if let Ok(mut core) = self.shared.core.lock() {
            core.state = DictationState::Listening;
        }

        let fallback_active = self.spec.force_silence_fallback
            || (!self.spec.capabilities.eou_head && self.spec.silence_fallback_ms > 0);
        let mut buf = vec![0.0f32; 4096];
        let mut last_activity = self.spec.clock.now_ms();
        let mut stop_policy: Option<StopPolicy> = None;

        'main: loop {
            // 1. Commands (stop).
            match self.cmd_rx.try_recv() {
                Ok(WorkerCmd::Stop(policy)) => {
                    stop_policy = Some(policy);
                    break 'main;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    stop_policy = Some(StopPolicy::Finalize);
                    break 'main;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }

            // 2. Audio → engine.
            let n = self.queue.pop(&mut buf);
            if n > 0 {
                self.shared.processed.fetch_add(n as u64, Ordering::Relaxed);
                last_activity = self.spec.clock.now_ms();
                match engine.push(&buf[..n]) {
                    Ok(events) => {
                        if self.apply_events(events, &mut stop_policy) {
                            break 'main;
                        }
                    }
                    Err(err) => {
                        self.fail(err.to_string());
                        return;
                    }
                }
                continue;
            }

            // 3. Producer gone → finalize what we have.
            if self.queue.is_closed() {
                stop_policy = Some(StopPolicy::Finalize);
                break 'main;
            }

            // 4. Silence fallback (only per verified model capability).
            if fallback_active {
                let now = self.spec.clock.now_ms();
                if now.saturating_sub(last_activity) >= self.spec.silence_fallback_ms {
                    last_activity = now; // re-arm after each trigger
                    if self.boundary(BoundaryKind::SilenceFallback, 1.0, &mut stop_policy) {
                        break 'main;
                    }
                }
            }

            // 5. Idle: wait briefly for commands/audio (a Stop delivered
            // here must not be swallowed).
            match self.cmd_rx.recv_timeout(Duration::from_millis(2)) {
                Ok(WorkerCmd::Stop(policy)) => {
                    stop_policy = Some(policy);
                    break 'main;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    stop_policy = Some(StopPolicy::Finalize);
                    break 'main;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }

        // Finalize sequence (also reached via auto-stop and producer
        // close): stop accepting, apply the queue policy, finish the
        // engine, seal the transcript, publish the report.
        self.shared
            .state_code
            .store(DictationState::Finalizing.code(), Ordering::Release);
        if let Ok(mut core) = self.shared.core.lock() {
            core.state = DictationState::Finalizing;
        }
        let policy = stop_policy.unwrap_or(StopPolicy::Finalize);

        let mut discarded = 0u64;
        match policy {
            StopPolicy::Finalize => loop {
                let n = self.queue.pop(&mut buf);
                if n == 0 {
                    break;
                }
                self.shared.processed.fetch_add(n as u64, Ordering::Relaxed);
                match engine.push(&buf[..n]) {
                    Ok(events) => {
                        self.apply_events(events, &mut stop_policy);
                    }
                    Err(err) => {
                        self.fail(err.to_string());
                        return;
                    }
                }
            },
            StopPolicy::Discard => {
                discarded = self.queue.discard_all();
            }
        }
        self.queue.close();

        match engine.finish() {
            Ok(events) => {
                self.apply_events(events, &mut stop_policy);
            }
            Err(err) => {
                self.fail(err.to_string());
                return;
            }
        }

        let mut core = self.shared.core.lock().expect("status lock");
        core.discarded = discarded;
        core.transcript.finish();
        let report = SessionShutdownReport {
            state: DictationState::Stopped,
            policy,
            pushed_frames: self.shared.pushed.load(Ordering::Relaxed),
            processed_frames: self.shared.processed.load(Ordering::Relaxed),
            dropped_frames: self.shared.dropped.load(Ordering::Relaxed),
            discarded_frames: discarded,
            events: core.events,
            committed_words: core.transcript.committed_words().len(),
            truncated_words: core.transcript.truncated_words(),
        };
        core.shutdown = Some(report);
        drop(core);
        self.shared
            .state_code
            .store(DictationState::Stopped.code(), Ordering::Release);
        if let Ok(mut core) = self.shared.core.lock() {
            core.state = DictationState::Stopped;
        }
    }

    /// Engine failure: fatal, but the transcript is sealed for recovery.
    fn fail(&self, message: String) {
        let mut core = self.shared.core.lock().expect("status lock");
        core.last_error = Some(message);
        core.transcript.finish();
        drop(core);
        self.shared
            .state_code
            .store(DictationState::FatalError.code(), Ordering::Release);
        if let Ok(mut core) = self.shared.core.lock() {
            core.state = DictationState::FatalError;
        }
    }

    /// Apply engine events; returns true when the episode must stop
    /// (auto-stop policy).
    fn apply_events(&self, events: Vec<AsrEvent>, stop: &mut Option<StopPolicy>) -> bool {
        let mut trigger = false;
        let mut core = self.shared.core.lock().expect("status lock");
        for event in events {
            if let AsrEvent::EndOfTurn { p, .. } = &event {
                match self.spec.eou_policy {
                    // Record: transcript diagnostics only.
                    EouPolicy::Record => {}
                    EouPolicy::Signal | EouPolicy::AutoStop => {
                        core.utterance_boundaries += 1;
                        core.last_boundary = Some(BoundaryKind::EndOfUtterance);
                        if matches!(self.spec.eou_policy, EouPolicy::AutoStop)
                            && *p >= self.spec.eou_min_p
                        {
                            trigger = true;
                        }
                    }
                }
            }
            core.transcript.apply(event.clone());
            core.events += 1;
            if core.recent.len() == RECENT_EVENTS_CAP {
                core.recent.pop_front();
            }
            core.recent.push_back(event);
        }
        drop(core);
        if trigger {
            *stop = Some(StopPolicy::Finalize);
        }
        trigger
    }

    /// Silence-fallback boundary (same policy map as `Eou`).
    fn boundary(&self, kind: BoundaryKind, p: f32, stop: &mut Option<StopPolicy>) -> bool {
        let mut trigger = false;
        let mut core = self.shared.core.lock().expect("status lock");
        match self.spec.eou_policy {
            EouPolicy::Record => {}
            EouPolicy::Signal | EouPolicy::AutoStop => {
                core.utterance_boundaries += 1;
                core.last_boundary = Some(kind);
                if matches!(self.spec.eou_policy, EouPolicy::AutoStop) && p >= self.spec.eou_min_p {
                    trigger = true;
                }
            }
        }
        drop(core);
        if trigger {
            *stop = Some(StopPolicy::Finalize);
        }
        trigger
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asr::NullEngine;

    fn spec() -> DictationSpec {
        DictationSpec {
            engine_factory: Arc::new(|| Ok(Box::new(NullEngine::new("fa")))),
            queue_capacity_frames: 1024,
            eou_policy: EouPolicy::Signal,
            eou_min_p: 0.8,
            silence_fallback_ms: 1600,
            force_silence_fallback: false,
            capabilities: ModelCapabilities { eou_head: true },
            transcript_max_words: 10_000,
            clock: Arc::new(MonotonicClock::new()),
        }
    }

    #[test]
    fn invalid_transitions_are_rejected() {
        let mut c = DictationController::new(spec());
        assert!(matches!(
            c.stop(StopPolicy::Finalize),
            Err(SessionError::InvalidTransition { .. })
        ));
        assert!(matches!(
            c.resume(),
            Err(SessionError::InvalidTransition { .. })
        ));
        c.start().unwrap();
        assert!(matches!(
            c.start(),
            Err(SessionError::InvalidTransition { .. })
        ));
        c.stop(StopPolicy::Finalize).unwrap();
    }

    #[test]
    fn start_stop_is_deterministic() {
        let mut c = DictationController::new(spec());
        c.start().unwrap();
        assert!(c.wait_until(DictationState::Listening, Duration::from_secs(5)));
        let report = c.stop(StopPolicy::Finalize).unwrap();
        assert_eq!(report.state, DictationState::Stopped);
        assert!(!c.status().worker_alive);
    }
}
