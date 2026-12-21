//! Updates, through NSH's updater: a check in the background once a day, the
//! download, and the new version going in when the app quits or restarts.
//!
//! Releases are on GitHub (`ultrafastwork/selegrid`): each has `latest.json`,
//! signed with the owner's key (`nsh keygen`), and a zip of the app
//! (`scripts/release.ps1`). The app trusts only manifests signed with that
//! key, whose public half is in `nsh-updater.json`.
//!
//! Only an installed copy updates: the installer puts `nsh\app.json` and
//! `nsh\assets\nsh-updater.json` beside the program, where NSH's updater
//! looks for them. A copy run from the build folder finds none and never
//! checks.
//!
//! NSH asks about an update in a window of its own, in its colors, and
//! tells about failures in Windows' message boxes. Here it is ours: NSH hands
//! each update it finds to [`Updates::found`] ([`set_update_presenter`]),
//! and the title bar shows a button for it ("Update available", "Restart to
//! update"), as VS Code does. The HTTP is ours too ([`fetch`]), so a check
//! that finds nothing can tell "up to date" from "couldn't check".
//!
//! The update's notes are kept when it downloads; the first run of the new
//! version shows them ("Selegrid is updated to …"), and Help > What's New
//! shows them again (else the release's page).

use std::io::Read as _;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nsh_core::prelude::*;
use nsh_core::runtime::{
    UpdatePrompt, UpdatePromptOptions, UpdaterSink, prompt_for_update, set_update_presenter,
    set_updater_transport,
};
use sg_io::updates::{KeptNotes, UpdateSettings, plain_notes};

use crate::files::Files;
use crate::grid::Grid;
use crate::message::message;

/// The version that runs.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// How long after the window opens the first background check waits: the
/// app's own start comes first.
const FIRST_CHECK_AFTER: Duration = Duration::from_secs(15);
/// How often a running app sees whether a day has passed since the last
/// check.
const LOOK_EVERY: Duration = Duration::from_secs(60 * 60);

/// The folder of NSH's updater files beside the program
/// (`nsh\assets`), if this is an installed copy.
pub fn update_assets() -> Option<PathBuf> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        let dir = exe.parent()?.join("nsh").join("assets");
        dir.join(nsh_updater::CONFIG_ASSET).is_file().then_some(dir)
    })
    .clone()
}

/// The update settings' file.
fn settings_file() -> Option<PathBuf> {
    sg_io::app_data_dir().map(|dir| dir.join("updates.txt"))
}

/// The notes of the update downloaded, for the version they're about.
fn notes_file() -> Option<PathBuf> {
    sg_io::app_data_dir().map(|dir| dir.join("update-notes.md"))
}

/// The releases' page.
const RELEASES: &str = "https://github.com/ultrafastwork/selegrid/releases";

/// The page of `version`'s release.
fn release_page(version: &str) -> String {
    format!("{RELEASES}/tag/v{version}")
}

/// Keeps `version`'s notes for when it runs (none: what an older update
/// kept goes).
fn keep_notes(version: &str, notes: Option<&str>) {
    let Some(file) = notes_file() else {
        return;
    };
    let kept = KeptNotes {
        version: version.to_owned(),
        notes: notes.unwrap_or_default().to_owned(),
    };
    if let Err(err) = kept.save(&file) {
        log::warn!("could not keep the notes of {version}: {err}");
    }
}

