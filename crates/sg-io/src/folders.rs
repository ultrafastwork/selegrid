//! The app's own folders: `%APPDATA%\Selegrid` (recent files, NSH's storage
//! with the window's place) and `%LOCALAPPDATA%\Selegrid` (AutoRecover).
//!
//! Until 2026-12-21 the app was called FastSpreadsheet and its folders were
//! named so. The first start after the rename moves them ([`take_over`]):
//! nothing in them may be lost, AutoRecover copies of unsaved work least of
//! all. Where the move fails the old folder stays in use.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::APP_NAME;

/// The app's name before 2026-12-21, kept only to find its folders.
const OLD_APP_NAME: &str = "FastSpreadsheet";

/// Where the app keeps its own files (`%APPDATA%\Selegrid`).
pub fn app_data_dir() -> Option<PathBuf> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| app_folder("APPDATA")).clone()
}

/// Where AutoRecover files go (`%LOCALAPPDATA%\Selegrid\Recovery`).
pub fn recovery_dir() -> Option<PathBuf> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| app_folder("LOCALAPPDATA"))
        .as_ref()
        .map(|dir| dir.join("Recovery"))
}

/// Moves the folders of the app's old name now, once, before anything reads
/// them (each folder is otherwise moved the first time it is asked for).
pub fn move_old_folders() {
    let _ = app_data_dir();
    let _ = recovery_dir();
}

/// The app's folder in the one the environment variable `var` names.
fn app_folder(var: &str) -> Option<PathBuf> {
    let base = PathBuf::from(std::env::var_os(var)?);
    Some(take_over(&base.join(OLD_APP_NAME), &base.join(APP_NAME)))
}

/// Makes `new` hold what `old` holds, and returns the folder to use:
/// - `old` only: it is renamed to `new`. If that fails (a file in it is
///   open, as an older version that is still running holds its AutoRecover
///   lock), `old` is returned and stays in use;
/// - both: what `new` lacks is moved into it, folder by folder; a file both
///   have stays in `old`, as does one that can't be moved, and `old` goes
///   once it is empty;
/// - `new` only, or neither: nothing to do.
fn take_over(old: &Path, new: &Path) -> PathBuf {
    if !old.is_dir() {
        return new.to_path_buf();
    }
    if !new.exists() {
        return match fs::rename(old, new) {
            Ok(()) => {
                log::info!("moved {} to {}", old.display(), new.display());
                new.to_path_buf()
            }
            Err(err) => {
                log::warn!(
                    "could not move {} to {}: {err}; using it where it is",
                    old.display(),
                    new.display()
                );
                old.to_path_buf()
            }
        };
    }
    let left = merge(old, new);
    if left == 0 {
        log::info!("moved what {} held into {}", old.display(), new.display());
    } else {
        log::warn!(
            "{} keeps {left} file(s) that {} has too, or that could not be moved",
            old.display(),
            new.display()
        );
    }
    new.to_path_buf()
}

/// Moves into folder `new` what folder `old` holds and `new` lacks, and
/// removes `old` if nothing is left in it. Returns how many files stayed.
fn merge(old: &Path, new: &Path) -> usize {
    let entries = match fs::read_dir(old) {
        Ok(entries) => entries,
        Err(err) => {
            log::warn!("could not read {}: {err}", old.display());
            return 1;
        }
    };
    let mut left = 0;
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) => {
                log::warn!("could not read {}: {err}", old.display());
                left += 1;
                continue;
            }
        };
        let from = entry.path();
        let to = new.join(entry.file_name());
        if from.is_dir() && to.is_dir() {
            left += merge(&from, &to);
        } else if to.exists() {
            log::warn!("kept {}: {} is there too", from.display(), to.display());
            left += 1;
        } else if let Err(err) = fs::rename(&from, &to) {
            log::warn!("could not move {}: {err}", from.display());
            left += 1;
        }
    }
    if left == 0
        && let Err(err) = fs::remove_dir(old)
    {
        log::warn!("could not remove {}: {err}", old.display());
    }
    left
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh folder for one test, holding `Old` and `New` paths.
    fn place(name: &str) -> (PathBuf, PathBuf, PathBuf) {
        let base = std::env::temp_dir().join(format!("sg-folders-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        assert!(fs::create_dir_all(&base).is_ok());
        let (old, new) = (base.join("Old"), base.join("New"));
        (base, old, new)
    }

    fn write(path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            assert!(fs::create_dir_all(parent).is_ok());
        }
        assert!(fs::write(path, text).is_ok());
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).unwrap_or_else(|err| panic!("{}: {err}", path.display()))
    }

    #[test]
    fn only_the_old_folder_is_moved() {
        let (base, old, new) = place("old");
        write(&old.join("recent.txt"), "a");
        write(&old.join("Recovery").join("1.xlsx"), "unsaved work");
        assert_eq!(take_over(&old, &new), new);
        assert!(!old.exists());
        assert_eq!(read(&new.join("recent.txt")), "a");
        assert_eq!(read(&new.join("Recovery").join("1.xlsx")), "unsaved work");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn only_the_new_folder_is_left_as_it_is() {
        let (base, old, new) = place("new");
        write(&new.join("recent.txt"), "b");
        assert_eq!(take_over(&old, &new), new);
        assert!(!old.exists());
        assert_eq!(read(&new.join("recent.txt")), "b");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn both_folders_are_merged_and_nothing_is_overwritten() {
        let (base, old, new) = place("both");
        write(&old.join("recent.txt"), "old list");
        write(&old.join("storage.json"), "old place");
        write(&old.join("Recovery").join("1.xlsx"), "old work");
        write(&new.join("recent.txt"), "new list");
        write(&new.join("Recovery").join("2.xlsx"), "new work");
        assert_eq!(take_over(&old, &new), new);
        // What the new folder lacked came over.
        assert_eq!(read(&new.join("storage.json")), "old place");
        assert_eq!(read(&new.join("Recovery").join("1.xlsx")), "old work");
        // What it had stays, and the old copy is kept, not deleted.
        assert_eq!(read(&new.join("recent.txt")), "new list");
        assert_eq!(read(&new.join("Recovery").join("2.xlsx")), "new work");
        assert_eq!(read(&old.join("recent.txt")), "old list");
        assert!(!old.join("Recovery").exists(), "an emptied folder goes");
        // Once nothing is left in it, the old folder goes too.
        assert!(fs::remove_file(old.join("recent.txt")).is_ok());
        assert_eq!(take_over(&old, &new), new);
        assert!(!old.exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn neither_folder_makes_nothing() {
        let (base, old, new) = place("neither");
        assert_eq!(take_over(&old, &new), new);
        assert!(!old.exists());
        assert!(!new.exists(), "the app makes it when it writes there");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn a_failed_move_keeps_using_the_old_folder() {
        use std::os::windows::fs::OpenOptionsExt;
        let (base, old, new) = place("held");
        let lock = old.join("Recovery").join("7.lock");
        write(&lock, "");
        write(&old.join("Recovery").join("7.xlsx"), "unsaved work");
        // As a running app holds its AutoRecover lock.
        let held = fs::OpenOptions::new().read(true).share_mode(0).open(&lock);
        assert!(held.is_ok());
        assert_eq!(take_over(&old, &new), old);
        assert_eq!(read(&old.join("Recovery").join("7.xlsx")), "unsaved work");
        assert!(!new.exists());
        drop(held);
        let _ = fs::remove_dir_all(&base);
    }
}
