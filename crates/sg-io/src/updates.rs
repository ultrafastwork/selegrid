//! What the user chose about updates, and when the app last looked for one:
//! a few `key=value` lines in `updates.txt` in the app's data folder.
//!
//! The app checks at most once a day, in the background, as Excel's Office
//! updates do. "Install updates automatically" is on unless the user turns it
//! off: an update then downloads by itself and goes in when the app quits.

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
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            automatic: true,
            skipped: None,
            last_check: None,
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
        text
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
        };
        assert!(settings.save(&file).is_ok());
        assert_eq!(UpdateSettings::load(&file), settings);
        let _ = fs::remove_dir_all(&dir);
    }
}
