//! The app's Windows clipboard code against the real clipboard, for
//! `scripts/excel-clipboard.ps1`:
//!
//! - `clipboard_live put <folder>` puts `<folder>`'s `text.txt`, `html.html`
//!   and `xmlss.xml` (from the `fs-io` example `clipboard_out`) on the
//!   clipboard the way a copy in the app does; `excel-clipboard.ps1 paste
//!   <folder> -AsIs` then pastes it into Excel and checks it.
//! - `clipboard_live get <folder>` reads the clipboard the way a paste in
//!   the app does and checks it against `<folder>/xmlss.xml` (what Excel put
//!   there, saved by `excel-clipboard.ps1 dump <folder> -Run ...`).
//!
//! `cargo run -p fs-app --example clipboard_live -- put <folder>`

use std::path::{Path, PathBuf};

use fs_app::system_clipboard::{self, Found};
use fs_io::clipboard::{Formats, read_xml};

fn main() {
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

fn file(folder: &Path, name: &str) -> Result<String, String> {
    std::fs::read_to_string(folder.join(name)).map_err(|e| format!("{name}: {e}"))
}

fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let usage = "usage: clipboard_live put|get <folder>";
    let mode = args.next().ok_or(usage)?;
    let folder = PathBuf::from(args.next().ok_or(usage)?);
    match mode.as_str() {
        "put" => {
            let html = file(&folder, "html.html")?;
            let xml = file(&folder, "xmlss.xml")?;
            let formats = Formats {
                text: file(&folder, "text.txt")?,
                html: (!html.is_empty()).then_some(html),
                xml: (!xml.is_empty()).then_some(xml),
            };
            system_clipboard::newest(1);
            let seq = system_clipboard::write_formats(1, &formats)?;
            println!("on the clipboard (sequence {seq})");
            Ok(())
        }
        "get" => {
            let Some(Found::Cells(read)) = system_clipboard::read()? else {
                return Err("the clipboard holds no cells to paste".to_owned());
            };
            let expected =
                read_xml(&file(&folder, "xmlss.xml")?).ok_or("xmlss.xml holds no table")?;
            if read != expected {
                return Err(format!(
                    "the clipboard reads differently from xmlss.xml:\n{read:#?}\n{expected:#?}"
                ));
            }
            println!("read {} cells as Excel put them", read.cells.len());
            Ok(())
        }
        _ => Err(usage.to_owned()),
    }
}
