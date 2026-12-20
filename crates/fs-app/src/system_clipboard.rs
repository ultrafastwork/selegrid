//! The Windows clipboard, for worker threads: our copies go on it as text,
//! HTML and XML Spreadsheet (what Excel reads), and a paste reads what
//! another program put there, XML Spreadsheet first (Excel's, with
//! formulas), then an HTML table, then text. NSH's clipboard offers only
//! text and HTML out, and text in. Pictures go on it as a PNG and a bitmap,
//! and come off it as those or as files copied in Explorer.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use fs_calc::{BlockData, ForeignBlock};
use fs_io::clipboard::{
    Formats, HTML_FORMAT, XML_FORMAT, read_html, read_text, read_xml, write_all,
};

use crate::pictures::{Inserts, PictureWrite, is_image_file, load};
use crate::shelf::draw_svg;

/// The clipboard format programs trade PNGs in.
const PNG_FORMAT: &str = "PNG";

/// Writes take turns; one that a newer copy overtook skips its write.
static WRITING: Mutex<()> = Mutex::new(());
static LATEST: AtomicU64 = AtomicU64::new(0);

/// The clipboard's sequence number now (it changes with every write, ours
/// or another program's).
pub fn sequence() -> Option<u32> {
    clipboard_win::seq_num().map(|n| n.get())
}

/// Copy `id` is the newest: older writes still waiting are skipped.
pub fn newest(id: u64) {
    LATEST.fetch_max(id, Ordering::SeqCst);
}

/// Puts copy `id`'s cells on the clipboard. The sequence number after, or
/// why not.
pub fn write(id: u64, data: &BlockData) -> Result<u32, String> {
    write_formats(id, &write_all(data))
}

/// Puts `formats` on the clipboard as copy `id`.
pub fn write_formats(id: u64, formats: &Formats) -> Result<u32, String> {
    let _turn = WRITING.lock().unwrap_or_else(|p| p.into_inner());
    if LATEST.load(Ordering::SeqCst) > id {
        return Err("a newer copy came".to_owned());
    }
    {
        use clipboard_win::{options::NoClear, raw};
        let _open = clipboard_win::Clipboard::new_attempts(20).map_err(|e| e.to_string())?;
        raw::empty().map_err(|e| e.to_string())?;
        raw::set_string_with(&formats.text, NoClear).map_err(|e| e.to_string())?;
        let rich = [(HTML_FORMAT, &formats.html), (XML_FORMAT, &formats.xml)];
        for (name, content) in rich {
            if let (Some(content), Some(format)) = (content, clipboard_win::register_format(name)) {
                raw::set_without_clear(format.get(), content.as_bytes())
                    .map_err(|e| format!("{name}: {e}"))?;
            }
        }
    }
    sequence().ok_or_else(|| "the clipboard can't be read".to_owned())
}

/// Puts copy `id`'s pictures on the clipboard, drawn as one image.
pub fn write_pictures(id: u64, pictures: &PictureWrite) -> Result<u32, String> {
    let read = |media: &_| pictures.kept.image(media, pictures.source.as_deref());
    let drawing = fs_io::picture_copy::drawing(&pictures.drawn, &read, &draw_svg)?;
    let (png, dib) = (drawing.png()?, drawing.dib());
    let _turn = WRITING.lock().unwrap_or_else(|p| p.into_inner());
    if LATEST.load(Ordering::SeqCst) > id {
        return Err("a newer copy came".to_owned());
    }
    {
        use clipboard_win::{formats, raw};
        let _open = clipboard_win::Clipboard::new_attempts(20).map_err(|e| e.to_string())?;
        raw::empty().map_err(|e| e.to_string())?;
        if let Some(format) = clipboard_win::register_format(PNG_FORMAT) {
            raw::set_without_clear(format.get(), &png).map_err(|e| e.to_string())?;
        }
        raw::set_without_clear(formats::CF_DIB, &dib).map_err(|e| e.to_string())?;
    }
    sequence().ok_or_else(|| "the clipboard can't be read".to_owned())
}

/// What another program copied.
pub enum Found {
    Cells(ForeignBlock),
    /// Files copied in Explorer, the ones that are images.
    Files(Vec<PathBuf>),
    /// An image: a PNG.
    Png(Vec<u8>),
    /// An image: a device-independent bitmap.
    Dib(Vec<u8>),
}

impl Found {
    /// Its images ready to insert, if it is images: reads and decodes
    /// them, so on a worker.
    pub fn images(self, generation: u64) -> Result<Inserts, ForeignBlock> {
        let one = |made: Result<_, String>| match made {
            Ok(i) => (vec![i], Vec::new()),
            Err(why) => (
                Vec::new(),
                vec![format!(
                    "The picture on the clipboard can't be pasted: {why}."
                )],
            ),
        };
        let (ready, failed) = match self {
            Found::Cells(block) => return Err(block),
            Found::Files(paths) => load(&paths),
            Found::Png(bytes) => one(fs_io::picture::insert(bytes, &draw_svg)),
            Found::Dib(bytes) => one(fs_io::picture_copy::insert_dib(&bytes)),
        };
        Ok(Inserts {
            generation,
            at: None,
            ready,
            failed,
        })
    }
}

/// What another program copied: cells, else images, else text. `None` when
/// it holds nothing a sheet can take.
pub fn read() -> Result<Option<Found>, String> {
    use clipboard_win::{formats, raw};
    let _open = clipboard_win::Clipboard::new_attempts(20).map_err(|e| e.to_string())?;
    let bytes = |format: u32| -> Option<String> {
        let mut out = Vec::new();
        raw::get_vec(format, &mut out).ok()?;
        let text = String::from_utf8_lossy(&out);
        Some(text.trim_end_matches('\0').to_owned())
    };
    if let Some(format) = clipboard_win::register_format(XML_FORMAT)
        && raw::is_format_avail(format.get())
        && let Some(xml) = bytes(format.get())
        && let Some(block) = read_xml(&xml)
    {
        return Ok(Some(Found::Cells(block)));
    }
    if let Some(format) = clipboard_win::register_format(HTML_FORMAT)
        && raw::is_format_avail(format.get())
        && let Some(html) = bytes(format.get())
        && let Some(block) = read_html(&html)
        // A picture copied in a browser comes with HTML that only names it.
        && !block.is_empty()
    {
        return Ok(Some(Found::Cells(block)));
    }
    let mut names: Vec<String> = Vec::new();
    if raw::is_format_avail(formats::CF_HDROP) && raw::get_file_list(&mut names).is_ok() {
        let files = names.into_iter().map(PathBuf::from);
        let files: Vec<PathBuf> = files.filter(|f| is_image_file(f)).collect();
        if !files.is_empty() {
            return Ok(Some(Found::Files(files)));
        }
    }
    let whole = |format: u32| -> Option<Vec<u8>> {
        let mut out = Vec::new();
        let there = raw::is_format_avail(format) && raw::get_vec(format, &mut out).is_ok();
        (there && !out.is_empty()).then_some(out)
    };
    if let Some(format) = clipboard_win::register_format(PNG_FORMAT)
        && let Some(png) = whole(format.get())
    {
        return Ok(Some(Found::Png(png)));
    }
    if let Some(dib) = whole(formats::CF_DIB) {
        return Ok(Some(Found::Dib(dib)));
    }
    if raw::is_format_avail(formats::CF_UNICODETEXT) {
        let mut out = Vec::new();
        raw::get_string(&mut out).map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&out);
        let block = read_text(text.trim_end_matches('\0'));
        return Ok((!block.is_empty()).then_some(Found::Cells(block)));
    }
    Ok(None)
}