/// The notes kept for the version that runs, as plain text.
fn notes_for_this_version() -> Option<String> {
    let kept = KeptNotes::load(&notes_file()?)?;
    let notes = plain_notes(&kept.notes);
    (kept.version == VERSION && !notes.is_empty()).then_some(notes)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

// ----- HTTP ------------------------------------------------------------------

/// What the last check read: the manifest and its signature, kept to see
/// why it offered nothing; and the last failure.
#[derive(Default)]
struct Seen {
    manifest: Option<Vec<u8>>,
    signature: Option<Vec<u8>>,
    failure: Option<String>,
}

static SEEN: Mutex<Option<Seen>> = Mutex::new(None);

fn seen<R>(f: impl FnOnce(&mut Seen) -> R) -> R {
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    f(seen.get_or_insert_with(Seen::default))
}

/// Makes NSH's updater download with [`fetch`]. Call before the window
/// opens.
pub fn use_own_http() {
    set_updater_transport(|url, from, sink| {
        let result = fetch(url, from, sink);
        if let Err(why) = &result {
            log::warn!("update download: {why}");
            seen(|s| s.failure = Some(why.clone()));
        }
        result
    });
}

/// The HTTP client: Windows' certificate store, as browsers there use it.
fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        let tls = ureq::tls::TlsConfig::builder()
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build();
        ureq::Agent::config_builder()
            .tls_config(tls)
            .http_status_as_error(false)
            .user_agent(format!("Selegrid/{VERSION}"))
            // Offsets count the file's own bytes, not a compressed stream's.
            .accept_encoding("identity")
            .timeout_connect(Some(Duration::from_secs(30)))
            .timeout_per_read(Some(Duration::from_secs(60)))
            .build()
            .into()
    })
}

/// Gets `url` from byte `from` on, as NSH's [`nsh_core::runtime::UpdaterHost::get`]
/// does: each piece to `sink` with its offset; a server that ignores the
/// range sends from 0, one that can't satisfy it (416) sends nothing.
fn fetch(url: &str, from: u64, sink: UpdaterSink<'_>) -> Result<(), String> {
    let mut request = agent().get(url);
    if from > 0 {
        request = request.header("Range", format!("bytes={from}-"));
    }
    let response = request.call().map_err(|e| format!("{url}: {e}"))?;
    let status = response.status().as_u16();
    if status == 416 {
        return Ok(());
    }
    if !(200..300).contains(&status) {
        return Err(format!("{url}: the server answered {status}"));
    }
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    let (mut at, total) = if status == 206 {
        let total = header("content-range").and_then(|r| range_total(&r));
        (from, total)
    } else {
        (0, header("content-length").and_then(|l| l.parse().ok()))
    };
    // The manifest and its signature are kept, to say why a check offered
    // nothing; archives aren't.
    let keep = url.ends_with(nsh_updater::MANIFEST) || url.ends_with(nsh_updater::SIGNATURE);
    let mut kept = Vec::new();
    let mut reader = response.into_body().into_reader();
    let mut buf = vec![0_u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("{url}: {e}"))?;
        if n == 0 {
            break;
        }
        let piece = buf.get(..n).unwrap_or_default();
        sink(at, piece, total)?;
        if keep {
            kept.extend_from_slice(piece);
        }
        at += n as u64;
    }
    if keep {
        seen(|s| {
            if url.ends_with(nsh_updater::MANIFEST) {
                s.manifest = Some(kept);
            } else {
                s.signature = Some(kept);
            }
        });
    }
    Ok(())
}

/// The whole size in a `Content-Range` header (`bytes 100-199/1234`).
fn range_total(range: &str) -> Option<u64> {
    range.rsplit_once('/')?.1.trim().parse().ok()
}

/// Why a check that offered nothing offered nothing: `None` when the app is
/// up to date, else what went wrong.
fn why_nothing(seen: &Seen) -> Option<String> {
    if let Some(failure) = &seen.failure {
        return Some(failure.clone());
    }
    let Some(manifest) = &seen.manifest else {
        return Some("the update information couldn't be read".to_owned());
    };
    let config = update_assets()
        .and_then(|dir| std::fs::read(dir.join(nsh_updater::CONFIG_ASSET)).ok())
        .map(|bytes| nsh_updater::Config::parse(&bytes));
    match config {
        Some(Ok(config)) => match config.check(
            manifest,
            seen.signature.as_deref(),
            &nsh_updater::platform(),
        ) {
            Ok(None) => None,
            // NSH offered nothing though there is something: it can't be
            // put in here.
            Ok(Some(found)) => Some(format!(
                "version {} was found but can't be installed here",
                found.version
            )),
            Err(e) => Some(e.to_string()),
        },
        Some(Err(e)) => Some(e.to_string()),
        None => Some("this copy has no update settings".to_owned()),
    }
}

