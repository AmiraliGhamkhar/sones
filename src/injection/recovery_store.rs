//! Local persistence for undelivered text, used only when recovery is needed.
//!
//! This store contains **only** pending recovery fragments, never successful
//! transcripts or session history. On Windows the file is sealed with DPAPI
//! for the current user ([`crate::injection::protect`]) and lives under the
//! machine-local application-data directory (`%LOCALAPPDATA%\Sones`), so it
//! does not roam to other machines. There is no automatic replay: loading
//! this file is for explicit review, copying, or clearing by the user.
//!
//! Older builds wrote plaintext `recovery.toml`. Such legacy files are
//! migrated on first use: their entries are merged into the sealed store and
//! the plaintext file is overwritten with zeros and deleted.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::injection::RecoveryBuffer;
use crate::injection::protect;

const MAX_RECOVERY_BYTES: u64 = 1_048_576;
const MAX_ENTRIES: usize = 256;
/// Sealed store file name.
const FILE_NAME: &str = "recovery.bin";
/// Plaintext file name written by earlier builds.
const LEGACY_FILE_NAME: &str = "recovery.toml";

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
    legacy: Vec<PathBuf>,
}

fn invalid(message: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, message.to_string())
}

impl RecoveryStore {
    /// Store at `<app_data_dir>/recovery.bin`, migrating a plaintext
    /// `<app_data_dir>/recovery.toml` from earlier builds.
    pub fn in_dir(app_data_dir: impl AsRef<Path>) -> Self {
        let dir = app_data_dir.as_ref();
        Self {
            path: dir.join(FILE_NAME),
            legacy: vec![dir.join(LEGACY_FILE_NAME)],
        }
    }

    /// Explicit path constructor (primarily useful for isolated tests).
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            legacy: Vec::new(),
        }
    }

    /// Also migrate the plaintext `recovery.toml` found in `dir` (for
    /// example the roaming config directory used by earlier builds).
    pub fn with_legacy_dir(mut self, dir: impl AsRef<Path>) -> Self {
        let legacy = dir.as_ref().join(LEGACY_FILE_NAME);
        if !self.legacy.contains(&legacy) && legacy != self.path {
            self.legacy.push(legacy);
        }
        self
    }

    /// Location of the local recovery file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether stored text is sealed at rest on this platform.
    pub fn protected_at_rest(&self) -> bool {
        protect::PROTECTED_AT_REST
    }

    /// Persist the current in-memory recovery buffer as the complete local
    /// backup. Empty buffers remove the file; call only when that behavior is
    /// intended (normal app updates should use [`Self::append_new`]).
    pub fn persist(&self, recovery: &RecoveryBuffer) -> std::io::Result<()> {
        let mut entries = self.migrate_legacy()?;
        entries.clear();
        entries.extend(recovery.entries().iter().map(|entry| entry.text.clone()));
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
            return self.remove_store();
        }
        if entries.len() > MAX_ENTRIES {
            return Err(invalid("recovery entry limit exceeded"));
        }
        let text = toml::to_string(&RecoveryDocument { entries }).map_err(std::io::Error::other)?;
        let mut plain = text.into_bytes();
        if plain.len() as u64 > MAX_RECOVERY_BYTES {
            protect::wipe(&mut plain);
            return Err(invalid("recovery text exceeds local storage limit"));
        }
        let sealed = protect::seal(&plain);
        protect::wipe(&mut plain);
        let sealed = sealed?;
        let parent = self.path.parent().unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(parent)?;
        let tmp = self.path.with_extension("bin.tmp");
        {
            let mut file = std::fs::File::create(&tmp)?;
            set_private_file_permissions(&tmp)?;
            file.write_all(&sealed)?;
            file.sync_all()?;
        }
        // `rename` replaces the destination atomically on Windows
        // (MoveFileExW with MOVEFILE_REPLACE_EXISTING) and Unix alike, so a
        // crash never leaves the store missing.
        std::fs::rename(&tmp, &self.path)
    }

    fn read_store(&self) -> std::io::Result<Vec<String>> {
        let metadata = match std::fs::metadata(&self.path) {
            Ok(metadata) => metadata,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(err),
        };
        // Sealing adds a bounded overhead on top of the plaintext limit.
        if metadata.len() > MAX_RECOVERY_BYTES + 64 * 1024 {
            return Err(invalid("recovery file exceeds local storage limit"));
        }
        let sealed = std::fs::read(&self.path)?;
        let mut plain = protect::open(&sealed)?;
        let parsed = std::str::from_utf8(&plain)
            .map_err(|_| invalid("recovery file is not valid UTF-8"))
            .and_then(|text| {
                toml::from_str::<RecoveryDocument>(text).map_err(std::io::Error::other)
            });
        protect::wipe(&mut plain);
        let doc = parsed?;
        if doc.entries.len() > MAX_ENTRIES {
            return Err(invalid("recovery entry limit exceeded"));
        }
        Ok(doc.entries)
    }

    fn read_legacy(path: &Path) -> std::io::Result<Option<Vec<String>>> {
        let metadata = match std::fs::metadata(path) {
            Ok(metadata) => metadata,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err),
        };
        if metadata.len() > MAX_RECOVERY_BYTES {
            return Err(invalid("legacy recovery file exceeds local storage limit"));
        }
        let mut bytes = std::fs::read(path)?;
        let parsed = std::str::from_utf8(&bytes)
            .map_err(|_| invalid("legacy recovery file is not valid UTF-8"))
            .and_then(|text| {
                toml::from_str::<RecoveryDocument>(text).map_err(std::io::Error::other)
            });
        protect::wipe(&mut bytes);
        Ok(Some(parsed?.entries))
    }

    /// Merge plaintext legacy files into the sealed store, then scrub them.
    /// Returns the store's entries after migration.
    fn migrate_legacy(&self) -> std::io::Result<Vec<String>> {
        let mut entries = self.read_store()?;
        let mut found = Vec::new();
        for path in &self.legacy {
            if let Some(legacy) = Self::read_legacy(path)? {
                entries.extend(legacy);
                found.push(path);
            }
        }
        if found.is_empty() {
            return Ok(entries);
        }
        if entries.len() > MAX_ENTRIES {
            return Err(invalid("recovery entry limit exceeded"));
        }
        // Seal first; only then destroy the plaintext copies.
        self.write_entries(entries.clone())?;
        for path in found {
            scrub_file(path)?;
        }
        Ok(entries)
    }

    /// Load pending text for explicit review. Nothing is replayed or injected.
    pub fn review(&self) -> std::io::Result<Vec<String>> {
        self.migrate_legacy()
    }

    fn remove_store(&self) -> std::io::Result<()> {
        if self.path.exists() {
            scrub_file(&self.path)?;
        }
        Ok(())
    }

    /// Explicitly clear persisted pending text, including any plaintext
    /// legacy copies.
    pub fn clear(&self) -> std::io::Result<()> {
        self.remove_store()?;
        for path in &self.legacy {
            if path.exists() {
                scrub_file(path)?;
            }
        }
        Ok(())
    }
}

