//! AutoRecover: while a workbook has unsaved changes, the app saves a copy
//! every few minutes into a recovery folder. A clean exit removes it; after
//! a crash the next start finds it and offers it back.
//!
//! Each running app has a session id. It holds `<id>.lock` open without
//! sharing, so another instance can't delete it while it runs: a recovery
//! file whose lock can be deleted (or is gone) belongs to an app that is
//! no longer running.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Excel saves AutoRecover information every 10 minutes by default.
pub const AUTOSAVE_EVERY: Duration = Duration::from_secs(10 * 60);

/// What a recovery file is a copy of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryInfo {
    /// The workbook's name (`Book1`, `Budget`).
    pub name: String,
    /// Where it was saved, if it was.
    pub path: Option<PathBuf>,
    /// When the copy was made (seconds since 1970).
    pub saved_at: u64,
}

impl RecoveryInfo {
    fn to_text(&self) -> String {
        let mut text = format!(
            "name={}\ntime={}\n",
            self.name.replace('\n', " "),
            self.saved_at
        );
        if let Some(path) = self.path.as_ref().and_then(|p| p.to_str()) {
            text.push_str(&format!("path={path}\n"));
        }
        text
    }

    fn parse(text: &str) -> RecoveryInfo {
        let mut info = RecoveryInfo {
            name: "Book1".to_owned(),
            path: None,
            saved_at: 0,
        };
        for line in text.lines() {
            match line.split_once('=') {
                Some(("name", v)) => info.name = v.to_owned(),
                Some(("time", v)) => info.saved_at = v.parse().unwrap_or(0),
                Some(("path", v)) if !v.is_empty() => info.path = Some(PathBuf::from(v)),
                _ => {}
            }
        }
        info
    }

    /// How long ago the copy was made, in words ("3 minutes ago").
    pub fn age(&self) -> String {
        let secs = now().saturating_sub(self.saved_at);
        match secs {
            0..60 => "less than a minute ago".to_owned(),
            60..120 => "1 minute ago".to_owned(),
            120..3600 => format!("{} minutes ago", secs / 60),
            3600..7200 => "1 hour ago".to_owned(),
            7200..172_800 => format!("{} hours ago", secs / 3600),
            _ => format!("{} days ago", secs / 86_400),
        }
    }
}

/// Seconds since 1970.
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// A recovery file left by an app that didn't close cleanly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Orphan {
    pub file: PathBuf,
    pub info: RecoveryInfo,
}

impl Orphan {
    /// Deletes the recovery file (the user doesn't want it, or opened it).
    pub fn discard(&self) {
        let _ = fs::remove_file(&self.file);
        let _ = fs::remove_file(self.file.with_extension("txt"));
    }
}

/// This app's place in the recovery folder.
#[derive(Debug)]
pub struct RecoveryStore {
    dir: PathBuf,
    id: String,
    /// Held open without sharing while the app runs.
    lock: Option<File>,
    /// The copy stays when the app exits ([`RecoveryStore::keep`]).
    keep: AtomicBool,
}

impl RecoveryStore {
    /// Takes a session id in `dir` (made if needed).
    pub fn open(dir: &Path) -> io::Result<RecoveryStore> {
        fs::create_dir_all(dir)?;
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let id = format!("{}-{}-{nanos}", std::process::id(), now());
        let lock = lock_file(&dir.join(format!("{id}.lock")))?;
        Ok(RecoveryStore {
            dir: dir.to_owned(),
            id,
            lock: Some(lock),
            keep: AtomicBool::new(false),
        })
    }

    fn file(&self) -> PathBuf {
        self.dir.join(format!("{}.xlsx", self.id))
    }

    /// Saves `bytes` (an .xlsx file) as this app's recovery copy.
    pub fn save(&self, bytes: &[u8], info: &RecoveryInfo) -> io::Result<()> {
        crate::replace_file(&self.file(), bytes)?;
        crate::replace_file(
            &self.file().with_extension("txt"),
            info.to_text().as_bytes(),
        )
    }

    /// Windows or an installer ends the app with unsaved changes: its copy
    /// stays for the next start to offer.
    pub fn keep(&self) {
        self.keep.store(true, Ordering::Relaxed);
    }

    /// Removes this app's recovery copy (saved, or changes thrown away).
    pub fn clear(&self) {
        let _ = fs::remove_file(self.file());
        let _ = fs::remove_file(self.file().with_extension("txt"));
    }