// ----- The app's side -------------------------------------------------------

/// Where an update stands, as the title bar and File > Account show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    /// Nothing to show.
    Idle,
    /// The user asked; looking.
    Checking,
    /// A newer version, not taken yet.
    Available(String),
    /// Downloading it; how far, in percent, when known.
    Downloading(String, Option<u8>),
    /// Downloaded and checked: it goes in when the app quits or restarts.
    Ready(String),
}

/// What the title bar's button says in `phase`, if it shows.
pub fn button_text(phase: &Phase) -> Option<String> {
    match phase {
        Phase::Idle | Phase::Checking => None,
        Phase::Available(_) => Some("Update available".to_owned()),
        Phase::Downloading(_, Some(p)) => Some(format!("Downloading update {p}%")),
        Phase::Downloading(_, None) => Some("Downloading update".to_owned()),
        Phase::Ready(_) => Some("Restart to update".to_owned()),
    }
}

/// The percent `received` is of `total`.
fn percent(received: u64, total: Option<u64>) -> Option<u8> {
    let total = total.filter(|t| *t > 0)?;
    Some((received.min(total) * 100 / total) as u8)
}

#[derive(Clone, Copy)]
pub struct Updates {
    grid: Grid,
    files: Files,
    pub phase: Signal<Phase>,
    /// "Install updates automatically".
    pub automatic: Signal<bool>,
    /// What the last check the user asked for found, for File > Account.
    pub note: Signal<Option<String>>,
    /// The update NSH found, to download and put in.
    prompt: Stored<Option<UpdatePrompt>>,
    /// The check running was asked for (not a background one).
    asked: Stored<bool>,
    /// It was asked for from Help: what it finds shows in a box.
    tell: Stored<bool>,
    /// NSH found something during the check running.
    found_one: Stored<bool>,
    /// The running tasks, each in its own place: one may start another.
    check_task: Stored<Option<Spawned<()>>>,
    ask_task: Stored<Option<Spawned<()>>>,
    download_task: Stored<Option<Spawned<()>>>,
    /// A box that only tells (what's new, a check's outcome).
    news_task: Stored<Option<Spawned<()>>>,
    timer: Stored<Option<Spawned<()>>>,
}

impl Updates {
    pub fn new(grid: Grid, files: Files) -> Self {
        let settings = settings_file()
            .map(|file| UpdateSettings::load(&file))
            .unwrap_or_default();
        Self {
            grid,
            files,
            phase: signal(Phase::Idle),
            automatic: signal(settings.automatic),
            note: signal(None),
            prompt: stored(None),
            asked: stored(false),
            tell: stored(false),
            found_one: stored(false),
            check_task: stored(None),
            ask_task: stored(None),
            download_task: stored(None),
            news_task: stored(None),
            timer: stored(None),
        }
    }

    /// Whether this copy updates (it was installed).
    pub fn can_update(self) -> bool {
        update_assets().is_some()
    }

    fn settings(self) -> UpdateSettings {
        settings_file()
            .map(|file| UpdateSettings::load(&file))
            .unwrap_or_default()
    }

    fn change_settings(self, change: impl FnOnce(&mut UpdateSettings)) {
        let Some(file) = settings_file() else {
            return;
        };
        let mut settings = UpdateSettings::load(&file);
        change(&mut settings);
        if let Err(err) = settings.save(&file) {
            log::warn!("could not keep the update settings: {err}");
        }
    }

