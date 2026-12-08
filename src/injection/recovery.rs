//! Recoverable buffer for undelivered text (requirements 16, 17).
//!
//! Any text that could not be committed — refused target, failed SendInput,
//! refused clipboard fallback — is stored here with the reason and the
//! target it was meant for. Nothing is ever discarded silently: the entry
//! stays until the *user* takes it ([`RecoveryBuffer::take`] /
//! [`RecoveryBuffer::take_all`]).
//!
//! There is deliberately **no** automatic or bulk "replay into whatever is
//! focused now" method (requirement 17). [`crate::injection::Injector::replay_recovered`]
//! is the only way back out, it requires an explicit user action, a target
//! the user chose, and it revalidates that target like any other commit.

use crate::injection::{FocusTarget, RefuseReason, WindowId};

/// Where a recovered fragment was supposed to go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetDescriptor {
    /// Foreground window at capture time.
    pub foreground: WindowId,
    /// Focused control at capture time.
    pub focus: WindowId,
    /// Focused control class at capture time.
    pub class: String,
}

impl TargetDescriptor {
    /// Describe a captured [`FocusTarget`].
    pub fn from_target(target: &FocusTarget) -> Self {
        Self {
            foreground: target.foreground,
            focus: target.focus,
            class: target.focus_class.clone(),
        }
    }
}

impl core::fmt::Display for TargetDescriptor {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "window {} / control {} ({})",
            self.foreground, self.focus, self.class
        )
    }
}

/// One undelivered fragment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveryEntry {
    /// Buffer-unique id (used for explicit user take/replay).
    pub id: u64,
    /// The undelivered text.
    pub text: String,
    /// Why it was not delivered.
    pub reason: RefuseReason,
    /// The intended target.
    pub target: TargetDescriptor,
    /// Monotonic capture clock (ms) when the entry was created.
    pub at_ms: u64,
}

/// FIFO buffer of undelivered fragments (append-only until user action).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecoveryBuffer {
    entries: Vec<RecoveryEntry>,
    next_id: u64,
}

impl RecoveryBuffer {
    /// Empty buffer.
    pub fn new() -> Self {
        Self::default()
    }

    /// Append one fragment; returns its entry id.
    pub fn push(
        &mut self,
        text: &str,
        reason: RefuseReason,
        target: &TargetDescriptor,
        at_ms: u64,
    ) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.entries.push(RecoveryEntry {
            id,
            text: text.to_string(),
            reason,
            target: target.clone(),
            at_ms,
        });
        id
    }

    /// All entries, oldest first.
    pub fn entries(&self) -> &[RecoveryEntry] {
        &self.entries
    }

    /// Number of pending entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// True when nothing is pending.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Remove and return one entry (explicit user action).
    pub fn take(&mut self, id: u64) -> Option<RecoveryEntry> {
        let idx = self.entries.iter().position(|e| e.id == id)?;
        Some(self.entries.remove(idx))
    }

    /// Remove and return every entry (explicit user action).
    pub fn take_all(&mut self) -> Vec<RecoveryEntry> {
        core::mem::take(&mut self.entries)
    }
}
