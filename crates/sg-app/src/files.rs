//! The File page's commands: New, Open, Save, Save As, recent files,
//! closing with unsaved changes, opening a dropped file or one named on the
//! command line, and AutoRecover (a copy every 10 minutes, offered back
//! after a crash).
//!
//! These are async flows because dialogs are: each asks what it needs,
//! then hands the work to the model ([`crate::document`]) and file work to
//! worker threads. One flow runs at a time.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nsh_core::desktop::CloseReason;
use nsh_core::desktop::QuitRequestOptions;
use nsh_core::element::desktop::{
    cancel_quit_request, on_app_quit, on_quit_request, quit, set_quit_request_options,
};
use nsh_core::file_dialog::{FileFilter, OpenDialog, SaveDialog};
use nsh_core::prelude::*;
use sg_io::recent::RecentFiles;
use sg_io::recovery::{AUTOSAVE_EVERY, Orphan, RecoveryInfo, RecoveryStore};
use sg_io::{FileFormat, KeepParts, Progress};

use crate::bench::ScrollBench;
use crate::document::{APP_NAME, Handoff, OpenedFile, SaveState, SaveTarget, display_name};
use crate::editing::{Alert, Input};
use crate::grid::Grid;
use crate::message::message;
use crate::pictures::is_image_file;

/// How often the status bar shows how far opening got.
const PROGRESS_EVERY: Duration = Duration::from_millis(100);

/// The file commands' state.
#[derive(Clone, Copy)]
pub struct Files {
    grid: Grid,
    recent: Stored<RecentFiles>,
    /// The flow running (dropping it cancels it), and whether one is.
    flow: Stored<Option<Spawned<()>>>,
    busy: Stored<bool>,
    autosave: Stored<Option<Spawned<()>>>,
    /// The user saved or threw the changes away: quitting loses nothing.
    settled: Stored<bool>,
}

impl Files {
    pub fn new(grid: Grid) -> Self {
        Self {
            grid,
            recent: stored(RecentFiles::default()),
            flow: stored(None),
            busy: stored(false),
            autosave: stored(None),
            settled: stored(false),
        }
    }

    /// Runs `flow` unless another one runs (then the request is dropped,
    /// as a second click on a busy menu would be).
    fn run(self, flow: impl Future<Output = ()> + 'static) {
        if self.busy.with(|b| *b) {
            return;
        }
        self.busy.replace(true);
        let files = self;
        let task = self.grid.spawn_task(async move {
            flow.await;
            files.busy.replace(false);
            files.grid.focus.focus();
        });
        self.flow.replace(Some(task));
    }

    /// After the first frame: the recent files, the AutoRecover folder (and
    /// what a crash left in it), the file named on the command line, and
    /// the AutoRecover timer.
    pub fn start(self, file: Option<PathBuf>) {
        self.run(async move {
            if let Some(list) = recent_list() {
                let recent = blocking(move || RecentFiles::load(&list)).await;
                if let Ok(recent) = recent {
                    self.recent.replace(recent);
                }
            }
            let store = blocking(|| {
                let dir = sg_io::recovery_dir()?;
                match RecoveryStore::open(&dir) {
                    Ok(store) => {
                        let orphans = store.orphans();
                        Some((store, orphans))
                    }
                    Err(err) => {
                        log::warn!("AutoRecover is off: {}: {err}", dir.display());
                        None
                    }
                }
            })
            .await;
            let mut orphans = Vec::new();
            if let Ok(Some((store, found))) = store {
                self.grid.recovery.replace(Some(Arc::new(store)));
                orphans = found;
            }
            match file {
                Some(path) => {
                    self.load(path, None).await;
                }
                None => {
                    if let Some(orphan) = orphans.into_iter().next() {
                        self.offer_recovered(orphan).await;
                    }
                }
            }
            self.start_autosave();
        });
    }

