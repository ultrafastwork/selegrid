//! The recently opened files, newest first, kept in a text file (one path
//! per line) in the app's data folder.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// How many files the list keeps.
pub const MAX_RECENT: usize = 10;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecentFiles {
    pub paths: Vec<PathBuf>,
}

impl RecentFiles {
    /// The list stored in `file`; empty when there is none or it can't be
    /// read (logged).
    pub fn load(file: &Path) -> RecentFiles {
        match fs::read_to_string(file) {
            Ok(text) => RecentFiles {
                paths: text
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(PathBuf::from)
                    .take(MAX_RECENT)
                    .collect(),
            },
            Err(err) => {
                if err.kind() != io::ErrorKind::NotFound {
                    log::warn!(
                        "could not read the recent files from {}: {err}",
                        file.display()
                    );
                }
                RecentFiles::default()
            }
        }
    }

    /// Writes the list to `file`, making its folder if needed.
    pub fn save(&self, file: &Path) -> io::Result<()> {
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut text = String::new();
        for path in &self.paths {
            // Paths that aren't valid Unicode can't round-trip a text file.
            if let Some(p) = path.to_str() {
                text.push_str(p);
                text.push('\n');
            }
        }
        crate::replace_file(file, text.as_bytes())
    }

    /// Puts `path` first (once; Windows paths compare without case).
    pub fn add(&mut self, path: &Path) {
        self.remove(path);
        self.paths.insert(0, path.to_owned());
        self.paths.truncate(MAX_RECENT);
    }

    /// Takes `path` off the list (it couldn't be opened).
    pub fn remove(&mut self, path: &Path) {
        let key = key(path);
        self.paths.retain(|p| self::key(p) != key);
    }
}

fn key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_newest_first_without_doubles() {
        let mut recent = RecentFiles::default();
        for i in 0..12 {
            recent.add(Path::new(&format!(r"C:\f{i}.xlsx")));
        }
        assert_eq!(recent.paths.len(), MAX_RECENT);
        assert_eq!(recent.paths[0], PathBuf::from(r"C:\f11.xlsx"));
        recent.add(Path::new(r"c:\F5.XLSX"));
        assert_eq!(recent.paths[0], PathBuf::from(r"c:\F5.XLSX"));
        assert_eq!(recent.paths.len(), MAX_RECENT);
        recent.remove(Path::new(r"C:\f11.xlsx"));
        assert!(!recent.paths.contains(&PathBuf::from(r"C:\f11.xlsx")));
    }

    #[test]
    fn saves_and_loads() {
        let dir = std::env::temp_dir().join(format!("fs-recent-{}", std::process::id()));
        let file = dir.join("recent.txt");
        assert_eq!(RecentFiles::load(&file), RecentFiles::default());
        let mut recent = RecentFiles::default();
        recent.add(Path::new(r"C:\a b\x.xlsx"));
        recent.add(Path::new(r"D:\y.csv"));
        assert!(recent.save(&file).is_ok());
        assert_eq!(RecentFiles::load(&file), recent);
        let _ = fs::remove_dir_all(&dir);
    }
}
