//! Writing a zip package whose big parts were compressed in pieces on
//! several threads: each piece is a raw deflate stream ended with a sync
//! flush, so the pieces of a part, one after another, make one deflate
//! stream, and their checksums combine into the part's.

use std::io::{self, Read, Write};

use crc32fast::Hasher;
use flate2::{Compress, Compression, FlushCompress, Status};

/// Deflate level for the parts written here: 6 (zlib's default) compresses
/// about as well as IronCalc's exporter; with the work on every core it
/// costs little.
pub const LEVEL: u32 = 6;

/// Some data compressed on its own, ready to be put in a part.
#[derive(Debug, Clone, Default)]
pub struct Deflated {
    pub(crate) data: Vec<u8>,
    pub(crate) crc: u32,
    pub(crate) len: u64,
}

impl Deflated {
    /// `data` deflated, ended with a sync flush (`last`: the stream's end).
    pub fn new(data: &[u8], level: u32, last: bool) -> Result<Deflated, String> {
        let mut c = Compress::new(Compression::new(level), false);
        let mut out = Vec::with_capacity(data.len() / 3 + 64);
        let flush = if last {
            FlushCompress::Finish
        } else {
            FlushCompress::Sync
        };
        loop {
            let read = usize::try_from(c.total_in()).unwrap_or(usize::MAX);
            if out.capacity() - out.len() < 64 {
                out.reserve(out.capacity().max(4096));
            }
            let status = c
                .compress_vec(data.get(read..).unwrap_or(&[]), &mut out, flush)
                .map_err(|e| e.to_string())?;
            let all_in = usize::try_from(c.total_in()).unwrap_or(usize::MAX) >= data.len();
            let done = match status {
                Status::StreamEnd => true,
                // A sync flush is complete once it stops filling the output.
                Status::Ok | Status::BufError => {
                    !last && all_in && out.capacity() - out.len() >= 64
                }
            };
            if done {
                break;
            }
        }
        let mut hasher = Hasher::new();
        hasher.update(data);
        Ok(Deflated {
            data: out,
            crc: hasher.finalize(),
            len: data.len() as u64,
        })
    }

    /// The size before compression.
    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

/// A part made of text around pieces compressed elsewhere.
#[derive(Debug, Clone, Default)]
pub struct Streamed {
    pub head: Vec<u8>,
    pub pieces: Vec<Deflated>,
    pub tail: Vec<u8>,
}

impl Streamed {
    /// The size of the part before compression.
    pub fn len(&self) -> u64 {
        self.head.len() as u64
            + self.pieces.iter().map(|p| p.len).sum::<u64>()
            + self.tail.len() as u64
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// A part copied from another zip as it is stored there.
pub struct RawPart<'r> {
    /// 0 stored, 8 deflated.
    pub method: u16,
    pub crc: u32,
    pub compressed_size: u64,
    pub size: u64,
    pub data: &'r mut dyn Read,
}

struct Entry {
    name: Vec<u8>,
    method: u16,
    crc: u32,
    compressed: u64,
    size: u64,
    offset: u64,
}

/// A zip file being written to `W`, one part at a time.
pub struct ZipOut<W: Write> {
    out: W,
    offset: u64,
    entries: Vec<Entry>,
}

const MAX32: u64 = 0xFFFF_FFFF;

fn le16(v: u16) -> [u8; 2] {
    v.to_le_bytes()
}

fn le32(v: u32) -> [u8; 4] {
    v.to_le_bytes()
}

fn clamp32(v: u64) -> u32 {
    u32::try_from(v).unwrap_or(u32::MAX)
}

impl<W: Write> ZipOut<W> {
    pub fn new(out: W) -> Self {
        Self {
            out,
            offset: 0,
            entries: Vec::new(),
        }
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.out.write_all(bytes)?;
        self.offset += bytes.len() as u64;
        Ok(())
    }

