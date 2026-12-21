//! Windows' printers (through `winprint`): which there are, and sending
//! one a PDF, which Windows' own PDF engine draws for it. Everything here
//! waits for the printer's driver: call it on a worker.

use std::error::Error;
use std::ffi::OsString;
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use winprint::printer::{
    DxgiRenderContext, FilePrinter, PrintOutcome, PrinterDevice, WinPdfPrinter,
};
use winprint::ticket::{
    Copies, FeatureOptionPackWithPredefined, PredefinedPageOrientation, PrintCapabilities,
    PrintTicket, PrintTicketBuilder,
};

use crate::document::APP_NAME;

/// How far a paper's sides may be off to be the same paper, in thousandths
/// of a millimeter.
const SAME_PAPER: f64 = 1_500.0;

/// A printer as Windows lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Printer {
    /// As people see it.
    pub name: String,
    /// What Windows finds it by.
    pub id: OsString,
}

/// The printers, and which of them is Windows' default.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Printers {
    pub all: Vec<Printer>,
    pub default: Option<usize>,
}

/// An error with what caused it.
fn told(err: &dyn Error) -> String {
    let mut text = err.to_string();
    let mut cause = err.source();
    while let Some(c) = cause {
        let more = c.to_string();
        if !text.contains(&more) {
            text.push_str(": ");
            text.push_str(&more);
        }
        cause = c.source();
    }
    text
}

/// What there is to print on.
pub fn printers() -> Result<Printers, String> {
    let mut all: Vec<Printer> = PrinterDevice::all()
        .map_err(|e| told(&e))?
        .iter()
        .map(|p| Printer {
            name: p.name().to_owned(),
            id: p.os_name().to_owned(),
        })
        .collect();
    all.sort_by_key(|p| p.name.to_lowercase());
    // Without a default one any will do.
    let usual = PrinterDevice::user_default().ok().flatten();
    let default = usual.and_then(|d| all.iter().position(|p| p.id == d.os_name()));
    Ok(Printers { all, default })
}

/// A PDF for a printer: pages of one paper.
#[derive(Debug)]
pub struct Job {
    pub pdf: Vec<u8>,
    /// The paper as it lies in the printer, in points.
    pub paper: (f64, f64),
    pub landscape: bool,
    pub copies: u16,
    /// What the printer's list calls it.
    pub title: String,
}

/// The driver's settings for `job`.
fn ticket(device: &PrinterDevice, job: &Job) -> Result<PrintTicket, String> {
    let can = PrintCapabilities::fetch(device).map_err(|e| told(&e))?;
    let mut ticket = PrintTicketBuilder::new(device).map_err(|e| told(&e))?;
    let microns = |points: f64| points / 72.0 * 25_400.0;
    let (w, h) = (microns(job.paper.0), microns(job.paper.1));
    let off = |s: &winprint::ticket::PageMediaSize| {
        let s = s.size();
        let (a, b) = (
            f64::from(s.width_in_micron()) - w,
            f64::from(s.height_in_micron()) - h,
        );
        a.abs().max(b.abs())
    };
    let paper = can
        .page_media_sizes()
        .min_by(|a, b| off(a).total_cmp(&off(b)));
    match paper.filter(|p| off(p) <= SAME_PAPER) {
        Some(paper) => ticket.merge(paper).map_err(|e| told(&e))?,
        // It prints on what is in the printer.
        None => log::warn!("the printer has no paper of {w:.0} x {h:.0} microns"),
    }
    let way = if job.landscape {
        PredefinedPageOrientation::Landscape
    } else {
        PredefinedPageOrientation::Portrait
    };
    let way = can
        .page_orientations()
        .find(|o| o.as_predefined_name() == Some(way));
    if let Some(way) = way {
        ticket.merge(way).map_err(|e| told(&e))?;
    }
    if job.copies > 1 {
        ticket.merge(Copies(job.copies)).map_err(|e| told(&e))?;
    }
    ticket.build().map_err(|e| told(&e))
}

/// A folder of our own for one job's file, gone after it.
struct Folder(PathBuf);

impl Folder {
    fn new() -> std::io::Result<Folder> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("{APP_NAME}-print-{}-{n}", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&path)?;
        Ok(Folder(path))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        if let Err(err) = std::fs::remove_dir_all(&self.0) {
            log::warn!("{} stays: {err}", self.0.display());
        }
    }
}

/// Sends `job` to `printer`. `go_on` is asked between the pages; whether it
/// was all sent.
pub fn send(printer: &Printer, job: &Job, go_on: &mut dyn FnMut() -> bool) -> Result<bool, String> {
    // Its own handle of COM, which the driver's settings need as well.
    let _com = DxgiRenderContext::new().map_err(|e| told(&e))?;
    let device = PrinterDevice::by_os_name(&printer.id).map_err(|e| told(&e))?;
    let ticket = ticket(&device, job)?;
    let folder = Folder::new().map_err(|e| format!("no room for the pages: {e}"))?;
    // The file's name is what the printer's list shows.
    let safe: String = job
        .title
        .chars()
        .map(|c| {
            if r#"\/:*?"<>|"#.contains(c) || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let file = folder.0.join(if safe.trim().is_empty() {
        "Book"
    } else {
        safe.trim()
    });
    std::fs::write(&file, &job.pdf).map_err(|e| format!("no room for the pages: {e}"))?;
    let sent = WinPdfPrinter::new(device).print_with_progress(&file, ticket, &mut |_| {
        if go_on() {
            ControlFlow::Continue(())
        } else {
            ControlFlow::Break(())
        }
    });
    match sent {
        Ok(PrintOutcome::Completed) => Ok(true),
        Ok(PrintOutcome::Canceled) => Ok(false),
        Err(err) => Err(told(&err)),
    }
}

/// What the driver makes of `job`'s paper, orientation and copies, without
/// printing: for checking.
pub fn settings(printer: &Printer, job: &Job) -> Result<String, String> {
    let _com = DxgiRenderContext::new().map_err(|e| told(&e))?;
    let device = PrinterDevice::by_os_name(&printer.id).map_err(|e| told(&e))?;
    let ticket = ticket(&device, job)?;
    Ok(String::from_utf8_lossy(ticket.get_xml()).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Asks the driver only; nothing is printed. Windows' own PDF printer
    /// has to be there.
    #[test]
    #[ignore = "asks the printers of this computer"]
    fn the_driver_takes_our_settings() {
        let printers = printers().expect("the printers");
        let pdf = "Microsoft Print to PDF";
        let found = printers.all.iter().find(|p| p.name == pdf);
        let printer = found.expect("Windows' PDF printer");
        let a4_landscape = Job {
            pdf: Vec::new(),
            paper: (595.3, 841.9),
            landscape: true,
            copies: 1,
            title: "Book".to_owned(),
        };
        let xml = settings(printer, &a4_landscape).expect("settings");
        println!("{xml}");
        assert!(xml.contains("ISOA4") && xml.contains("Landscape"), "{xml}");
        let letter = Job {
            paper: (612.0, 792.0),
            landscape: false,
            ..a4_landscape
        };
        let xml = settings(printer, &letter).expect("settings");
        assert!(
            xml.contains("NorthAmericaLetter") && xml.contains("Portrait"),
            "{xml}"
        );
    }
}
