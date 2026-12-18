//! Settings remembered between runs, stored as a small `key=value` file.

use crate::state::{SchedMode, UiMode};
use std::{env, fs, path::PathBuf};

/// The user's choices that persist across launches.
pub struct Settings {
    pub minimize_to_tray: bool,
    pub ui_mode: UiMode,
    pub scheduler: String,
    pub mode: SchedMode,
    pub use_custom_args: bool,
    pub custom_args: String,
}

impl Default for Settings {
    /// Values used on first run, or when the file is missing.
    fn default() -> Self {
        Self {
            minimize_to_tray: true,
            ui_mode: UiMode::Advanced,
            scheduler: String::new(),
            mode: SchedMode::Auto,
            use_custom_args: false,
            custom_args: String::new(),
        }
    }
}

/// Location of the settings file (`$XDG_CONFIG_HOME` or `~/.config`, then `scx-gui/`).
fn config_path() -> Option<PathBuf> {
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("scx-gui").join("settings.conf"))
}

impl Settings {
    /// Reads the settings file, using defaults for anything missing or invalid.
    pub fn load() -> Self {
        let mut s = Self::default();
        let Some(path) = config_path() else {
            return s;
        };
        let Ok(text) = fs::read_to_string(path) else {
            return s;
        };

        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "minimize_to_tray" => {
                    s.minimize_to_tray = value.parse().unwrap_or(s.minimize_to_tray);
                }
                "ui_mode" => s.ui_mode = UiMode::from_label(value).unwrap_or(s.ui_mode),
                "scheduler" => s.scheduler = value.to_string(),
                "mode" => {
                    s.mode = value.parse().map(SchedMode::from_u32).unwrap_or(s.mode);
                }
                "use_custom_args" => {
                    s.use_custom_args = value.parse().unwrap_or(s.use_custom_args);
                }
                "custom_args" => s.custom_args = value.to_string(),
                _ => {}
            }
        }
        s
    }

    /// Writes the settings file, ignoring errors (losing a setting is harmless).
    pub fn save(&self) {
        let Some(path) = config_path() else {
            return;
        };
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let contents = format!(
            "minimize_to_tray={}\nui_mode={}\nscheduler={}\nmode={}\nuse_custom_args={}\ncustom_args={}\n",
            self.minimize_to_tray,
            self.ui_mode.label(),
            self.scheduler,
            self.mode as u32,
            self.use_custom_args,
            self.custom_args.replace(['\n', '\r'], " "),
        );
        let _ = fs::write(path, contents);
    }
}