    fn local_header(
        &mut self,
        name: &str,
        method: u16,
        crc: u32,
        compressed: u64,
        size: u64,
    ) -> io::Result<()> {
        let zip64 = compressed >= MAX32 || size >= MAX32;
        let utf8 = !name.is_ascii();
        let mut h = Vec::with_capacity(30 + name.len() + 20);
        h.extend_from_slice(&le32(0x0403_4b50));
        h.extend_from_slice(&le16(if zip64 { 45 } else { 20 }));
        h.extend_from_slice(&le16(if utf8 { 1 << 11 } else { 0 }));
        h.extend_from_slice(&le16(method));
        h.extend_from_slice(&le16(0)); // time 00:00
        h.extend_from_slice(&le16(0x21)); // date 1980-01-01
        h.extend_from_slice(&le32(crc));
        if zip64 {
            h.extend_from_slice(&le32(u32::MAX));
            h.extend_from_slice(&le32(u32::MAX));
        } else {
            h.extend_from_slice(&le32(clamp32(compressed)));
            h.extend_from_slice(&le32(clamp32(size)));
        }
        let name_len =
            u16::try_from(name.len()).map_err(|_| io::Error::other("part name too long"))?;
        h.extend_from_slice(&le16(name_len));
        h.extend_from_slice(&le16(if zip64 { 20 } else { 0 }));
        h.extend_from_slice(name.as_bytes());
        if zip64 {
            h.extend_from_slice(&le16(1));
            h.extend_from_slice(&le16(16));
            h.extend_from_slice(&size.to_le_bytes());
            h.extend_from_slice(&compressed.to_le_bytes());
        }
        self.entries.push(Entry {
            name: name.as_bytes().to_vec(),
            method,
            crc,
            compressed,
            size,
            offset: self.offset,
        });
        self.write(&h)
    }

    /// A part, deflated here (or stored when `compress` is false, for
    /// pictures that are compressed already).
    pub fn add(&mut self, name: &str, bytes: &[u8], compress: bool) -> io::Result<()> {
        if !compress {
            let mut h = Hasher::new();
            h.update(bytes);
            self.local_header(
                name,
                0,
                h.finalize(),
                bytes.len() as u64,
                bytes.len() as u64,
            )?;
            return self.write(bytes);
        }
        let d = Deflated::new(bytes, LEVEL, true).map_err(io::Error::other)?;
        self.local_header(name, 8, d.crc, d.data.len() as u64, d.len)?;
        self.write(&d.data)
    }

    /// A part made of `part`'s head, its pieces and its tail.
    pub fn add_streamed(&mut self, name: &str, part: &Streamed) -> io::Result<()> {
        let head = Deflated::new(&part.head, LEVEL, false).map_err(io::Error::other)?;
        let tail = Deflated::new(&part.tail, LEVEL, true).map_err(io::Error::other)?;
        let all = || {
            std::iter::once(&head)
                .chain(&part.pieces)
                .chain(std::iter::once(&tail))
        };
        let mut crc = Hasher::new();
        for d in all() {
            crc.combine(&Hasher::new_with_initial_len(d.crc, d.len));
        }
        let compressed = all().map(|d| d.data.len() as u64).sum();
        let size = all().map(|d| d.len).sum();
        self.local_header(name, 8, crc.finalize(), compressed, size)?;
        for d in all() {
            self.write(&d.data)?;
        }
        Ok(())
    }

    /// A part copied from another zip without recompressing it.
    pub fn add_raw(&mut self, name: &str, part: RawPart<'_>) -> io::Result<()> {
        self.local_header(name, part.method, part.crc, part.compressed_size, part.size)?;
        let copied = io::copy(&mut part.data.take(part.compressed_size), &mut self.out)?;
        self.offset += copied;
        if copied != part.compressed_size {
            return Err(io::Error::other(format!("{name} ended early")));
        }
        Ok(())
    }

