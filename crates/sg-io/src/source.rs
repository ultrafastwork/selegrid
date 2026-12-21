//! The file a workbook was opened from, held open while the workbook is
//! open, as Excel does: other programs can read it but not change it, so
//! saving can copy the parts kept from it (pictures, charts, …) straight
//! from the file instead of holding them in memory.
//!
//! The handle shares reading and deleting: another program can still
//! replace the file (saving over it by renaming, as we do ourselves); the
//! handle then goes on reading what was opened.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use zip::ZipArchive;

/// A file held open against changes.
#[derive(Debug)]
pub struct Source {
    /// Replaced whole by a save: who reads from it goes on reading the
    /// files it had.
    held: Mutex<Arc<Held>>,
}

/// The file, and what it no longer holds as it was opened.
#[derive(Debug)]
pub(crate) struct Held {
    file: Zipped,
    /// Where it is.
    path: PathBuf,
    past: Past,
}

/// What saves have changed in the file since it was opened (a chart whose
/// rows moved) or left out (a deleted sheet's pictures). The changes since
/// opening are applied to the parts as they were at every save, so they
/// must never be applied to their own result.
#[derive(Debug, Clone, Default)]
pub(crate) struct Past {
    /// A file a save put another in place of: only this handle still reads
    /// it. At most one, however often the workbook is saved.
    replaced: Option<Arc<Zipped>>,
    /// Those parts as they were opened, by path.
    parts: HashMap<String, Original>,
}

#[derive(Debug, Clone)]
enum Original {
    /// In the replaced file.
    Replaced,
    Bytes(Arc<[u8]>),
}

/// A zip file, its list of parts read once.
#[derive(Debug)]
struct Zipped {
    file: Arc<File>,
    list: OnceLock<Archive>,
}

pub(crate) type Archive = ZipArchive<ReadAt<Arc<File>>>;

/// Where a part as it was opened is.
pub(crate) enum Found<'h> {
    Bytes(&'h [u8]),
    In(Archive),
}

impl Zipped {
    fn new(file: File) -> Self {
        Zipped {
            file: Arc::new(file),
            list: OnceLock::new(),
        }
    }

    /// A reader of its own.
    fn archive(&self) -> Result<Archive, String> {
        if let Some(list) = self.list.get() {
            return Ok(list.clone());
        }
        let list = ZipArchive::new(ReadAt::new(self.file.clone())).map_err(|e| e.to_string())?;
        Ok(self.list.get_or_init(|| list).clone())
    }
}

impl Source {
    /// Opens `path` so that no one can write to it while it is held.
    /// Fails if someone has it open for writing (Excel, for one).
    pub fn lock(path: &Path) -> io::Result<Source> {
        Ok(Source {
            held: Mutex::new(Arc::new(Held {
                file: Zipped::new(lock_file(path)?),
                path: path.to_owned(),
                past: Past::default(),
            })),
        })
    }