    /// After the first frame: the background checks, once a day.
    pub fn start(self) {
        if !self.can_update() {
            log::info!("updates: not an installed copy, no checks");
            return;
        }
        show_version_in_apps_list();
        let updated = self.settings().updated(VERSION);
        self.change_settings(|s| s.last_run = Some(VERSION.to_owned()));
        if updated {
            log::info!("updates: updated to {VERSION}");
            self.whats_new(true);
        }
        let timer = self.grid.spawn_task(async move {
            timer(FIRST_CHECK_AFTER).await;
            loop {
                let idle = self.phase.get_untracked() == Phase::Idle;
                if idle && self.settings().check_due(now()) {
                    self.check(false, false).await;
                }
                timer(LOOK_EVERY).await;
            }
        });
        self.timer.replace(Some(timer));
    }

    /// File > Account > Check for Updates.
    pub fn check_now(self) {
        if !self.can_update() {
            return;
        }
        if matches!(
            self.phase.get_untracked(),
            Phase::Checking | Phase::Downloading(..)
        ) {
            return;
        }
        let task = self
            .grid
            .spawn_task(async move { self.check(true, false).await });
        self.check_task.replace(Some(task));
    }

    /// Help > Check for Updates: as File > Account's, but what it finds
    /// shows in a box, since nothing else on the Help tab would show it.
    pub fn check_and_tell(self) {
        if !self.can_update() {
            let task = self.grid.spawn_task(async move {
                let answer = message("This copy doesn't update itself")
                    .text(format!(
                        "Only an installed copy of {APP} updates itself. You have {VERSION}; newer versions are on the releases page."
                    ))
                    .cancel("ok", "OK")
                    .action("page", "Open Releases Page")
                    .show(self.grid)
                    .await;
                if answer == Some("page") {
                    open_url(RELEASES).await;
                }
            });
            self.news_task.replace(Some(task));
            return;
        }
        match self.phase.get_untracked() {
            // Already found: ask about it as the title bar's button does.
            Phase::Available(_) | Phase::Ready(_) => self.pressed(),
            // The title bar shows how it goes.
            Phase::Checking | Phase::Downloading(..) => {}
            Phase::Idle => {
                let task = self
                    .grid
                    .spawn_task(async move { self.check(true, true).await });
                self.check_task.replace(Some(task));
            }
        }
    }

    /// What's new in the version that runs: its notes, kept when it was
    /// downloaded, else its release page. `after_update`: the first run
    /// after an update put it in, which says so.
    pub fn whats_new(self, after_update: bool) {
        let notes = notes_for_this_version();
        if notes.is_none() && !after_update {
            let task = self.grid.spawn_task(async move {
                open_url(release_page(VERSION)).await;
            });
            self.news_task.replace(Some(task));
            return;
        }
        let title = if after_update {
            format!("{APP} is updated to {VERSION}")
        } else {
            format!("What's new in {APP} {VERSION}")
        };
        let text = match notes {
            Some(notes) if after_update => format!("What's new:\n\n{notes}"),
            Some(notes) => notes,
            None => "What's new in this version is on its release page.".to_owned(),
        };
        let task = self.grid.spawn_task(async move {
            let answer = message(title)
                .text(text)
                .action("page", "View Release Page")
                .action("ok", "OK")
                .show(self.grid)
                .await;
            if answer == Some("page") {
                open_url(release_page(VERSION)).await;
            }
        });
        self.news_task.replace(Some(task));
    }

