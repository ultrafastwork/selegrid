//! The Windows clipboard, for worker threads: our copies go on it as text,
//! HTML and XML Spreadsheet (what Excel reads), and a paste reads what
//! another program put there, XML Spreadsheet first (Excel's, with
//! formulas), then an HTML table, then text. NSH's clipboard offers only
//! text and HTML out, and text in.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use fs_calc::{BlockData, ForeignBlock};
use fs_io::clipboard::{
    Formats, HTML_FORMAT, XML_FORMAT, read_html, read_text, read_xml, write_all,
};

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

/// What another program copied, as cells. `None` when it holds nothing a
/// sheet can take.
pub fn read() -> Result<Option<ForeignBlock>, String> {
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
        return Ok(Some(block));
    }
    if let Some(format) = clipboard_win::register_format(HTML_FORMAT)
        && raw::is_format_avail(format.get())
        && let Some(html) = bytes(format.get())
        && let Some(block) = read_html(&html)
    {
        return Ok(Some(block));
    }
    if raw::is_format_avail(formats::CF_UNICODETEXT) {
        let mut out = Vec::new();
        raw::get_string(&mut out).map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&out);
        let block = read_text(text.trim_end_matches('\0'));
        return Ok((!block.is_empty()).then_some(block));
    }
    Ok(None)
}
