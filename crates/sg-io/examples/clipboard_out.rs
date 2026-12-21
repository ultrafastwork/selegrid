//! Writes what our copy puts on the clipboard for a sample block, for
//! `scripts/excel-clipboard.ps1 paste <folder>` to paste into Excel:
//! `text.txt`, `html.html`, `xmlss.xml`, and what Excel should then show
//! (`expected.tsv` with everything, `expected-html.tsv` and
//! `expected-text.tsv` for those formats alone).
//!
//! `cargo run -p sg-io --example clipboard_out -- <folder>`

use std::path::PathBuf;

use sg_calc::style::{Color, Edge, FormatChange, LineStyle};
use sg_calc::{CellArea, Engine, IronCalcEngine};

fn main() {
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let folder = PathBuf::from(
        std::env::args()
            .nth(1)
            .ok_or("usage: clipboard_out <folder>")?,
    );
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let mut e = IronCalcEngine::new_empty().map_err(|e| e.to_string())?;
    let set = |e: &mut IronCalcEngine, r: u32, c: u32, input: &str| -> Result<(), String> {
        e.set_input(0, r, c, input).map_err(|e| e.to_string())
    };
    set(&mut e, 1, 1, "Name")?;
    set(&mut e, 1, 2, "Amount")?;
    set(&mut e, 2, 1, "Apples")?;
    set(&mut e, 2, 2, "1234.5")?;
    set(&mut e, 2, 3, "=DATE(2026,1,31)")?;
    set(&mut e, 2, 4, "=B2*2")?;
    set(&mut e, 3, 1, "Line one\nline two")?;
    set(&mut e, 3, 2, "-7")?;
    set(&mut e, 3, 3, "25%")?;
    set(&mut e, 3, 4, "=SUM($B$2:B3)")?;
    set(&mut e, 4, 1, "tab\there")?;
    set(&mut e, 4, 2, "TRUE")?;
    set(&mut e, 4, 3, "'007")?;
    set(&mut e, 4, 4, "=1/0")?;
    set(&mut e, 5, 1, "Merged title")?;
    set(&mut e, 5, 4, "Big")?;
    let format = |e: &mut IronCalcEngine, r: u32, c: u32, changes: &[FormatChange]| {
        let mut s = e.style_index(0, r, c);
        for ch in changes {
            s = e.style_with(s, ch).map_err(|e| e.to_string())?;
        }
        e.set_style_index(0, r, c, s).map_err(|e| e.to_string())
    };
    let header = [
        FormatChange::Bold(true),
        FormatChange::Fill(Some(Color::rgb(0xFFFF00))),
        FormatChange::Edges {
            left: None,
            top: None,
            right: None,
            bottom: Some(Edge {
                style: LineStyle::Medium,
                color: None,
            }),
        },
    ];
    format(&mut e, 1, 1, &header)?;
    format(&mut e, 1, 2, &header)?;
    let money = [FormatChange::NumberFormat("#,##0.00".into())];
    format(&mut e, 2, 2, &money)?;
    format(&mut e, 3, 2, &money)?;
    format(
        &mut e,
        3,
        2,
        &[FormatChange::FontColor(Color::rgb(0xFF0000))],
    )?;
    format(
        &mut e,
        2,
        3,
        &[FormatChange::NumberFormat("m/d/yyyy".into())],
    )?;
    format(&mut e, 3, 1, &[FormatChange::Wrap(true)])?;
    format(
        &mut e,
        5,
        4,
        &[
            FormatChange::FontName("Arial".into()),
            FormatChange::FontSize(14.0),
            FormatChange::Italic(true),
        ],
    )?;
    e.merge(
        0,
        CellArea {
            top: 5,
            left: 1,
            bottom: 5,
            right: 3,
        },
    )
    .map_err(|e| e.to_string())?;
    e.evaluate();
    let area = CellArea {
        top: 1,
        left: 1,
        bottom: 5,
        right: 4,
    };
    let block = e.copy_block(0, area, false).map_err(|e| e.to_string())?;
    let data = e.block_data(&block).map_err(|e| e.to_string())?;
    let formats = sg_io::clipboard::write_all(&data);
    let write = |name: &str, text: &str| {
        std::fs::write(folder.join(name), text).map_err(|e| format!("{name}: {e}"))
    };
    write("text.txt", &formats.text)?;
    write("html.html", formats.html.as_deref().unwrap_or(""))?;
    write("xmlss.xml", formats.xml.as_deref().unwrap_or(""))?;
    // row, col, formula, text, bold, format ('*': not checked).
    let header_line = "row\tcol\tformula\ttext\tbold\tformat\n";
    let all = [
        "1\t1\t\tName\tTrue\tGeneral",
        "1\t2\t\tAmount\tTrue\t*",
        "2\t2\t\t1,234.50\tFalse\t#,##0.00",
        "2\t3\t=DATE(2026,1,31)\t1/31/2026\tFalse\tm/d/yyyy",
        "2\t4\t=B2*2\t2469\tFalse\tGeneral",
        "3\t2\t\t-7.00\tFalse\t#,##0.00",
        "3\t3\t\t25%\tFalse\t0%",
        "3\t4\t=SUM($B$2:B3)\t1227.5\tFalse\t*",
        "4\t2\t\tTRUE\tFalse\t*",
        "4\t3\t\t007\tFalse\t*",
        "4\t4\t=1/0\t#DIV/0!\tFalse\t*",
        "5\t1\t\tMerged title\tFalse\t*",
        "5\t4\t\tBig\tFalse\t*",
    ];
    let mut expected = header_line.to_owned();
    let mut html = header_line.to_owned();
    let mut text = header_line.to_owned();
    for line in all {
        expected.push_str(line);
        expected.push('\n');
        let cols: Vec<&str> = line.split('\t').collect();
        if let [row, col, _formula, shown, bold, fmt] = cols.as_slice() {
            html.push_str(&format!("{row}\t{col}\t\t{shown}\t{bold}\t{fmt}\n"));
            // Text is typed in: '007 comes back as the number 7.
            let shown = match (*row, *col) {
                ("4", "3") => "7",
                ("3", "2") => "-7",
                _ => shown,
            };
            text.push_str(&format!("{row}\t{col}\t\t{shown}\t*\t*\n"));
        }
    }
    write("expected.tsv", &expected)?;
    write("expected-html.tsv", &html)?;
    write("expected-text.tsv", &text)?;
    println!("wrote {}", folder.display());
    Ok(())
}
