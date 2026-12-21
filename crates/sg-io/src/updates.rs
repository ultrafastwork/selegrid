//! What the user chose about updates, and when the app last looked for one:
//! a few `key=value` lines in `updates.txt` in the app's data folder.
//!
//! The app checks at most once a day, in the background, as Excel's Office
//! updates do. "Install updates automatically" is on unless the user turns it
//! off: an update then downloads by itself and goes in when the app quits.
//!
//! The notes of the update downloaded are kept beside it ([`KeptNotes`]), so
//! the new version can say what's new the first time it runs, as VS Code
//! does.

use std::fs;
use std::io;
use std::path::Path;

/// How long after a check the next one waits: a day.
pub const CHECK_EVERY_SECS: u64 = 24 * 60 * 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateSettings {
    /// Download updates by themselves and put them in when the app quits.
    pub automatic: bool,
    /// The version the user chose to skip: no background check offers it.
    pub skipped: Option<String>,
    /// When the last check was made, in seconds since 1970.
    pub last_check: Option<u64>,
    /// The version that ran last, to see that an update went in.
    pub last_run: Option<String>,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            automatic: true,
            skipped: None,
            last_check: None,
            last_run: None,
        }
    }
}

impl UpdateSettings {
    /// The settings stored in `file`; the defaults when there are none or
    /// they can't be read (logged). Lines it doesn't know are left out.
    pub fn load(file: &Path) -> UpdateSettings {
        match fs::read_to_string(file) {
            Ok(text) => Self::parse(&text),
            Err(err) => {
                if err.kind() != io::ErrorKind::NotFound {
                    log::warn!(
                        "could not read the update settings from {}: {err}",
                        file.display()
                    );
                }
                UpdateSettings::default()
            }
        }
    }

    fn parse(text: &str) -> UpdateSettings {
        let mut settings = UpdateSettings::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "automatic" => settings.automatic = value != "false",
                "skipped" if !value.is_empty() => settings.skipped = Some(value.to_owned()),
                "last_check" => settings.last_check = value.parse().ok(),
                "last_run" if !value.is_empty() => settings.last_run = Some(value.to_owned()),
                _ => {}
            }
        }
        settings
    }

    fn text(&self) -> String {
        let mut text = format!("automatic={}\n", self.automatic);
        if let Some(version) = &self.skipped {
            text.push_str(&format!("skipped={version}\n"));
        }
        if let Some(at) = self.last_check {
            text.push_str(&format!("last_check={at}\n"));
        }
        if let Some(version) = &self.last_run {
            text.push_str(&format!("last_run={version}\n"));
        }
        text
    }

    /// Whether `running` is newer than the version that ran before it: an
    /// update went in. A version from before `last_run` was kept left only
    /// `last_check`: it ran (and checked), so this is an update too. A
    /// first run, or an older version put back, isn't.
    pub fn updated(&self, running: &str) -> bool {
        match &self.last_run {
            Some(before) => newer(running, before),
            None => self.last_check.is_some(),
        }
    }

    /// Writes the settings to `file`, making its folder if needed.
    pub fn save(&self, file: &Path) -> io::Result<()> {
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir)?;
        }
        crate::replace_file(file, self.text().as_bytes())
    }

    /// Whether a background check is due at `now` (seconds since 1970): a
    /// day after the last one, or at once if the clock went back.
    pub fn check_due(&self, now: u64) -> bool {
        self.last_check
            .is_none_or(|at| now < at || now - at >= CHECK_EVERY_SECS)
    }
}

/// Whether version `a` comes after `b`, number by number (`0.10.0` after
/// `0.9.1`). A part that isn't a number counts as 0.
pub fn newer(a: &str, b: &str) -> bool {
    let parts = |v: &str| -> Vec<u64> {
        v.trim()
            .trim_start_matches('v')
            .split(['.', '-', '+'])
            .take(3)
            .map(|p| p.parse().unwrap_or(0))
            .collect()
    };
    let (mut a, mut b) = (parts(a), parts(b));
    a.resize(3, 0);
    b.resize(3, 0);
    a > b
}

/// The notes of an update downloaded, kept for the version that runs once
/// it goes in: `version=<v>` on the first line, the notes (Markdown) after.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptNotes {
    pub version: String,
    pub notes: String,
}

impl KeptNotes {
    /// The notes kept in `file`, if any can be read.
    pub fn load(file: &Path) -> Option<KeptNotes> {
        let text = match fs::read_to_string(file) {
            Ok(text) => text,
            Err(err) => {
                if err.kind() != io::ErrorKind::NotFound {
                    log::warn!(
                        "could not read the update notes from {}: {err}",
                        file.display()
                    );
                }
                return None;
            }
        };
        let (first, notes) = text.split_once('\n').unwrap_or((text.as_str(), ""));
        let version = first.trim().strip_prefix("version=")?.trim();
        (!version.is_empty()).then(|| KeptNotes {
            version: version.to_owned(),
            notes: notes.trim().to_owned(),
        })
    }