    /// Writes the directory and returns the writer.
    pub fn finish(mut self) -> io::Result<W> {
        let start = self.offset;
        let mut dir = Vec::new();
        for e in &self.entries {
            let size64 = e.size >= MAX32;
            let compressed64 = e.compressed >= MAX32;
            let offset64 = e.offset >= MAX32;
            let mut extra = Vec::new();
            if size64 || compressed64 || offset64 {
                let mut fields = Vec::new();
                if size64 {
                    fields.extend_from_slice(&e.size.to_le_bytes());
                }
                if compressed64 {
                    fields.extend_from_slice(&e.compressed.to_le_bytes());
                }
                if offset64 {
                    fields.extend_from_slice(&e.offset.to_le_bytes());
                }
                extra.extend_from_slice(&le16(1));
                extra.extend_from_slice(&le16(u16::try_from(fields.len()).unwrap_or(24)));
                extra.extend_from_slice(&fields);
            }
            let version = if extra.is_empty() { 20 } else { 45 };
            dir.extend_from_slice(&le32(0x0201_4b50));
            dir.extend_from_slice(&le16(version));
            dir.extend_from_slice(&le16(version));
            dir.extend_from_slice(&le16(if e.name.is_ascii() { 0 } else { 1 << 11 }));
            dir.extend_from_slice(&le16(e.method));
            dir.extend_from_slice(&le16(0));
            dir.extend_from_slice(&le16(0x21));
            dir.extend_from_slice(&le32(e.crc));
            dir.extend_from_slice(&le32(if compressed64 {
                u32::MAX
            } else {
                clamp32(e.compressed)
            }));
            dir.extend_from_slice(&le32(if size64 { u32::MAX } else { clamp32(e.size) }));
            dir.extend_from_slice(&le16(u16::try_from(e.name.len()).unwrap_or(u16::MAX)));
            dir.extend_from_slice(&le16(u16::try_from(extra.len()).unwrap_or(0)));
            dir.extend_from_slice(&le16(0)); // comment
            dir.extend_from_slice(&le16(0)); // disk
            dir.extend_from_slice(&le16(0)); // internal attributes
            dir.extend_from_slice(&le32(0)); // external attributes
            dir.extend_from_slice(&le32(if offset64 {
                u32::MAX
            } else {
                clamp32(e.offset)
            }));
            dir.extend_from_slice(&e.name);
            dir.extend_from_slice(&extra);
        }
        self.write(&dir)?;
        let size = dir.len() as u64;
        let count = self.entries.len() as u64;
        let zip64 = count >= 0xFFFF || start >= MAX32 || size >= MAX32;
        let mut end = Vec::new();
        if zip64 {
            let record = self.offset;
            end.extend_from_slice(&le32(0x0606_4b50));
            end.extend_from_slice(&44u64.to_le_bytes());
            end.extend_from_slice(&le16(45));
            end.extend_from_slice(&le16(45));
            end.extend_from_slice(&le32(0));
            end.extend_from_slice(&le32(0));
            end.extend_from_slice(&count.to_le_bytes());
            end.extend_from_slice(&count.to_le_bytes());
            end.extend_from_slice(&size.to_le_bytes());
            end.extend_from_slice(&start.to_le_bytes());
            end.extend_from_slice(&le32(0x0706_4b50));
            end.extend_from_slice(&le32(0));
            end.extend_from_slice(&record.to_le_bytes());
            end.extend_from_slice(&le32(1));
        }
        let count16 = u16::try_from(count)
            .ok()
            .filter(|_| !zip64)
            .unwrap_or(u16::MAX);
        end.extend_from_slice(&le32(0x0605_4b50));
        end.extend_from_slice(&le16(0));
        end.extend_from_slice(&le16(0));
        end.extend_from_slice(&le16(count16));
        end.extend_from_slice(&le16(count16));
        end.extend_from_slice(&le32(if zip64 { u32::MAX } else { clamp32(size) }));
        end.extend_from_slice(&le32(if zip64 { u32::MAX } else { clamp32(start) }));
        end.extend_from_slice(&le16(0));
        self.write(&end)?;
        self.out.flush()?;
        Ok(self.out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn pieces_make_one_part() {
        let text: Vec<u8> = (0..200_000u32)
            .flat_map(|i| format!("<c r=\"A{i}\"><v>{i}</v></c>").into_bytes())
            .collect();
        let (a, b) = text.split_at(text.len() / 3);
        let part = Streamed {
            head: b"<sheetData>".to_vec(),
            pieces: vec![
                Deflated::new(a, LEVEL, false).unwrap_or_default(),
                Deflated::new(b, LEVEL, false).unwrap_or_default(),
                Deflated::new(b"", LEVEL, false).unwrap_or_default(),
            ],
            tail: b"</sheetData>".to_vec(),
        };
        let mut zip = ZipOut::new(Cursor::new(Vec::new()));
        let ok = zip.add_streamed("xl/worksheets/sheet1.xml", &part).is_ok()
            && zip.add("docProps/app.xml", b"<x/>", true).is_ok()
            && zip.add("xl/media/image1.png", b"png", false).is_ok();
        assert!(ok);
        let bytes = zip.finish().map(Cursor::into_inner).unwrap_or_default();
        let mut archive = match ::zip::ZipArchive::new(Cursor::new(bytes)) {
            Ok(a) => a,
            Err(e) => panic!("{e}"),
        };
        let mut read = |name: &str| {
            let mut out = Vec::new();
            match archive.by_name(name) {
                Ok(mut f) => f.read_to_end(&mut out).map(|_| out).unwrap_or_default(),
                Err(e) => panic!("{e}"),
            }
        };
        let mut want = b"<sheetData>".to_vec();
        want.extend_from_slice(&text);
        want.extend_from_slice(b"</sheetData>");
        assert_eq!(read("xl/worksheets/sheet1.xml"), want);
        assert_eq!(read("docProps/app.xml"), b"<x/>");
        assert_eq!(read("xl/media/image1.png"), b"png");
    }
}