    /// Every [`AUTOSAVE_EVERY`] (or `SG_AUTOSAVE_SECONDS`, for checking
    /// it), a copy of a workbook with unsaved changes.
    fn start_autosave(self) {
        let every = std::env::var("SG_AUTOSAVE_SECONDS")
            .ok()
            .and_then(|s| s.parse().ok())
            .map_or(AUTOSAVE_EVERY, Duration::from_secs);
        let grid = self.grid;
        let timer = grid.spawn_task(async move {
            // Checked often, so the copy is made at the first pause in
            // typing once `every` has passed.
            let mut last = Instant::now();
            loop {
                timer(every.min(Duration::from_secs(5))).await;
                if last.elapsed() < every {
                    continue;
                }
                let due =
                    grid.recovery.with(|r| r.is_some()) && grid.model.with(|m| m.needs_autosave());
                if due {
                    grid.send(Input::Autosave);
                    last = Instant::now();
                }
            }
        });
        self.autosave.replace(Some(timer));
    }

    /// After a crash: offers the AutoRecover copy back.
    async fn offer_recovered(self, orphan: Orphan) {
        let answer = message(format!("{APP_NAME} didn't close properly"))
            .text(format!(
                "A copy of \u{2018}{}\u{2019} was saved automatically {}. Do you want to open it?",
                orphan.info.name,
                orphan.info.age()
            ))
            .action("open", "Open")
            .destructive("discard", "Delete It")
            .cancel("later", "Not Now")
            .show(self.grid)
            .await;
        match answer {
            Some("open") => {
                let name = orphan.info.name.clone();
                if self.load(orphan.file.clone(), Some(name)).await {
                    let _ = blocking(move || orphan.discard()).await;
                }
            }
            Some("discard") => {
                let _ = blocking(move || orphan.discard()).await;
            }
            _ => {}
        }
    }

    /// File > New (Ctrl+N).
    pub fn new_workbook(self) {
        self.run(async move {
            if self.confirm_discard().await {
                self.grid.send(Input::NewWorkbook);
                self.clear_recovery().await;
            }
        });
    }

