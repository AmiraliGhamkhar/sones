//! The explicit dictation state machine.
//!
//! ```text
//!                  start()                 engine ready
//!   Idle ───────────────────▶ Starting ────────────────▶ Listening ◀────┐
//!    ▲                        │    │                      │  │  ▲       │ resume()
//!    │                        │    │ engine create failed │  │  │       │
//!    │                        │    ▼                      │  │  └─ RecoverableError
//!    │                        │ FatalError                │  │          ▲
//!    │                        │                           │  │ audio loss
//!    │                        │      stop(policy) /       │  │          │
//!    │                        │      auto-stop /          │  │          │
//!    │                        │      producer closed      │  │          │
//!    │                        ▼                           ▼  │          │
//!    │                     Finalizing ◀───────────────────────┘          │
//!    │                        │                                          │
//!    │                        │ flush + seal                             │
//!    │                        ▼                                          │
//!    └────── start() ──── Stopped          engine failure ──▶ FatalError ┘
//! ```
//!
//! Transitions are enforced ([`DictationState::can_start`] etc.); misuse
//! returns [`SessionError::InvalidTransition`](crate::error::SessionError)
//! instead of corrupting state. `RecoverableError` keeps all resources
//! (the worker and queue stay live) and `resume()` returns to
//! `Listening`; `FatalError` is an engine-side failure — the worker has
//! stopped, `stop()` joins it deterministically, and a fresh `start()`
//! begins a new episode.

/// State of a dictation session controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DictationState {
    /// No episode running (fresh controller).
    Idle,
    /// `start()` accepted; the worker is creating the engine session.
    Starting,
    /// Audio flows in; events flow to the transcript.
    Listening,
    /// `stop()` (or auto-stop) accepted; the worker is flushing the
    /// engine and sealing the transcript.
    Finalizing,
    /// Episode finished; the worker has been (or will be) joined.
    Stopped,
    /// Audio-side problem (loss/overrun reported by capture). Resources
    /// are kept; `resume()` returns to [`DictationState::Listening`].
    RecoverableError,
    /// Engine-side failure. The worker has exited; only `stop()` (join)
    /// and `start()` (new episode) are legal.
    FatalError,
}

impl DictationState {
    /// Stable name used in errors, logs and status.
    pub fn name(self) -> &'static str {
        match self {
            DictationState::Idle => "idle",
            DictationState::Starting => "starting",
            DictationState::Listening => "listening",
            DictationState::Finalizing => "finalizing",
            DictationState::Stopped => "stopped",
            DictationState::RecoverableError => "recoverable-error",
            DictationState::FatalError => "fatal-error",
        }
    }

    /// Compact code for the lock-free atomic mirror.
    pub fn code(self) -> u8 {
        match self {
            DictationState::Idle => 0,
            DictationState::Starting => 1,
            DictationState::Listening => 2,
            DictationState::Finalizing => 3,
            DictationState::Stopped => 4,
            DictationState::RecoverableError => 5,
            DictationState::FatalError => 6,
        }
    }

    /// Inverse of [`DictationState::code`].
    pub fn from_code(code: u8) -> DictationState {
        match code {
            1 => DictationState::Starting,
            2 => DictationState::Listening,
            3 => DictationState::Finalizing,
            4 => DictationState::Stopped,
            5 => DictationState::RecoverableError,
            6 => DictationState::FatalError,
            _ => DictationState::Idle,
        }
    }

    /// True when the capture side may feed audio (the RT push path uses
    /// this through the atomic mirror; a push elsewhere is counted as
    /// dropped).
    pub fn accepts_audio(self) -> bool {
        matches!(
            self,
            DictationState::Starting | DictationState::Listening | DictationState::RecoverableError
        )
    }

    /// True when `start()` may begin a new episode.
    pub fn can_start(self) -> bool {
        matches!(
            self,
            DictationState::Idle | DictationState::Stopped | DictationState::FatalError
        )
    }

    /// True when `stop()` has work to do (it is idempotent from
    /// [`DictationState::Stopped`] and still joins from
    /// [`DictationState::FatalError`]).
    pub fn can_stop(self) -> bool {
        !matches!(self, DictationState::Idle)
    }

    /// True when `resume()` may leave a recoverable error.
    pub fn can_resume(self) -> bool {
        matches!(self, DictationState::RecoverableError)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_codes_round_trip() {
        for s in [
            DictationState::Idle,
            DictationState::Starting,
            DictationState::Listening,
            DictationState::Finalizing,
            DictationState::Stopped,
            DictationState::RecoverableError,
            DictationState::FatalError,
        ] {
            assert_eq!(DictationState::from_code(s.code()), s);
            assert!(!s.name().is_empty());
        }
    }

    #[test]
    fn audio_is_accepted_only_while_live() {
        assert!(DictationState::Starting.accepts_audio());
        assert!(DictationState::Listening.accepts_audio());
        assert!(DictationState::RecoverableError.accepts_audio());
        assert!(!DictationState::Idle.accepts_audio());
        assert!(!DictationState::Finalizing.accepts_audio());
        assert!(!DictationState::Stopped.accepts_audio());
        assert!(!DictationState::FatalError.accepts_audio());
    }

    #[test]
    fn lifecycle_guards() {
        assert!(DictationState::Idle.can_start());
        assert!(DictationState::Stopped.can_start());
        assert!(DictationState::FatalError.can_start());
        assert!(!DictationState::Listening.can_start());
        assert!(DictationState::Listening.can_stop());
        assert!(!DictationState::Idle.can_stop());
        assert!(DictationState::RecoverableError.can_resume());
        assert!(!DictationState::Listening.can_resume());
    }
}