    /// Writes them to `file`, making its folder if needed.
    pub fn save(&self, file: &Path) -> io::Result<()> {
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir)?;
        }
        let text = format!("version={}\n{}\n", self.version, self.notes.trim());
        crate::replace_file(file, text.as_bytes())
    }
}

/// Release notes (Markdown) as plain text for a message box: list marks as
/// bullets, headings, emphasis and code marks left out, links as their text.
pub fn plain_notes(markdown: &str) -> String {
    let mut out = Vec::new();
    for line in markdown.lines() {
        let trimmed = line.trim_start();
        let indent = &line[..line.len() - trimmed.len()];
        let line = if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("+ "))
        {
            format!("{indent}• {rest}")
        } else if trimmed.starts_with('#') {
            trimmed.trim_start_matches('#').trim_start().to_owned()
        } else {
            line.to_owned()
        };
        out.push(links_as_text(&line.replace("**", "").replace('`', "")));
    }
    // No more than one empty line in a row, none at the ends.
    let mut text = String::new();
    let mut empty = false;
    for line in out {
        if line.trim().is_empty() {
            empty = !text.is_empty();
            continue;
        }
        if empty {
            text.push('\n');
            empty = false;
        }
        text.push_str(line.trim_end());
        text.push('\n');
    }
    text.trim_end().to_owned()
}

/// `[text](url)` as `text`.
fn links_as_text(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(open) = rest.find('[') {
        let after = &rest[open + 1..];
        let Some(close) = after.find("](") else {
            break;
        };
        let Some(end) = after[close + 2..].find(')') else {
            break;
        };
        out.push_str(&rest[..open]);
        out.push_str(&after[..close]);
        rest = &after[close + 2 + end + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_unless_turned_off() {
        assert!(UpdateSettings::default().automatic);
        assert!(UpdateSettings::parse("").automatic);
        assert!(!UpdateSettings::parse("automatic=false\n").automatic);
        // Lines it doesn't know, and broken ones, change nothing.
        let read = UpdateSettings::parse("color=green\nlast_check=soon\nnonsense\n");
        assert_eq!(read, UpdateSettings::default());
    }

    #[test]
    fn checks_once_a_day() {
        let mut s = UpdateSettings::default();
        assert!(s.check_due(1_000));
        s.last_check = Some(1_000);
        assert!(!s.check_due(1_000 + CHECK_EVERY_SECS - 1));
        assert!(s.check_due(1_000 + CHECK_EVERY_SECS));
        // The clock went back: check rather than wait.
        assert!(s.check_due(999));
    }

    #[test]
    fn saves_and_loads() {
        let dir = std::env::temp_dir().join(format!("sg-updates-{}", std::process::id()));
        let file = dir.join("updates.txt");
        assert_eq!(UpdateSettings::load(&file), UpdateSettings::default());
        let settings = UpdateSettings {
            automatic: false,
            skipped: Some("0.3.0".to_owned()),
            last_check: Some(1_766_300_000),
            last_run: Some("0.2.1".to_owned()),
        };
        assert!(settings.save(&file).is_ok());
        assert_eq!(UpdateSettings::load(&file), settings);
        let notes = dir.join("update-notes.md");
        assert_eq!(KeptNotes::load(&notes), None);
        let kept = KeptNotes {
            version: "0.3.0".to_owned(),
            notes: "- Faster\n- A Help tab".to_owned(),
        };
        assert!(kept.save(&notes).is_ok());
        assert_eq!(KeptNotes::load(&notes), Some(kept));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn versions_compare_by_number() {
        assert!(newer("0.10.0", "0.9.1"));
        assert!(newer("0.2.1", "0.2.0"));
        assert!(newer("1.0", "0.9.9"));
        assert!(!newer("0.2.0", "0.2.0"));
        assert!(!newer("0.2.0", "0.3.0"));
        assert!(newer("v0.3.0", "0.2.9"));
    }

    #[test]
    fn an_update_is_seen_once() {
        let mut s = UpdateSettings::default();
        // The first run ever.
        assert!(!s.updated("0.3.0"));
        // A version that kept no `last_run` checked before: updated.
        s.last_check = Some(1_000);
        assert!(s.updated("0.3.0"));
        s.last_run = Some("0.3.0".to_owned());
        assert!(!s.updated("0.3.0"));
        assert!(s.updated("0.3.1"));
        // An older version put back.
        assert!(!s.updated("0.2.0"));
    }

    #[test]
    fn notes_read_as_plain_text() {
        let md = "## What's new\n\n- **Faster** scrolling\n* A [Help](https://x.y/z) tab\n\n\n  - `Ctrl+K`\nDone";
        assert_eq!(
            plain_notes(md),
            "What's new\n\n• Faster scrolling\n• A Help tab\n\n  • Ctrl+K\nDone"
        );
        assert_eq!(plain_notes("a [b] c [d](e"), "a [b] c [d](e");
    }
}