    /// Looks for a newer version. NSH hands what it finds to [`found`].
    async fn check(self, asked: bool, tell: bool) {
        self.asked.replace(asked);
        self.tell.replace(tell);
        self.found_one.replace(false);
        if asked {
            self.note.set(None);
            self.phase.set(Phase::Checking);
        }
        seen(|s| *s = Seen::default());
        set_update_presenter(move |prompt| {
            self.found(prompt.clone());
            true
        });
        // Quiet: NSH shows nothing of its own (no "up to date" box) and
        // remembers no choice; those are ours.
        prompt_for_update(UpdatePromptOptions::default().quiet(true)).await;
        self.change_settings(|s| s.last_check = Some(now()));
        if self.found_one.with(|f| *f) {
            return;
        }
        let why = seen(|s| why_nothing(s));
        match &why {
            Some(why) => log::warn!("update check: {why}"),
            None => log::info!("update check: {VERSION} is the newest"),
        }
        if asked {
            self.phase.set(Phase::Idle);
            let (title, text, note) = match why {
                None => (
                    "You're up to date",
                    format!("{APP} {VERSION} is the newest version."),
                    format!("You're up to date: {VERSION} is the newest version."),
                ),
                Some(why) => (
                    "Couldn't check for updates",
                    why.clone(),
                    format!("Couldn't check for updates: {why}"),
                ),
            };
            self.note.set(Some(note));
            if tell {
                self.tell_box(title.to_owned(), text);
            }
        }
    }

    /// A box that only tells, in its own task: another check may start
    /// while it shows.
    fn tell_box(self, title: String, text: String) {
        let task = self.grid.spawn_task(async move {
            let _ = message(title)
                .text(text)
                .action("ok", "OK")
                .show(self.grid)
                .await;
        });
        self.news_task.replace(Some(task));
    }

    /// NSH found a newer version.
    fn found(self, prompt: UpdatePrompt) {
        self.found_one.replace(true);
        let version = prompt.version.clone();
        let asked = self.asked.with(|a| *a);
        log::info!("update check: {version} is available");
        if !asked && self.settings().skipped.as_deref() == Some(version.as_str()) {
            log::info!("updates: {version} was skipped");
            return;
        }
        let automatic = self.automatic.get_untracked() && prompt.can_install;
        self.prompt.replace(Some(prompt));
        if asked {
            self.note
                .set(Some(format!("Version {version} is available.")));
        }
        if automatic {
            self.download();
        } else {
            self.phase.set(Phase::Available(version.clone()));
            if self.tell.with(|t| *t) {
                self.offer(version);
            }
        }
    }

    /// Downloads the update found and readies it to go in when the app
    /// quits.
    fn download(self) {
        let Some(prompt) = self.prompt.with(|p| p.clone()) else {
            return;
        };
        let version = prompt.version.clone();
        if !prompt.can_install {
            // Not where this copy can write: the user gets it by hand.
            let page = prompt.open_url();
            let task = self.grid.spawn_task(async move {
                page.await;
            });
            self.download_task.replace(Some(task));
            return;
        }
        self.phase.set(Phase::Downloading(version.clone(), None));
        let phase = self.phase;
        let progress = {
            let version = version.clone();
            move |received: u64, total: Option<u64>| {
                let shown = Phase::Downloading(version.clone(), percent(received, total));
                if phase.get_untracked() != shown {
                    phase.set(shown);
                }
            }
        };
        let downloaded = prompt.download(progress);
        let notes = prompt.notes.clone();
        let task = self.grid.spawn_task(async move {
            let result = match downloaded.await {
                Ok(()) => prompt.install_on_quit().await,
                Err(e) => Err(e),
            };
            match result {
                Ok(()) => {
                    log::info!("updates: {version} goes in when the app quits");
                    keep_notes(&version, notes.as_deref());
                    self.phase.set(Phase::Ready(version));
                }
                Err(why) => {
                    log::warn!("updates: could not get {version}: {why}");
                    self.phase.set(Phase::Available(version.clone()));
                    if self.asked.with(|a| *a) {
                        let _ = message(format!("Couldn't download {APP} {version}"))
                            .text(why)
                            .action("ok", "OK")
                            .show(self.grid)
                            .await;
                    }
                }
            }
        });
        self.download_task.replace(Some(task));
    }

    /// The title bar's button.
    pub fn pressed(self) {
        match self.phase.get_untracked() {
            Phase::Available(version) => self.offer(version),
            Phase::Ready(version) => self.offer_restart(version),
            Phase::Idle | Phase::Checking | Phase::Downloading(..) => {}
        }
    }