    /// File > Open (Ctrl+O), or a file dropped on the window or chosen in
    /// the recent list (`path`).
    pub fn open(self, path: Option<PathBuf>) {
        self.run(async move {
            // A recent file that is gone: say so before asking to save, as
            // Excel does (a network path can be slow, so on a worker).
            if let Some(p) = path.clone() {
                let missing = blocking(move || match std::fs::metadata(&p) {
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                        Some(sg_io::io_message(&p, &err))
                    }
                    _ => None,
                })
                .await
                .ok()
                .flatten();
                if let (Some(why), Some(p)) = (missing, path.as_ref()) {
                    self.alert(Alert::OpenFailed(why));
                    self.forget(p);
                    return;
                }
            }
            if !self.confirm_discard().await {
                return;
            }
            let path = match path {
                Some(path) => path,
                None => {
                    let folder = self.grid.model.with(|m| {
                        m.doc
                            .path
                            .as_ref()
                            .and_then(|p| p.parent())
                            .map(Path::to_owned)
                    });
                    let mut dialog = OpenDialog::files()
                        .filter(FileFilter::new("All Excel Files", ["xlsx", "csv"]))
                        .filter(FileFilter::new("Excel Workbook", ["xlsx"]))
                        .filter(FileFilter::new("CSV (Comma delimited)", ["csv", "txt"]));
                    if let Some(folder) = folder {
                        dialog = dialog.directory(folder);
                    }
                    match pick_paths(dialog).await {
                        Ok(Some(paths)) => match paths.into_iter().next() {
                            Some(path) => path,
                            None => return,
                        },
                        Ok(None) => return,
                        Err(why) => {
                            self.alert(Alert::OpenFailed(why));
                            return;
                        }
                    }
                }
            };
            if self.load(path, None).await {
                self.clear_recovery().await;
            }
        });
    }

    /// Insert > Pictures: asks for image files and puts them on the sheet.
    pub fn insert_pictures(self) {
        self.run(async move {
            let all = sg_io::picture::EXTENSIONS;
            let dialog = OpenDialog::files()
                .title("Insert Picture")
                .button_label("Insert")
                .multiple(true)
                .filter(FileFilter::new("All Pictures", all))
                .filter(FileFilter::new("PNG", ["png"]))
                .filter(FileFilter::new("JPEG", ["jpg", "jpeg", "jfif"]))
                .filter(FileFilter::new("GIF", ["gif"]))
                .filter(FileFilter::new("SVG", ["svg"]))
                .filter(FileFilter::new("WebP", ["webp"]));
            match pick_paths(dialog).await {
                Ok(Some(paths)) => self.grid.insert_files(paths, None),
                Ok(None) => {}
                Err(why) => self.alert(Alert::OpenFailed(why)),
            }
        });
    }

    /// Files dropped on the window at `at`: images go on the sheet, else the
    /// first one opens.
    pub fn dropped(self, paths: Vec<PathBuf>, at: Option<Point<Points>>) {
        let (images, others): (Vec<PathBuf>, Vec<PathBuf>) =
            paths.into_iter().partition(|p| is_image_file(p));
        if images.is_empty() {
            if let Some(first) = others.into_iter().next() {
                self.open(Some(first));
            }
        } else {
            self.grid.insert_files(images, at);
        }
    }

    /// Opens `path`, writes a picture of each of its charts into `folder`
    /// and quits: for comparing them with Excel's.
    pub fn chart_images(self, path: PathBuf, folder: PathBuf) {
        self.run(async move {
            if self.load(path.clone(), None).await
                && let Err(err) = crate::bench::chart_images(self.grid, &folder).await
            {
                log::error!("{err}");
            }
            nsh_core::element::desktop::quit();
        });
    }

    /// Opens `path`, then runs the scroll benchmark over it.
    pub fn bench(self, path: PathBuf, bench: ScrollBench) {
        self.run(async move {
            let started = Instant::now();
            let header = if self.load(path.clone(), None).await {
                format!(
                    "opened {} in {:.2} s{}",
                    crate::document::display_name(&path),
                    started.elapsed().as_secs_f64(),
                    if bench.pictures {
                        ""
                    } else {
                        " (pictures off)"
                    }
                )
            } else {
                "could not open the file".to_owned()
            };
            self.grid.update(|m| m.show_pictures(bench.pictures));
            crate::bench::run(self.grid, bench, header);
        });
    }

    /// File > Save (Ctrl+S, Shift+F12) or Save As (F12).
    pub fn save(self, save_as: bool) {
        self.run(async move {
            self.save_flow(save_as).await;
        });
    }

    /// Windows shutting down or signing out asks about unsaved changes, as
    /// closing the window does. Where nobody can be asked (the user shuts
    /// down anyway, an installer closes the app), a copy is left for the next
    /// start.
    pub fn watch_session_end(self) {
        // Held only while there is something to ask about.
        let held = stored(false);
        effect(move || {
            let dirty = self.grid.read(|m| m.is_dirty());
            if held.with(|h| std::mem::replace(h, dirty)) != dirty {
                set_quit_request_options(QuitRequestOptions::default().system(dirty));
            }
        });
        on_quit_request(move || self.close());
        on_app_quit(move || {
            self.leave_copy();
            std::future::ready(())
        });
    }

    /// Writes the recovery copy before the app ends: here, as what waits for
    /// a worker would be cut off.
    fn leave_copy(self) {
        let dirty = self.grid.model.with(|m| m.is_dirty());
        let Some(store) = self.grid.recovery.with(|r| r.clone()) else {
            return;
        };
        if !dirty || self.settled.with(|s| *s) {
            return;
        }
        store.keep();
        let Some(task) = self.grid.model.with(|m| m.last_copy()) else {
            return;
        };
        let info = self.grid.model.with(|m| RecoveryInfo {
            name: m.doc.name.clone(),
            path: m.doc.path.clone(),
            saved_at: sg_io::recovery::now(),
        });
        let written = sg_io::xlsx_bytes(task.exported, &task.kept, task.source.as_deref())
            .and_then(|bytes| store.save(&bytes, &info).map_err(|e| e.to_string()));
        if let Err(why) = written {
            log::error!("could not keep the unsaved changes: {why}");
        }
    }

    /// The window's close button, Alt+F4 or File > Exit: asks about unsaved
    /// changes, then quits.
    pub fn close(self) {
        self.run(async move {
            if !self.confirm_discard().await {
                cancel_quit_request();
                return;
            }
            self.settled.replace(true);
            // Saved, or the changes are thrown away: no copy to recover.
            if let Some(store) = self.grid.recovery.with(|v| v.clone()) {
                let _ = blocking(move || store.clear()).await;
            }
            quit();
        });
    }

    /// As [`Files::close`], with `then` in place of quitting: restarting into
    /// an update. Unsaved changes are asked about first; a cancel stops here.
    pub fn close_then(self, then: impl Future<Output = ()> + 'static) {
        self.run(async move {
            if !self.confirm_discard().await {
                return;
            }
            self.settled.replace(true);
            if let Some(store) = self.grid.recovery.with(|v| v.clone()) {
                let _ = blocking(move || store.clear()).await;
            }
            then.await;
            // It didn't restart: the workbook stays as it is.
            self.settled.replace(false);
        });
    }

    /// The recent files, the latest first.
    pub fn recent_paths(self) -> Vec<PathBuf> {
        self.recent.with(|r| r.paths.clone())
    }

    /// The window's close button.
    pub fn close_pressed(self, _reason: CloseReason) {
        self.close();
    }

    /// Asks whether to save unsaved changes first. Whether to go on.
    async fn confirm_discard(self) -> bool {
        let (dirty, name) = self.grid.model.with(|m| (m.is_dirty(), m.doc.name.clone()));
        if !dirty {
            return true;
        }
        let answer = message(format!(
            "Want to save your changes to \u{2018}{name}\u{2019}?"
        ))
        .action("save", "Save")
        .destructive("discard", "Don't Save")
        .cancel("cancel", "Cancel")
        .show(self.grid)
        .await;
        match answer {
            Some("save") => self.save_flow(false).await,
            Some("discard") => true,
            _ => false,
        }
    }

    /// Asks where to save if needed, warns about what the format loses,
    /// saves and waits for the file to be written. Whether it was saved.
    async fn save_flow(self, save_as: bool) -> bool {
        let target = self.grid.model.with(|m| m.save_target(save_as));
        let (path, format) = match target {
            SaveTarget::Path(path, format) => (path, format),
            SaveTarget::Ask { file_name, folder } => {
                let csv_first = self.grid.model.with(|m| m.doc.format.is_csv()) && save_as;
                let xlsx = FileFilter::new("Excel Workbook", ["xlsx"]);
                let csv = FileFilter::new("CSV UTF-8 (Comma delimited)", ["csv"]);
                let mut dialog = SaveDialog::new().file_name(file_name);
                dialog = if csv_first {
                    dialog.filter(csv).filter(xlsx)
                } else {
                    dialog.filter(xlsx).filter(csv)
                };
                if let Some(folder) = folder {
                    dialog = dialog.directory(folder);
                }
                let path = match pick_save_path(dialog).await {
                    Ok(Some(path)) => with_known_extension(path),
                    Ok(None) => return false,
                    Err(why) => {
                        self.alert(Alert::SaveFailed(why));
                        return false;
                    }
                };
                let format = self.grid.model.with(|m| m.format_for(&path));
                (path, format)
            }
        };
        let warnings = self.grid.model.with(|m| m.save_warnings(format));
        if !warnings.is_empty() && !self.confirm_losses(format, &path, &warnings).await {
            return false;
        }
        self.grid.update(|m| {
            m.accept_warnings(format);
            m.save_state = SaveState::Running;
        });
        self.grid.send(Input::Save {
            path: path.clone(),
            format,
        });
        let result = loop {
            if let SaveState::Done(result) = self.grid.model.with(|m| m.save_state.clone()) {
                break result;
            }
            timer(Duration::from_millis(25)).await;
        };
        self.grid.update(|m| m.save_state = SaveState::Idle);
        if result.is_ok() {
            self.remember(&path);
        }
        result.is_ok()
    }

    /// Excel's warnings before saving loses something. Whether to save.
    async fn confirm_losses(self, format: FileFormat, path: &Path, lost: &[String]) -> bool {
        let (title, body) = if format.is_csv() {
            (
                "Possible data loss".to_owned(),
                format!(
                    "Some features in your workbook might be lost if you save it as CSV. {}\n\nTo keep these features, save it as an Excel workbook (.xlsx) instead.",
                    lost.join(" ")
                ),
            )
        } else {
            // Over the opened file, the original goes; to another name it stays.
            let over_original = self
                .grid
                .model
                .with(|m| m.doc.path.as_deref() == Some(path));
            let hint = if over_original {
                "\n\nTo keep the original as it is, use Save As and choose another name."
            } else {
                ""
            };
            (
                "Some features can't be saved".to_owned(),
                format!(
                    "{} has parts {APP_NAME} can't keep yet. Saving leaves them out of {}:\n\n{}{hint}",
                    display_name(path),
                    if over_original {
                        "the file"
                    } else {
                        "the copy"
                    },
                    lost.iter()
                        .map(|l| format!("\u{2022} {l}"))
                        .collect::<Vec<_>>()
                        .join("\n")
                ),
            )
        };
        let answer = message(title)
            .text(body)
            .action("save", "Save Anyway")
            .cancel("cancel", "Cancel")
            .show(self.grid)
            .await;
        matches!(answer, Some("save"))
    }

    /// Reads `path` on a worker thread, showing how far it got, then puts
    /// it in place of the workbook. `recovered`: the name of the workbook
    /// an AutoRecover copy is of. Whether it opened.
    async fn load(self, path: PathBuf, recovered: Option<String>) -> bool {
        let name = recovered
            .as_ref()
            .map_or_else(|| display_name(&path), Clone::clone);
        self.grid.update(|m| m.opening = Some(name.clone()));
        let progress: Arc<Mutex<Option<Progress>>> = Arc::new(Mutex::new(None));
        let shared = progress.clone();
        let started = Instant::now();
        let grid = self.grid;
        let ticker = grid.spawn_task(async move {
            loop {
                timer(PROGRESS_EVERY).await;
                let seen = progress.lock().ok().and_then(|p| *p);
                // Reading the file is quick next to reading what it holds.
                let share = match seen {
                    Some(Progress::Reading(f)) => Some(f * 0.05),
                    Some(Progress::Loading(f) | Progress::Filling(f)) => Some(0.05 + f * 0.95),
                    None => None,
                };
                let text = match share {
                    Some(f) => format!("{name} ({:.0}%)", f * 100.0),
                    None => format!("{name} ({:.0} s)", started.elapsed().as_secs_f64()),
                };
                grid.update(|m| {
                    if m.opening.is_some() {
                        m.opening = Some(text);
                    }
                });
            }
        });
        let job_path = path.clone();
        // An AutoRecover copy goes away once saved: what it keeps is held
        // in memory. Other files are held open while the workbook is.
        let keep = if recovered.is_some() {
            KeepParts::InMemory
        } else {
            KeepParts::InFile
        };
        let opened = blocking(move || {
            sg_io::open_with(&job_path, keep, &mut |p| {
                if let Ok(mut slot) = shared.lock() {
                    *slot = Some(p);
                }
            })
        })
        .await;
        drop(ticker);
        let opened = opened.unwrap_or_else(|err| Err(format!("opening stopped: {err}")));
        match opened {
            Ok(opened) => {
                let is_recovered = recovered.is_some();
                self.grid.send(Input::Opened(Handoff::new(OpenedFile {
                    opened,
                    path: path.clone(),
                    recovered_name: recovered,
                })));
                if !is_recovered {
                    self.remember(&path);
                }
                true
            }
            Err(why) => {
                self.grid.send(Input::OpenFailed(why));
                if recovered.is_none() {
                    self.forget(&path);
                }
                false
            }
        }
    }

    /// Puts `path` first in the recent files.
    fn remember(self, path: &Path) {
        self.recent.with(|r| r.add(path));
        self.save_recent();
    }

    /// Takes `path` off the recent files (it couldn't be opened).
    fn forget(self, path: &Path) {
        self.recent.with(|r| r.remove(path));
        self.save_recent();
    }

    fn save_recent(self) {
        let Some(list) = recent_list() else { return };
        let recent = self.recent.with(|v| v.clone());
        drop(blocking(move || {
            if let Err(err) = recent.save(&list) {
                log::warn!("could not save the recent files: {err}");
            }
        }));
    }

    /// The workbook changed for another (New, Open): the old one's
    /// AutoRecover copy goes.
    async fn clear_recovery(self) {
        if let Some(store) = self.grid.recovery.with(|v| v.clone()) {
            let _ = blocking(move || store.clear()).await;
        }
    }

    fn alert(self, alert: Alert) {
        self.grid.update(|m| m.alerts.push_back(alert));
    }
}

