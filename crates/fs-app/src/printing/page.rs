//! The Print page (Ctrl+P): what to print and how at the left, the pages as
//! they come out at the right; printing and Export to PDF. The pages are
//! made on the engine's worker ([`crate::printing::pages`]), one when it is
//! looked at; the files and the printer have a worker of their own.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use fs_calc::drawing::Piece;
use fs_calc::page::{Margins, PAPERS, paper};
use fs_render::scene::Item;
use nsh_base::theme;
use nsh_core::element::desktop::MenuItem;
use nsh_core::element::{canvas, modal, scroll};
use nsh_core::file_dialog::{FileFilter, SaveDialog};
use nsh_core::prelude::*;

use crate::dialogs::{button, check, choice, field};
use crate::editing::{Alert, Input};
use crate::grid::Grid;
use crate::looks::Face;
use crate::paint::{Palette, chart_painter};
use crate::printing::pages::{Order, PrintedPage, Printout};
use crate::printing::printer::{self, Job, Printer, Printers};
use crate::printing::setup::{PageAction, PageState, Part};
use crate::shelf::Shelf;

/// Excel's words for a sheet without anything on it.
const NOTHING: &str = "We didn't find anything to print.";

/// The settings' width.
const SIDE: f32 = 300.0;
/// Space around the page shown.
const AROUND: f64 = 18.0;

/// What of the workbook prints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    Active,
    Workbook,
    Selection,
}

impl What {
    const ALL: [What; 3] = [What::Active, What::Workbook, What::Selection];

    fn name(self) -> &'static str {
        match self {
            What::Active => "Print Active Sheet",
            What::Workbook => "Print Entire Workbook",
            What::Selection => "Print Selection",
        }
    }
}

/// A page to look at: what is on it, its images and its fonts.
struct Shown {
    page: PrintedPage,
    pieces: Vec<(String, Piece)>,
    faces: Vec<Face>,
    shelf: Arc<Shelf>,
    /// The sheet's tab, and the scaling it got.
    sheet: u32,
    scale: u32,
}

impl PartialEq for Shown {
    /// Each is made once: another one is another page.
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

/// Printing or exporting, as it goes on.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Working {
    what: String,
    done: usize,
    of: usize,
}

/// The Print page's state.
#[derive(Clone, Copy)]
pub struct PrintPage {
    grid: Grid,
    what: Signal<What>,
    ignore_area: Signal<bool>,
    /// The page shown, from 0, and how many there are once known.
    at: Signal<usize>,
    count: Signal<Option<usize>>,
    shown: Signal<Option<Rc<Shown>>>,
    copies: Signal<String>,
    /// The pages to print, as typed; empty: from the first, to the last.
    from: Signal<String>,
    to: Signal<String>,
    printers: Signal<Printers>,
    printer: Signal<Option<usize>>,
    working: Signal<Option<Working>>,
    /// Tells the worker to stop.
    stop: Stored<Arc<AtomicBool>>,
    printout: Stored<Option<Arc<Mutex<Printout>>>>,
    look: Stored<Option<Spawned<()>>>,
    job: Stored<Option<Spawned<()>>>,
    listing: Stored<Option<Spawned<()>>>,
    /// The sheet and its changes the pages shown are of.
    made_of: Stored<Option<(u64, u32, What, bool)>>,
}

/// The images a page names, with those in its groups.
fn images(items: &[Item], found: &mut Vec<String>) {
    for item in items {
        match item {
            Item::Image { uri, .. } if !found.iter().any(|f| **f == **uri) => {
                found.push(uri.to_string());
            }
            Item::Group { items, .. } => images(items, found),
            _ => {}
        }
    }
}

/// `items` with the pictures' images as the canvas can show them. `scale`:
/// pixels to a point.
fn with_images(items: &[Item], shown: &Shown, scale: f64) -> Vec<Item> {
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        match item {
            Item::Image { uri, rect } => {
                let piece = shown.pieces.iter().find(|(name, _)| **name == **uri);
                let Some((_, piece)) = piece else { continue };
                let longest = rect.w.max(rect.h) * scale;
                for uri in shown.shelf.show(piece, longest, false).uris {
                    out.push(Item::Image { uri, rect: *rect });
                }
            }
            Item::Group {
                x,
                y,
                sx,
                sy,
                items,
            } => out.push(Item::Group {
                x: *x,
                y: *y,
                sx: *sx,
                sy: *sy,
                items: with_images(items, shown, scale * sx).into(),
            }),
            other => out.push(other.clone()),
        }
    }
    out
}