    /// Asks about the version found: install it, skip it, or later.
    fn offer(self, version: String) {
        let notes = self
            .prompt
            .with(|p| p.as_ref().and_then(|p| p.notes.clone()))
            .unwrap_or_default();
        let mut text = format!("You have {VERSION}.");
        let notes = notes.trim();
        if !notes.is_empty() {
            text.push_str("\n\n");
            text.push_str(notes);
        }
        let task = self.grid.spawn_task(async move {
            let answer = message(format!("{APP} {version} is available"))
                .text(text)
                .action("skip", "Skip This Version")
                .cancel("later", "Later")
                .action("install", "Download and Install")
                .show(self.grid)
                .await;
            match answer {
                Some("install") => {
                    self.asked.replace(true);
                    self.download();
                }
                Some("skip") => {
                    self.change_settings(|s| s.skipped = Some(version));
                    self.phase.set(Phase::Idle);
                }
                _ => {}
            }
        });
        self.ask_task.replace(Some(task));
    }

    /// Asks whether to restart into the update now.
    fn offer_restart(self, version: String) {
        let task = self.grid.spawn_task(async move {
            let answer = message(format!("Restart {APP} to finish updating?"))
                .text(format!(
                    "{APP} {version} is ready. It goes in when {APP} restarts, or the next time you close it."
                ))
                .cancel("later", "Later")
                .action("restart", "Restart Now")
                .show(self.grid)
                .await;
            if answer == Some("restart") {
                self.restart();
            }
        });
        self.ask_task.replace(Some(task));
    }

    /// Closes the workbook (asking about unsaved changes) and restarts
    /// into the update.
    fn restart(self) {
        let Some(prompt) = self.prompt.with(|p| p.clone()) else {
            return;
        };
        let grid = self.grid;
        self.files.close_then(async move {
            if let Err(why) = prompt.install_and_restart().await {
                log::warn!("updates: could not restart into the update: {why}");
                let _ = message(format!("Couldn't restart {APP}"))
                    .text(format!(
                        "{why}\n\nThe update goes in the next time you close {APP}."
                    ))
                    .action("ok", "OK")
                    .show(grid)
                    .await;
            }
        });
    }

    /// File > Account's "Install updates automatically".
    pub fn set_automatic(self, on: bool) {
        self.automatic.set(on);
        self.change_settings(|s| s.automatic = on);
    }
}

const APP: &str = crate::document::APP_NAME;