/// Where the recent files are kept.
fn recent_list() -> Option<PathBuf> {
    sg_io::app_data_dir().map(|d| d.join("recent.txt"))
}

/// `path` with `.xlsx` added when it has no extension we save.
fn with_known_extension(path: PathBuf) -> PathBuf {
    if FileFormat::from_path(&path).is_some() {
        path
    } else {
        let mut name = path.into_os_string();
        name.push(".xlsx");
        PathBuf::from(name)
    }
}

/// The local path of a `file:` URL (`file:///C:/a%20b.xlsx`), as dropped
/// files come.
pub fn path_of_file_url(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    let decoded = percent_decode(rest);
    let path = match decoded.strip_prefix('/') {
        // file:///C:/x → C:\x
        Some(local) if local.as_bytes().get(1) == Some(&b':') => local.replace('/', "\\"),
        // file://server/share/x → \\server\share\x
        _ if !decoded.starts_with('/') => format!("\\\\{}", decoded.replace('/', "\\")),
        _ => decoded.replace('/', "\\"),
    };
    Some(PathBuf::from(path))
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = text.get(i + 1..i + 3)
            && let Ok(b) = u8::from_str_radix(hex, 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_urls_become_paths() {
        assert_eq!(
            path_of_file_url("file:///C:/Users/me/My%20Budget.xlsx"),
            Some(PathBuf::from(r"C:\Users\me\My Budget.xlsx"))
        );
        assert_eq!(
            path_of_file_url("file://server/share/a.csv"),
            Some(PathBuf::from(r"\\server\share\a.csv"))
        );
        assert_eq!(path_of_file_url("https://x"), None);
    }

    #[test]
    fn save_paths_get_an_extension() {
        assert_eq!(
            with_known_extension(PathBuf::from("a")),
            PathBuf::from("a.xlsx")
        );
        assert_eq!(
            with_known_extension(PathBuf::from("a.csv")),
            PathBuf::from("a.csv")
        );
        assert_eq!(
            with_known_extension(PathBuf::from("a.b")),
            PathBuf::from("a.b.xlsx")
        );
    }
}