/// The pages typed, from 0: the first and the last of `count`.
fn page_range(from: &str, to: &str, count: usize) -> Result<(usize, usize), String> {
    let number = |text: &str, empty: usize| -> Option<usize> {
        let text = text.trim();
        if text.is_empty() {
            Some(empty)
        } else {
            text.parse().ok().filter(|n| *n >= 1)
        }
    };
    let wrong = || format!("Type page numbers between 1 and {count}, the lower one first.");
    let first = number(from, 1).ok_or_else(wrong)?;
    let last = number(to, count).ok_or_else(wrong)?.min(count);
    if first > last {
        return Err(wrong());
    }
    Ok((first - 1, last - 1))
}

/// Runs of pages of one size, first and last.
fn runs(sizes: &[(f64, f64)], first: usize) -> Vec<(usize, usize, (f64, f64))> {
    let mut out: Vec<(usize, usize, (f64, f64))> = Vec::new();
    for (i, size) in sizes.iter().enumerate() {
        match out.last_mut() {
            Some(run) if run.2 == *size => run.1 = first + i,
            _ => out.push((first + i, first + i, *size)),
        }
    }
    out
}

fn lock(printout: &Mutex<Printout>) -> std::sync::MutexGuard<'_, Printout> {
    printout.lock().unwrap_or_else(PoisonError::into_inner)
}

impl PrintPage {
    pub fn new(grid: Grid) -> Self {
        let page = Self {
            grid,
            what: signal(What::Active),
            ignore_area: signal(false),
            at: signal(0),
            count: signal(None),
            shown: signal(None),
            copies: signal("1".to_owned()),
            from: signal(String::new()),
            to: signal(String::new()),
            printers: signal(Printers::default()),
            printer: signal(None),
            working: signal(None),
            stop: stored(Arc::new(AtomicBool::new(false))),
            printout: stored(None),
            look: stored(None),
            job: stored(None),
            listing: stored(None),
            made_of: stored(None),
        };
        // Page Setup, Undo, another choice: the pages are cut again.
        effect(move || {
            if !grid.printing.get() {
                return;
            }
            let key = (
                grid.read(|m| m.changes()),
                grid.read(|m| m.sheet),
                page.what.get(),
                page.ignore_area.get(),
            );
            if page.made_of.replace(Some(key)) != Some(key) {
                untracked(|| page.cut());
            }
        });
        page
    }

    /// Ctrl+P.
    pub fn open(self) {
        let grid = self.grid;
        if grid.dialog.with_untracked(Option::is_some) || grid.printing.get_untracked() {
            return;
        }
        self.at.set(0);
        self.count.set(None);
        self.shown.set(None);
        self.from.set(String::new());
        self.to.set(String::new());
        self.copies.set("1".to_owned());
        self.what.set(What::Active);
        self.ignore_area.set(false);
        self.made_of.replace(None);
        grid.close_menu();
        grid.printing.set(true);
        let task = grid.spawn_task(async move {
            let found = blocking(printer::printers).await;
            let found = found.unwrap_or_else(|e| Err(e.to_string()));
            let found = found.unwrap_or_else(|why| {
                log::warn!("no list of printers: {why}");
                Printers::default()
            });
            // The one chosen before stays.
            let before = self.printer.with_untracked(|p| {
                let name = self
                    .printers
                    .with_untracked(|all| all.all.get((*p)?).cloned())?;
                found.all.iter().position(|p| *p == name)
            });
            let first = (!found.all.is_empty()).then_some(0);
            self.printer.set(before.or(found.default).or(first));
            self.printers.set(found);
        });
        self.listing.replace(Some(task));
    }

    pub fn close(self) {
        if self.working.with_untracked(Option::is_some) {
            return self.cancel();
        }
        self.look.replace(None);
        self.printout.replace(None);
        self.shown.set(None);
        self.grid.printing.set(false);
        self.grid.refocus();
    }

