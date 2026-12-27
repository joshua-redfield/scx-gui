//! Settings remembered between runs, stored as a small `key=value` file.

use crate::state::{AutoTrigger, Preset, SchedMode, UiMode};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::{env, fs};

/// The user's choices that persist across launches.
pub struct Settings {
    pub minimize_to_tray: bool,
    pub ui_mode: UiMode,
    pub scheduler: String,
    pub mode: SchedMode,
    pub use_custom_args: bool,
    pub custom_args: String,
    pub auto_trigger: AutoTrigger,
    /// Power profile that turns auto-enable on.
    pub auto_profile: String,
    /// CPU governor that turns auto-enable on.
    pub auto_governor: String,
    pub auto_scheduler: String,
    pub auto_mode: SchedMode,
    pub auto_use_args: bool,
    pub auto_args: String,
    /// Saved argument presets, one `preset=` line each.
    pub presets: Vec<Preset>,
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
            auto_trigger: AutoTrigger::Off,
            auto_profile: "performance".into(),
            auto_governor: "performance".into(),
            auto_scheduler: String::new(),
            auto_mode: SchedMode::Auto,
            auto_use_args: false,
            auto_args: String::new(),
            presets: Vec::new(),
        }
    }
}

/// The user's config directory (`$XDG_CONFIG_HOME` or `~/.config`).
fn config_base() -> Option<PathBuf> {
    env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
}

/// Location of the settings file (the config directory, then `scx-gui/`).
fn config_path() -> Option<PathBuf> {
    Some(config_base()?.join("scx-gui").join("settings.conf"))
}

/// Location of the start-at-login entry in the config directory's `autostart/` folder.
fn autostart_path() -> Option<PathBuf> {
    Some(config_base()?.join("autostart").join("scx-gui.desktop"))
}

/// Whether the app is set to start at login.
pub fn autostart_enabled() -> bool {
    autostart_path().is_some_and(|p| p.exists())
}

/// Path of this program's file, even if it has been rebuilt or reinstalled since it started.
fn program_path() -> Result<PathBuf, String> {
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    if exe.exists() {
        return Ok(exe);
    }
    // Linux appends " (deleted)" once the running file is gone; its replacement has the old name.
    exe.to_str()
        .and_then(|path| path.strip_suffix(" (deleted)"))
        .map(PathBuf::from)
        .filter(|path| path.exists())
        .ok_or_else(|| "the program file was moved or removed; restart the app".into())
}

/// Adds or removes the start-at-login entry; the app then starts hidden in the tray.
pub fn set_autostart(enabled: bool) -> Result<(), String> {
    let path = autostart_path().ok_or("no config directory found")?;
    if !enabled {
        return match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        };
    }
    let exe = program_path()?;
    let exe = exe.to_string_lossy();
    // Characters that need escaping in an `Exec` line are rare in paths, so refuse them.
    if exe.chars().any(|c| matches!(c, '"' | '`' | '$' | '\\' | '%' | '\n')) {
        return Err("the program path has characters an autostart entry can't hold".into());
    }
    let exec = if exe.contains(' ') { format!("\"{exe}\"") } else { exe.to_string() };
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName=scx-gui\nComment=sched_ext scheduler manager\nExec={exec} --minimized\nTerminal=false\n"
    );
    fs::write(path, entry).map_err(|e| e.to_string())
}

/// Replaces `path` in one step, so it holds either the old contents or the new, never part of one.
fn write_atomically(path: &Path, contents: &str) -> io::Result<()> {
    // Write through a symlink (e.g. into a dotfiles folder) instead of replacing the link.
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let tmp = target.with_extension("tmp");
    let written = fs::File::create(&tmp)
        .and_then(|mut file| {
            file.write_all(contents.as_bytes())?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&tmp, &target));
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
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
                "auto_trigger" => {
                    s.auto_trigger = AutoTrigger::from_key(value).unwrap_or(s.auto_trigger);
                }
                "auto_profile" if !value.is_empty() => s.auto_profile = value.to_string(),
                "auto_governor" if !value.is_empty() => s.auto_governor = value.to_string(),
                "auto_scheduler" => s.auto_scheduler = value.to_string(),
                "auto_mode" => {
                    s.auto_mode = value.parse().map(SchedMode::from_u32).unwrap_or(s.auto_mode);
                }
                "auto_use_args" => {
                    s.auto_use_args = value.parse().unwrap_or(s.auto_use_args);
                }
                "auto_args" => s.auto_args = value.to_string(),
                "preset" => {
                    let mut fields = value.splitn(3, '\t');
                    if let (Some(scheduler), Some(name), Some(args)) =
                        (fields.next(), fields.next(), fields.next())
                    {
                        s.presets.push(Preset {
                            scheduler: scheduler.to_string(),
                            name: name.to_string(),
                            args: args.to_string(),
                        });
                    }
                }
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
        let mut contents = format!(
            "minimize_to_tray={}\nui_mode={}\nscheduler={}\nmode={}\nuse_custom_args={}\ncustom_args={}\n\
             auto_trigger={}\nauto_scheduler={}\nauto_mode={}\nauto_use_args={}\nauto_args={}\nauto_profile={}\nauto_governor={}\n",
            self.minimize_to_tray,
            self.ui_mode.label(),
            self.scheduler,
            self.mode as u32,
            self.use_custom_args,
            self.custom_args.replace(['\n', '\r'], " "),
            self.auto_trigger.key(),
            self.auto_scheduler,
            self.auto_mode as u32,
            self.auto_use_args,
            self.auto_args.replace(['\n', '\r'], " "),
            self.auto_profile,
            self.auto_governor,
        );
        for p in &self.presets {
            contents.push_str(&format!("preset={}\t{}\t{}\n", p.scheduler, p.name, p.args));
        }
        let _ = write_atomically(&path, &contents);
    }
}