/// Settings > Apps shows the version the installer wrote; an update changes
/// the program, so it writes its own (`DisplayVersion` of the installer's
/// key, for this user). On a worker thread, with Windows' `reg`: the
/// workspace allows no `unsafe`.
fn show_version_in_apps_list() {
    std::thread::spawn(|| {
        use std::os::windows::process::CommandExt as _;
        use std::process::Command;
        /// No console window flashes up.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\{6E0C2B5B-3F0E-4C57-9C0B-5A4F3D7F2E11}_is1";
        let query = Command::new("reg")
            .args(["query", KEY, "/v", "DisplayVersion"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        let Ok(query) = query else { return };
        if !query.status.success() {
            // Not installed by our installer for this user.
            return;
        }
        let shown = String::from_utf8_lossy(&query.stdout);
        if shown_version(&shown) == Some(VERSION) {
            return;
        }
        let written = Command::new("reg")
            .args([
                "add",
                KEY,
                "/v",
                "DisplayVersion",
                "/t",
                "REG_SZ",
                "/d",
                VERSION,
                "/f",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        match written {
            Ok(s) if s.success() => log::info!("updates: Settings > Apps now shows {VERSION}"),
            other => log::warn!("updates: could not show {VERSION} in Settings > Apps: {other:?}"),
        }
    });
}

/// The version in `reg query`'s answer (`    DisplayVersion    REG_SZ    0.2.0`).
fn shown_version(answer: &str) -> Option<&str> {
    answer
        .lines()
        .find(|l| l.trim_start().starts_with("DisplayVersion"))?
        .split_whitespace()
        .nth(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_button_says_where_the_update_is() {
        assert_eq!(button_text(&Phase::Idle), None);
        assert_eq!(button_text(&Phase::Checking), None);
        assert_eq!(
            button_text(&Phase::Available("0.3.0".into())).as_deref(),
            Some("Update available")
        );
        assert_eq!(
            button_text(&Phase::Downloading("0.3.0".into(), Some(42))).as_deref(),
            Some("Downloading update 42%")
        );
        assert_eq!(
            button_text(&Phase::Ready("0.3.0".into())).as_deref(),
            Some("Restart to update")
        );
    }

    #[test]
    fn percents_and_ranges() {
        assert_eq!(percent(50, Some(200)), Some(25));
        assert_eq!(percent(300, Some(200)), Some(100));
        assert_eq!(percent(5, None), None);
        assert_eq!(percent(5, Some(0)), None);
        assert_eq!(range_total("bytes 100-199/1234"), Some(1234));
        assert_eq!(range_total("bytes 100-199/*"), None);
    }

    #[test]
    fn reads_the_version_reg_shows() {
        let answer = "\r\nHKEY_CURRENT_USER\\Software\\...\\{X}_is1\r\n    DisplayVersion    REG_SZ    0.2.0\r\n\r\n";
        assert_eq!(shown_version(answer), Some("0.2.0"));
        assert_eq!(shown_version("nothing"), None);
    }

    #[test]
    fn a_check_without_settings_says_so() {
        let failed = Seen {
            failure: Some("offline".into()),
            ..Seen::default()
        };
        assert_eq!(why_nothing(&failed).as_deref(), Some("offline"));
        // A test build isn't installed: no settings to check against.
        let read = Seen {
            manifest: Some(b"{}".to_vec()),
            ..Seen::default()
        };
        assert!(why_nothing(&read).is_some());
    }

    /// An installed copy's settings (as `scripts/app-folder.ps1` writes
    /// them) take a manifest only when it's signed with the release key.
    #[test]
    fn only_manifests_signed_with_our_key_are_taken() {
        let nsh = include_str!("../nsh.json");
        let key = nsh
            .split("\"publicKey\": \"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .expect("nsh.json names the public key");
        let config = format!(
            r#"{{"id":"dev.selegrid.app","version":"0.1.0","name":"Selegrid","github":"ultrafastwork/selegrid","publicKey":"{key}"}}"#
        );
        let config = nsh_updater::Config::parse(config.as_bytes()).unwrap();
        assert_eq!(
            config.manifest_url(),
            "https://github.com/ultrafastwork/selegrid/releases/latest/download/latest.json"
        );
        let manifest = br#"{"id":"dev.selegrid.app","version":"0.2.0","platforms":{"windows-x86_64":{"url":"Selegrid-0.2.0-windows-x86_64.zip","sha256":"00","size":1}}}"#;
        // Someone else's key, and none.
        let theirs = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
        let signature = nsh_updater::sign(theirs, manifest).unwrap();
        assert!(
            config
                .check(manifest, Some(signature.as_bytes()), "windows-x86_64")
                .is_err()
        );
        assert!(config.check(manifest, None, "windows-x86_64").is_err());
        let seen = Seen {
            manifest: Some(manifest.to_vec()),
            signature: Some(signature.into_bytes()),
            failure: None,
        };
        assert!(why_nothing(&seen).is_some());
    }

    /// `nsh update-manifest` takes the version from `nsh.json`: it must be
    /// the program's.
    #[test]
    fn nsh_json_has_the_programs_version() {
        let json = include_str!("../nsh.json");
        assert!(
            json.contains(&format!("\"version\": \"{VERSION}\"")),
            "nsh.json's version isn't {VERSION}"
        );
    }
}