    /// Stops printing or exporting.
    fn cancel(self) {
        self.stop.with(|s| s.store(true, Ordering::Relaxed));
    }

    /// What is to be printed, as the page's choices say.
    fn order(self) -> Order {
        let (what, ignore_area) = (self.what.get_untracked(), self.ignore_area.get_untracked());
        self.grid.model.with(|m| {
            let path = m.doc.path.as_deref();
            let file = path
                .and_then(Path::file_name)
                .map_or_else(|| m.doc.name.clone(), |n| n.to_string_lossy().into_owned());
            let folder = path.and_then(Path::parent).map_or_else(String::new, |p| {
                let p = p.display().to_string();
                if p.ends_with('\\') { p } else { p + "\\" }
            });
            let sheets = match what {
                What::Workbook => {
                    let shown = m.tabs().iter().filter(|t| !t.hidden);
                    shown.map(|t| t.index).collect()
                }
                _ => vec![m.sheet],
            };
            Order {
                sheets,
                selection: (what == What::Selection).then(|| m.selected_areas()),
                ignore_area,
                file,
                folder,
                views: m.views_to_save(),
                kept: m.doc.kept.clone(),
                source: m.doc.source.clone(),
            }
        })
    }

    /// Cuts the sheets into pages and shows one.
    fn cut(self) {
        let order = self.order();
        let wanted = self.at.get_untracked();
        let task = self.grid.spawn_task(async move {
            let shelf = Shelf::new(order.kept.clone(), order.source.clone());
            let made = self.grid.with_engine(
                || {},
                move |engine| {
                    let mut printout = Printout::new(engine, order);
                    let at = wanted.min(printout.count().saturating_sub(1));
                    let shown = look(&mut printout, engine, at, shelf);
                    (Arc::new(Mutex::new(printout)), at, shown)
                },
            );
            match made.await {
                Ok((printout, at, shown)) => {
                    self.count.set(Some(lock(&printout).count()));
                    self.at.set(at);
                    self.shown.set(shown.map(Rc::new));
                    self.printout.replace(Some(printout));
                }
                Err(why) => {
                    log::warn!("no pages to show: {why}");
                    self.close();
                }
            }
        });
        self.look.replace(Some(task));
    }

    /// Shows page `at`, or the nearest there is.
    fn go_to(self, at: usize) {
        let last = self.count.get_untracked().unwrap_or(0).saturating_sub(1);
        let at = at.min(last);
        let Some(printout) = self.printout.with(|p| p.clone()) else {
            return;
        };
        if at == self.at.get_untracked() {
            return;
        }
        self.at.set(at);
        let shelf = self
            .shown
            .with_untracked(|s| s.as_ref().map(|s| s.shelf.clone()));
        let Some(shelf) = shelf else { return };
        let task = self.grid.spawn_task(async move {
            let made = self.grid.with_engine(
                || {},
                move |engine| look(&mut lock(&printout), engine, at, shelf),
            );
            if let Ok(Some(shown)) = made.await {
                self.shown.set(Some(Rc::new(shown)));
            }
        });
        self.look.replace(Some(task));
    }

    fn turn(self, pages: i64) {
        let at = self.at.get_untracked() as i64;
        self.go_to(usize::try_from(at + pages).unwrap_or(0));
    }

    fn say(self, why: String) {
        self.grid
            .update(|m| m.alerts.push_back(Alert::Refused(why)));
    }

    /// Runs `flow` unless one runs.
    fn run(self, flow: impl Future<Output = ()> + 'static) {
        if self.working.with_untracked(Option::is_some) {
            return;
        }
        self.stop.replace(Arc::new(AtomicBool::new(false)));
        let task = self.grid.spawn_task(async move {
            flow.await;
            self.working.set(None);
        });
        self.job.replace(Some(task));
    }

