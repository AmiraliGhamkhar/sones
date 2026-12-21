//! UI boundary.
//!
//! [`floating`] contains the thread-safe, framework-independent overlay
//! contract. A renderer is deliberately separated from audio and ASR workers:
//! it consumes immutable snapshots and posts bounded, nonblocking actions.
//! [`NullUi`] serves tests and headless/dry runs.

/// Live-words bubble next to the text cursor (Win32).
#[cfg(windows)]
pub mod caret;
/// Per-monitor DPI awareness (Win32).
#[cfg(windows)]
pub mod dpi;
/// Floating-interface snapshots, direction helpers and nonblocking mailbox.
pub mod floating;
/// Global start/stop hotkey parsing.
pub mod hotkey;
/// Overlay geometry and button decisions (platform independent).
pub mod layout;
/// Native Win32 no-activate overlay renderer.
#[cfg(windows)]
pub mod overlay;
/// Anti-aliased button rasterizer and state styles (platform independent).
pub mod render;

use std::collections::VecDeque;

use crate::asr::AsrEvent;
use crate::session::SessionState;

/// User/UI action affecting the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiCommand {
    /// Start (or resume) dictation.
    Start,
    /// Stop dictation (flush and freeze).
    Stop,
    /// Quit the application.
    Quit,
}

/// UI contract: pull commands, receive state/event updates.
pub trait Ui: Send {
    /// Next command, if any (non-blocking).
    fn poll_command(&mut self) -> Option<UiCommand>;
    /// Session lifecycle changed.
    fn on_state(&mut self, _state: SessionState) {}
    /// Engine event for display (overlay).
    fn on_event(&mut self, _event: &AsrEvent) {}
}

/// Headless UI: yields a scripted command list (or nothing).
#[derive(Debug, Default)]
pub struct NullUi {
    commands: VecDeque<UiCommand>,
    /// Every state observed (test hook).
    pub seen_states: Vec<SessionState>,
}

impl NullUi {
    /// UI that never issues commands (headless run; ends via shutdown signal).
    pub fn idle() -> Self {
        Self::default()
    }

    /// UI that replays `commands` in order (tests, scripted runs).
    pub fn scripted(commands: impl IntoIterator<Item = UiCommand>) -> Self {
        Self {
            commands: commands.into_iter().collect(),
            ..Self::default()
        }
    }
}

impl Ui for NullUi {
    fn poll_command(&mut self) -> Option<UiCommand> {
        self.commands.pop_front()
    }

    fn on_state(&mut self, state: SessionState) {
        self.seen_states.push(state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripted_ui_replays_commands_in_order() {
        let mut ui = NullUi::scripted([UiCommand::Start, UiCommand::Quit]);
        assert_eq!(ui.poll_command(), Some(UiCommand::Start));
        assert_eq!(ui.poll_command(), Some(UiCommand::Quit));
        assert_eq!(ui.poll_command(), None);
    }

    #[test]
    fn idle_ui_never_commands() {
        let mut ui = NullUi::idle();
        assert_eq!(ui.poll_command(), None);
    }
}
