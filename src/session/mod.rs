//! Dictation session state machine.
//!
//! Owns one engine instance and the events it produced. The lifecycle is
//! explicit — every transition is checked so misuse (pushing after finalize,
//! finalizing twice) fails loudly instead of losing dictation:
//!
//! ```text
//! Idle --start--> Running --finalize--> Finalizing --(flush)--> Stopped
//!                    |                                          ^
//!                    +-----------------stop()-------------------+
//! ```

use crate::asr::{AsrEngine, AsrEvent};
use crate::error::SessionError;

/// Session lifecycle state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    /// Created, not yet accepting audio.
    Idle,
    /// Accepting audio and emitting events.
    Running,
    /// Flushing the engine (no more audio accepted).
    Finalizing,
    /// Finished; the session is done.
    Stopped,
}

impl SessionState {
    /// Stable name used in error messages and logs.
    pub fn name(self) -> &'static str {
        match self {
            SessionState::Idle => "idle",
            SessionState::Running => "running",
            SessionState::Finalizing => "finalizing",
            SessionState::Stopped => "stopped",
        }
    }
}

/// Counters for diagnostics and latency work (Phase 2 extends this).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SessionStats {
    /// Audio samples pushed to the engine.
    pub samples: usize,
    /// Events received from the engine.
    pub events: usize,
}

/// One dictation session: state + engine + recorded events.
pub struct Session {
    state: SessionState,
    engine: Box<dyn AsrEngine>,
    events: Vec<AsrEvent>,
    stats: SessionStats,
}

impl Session {
    /// Wrap an engine in a fresh session (state [`SessionState::Idle`]).
    pub fn new(engine: Box<dyn AsrEngine>) -> Self {
        Self {
            state: SessionState::Idle,
            engine,
            events: Vec::new(),
            stats: SessionStats::default(),
        }
    }

    /// Current lifecycle state.
    pub fn state(&self) -> SessionState {
        self.state
    }

    /// Events recorded so far (in order).
    pub fn events(&self) -> &[AsrEvent] {
        &self.events
    }

    /// Counters for diagnostics.
    pub fn stats(&self) -> SessionStats {
        self.stats
    }

    /// Languages of the wrapped engine.
    pub fn languages(&self) -> &[String] {
        self.engine.languages()
    }

    /// Idle -> Running.
    pub fn start(&mut self) -> Result<(), SessionError> {
        if self.state != SessionState::Idle {
            return Err(self.invalid("start"));
        }
        self.state = SessionState::Running;
        Ok(())
    }

    /// Push audio; events are recorded and returned. Running only.
    pub fn push(&mut self, samples: &[f32]) -> Result<&[AsrEvent], SessionError> {
        if self.state != SessionState::Running {
            return Err(self.invalid("push"));
        }
        self.stats.samples += samples.len();
        let before = self.events.len();
        let events = self.engine.push(samples).map_err(SessionError::from)?;
        self.events.extend(events);
        self.stats.events += self.events.len() - before;
        Ok(&self.events[before..])
    }

    /// Flush and freeze the engine (Running -> Finalizing -> Stopped).
    /// Returns the events produced during the flush.
    pub fn finalize(&mut self) -> Result<&[AsrEvent], SessionError> {
        if self.state != SessionState::Running {
            return Err(self.invalid("finalize"));
        }
        self.state = SessionState::Finalizing;
        let before = self.events.len();
        let events = self.engine.finish().map_err(SessionError::from)?;
        self.events.extend(events);
        self.stats.events += self.events.len() - before;
        self.state = SessionState::Stopped;
        Ok(&self.events[before..])
    }

    /// Stop the session from any state without flushing (teardown path).
    /// Idempotent; already-recorded events are kept.
    pub fn stop(&mut self) {
        self.state = SessionState::Stopped;
    }

    fn invalid(&self, operation: &'static str) -> SessionError {
        SessionError::InvalidTransition {
            operation,
            state: self.state.name(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asr::NullEngine;

    fn session() -> Session {
        Session::new(Box::new(NullEngine::new("fa")))
    }

    #[test]
    fn lifecycle_happy_path() {
        let mut s = session();
        assert_eq!(s.state(), SessionState::Idle);
        s.start().unwrap();
        assert_eq!(s.state(), SessionState::Running);
        let events = s.push(&[0.0; 160]).unwrap();
        assert!(events.is_empty());
        let events = s.finalize().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(s.state(), SessionState::Stopped);
        assert_eq!(s.stats().samples, 160);
        assert_eq!(s.stats().events, 1);
    }

    #[test]
    fn invalid_transitions_are_errors() {
        let mut s = session();
        assert!(matches!(
            s.push(&[]),
            Err(SessionError::InvalidTransition {
                operation: "push",
                state: "idle"
            })
        ));
        assert!(matches!(
            s.finalize(),
            Err(SessionError::InvalidTransition {
                operation: "finalize",
                state: "idle"
            })
        ));
        s.start().unwrap();
        assert!(matches!(
            s.start(),
            Err(SessionError::InvalidTransition {
                operation: "start",
                state: "running"
            })
        ));
        s.finalize().unwrap();
        assert!(matches!(
            s.push(&[]),
            Err(SessionError::InvalidTransition {
                operation: "push",
                state: "stopped"
            })
        ));
    }

    #[test]
    fn stop_is_idempotent_and_keeps_events() {
        let mut s = session();
        s.start().unwrap();
        s.push(&[0.0; 32]).unwrap();
        s.stop();
        s.stop();
        assert_eq!(s.state(), SessionState::Stopped);
        assert_eq!(s.stats().samples, 32);
    }
}