    /// The pages typed as PDFs, one for each run of pages of one size, or
    /// all in one; with how many pages they are. `None`: stopped, or there
    /// is nothing (said already).
    async fn pdfs(self, what: String, apart: bool) -> Option<(Vec<Made>, usize)> {
        let order = self.order();
        let typed = (self.from.get_untracked(), self.to.get_untracked());
        let (done, of) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let stop = self.stop.with(|s| s.clone());
        let show = {
            let (done, of) = (done.clone(), of.clone());
            move || {
                let now = Working {
                    what: what.clone(),
                    done: done.load(Ordering::Relaxed),
                    of: of.load(Ordering::Relaxed),
                };
                if self.working.with_untracked(|w| w.as_ref() != Some(&now)) {
                    self.working.set(Some(now));
                }
            }
        };
        show();
        let made = self.grid.with_engine(show, move |engine| {
            let mut printout = Printout::new(engine, order);
            let count = printout.count();
            if count == 0 {
                return Err(NOTHING.to_owned());
            }
            let (first, last) = page_range(&typed.0, &typed.1, count)?;
            of.store(last + 1 - first, Ordering::Relaxed);
            let sizes: Vec<_> = (first..=last).map(|i| printout.size_of(i)).collect();
            let runs = if apart {
                runs(&sizes, first)
            } else {
                vec![(first, last, sizes[0])]
            };
            let mut out = Vec::new();
            for (from, to, size) in runs {
                let pdf = printout.pdf(engine, (from, to), &mut |n| {
                    done.store(from - first + n, Ordering::Relaxed);
                    !stop.load(Ordering::Relaxed)
                })?;
                let Some(pdf) = pdf else { return Ok(None) };
                out.push(Made { pdf, size });
            }
            Ok(Some((out, last + 1 - first)))
        });
        match made.await {
            Ok(Ok(made)) => made,
            Ok(Err(why)) | Err(why) => {
                self.say(why);
                None
            }
        }
    }

    /// Sends the pages to the printer, then closes, as Excel does.
    fn print(self) {
        let printer = self
            .printer
            .get_untracked()
            .and_then(|i| self.printers.with_untracked(|p| p.all.get(i).cloned()));
        let Some(printer) = printer else {
            return self
                .say("No printer is set up in Windows. You can export to PDF instead.".to_owned());
        };
        let copies: Option<u16> = self.copies.get_untracked().trim().parse().ok();
        let Some(copies) = copies.filter(|n| (1..=999).contains(n)) else {
            return self.say("The number of copies must be between 1 and 999.".to_owned());
        };
        self.run(async move {
            let Some((made, count)) = self.pdfs("Preparing the pages".to_owned(), true).await
            else {
                return;
            };
            let title = self.grid.model.with(|m| m.doc.name.clone());
            let name = printer.name.clone();
            self.working.set(Some(Working {
                what: format!("Sending to {name}"),
                done: 0,
                of: 0,
            }));
            let stop = self.stop.with(|s| s.clone());
            let sent = blocking(move || send_all(&printer, made, copies, &title, &stop)).await;
            match sent.unwrap_or_else(|e| Err(e.to_string())) {
                Ok(true) => {
                    let pages = if count == 1 { "page" } else { "pages" };
                    self.grid
                        .update(|m| m.message = Some(format!("Sent {count} {pages} to {name}")));
                    self.working.set(None);
                    self.close();
                }
                Ok(false) => {}
                Err(why) => self.say(format!("Printing on {name} failed: {why}")),
            }
        });
    }

    /// Asks for a name and writes the pages there as a PDF.
    pub fn export(self) {
        self.run(async move {
            let (name, folder) = self.grid.model.with(|m| {
                let folder = m.doc.path.as_deref().and_then(Path::parent);
                (m.doc.name.clone(), folder.map(Path::to_path_buf))
            });
            let mut dialog = SaveDialog::new()
                .file_name(format!("{name}.pdf"))
                .filter(FileFilter::new("PDF", ["pdf"]));
            if let Some(folder) = folder {
                dialog = dialog.directory(folder);
            }
            let path = match pick_save_path(dialog).await {
                Ok(Some(path)) => with_pdf_ending(path),
                Ok(None) => return,
                Err(why) => return self.say(why),
            };
            let Some((made, count)) = self.pdfs("Making the PDF".to_owned(), false).await else {
                return;
            };
            let to = path.clone();
            let written = blocking(move || {
                let pdf = made.first().map_or(&[][..], |m| &m.pdf);
                fs_io::replace_file(&to, pdf).map_err(|e| fs_io::io_message(&to, &e))
            })
            .await;
            match written.unwrap_or_else(|e| Err(e.to_string())) {
                Ok(()) => {
                    let pages = if count == 1 { "page" } else { "pages" };
                    let file = path.file_name().unwrap_or_default().to_string_lossy();
                    let text = format!("Saved {file} ({count} {pages})");
                    self.grid.update(|m| m.message = Some(text));
                    if self.grid.printing.get_untracked() {
                        self.working.set(None);
                        self.close();
                    }
                }
                Err(why) => self.say(why),
            }
        });
    }
}

