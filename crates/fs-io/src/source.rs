//! The file a workbook was opened from, held open while the workbook is
//! open, as Excel does: other programs can read it but not change it, so
//! saving can copy the parts kept from it (pictures, charts, …) straight
//! from the file instead of holding them in memory.
//!
//! The handle shares reading and deleting: another program can still
//! replace the file (saving over it by renaming, as we do ourselves); the
//! handle then goes on reading what was opened.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

/// A file held open against changes.
#[derive(Debug)]
pub struct Source {
    file: Mutex<File>,
}

impl Source {
    /// Opens `path` so that no one can write to it while it is held.
    /// Fails if someone has it open for writing (Excel, for one).
    pub fn lock(path: &Path) -> io::Result<Source> {
        Ok(Source {
            file: Mutex::new(lock_file(path)?),
        })
    }

    /// The held file, for one reader at a time.
    pub fn file(&self) -> Result<MutexGuard<'_, File>, String> {
        self.file
            .lock()
            .map_err(|_| "the original file is not available".to_owned())
    }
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

impl Source {
    /// The held file.
    pub(crate) fn into_file(self) -> Option<File> {
        self.file.into_inner().ok()
    }
}

/// Reads `file` from its own position: several can read one handle at
/// once (each read says where), as opening does with the cells and what
/// to keep.
pub(crate) struct ReadAt<'f> {
    file: &'f File,
    pos: u64,
}

impl<'f> ReadAt<'f> {
    pub(crate) fn new(file: &'f File) -> Self {
        ReadAt { file, pos: 0 }
    }
}

impl io::Read for ReadAt<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        #[cfg(windows)]
        let n = std::os::windows::fs::FileExt::seek_read(self.file, buf, self.pos)?;
        #[cfg(unix)]
        let n = std::os::unix::fs::FileExt::read_at(self.file, buf, self.pos)?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl io::Seek for ReadAt<'_> {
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
    use std::io::{Read, Seek, SeekFrom};

    #[test]
    fn a_held_file_cant_change_but_can_be_replaced() {
        let dir = std::env::temp_dir().join(format!("fs-source-{}", std::process::id()));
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
        let mut text = String::new();
        if let Ok(mut file) = source.file() {
            let _ = file.seek(SeekFrom::Start(0));
            let _ = file.read_to_string(&mut text);
        }
        assert_eq!(text, "opened", "the handle still reads what was opened");
        if let Ok(file) = source.file() {
            // Two readers of one handle keep their own places.
            let (mut x, mut y) = (ReadAt::new(&file), ReadAt::new(&file));
            let mut two = [0u8; 2];
            assert!(x.seek(SeekFrom::Start(2)).is_ok());
            assert!(x.read_exact(&mut two).is_ok() && &two == b"en");
            assert!(y.read_exact(&mut two).is_ok() && &two == b"op");
            assert!(x.read_exact(&mut two).is_ok() && &two == b"ed");
            assert_eq!(y.seek(SeekFrom::End(-1)).ok(), Some(5));
            assert!(y.seek(SeekFrom::Current(-9)).is_err());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