    /// The recovery copies of apps that aren't running any more, newest
    /// first.
    pub fn orphans(&self) -> Vec<Orphan> {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut found = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("xlsx") {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if id == self.id {
                continue;
            }
            let lock = self.dir.join(format!("{id}.lock"));
            // Deleting fails while its app holds the lock.
            if lock.exists() && fs::remove_file(&lock).is_err() {
                continue;
            }
            let info = fs::read_to_string(path.with_extension("txt"))
                .map(|t| RecoveryInfo::parse(&t))
                .unwrap_or_else(|_| RecoveryInfo {
                    name: "Book1".to_owned(),
                    path: None,
                    saved_at: 0,
                });
            found.push(Orphan { file: path, info });
        }
        // Lock files of apps that ended without a recovery copy.
        if let Ok(entries) = fs::read_dir(&self.dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let stale = path.extension().and_then(|e| e.to_str()) == Some("lock")
                    && path.file_stem().and_then(|s| s.to_str()) != Some(self.id.as_str());
                if stale {
                    let _ = fs::remove_file(&path);
                }
            }
        }
        found.sort_by_key(|o| std::cmp::Reverse(o.info.saved_at));
        found
    }
}

impl Drop for RecoveryStore {
    /// A clean exit leaves nothing to recover, unless the copy is to stay.
    fn drop(&mut self) {
        if !self.keep.load(Ordering::Relaxed) {
            self.clear();
        }
        self.lock = None;
        let _ = fs::remove_file(self.dir.join(format!("{}.lock", self.id)));
    }
}

#[cfg(windows)]
fn lock_file(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .share_mode(0)
        .open(path)
}

#[cfg(not(windows))]
fn lock_file(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("sg-recovery-{name}-{}", std::process::id()))
    }

    #[test]
    fn an_app_that_is_ended_leaves_its_copy() {
        let dir = temp_dir("ended");
        let _ = fs::remove_dir_all(&dir);
        let info = RecoveryInfo {
            name: "Budget".to_owned(),
            path: None,
            saved_at: now(),
        };
        let found = |keep: bool| {
            let Ok(ended) = RecoveryStore::open(&dir) else {
                panic!("could not open the recovery folder");
            };
            assert!(ended.save(b"PK", &info).is_ok());
            if keep {
                ended.keep();
            }
            drop(ended);
            RecoveryStore::open(&dir).map(|s| s.orphans().len()).ok()
        };
        assert_eq!(found(false), Some(0));
        assert_eq!(found(true), Some(1));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_running_app_keeps_its_copy_and_a_dead_one_leaves_an_orphan() {
        let dir = temp_dir("orphans");
        let _ = fs::remove_dir_all(&dir);
        let (Ok(alive), Ok(other)) = (RecoveryStore::open(&dir), RecoveryStore::open(&dir)) else {
            panic!("could not open the recovery folder");
        };
        let info = RecoveryInfo {
            name: "Budget".to_owned(),
            path: Some(PathBuf::from(r"C:\Budget.xlsx")),
            saved_at: now(),
        };
        assert!(alive.save(b"PK", &info).is_ok());
        // The other app is still running: nothing to recover.
        assert!(other.orphans().is_empty());
        // A crash: the system closes its lock, its files stay.
        let mut alive = alive;
        alive.lock = None;
        std::mem::forget(alive);
        let found = other.orphans();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].info, info);
        assert_eq!(found[0].info.age(), "less than a minute ago");
        found[0].discard();
        assert!(other.orphans().is_empty());
        drop(other);
        let left = fs::read_dir(&dir).map(|d| d.count()).unwrap_or(1);
        assert_eq!(left, 0, "the crashed app's lock was cleaned up too");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_clean_exit_removes_its_copy() {
        let dir = temp_dir("clean");
        let _ = fs::remove_dir_all(&dir);
        let Ok(store) = RecoveryStore::open(&dir) else {
            panic!("could not open the recovery folder");
        };
        let info = RecoveryInfo {
            name: "Book1".to_owned(),
            path: None,
            saved_at: now(),
        };
        assert!(store.save(b"PK", &info).is_ok());
        drop(store);
        let left = fs::read_dir(&dir).map(|d| d.count()).unwrap_or(1);
        assert_eq!(left, 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn info_round_trips() {
        let info = RecoveryInfo {
            name: "a=b".to_owned(),
            path: None,
            saved_at: 5,
        };
        assert_eq!(RecoveryInfo::parse(&info.to_text()), info);
    }
}