/// A PDF made, and its pages' size.
struct Made {
    pdf: Vec<u8>,
    size: (f64, f64),
}

/// Sends each run of pages as a job of its own.
fn send_all(
    printer: &Printer,
    made: Vec<Made>,
    copies: u16,
    title: &str,
    stop: &AtomicBool,
) -> Result<bool, String> {
    for Made { pdf, size: (w, h) } in made {
        let job = Job {
            pdf,
            paper: (w.min(h), w.max(h)),
            landscape: w > h,
            copies,
            title: title.to_owned(),
        };
        if !printer::send(printer, &job, &mut || !stop.load(Ordering::Relaxed))? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn with_pdf_ending(path: PathBuf) -> PathBuf {
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
    {
        return path;
    }
    let mut name = path.into_os_string();
    name.push(".pdf");
    PathBuf::from(name)
}

/// Page `at` of `printout`, to look at.
fn look(
    printout: &mut Printout,
    engine: &mut dyn fs_calc::Engine,
    at: usize,
    shelf: Arc<Shelf>,
) -> Option<Shown> {
    let page = printout.page(engine, at)?;
    let mut names = Vec::new();
    images(&page.items, &mut names);
    let pieces = names.into_iter().filter_map(|n| {
        let piece = printout.piece(&n)?.clone();
        Some((n, piece))
    });
    Some(Shown {
        pieces: pieces.collect(),
        faces: printout.faces(),
        shelf,
        sheet: printout.sheet_of(at)?,
        scale: printout.scale_of(at)?,
        page,
    })
}

// ----- The view ------------------------------------------------------------

fn small(t: &'static str) -> impl IntoElement {
    text(t)
        .text_xs()
        .text_color(move || theme().muted_foreground)
}

/// Excel's names of margins.
pub const MARGINS: [(&str, Margins); 3] = [
    ("Normal", Margins::NORMAL),
    ("Wide", Margins::WIDE),
    ("Narrow", Margins::NARROW),
];

/// The scalings the page offers.
pub const FITS: [(&str, Option<(u32, u32)>); 4] = [
    ("No Scaling", None),
    ("Fit Sheet on One Page", Some((1, 1))),
    ("Fit All Columns on One Page", Some((1, 0))),
    ("Fit All Rows on One Page", Some((0, 1))),
];

fn margins_name(page: &PageState) -> String {
    let m = &page.margins;
    MARGINS.iter().find(|(_, known)| known == m).map_or_else(
        || "Custom Margins".to_owned(),
        |(name, _)| format!("{name} Margins"),
    )
}

fn fit_name(page: &PageState) -> String {
    let (wide, tall) = page.fit;
    let fit = (page.fit != (0, 0)).then_some(page.fit);
    if fit.is_none() && page.scale != 100 {
        return format!("Custom Scaling ({}%)", page.scale);
    }
    FITS.iter().find(|(_, f)| *f == fit).map_or_else(
        || {
            let n = |n: u32| {
                if n == 0 {
                    "any".to_owned()
                } else {
                    n.to_string()
                }
            };
            format!("Fit to {} wide, {} tall", n(wide), n(tall))
        },
        |(name, _)| (*name).to_owned(),
    )
}

/// The Print page over the window, while it is open.
pub fn print_page(print: PrintPage) -> impl IntoElement {
    view()
        .child(when(
            move || print.grid.printing.get(),
            move || page_view(print),
        ))
        .child(when(
            move || print.working.with(Option::is_some),
            move || working_view(print),
        ))
}

/// How far printing or exporting is, with Cancel.
fn working_view(print: PrintPage) -> impl IntoElement {
    let says = move || {
        let now = print.working.get();
        SharedString::from(now.map_or_else(String::new, |w| {
            if w.of > 0 {
                format!("{}: page {} of {}", w.what, (w.done + 1).min(w.of), w.of)
            } else {
                format!("{}...", w.what)
            }
        }))
    };
    let stop = element_ref();
    let focusing = stored(None::<Spawned<()>>);
    focusing.replace(Some(request_animation_frame(move |_| stop.focus())));
    modal().on_cancel(move || print.cancel()).child(
        view()
            .absolute()
            .inset(px(0.0))
            .items_center()
            .justify_center()
            .bg(AdaptiveColor::rgb(0x000000, 0x000000).opacity(0.25))
            .child(
                view()
                    .flex_col()
                    .w(px(340.0))
                    .max_w(Percentage(1.0))
                    .p_4()
                    .gap_3()
                    .rounded(px(8.0))
                    .border(px(1.0))
                    .border_color(move || theme().border)
                    .bg(move || theme().background)
                    .text_color(move || theme().foreground)
                    .shadow_md()
                    .child(text(says).text_sm())
                    .child(
                        view()
                            .flex_row()
                            .justify_end()
                            .child(button("Cancel", move || print.cancel()).element_ref(&stop)),
                    ),
            ),
    )
}

fn page_view(print: PrintPage) -> impl IntoElement {
    let grid = print.grid;
    let print_button = element_ref();
    let focusing = stored(None::<Spawned<()>>);
    focusing.replace(Some(request_animation_frame(move |_| print_button.focus())));
    for (key, pages) in [("pagedown", 1), ("pageup", -1)] {
        crate::shortcut(key, move || {
            if grid.dialog.with_untracked(Option::is_none) {
                print.turn(pages);
            }
        });
    }
    let cancel = move || {
        if !grid.menu_took_key() {
            print.close();
        }
    };
    modal().on_cancel(cancel).child(
        view()
            .absolute()
            .left(px(0.0))
            .right(px(0.0))
            .top(px(crate::ribbon::view::TITLE_HEIGHT))
            .bottom(px(0.0))
            .flex_row()
            .bg(move || theme().background)
            .text_color(move || theme().foreground)
            .child(
                view()
                    .w(px(SIDE))
                    .flex_shrink_0()
                    .border_r(px(1.0))
                    .border_color(move || theme().border)
                    .child(scroll().flex_1().child(settings(print, print_button))),
            )
            .child(preview(print)),
    )
}

fn settings(print: PrintPage, print_button: ElementRef) -> View {
    let grid = print.grid;
    let wide = SIDE - 33.0;
    let send = move |action: PageAction| grid.send(Input::Page(action));
    let state = computed(move || grid.ribbon.with(|s| s.page.clone()));

    let typed = move |value: Signal<String>, name: &'static str| {
        field(52.0)
            .label(name)
            .value(move || value.get())
            .on_change(move |t: &str| value.set(t.to_owned()))
    };
    let printer_name = move || {
        let at = print.printer.get();
        let name = print
            .printers
            .with(|p| p.all.get(at?).map(|p| p.name.clone()));
        SharedString::from(name.unwrap_or_else(|| "No printer".to_owned()))
    };
    let printers = move || {
        let now = print.printer.get_untracked();
        let all = print.printers.get_untracked().all.into_iter().enumerate();
        all.map(|(i, p)| {
            MenuItem::new(p.name)
                .checked(now == Some(i))
                .on_select(move || print.printer.set(Some(i)))
        })
        .collect()
    };
    let what = move || {
        let now = print.what.get_untracked();
        What::ALL
            .into_iter()
            .map(|w| {
                MenuItem::new(w.name())
                    .checked(w == now)
                    .on_select(move || print.what.set(w))
            })
            .collect()
    };
    let ways = move || {
        let now = state.get_untracked().landscape;
        [
            ("Portrait Orientation", false),
            ("Landscape Orientation", true),
        ]
        .into_iter()
        .map(|(name, on)| {
            MenuItem::new(name)
                .checked(on == now)
                .on_select(move || send(PageAction::Landscape(on)))
        })
        .collect()
    };
    let papers = move || {
        let now = state.get_untracked().paper;
        PAPERS
            .iter()
            .map(|p| {
                let id = p.id;
                MenuItem::new(p.name)
                    .checked(id == now)
                    .on_select(move || send(PageAction::Paper(id)))
            })
            .collect()
    };
    let margins = move || {
        let now = state.get_untracked().margins;
        let named = MARGINS.into_iter().map(|(name, m)| {
            MenuItem::new(format!("{name} Margins"))
                .checked(m == now)
                .on_select(move || send(PageAction::Margins(m)))
        });
        let more = MenuItem::new("Custom Margins...")
            .on_select(move || send(PageAction::Open(Part::Margins)));
        named.chain([more]).collect()
    };
    let fits = move || {
        let now = fit_name(&state.get_untracked());
        let named = FITS.into_iter().map(|(name, fit)| {
            MenuItem::new(name)
                .checked(name == now)
                .on_select(move || send(PageAction::Fit(fit)))
        });
        let more = MenuItem::new("Custom Scaling Options...")
            .on_select(move || send(PageAction::Open(Part::Page)));
        named.chain([more]).collect()
    };
    let of = move |name: fn(&PageState) -> String| move || SharedString::from(state.with(name));
    view()
        .flex_col()
        .p_4()
        .gap_2()
        .child(text("Print").text_xl().font_weight(FontWeight::SEMIBOLD))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(button("Print", move || print.print()).element_ref(&print_button))
                .child(button("Export to PDF...", move || print.export())),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(text("Copies").text_sm())
                .child(typed(print.copies, "Copies")),
        )
        .child(small("Printer"))
        .child(choice(grid, wide, printer_name, printers))
        .child(small("Settings"))
        .child(choice(
            grid,
            wide,
            move || SharedString::from(print.what.get().name()),
            what,
        ))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(text("Pages").text_sm())
                .child(typed(print.from, "First page"))
                .child(text("to").text_sm())
                .child(typed(print.to, "Last page")),
        )
        .child(choice(
            grid,
            wide,
            of(|s| {
                let way = if s.landscape { "Landscape" } else { "Portrait" };
                format!("{way} Orientation")
            }),
            ways,
        ))
        .child(choice(
            grid,
            wide,
            of(|s| paper(s.paper).name.to_owned()),
            papers,
        ))
        .child(choice(grid, wide, of(margins_name), margins))
        .child(choice(grid, wide, of(fit_name), fits))
        .child(when(
            move || state.with(|s| s.has_area) && print.what.get() != What::Selection,
            move || {
                check(
                    "Ignore the print area",
                    move || print.ignore_area.get(),
                    move || print.ignore_area.update(|on| *on = !*on),
                )
            },
        ))
        .child(
            view()
                .flex_row()
                .gap_2()
                .child(button("Page Setup...", move || {
                    send(PageAction::Open(Part::Page));
                }))
                .child(button("Close", move || print.close())),
        )
}

