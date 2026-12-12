//! Local persistence for undelivered text, used only when recovery is needed.
//!
//! This store contains **only** pending recovery fragments, never successful
//! transcripts or session history. It is plain TOML under the user's local
//! application-data directory, so users must treat the file as sensitive.
//! There is no automatic replay: loading this file is for explicit review,
//! copying, or clearing by the user.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::injection::RecoveryBuffer;

const MAX_RECOVERY_BYTES: u64 = 1_048_576;
const MAX_ENTRIES: usize = 256;

#[derive(Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RecoveryDocument {
    #[serde(default)]
    entries: Vec<String>,
}

/// Persistence operations for locally pending text.
#[derive(Debug, Clone)]
pub struct RecoveryStore {
    path: PathBuf,
}

impl RecoveryStore {
    /// Store at `<app_data_dir>/recovery.toml`.
    pub fn in_dir(app_data_dir: impl AsRef<Path>) -> Self {
        Self {
            path: app_data_dir.as_ref().join("recovery.toml"),
        }
    }

    /// Explicit path constructor (primarily useful for isolated tests).
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Location of the local recovery file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Persist the current in-memory recovery buffer as the complete local
    /// backup. Empty buffers remove the file; call only when that behavior is
    /// intended (normal app updates should use [`Self::append_new`]).
    pub fn persist(&self, recovery: &RecoveryBuffer) -> std::io::Result<()> {
        let entries = recovery
            .entries()
            .iter()
            .map(|entry| entry.text.clone())
            .collect();
        self.write_entries(entries)
    }

    /// Append newly-created in-memory entries while preserving recovery text
    /// from earlier launches. `already_persisted` is the number of entries
    /// from this buffer that were appended by earlier calls.
    pub fn append_new(
        &self,
        recovery: &RecoveryBuffer,
        already_persisted: usize,
    ) -> std::io::Result<usize> {
        let mut entries = self.review()?;
        entries.extend(
            recovery
                .entries()
                .iter()
                .skip(already_persisted)
                .map(|entry| entry.text.clone()),
        );
        self.write_entries(entries)?;
        Ok(recovery.len())
    }

    fn write_entries(&self, entries: Vec<String>) -> std::io::Result<()> {
        if entries.is_empty() {
            return self.clear();
        }
        if entries.len() > MAX_ENTRIES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "recovery entry limit exceeded",
            ));
        }
        let text = toml::to_string(&RecoveryDocument { entries }).map_err(std::io::Error::other)?;
        if text.len() as u64 > MAX_RECOVERY_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "recovery text exceeds local storage limit",
            ));
        }
        let parent = self.path.parent().unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(parent)?;
        let tmp = self.path.with_extension("toml.tmp");
        std::fs::write(&tmp, text)?;
        set_private_file_permissions(&tmp)?;
        replace_file(&tmp, &self.path)
    }

    /// Load pending text for explicit review. Nothing is replayed or injected.
    pub fn review(&self) -> std::io::Result<Vec<String>> {
        let metadata = match std::fs::metadata(&self.path) {
            Ok(metadata) => metadata,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(err),
        };
        if metadata.len() > MAX_RECOVERY_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "recovery file exceeds local storage limit",
            ));
        }
        let text = std::fs::read_to_string(&self.path)?;
        let doc: RecoveryDocument = toml::from_str(&text).map_err(std::io::Error::other)?;
        if doc.entries.len() > MAX_ENTRIES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "recovery entry limit exceeded",
            ));
        }
        Ok(doc.entries)
    }

    /// Explicitly clear persisted pending text.
    pub fn clear(&self) -> std::io::Result<()> {
        match std::fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err),
        }
    }
}

fn replace_file(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    if to.exists() {
        std::fs::remove_file(to)?;
    }
    std::fs::rename(from, to)
}

#[cfg(unix)]
fn set_private_file_permissions(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn set_private_file_permissions(_path: &Path) -> std::io::Result<()> {
    // Windows inherits the user's profile directory ACL (normally user-only).
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::injection::{RecoveryBuffer, RefuseReason, TargetDescriptor};

    fn unique_dir() -> PathBuf {
        std::env::temp_dir().join(format!(
            "sones-recovery-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn only_pending_recovery_is_written_and_explicitly_reviewable() {
        let dir = unique_dir();
        let store = RecoveryStore::in_dir(&dir);
        let mut buffer = RecoveryBuffer::new();
        buffer.push(
            "synthetic pending phrase",
            RefuseReason::NoForegroundWindow,
            &TargetDescriptor {
                foreground: 0,
                focus: 0,
                class: "none".into(),
            },
            10,
        );
        store.persist(&buffer).unwrap();
        assert_eq!(
            store.review().unwrap(),
            vec!["synthetic pending phrase".to_string()]
        );
        store.clear().unwrap();
        assert!(store.review().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn appending_new_entries_preserves_prior_launch_recovery_without_duplication() {
        let dir = unique_dir();
        let store = RecoveryStore::in_dir(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(store.path(), "entries = [\"older phrase\"]\n").unwrap();
        let mut buffer = RecoveryBuffer::new();
        buffer.push(
            "new phrase",
            RefuseReason::NoForegroundWindow,
            &TargetDescriptor {
                foreground: 0,
                focus: 0,
                class: "none".into(),
            },
            11,
        );
        assert_eq!(store.append_new(&buffer, 0).unwrap(), 1);
        assert_eq!(store.append_new(&buffer, 1).unwrap(), 1);
        assert_eq!(
            store.review().unwrap(),
            vec!["older phrase".to_string(), "new phrase".to_string()]
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn empty_buffer_clears_old_disk_copy() {
        let dir = unique_dir();
        let store = RecoveryStore::in_dir(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(store.path(), "entries = [\"old\"]\n").unwrap();
        store.persist(&RecoveryBuffer::new()).unwrap();
        assert!(!store.path().exists());
        let _ = std::fs::remove_dir_all(dir);
    }
}