/// Overwrite a file with zeros, flush it, then delete it.
///
/// The file is first renamed to a unique name. On Windows, `DeleteFile`
/// only marks a file delete-pending while another process (an antivirus
/// scanner, the search indexer) still has it open, and the old name stays
/// visible until then. Renaming first frees the store's name at once, so a
/// following read never sees the zeroed, half-deleted file.
fn scrub_file(path: &Path) -> std::io::Result<()> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let doomed = path.with_extension(format!("scrub-{}-{nanos}", std::process::id()));
    match std::fs::rename(path, &doomed) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    }
    let len = std::fs::metadata(&doomed)?.len();
    {
        let mut file = std::fs::OpenOptions::new().write(true).open(&doomed)?;
        let zeros = vec![0u8; 64 * 1024];
        let mut left = len;
        while left > 0 {
            let n = left.min(zeros.len() as u64) as usize;
            file.write_all(&zeros[..n])?;
            left -= n as u64;
        }
        file.sync_all()?;
    }
    if let Err(err) = std::fs::remove_file(&doomed) {
        // Already zeroed and no longer under the store's name; a delete
        // that the OS completes later is not an error for the caller.
        tracing::warn!(error = %err, "scrubbed recovery file could not be removed yet");
    }
    Ok(())
}

#[cfg(unix)]
fn set_private_file_permissions(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn set_private_file_permissions(_path: &Path) -> std::io::Result<()> {
    // The file is DPAPI-sealed and sits in the user's local profile, whose
    // ACL is user-only by default.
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
        // An earlier build left plaintext recovery text behind.
        std::fs::write(dir.join("recovery.toml"), "entries = [\"older phrase\"]\n").unwrap();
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
        assert!(
            !dir.join("recovery.toml").exists(),
            "plaintext legacy file must be scrubbed after migration"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn empty_buffer_clears_old_disk_copy() {
        let dir = unique_dir();
        let store = RecoveryStore::in_dir(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("recovery.toml"), "entries = [\"old\"]\n").unwrap();
        store.persist(&RecoveryBuffer::new()).unwrap();
        assert!(!store.path().exists());
        assert!(!dir.join("recovery.toml").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stored_file_is_sealed_and_roaming_legacy_is_migrated_and_cleared() {
        let dir = unique_dir();
        let roaming = dir.join("roaming");
        std::fs::create_dir_all(&roaming).unwrap();
        std::fs::write(
            roaming.join("recovery.toml"),
            "entries = [\"roaming phrase\"]\n",
        )
        .unwrap();
        let store = RecoveryStore::in_dir(dir.join("local")).with_legacy_dir(&roaming);
        assert_eq!(store.review().unwrap(), vec!["roaming phrase".to_string()]);
        assert!(!roaming.join("recovery.toml").exists());
        let raw = std::fs::read(store.path()).unwrap();
        assert_eq!(&raw[..8], crate::injection::protect::MAGIC);
        if store.protected_at_rest() {
            assert!(
                !raw.windows(6).any(|w| w == b"phrase"),
                "recovery text must not be readable on disk"
            );
        }
        std::fs::write(roaming.join("recovery.toml"), "entries = [\"late\"]\n").unwrap();
        store.clear().unwrap();
        assert!(!store.path().exists());
        assert!(!roaming.join("recovery.toml").exists());
        assert!(store.review().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn corrupt_store_is_reported_not_silently_dropped() {
        let dir = unique_dir();
        std::fs::create_dir_all(&dir).unwrap();
        let store = RecoveryStore::in_dir(&dir);
        std::fs::write(store.path(), b"garbage").unwrap();
        assert!(store.review().is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