    /// What is held now.
    pub(crate) fn now(&self) -> Arc<Held> {
        match self.held.lock() {
            Ok(held) => held.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    /// `file`, just saved as `path`, is held instead.
    pub(crate) fn replace(&self, file: File, path: &Path, past: Past) {
        let held = Arc::new(Held {
            file: Zipped::new(file),
            path: path.to_owned(),
            past,
        });
        match self.held.lock() {
            Ok(mut now) => *now = held,
            Err(poisoned) => *poisoned.into_inner() = held,
        }
    }

    /// A part of the file as it was opened. Any thread, whatever else is
    /// reading or saving.
    pub fn part(&self, path: &str) -> Result<Vec<u8>, String> {
        self.now().read(path)
    }
}

impl Held {
    /// The file itself, as it is now.
    pub(crate) fn file(&self) -> &File {
        &self.file.file
    }

    /// Where a part as it was opened is.
    pub(crate) fn find(&self, path: &str) -> Result<Found<'_>, String> {
        Ok(match (self.past.parts.get(path), &self.past.replaced) {
            (Some(Original::Bytes(bytes)), _) => Found::Bytes(bytes),
            (Some(Original::Replaced), Some(replaced)) => Found::In(replaced.archive()?),
            _ => Found::In(self.file.archive()?),
        })
    }

    /// A part as it was opened.
    pub(crate) fn read(&self, path: &str) -> Result<Vec<u8>, String> {
        let missing =
            |why: String| format!("{path} couldn't be read from the original file ({why})");
        let mut archive = match self.find(path).map_err(missing)? {
            Found::Bytes(bytes) => return Ok(bytes.to_vec()),
            Found::In(archive) => archive,
        };
        let mut part = archive.by_name(path).map_err(|e| missing(e.to_string()))?;
        let mut bytes = Vec::with_capacity(usize::try_from(part.size()).unwrap_or(0));
        part.read_to_end(&mut bytes)
            .map_err(|e| missing(e.to_string()))?;
        Ok(bytes)
    }

    /// The past of the file about to be saved as `path`, in which the parts
    /// `changed` aren't as they were.
    pub(crate) fn past_after(&self, path: &Path, changed: Vec<String>) -> Result<Past, String> {
        let mut past = self.past.clone();
        // What is replaced can only be read by us, so it may stay open;
        // saved elsewhere, the old file is let go of, and what is needed of
        // it read now.
        let in_place = same_file(&self.path, path);
        for part in changed {
            if past.parts.contains_key(&part) {
                continue;
            }
            if past.replaced.is_none() && in_place {
                past.replaced = Some(Arc::new(Zipped {
                    file: self.file.file.clone(),
                    list: self.file.list.clone(),
                }));
            }
            let original = if past.replaced.is_some() {
                // It had every part that no save had changed until then.
                Original::Replaced
            } else {
                Original::Bytes(self.read(&part)?.into())
            };
            past.parts.insert(part, original);
        }
        Ok(past)
    }
}

/// Whether the two paths name one file (which need not be there).
fn same_file(a: &Path, b: &Path) -> bool {
    let full = |p: &Path| std::path::absolute(p).unwrap_or_else(|_| p.to_owned());
    let (a, b) = (full(a), full(b));
    a == b
        || cfg!(windows) && a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}
#[cfg(windows)]
fn lock_file(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 1;
    const FILE_SHARE_DELETE: u32 = 4;
    OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .open(path)
}

#[cfg(not(windows))]
fn lock_file(path: &Path) -> io::Result<File> {
    OpenOptions::new().read(true).open(path)
}

/// Opens `path` as [`Source`] holds a file.
pub(crate) fn hold(path: &Path) -> io::Result<File> {
    lock_file(path)
}

/// Reads `file` from its own position: several can read one handle at
/// once (each read says where), as opening does with the cells and what
/// to keep.
#[derive(Debug, Clone)]
pub(crate) struct ReadAt<F> {
    file: F,
    pos: u64,
}

impl<F: Deref<Target = File>> ReadAt<F> {
    pub(crate) fn new(file: F) -> Self {
        ReadAt { file, pos: 0 }
    }
}

impl<F: Deref<Target = File>> io::Read for ReadAt<F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        #[cfg(windows)]
        let n = std::os::windows::fs::FileExt::seek_read(&*self.file, buf, self.pos)?;
        #[cfg(unix)]
        let n = std::os::unix::fs::FileExt::read_at(&*self.file, buf, self.pos)?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl<F: Deref<Target = File>> io::Seek for ReadAt<F> {
    fn seek(&mut self, to: io::SeekFrom) -> io::Result<u64> {
        let (base, offset) = match to {
            io::SeekFrom::Start(n) => {
                self.pos = n;
                return Ok(n);
            }
            io::SeekFrom::Current(d) => (self.pos, d),
            io::SeekFrom::End(d) => (self.file.metadata()?.len(), d),
        };
        self.pos = base
            .checked_add_signed(offset)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek before the start"))?;
        Ok(self.pos)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::io::{Seek, SeekFrom};

    #[test]
    fn a_held_file_cant_change_but_can_be_replaced() {
        let dir = std::env::temp_dir().join(format!("sg-source-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let (a, b) = (dir.join("a.xlsx"), dir.join("b.tmp"));
        assert!(std::fs::write(&a, b"opened").is_ok());
        assert!(std::fs::write(&b, b"saved").is_ok());
        let source = match Source::lock(&a) {
            Ok(s) => s,
            Err(e) => panic!("{e}"),
        };
        assert!(
            OpenOptions::new().write(true).open(&a).is_err(),
            "no writing"
        );
        assert!(File::open(&a).is_ok(), "reading is fine");
        assert!(std::fs::rename(&b, &a).is_ok(), "saving over it is fine");
        let held = source.now();
        let mut text = String::new();
        let _ = ReadAt::new(held.file()).read_to_string(&mut text);
        assert_eq!(text, "opened", "the handle still reads what was opened");
        // Two readers of one handle keep their own places.
        let (mut x, mut y) = (ReadAt::new(held.file()), ReadAt::new(held.file()));
        let mut two = [0u8; 2];
        assert!(x.seek(SeekFrom::Start(2)).is_ok());
        assert!(x.read_exact(&mut two).is_ok() && &two == b"en");
        assert!(y.read_exact(&mut two).is_ok() && &two == b"op");
        assert!(x.read_exact(&mut two).is_ok() && &two == b"ed");
        assert_eq!(y.seek(SeekFrom::End(-1)).ok(), Some(5));
        assert!(y.seek(SeekFrom::Current(-9)).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn paths_name_one_file_whatever_their_case() {
        assert!(same_file(
            Path::new(r"C:\A\b.xlsx"),
            Path::new(r"c:\a\B.xlsx")
        ));
        assert!(!same_file(
            Path::new(r"C:\A\b.xlsx"),
            Path::new(r"C:\A\c.xlsx")
        ));
    }
}