/// The page shown, and the way to the others.
fn preview(print: PrintPage) -> View {
    let grid = print.grid;
    let room = signal((0.0_f64, 0.0_f64));
    let sizes = computed(move || {
        let paper = print.shown.with(|s| s.as_ref().map(|s| s.page.size));
        let ((w, h), (rw, rh)) = (paper.unwrap_or((612.0, 792.0)), room.get());
        let scale = ((rw - 2.0 * AROUND) / w)
            .min((rh - 2.0 * AROUND) / h)
            .max(0.05);
        (scale, w * scale, h * scale)
    });
    let drawing = canvas(move || {
        // Pictures come when they are ready.
        grid.read(|_| ());
        let (scale, _, _) = sizes.get();
        let shown = print.shown.get();
        let items = shown.as_ref().map_or_else(Vec::new, |s| {
            s.shelf.begin();
            let pixels = scale * f64::from(pixel_ratio());
            let items = with_images(&s.page.items, s, pixels);
            vec![Item::Group {
                x: 0.0,
                y: 0.0,
                sx: scale,
                sy: scale,
                items: items.into(),
            }]
        });
        let faces = shown.as_ref().map_or(&[][..], |s| &s.faces);
        chart_painter(&items, &Palette::light(), &mut |key, size| {
            let face = faces.get(key as usize).or(faces.first());
            face.map_or_else(|| format!("{size}px Calibri"), |f| f.css(size))
        })
    })
    .test_id("print-preview")
    .absolute()
    .inset(px(0.0));
    let says = move || {
        let names = print.shown.with(|s| {
            let s = s.as_ref()?;
            let name = grid.model.with(|m| {
                let tab = m.tabs().iter().find(|t| t.index == s.sheet);
                tab.map(|t| t.name.clone())
            })?;
            Some(format!("{name}, {}%", s.scale))
        });
        SharedString::from(names.unwrap_or_default())
    };
    let count = move || match print.count.get() {
        None => SharedString::from("Preparing the pages..."),
        Some(0) => SharedString::from(""),
        Some(n) => SharedString::from(format!("Page {} of {n}", print.at.get() + 1)),
    };
    view()
        .flex_1()
        .min_w(px(0.0))
        .flex_col()
        .bg(move || theme().muted)
        .child(
            view()
                .flex_1()
                .relative()
                .items_center()
                .justify_center()
                .on_layout(move |b: &Bounds<Points>| {
                    let now = (f64::from(b.size.width.0), f64::from(b.size.height.0));
                    if room.get_untracked() != now {
                        room.set(now);
                    }
                })
                .on_wheel(move |e: &WheelEvent| {
                    let down = match e.delta {
                        WheelDelta::Lines(l) => l.y,
                        WheelDelta::Points(p) => p.y.0,
                    };
                    if down != 0.0 {
                        print.turn(if down > 0.0 { 1 } else { -1 });
                    }
                })
                .child(when(
                    move || print.count.get() == Some(0),
                    || text(NOTHING).text_sm(),
                ))
                .child(when(
                    move || print.shown.with(Option::is_some),
                    move || {
                        view()
                            .relative()
                            .w(move || px(sizes.get().1 as f32))
                            .h(move || px(sizes.get().2 as f32))
                            .bg(AdaptiveColor::rgb(0xFFFFFF, 0xFFFFFF))
                            .overflow_hidden()
                            .shadow_md()
                            .child(drawing.clone())
                    },
                )),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_center()
                .gap_3()
                .p_2()
                .child(button("◀", move || print.turn(-1)).label("Previous Page"))
                .child(text(count).text_sm())
                .child(button("▶", move || print.turn(1)).label("Next Page"))
                .child(
                    text(says)
                        .text_xs()
                        .min_w(px(0.0))
                        .flex_shrink(1.0)
                        .truncate()
                        .text_color(move || theme().muted_foreground),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_numbers_typed() {
        assert_eq!(page_range("", "", 9), Ok((0, 8)));
        assert_eq!(page_range("2", "3", 9), Ok((1, 2)));
        assert_eq!(page_range("8", "20", 9), Ok((7, 8)));
        for (a, b) in [("0", ""), ("4", "3"), ("x", ""), ("12", "")] {
            assert!(page_range(a, b, 9).is_err(), "{a} to {b}");
        }
    }

    #[test]
    fn pages_of_one_paper_go_together() {
        let (a, b) = ((595.0, 842.0), (842.0, 595.0));
        assert_eq!(runs(&[a, a, b, a], 2), [(2, 3, a), (4, 4, b), (5, 5, a)]);
        assert!(runs(&[], 0).is_empty());
    }

    #[test]
    fn names_of_what_is_set() {
        let mut page = PageState::default();
        assert_eq!(margins_name(&page), "Normal Margins");
        assert_eq!(fit_name(&page), "No Scaling");
        page.scale = 80;
        assert_eq!(fit_name(&page), "Custom Scaling (80%)");
        page.fit = (1, 0);
        assert_eq!(fit_name(&page), "Fit All Columns on One Page");
        page.fit = (2, 0);
        assert_eq!(fit_name(&page), "Fit to 2 wide, any tall");
        page.margins.left = 3.0;
        assert_eq!(margins_name(&page), "Custom Margins");
    }

    #[test]
    fn pdf_names_end_in_pdf() {
        assert_eq!(with_pdf_ending("a.b".into()), PathBuf::from("a.b.pdf"));
        assert_eq!(with_pdf_ending("a.PDF".into()), PathBuf::from("a.PDF"));
    }
}
