use std::sync::Arc;

/// Name shown for the app in the tray.
pub const APP_NAME: &str = "sched_ext";

/// Placeholder used when no scheduler is running.
pub const NO_SCHEDULER: &str = "unknown";

/// Whether `name` (a loader's `CurrentScheduler`) refers to a running scheduler.
pub fn is_scheduler_running(name: &str) -> bool {
    !name.is_empty() && name != NO_SCHEDULER
}

/// Text shown when no scheduler is running.
pub const NO_SCHEDULER_TEXT: &str = "No scheduler running";

/// Formats the running scheduler with its mode or "custom args", or a notice when none is running.
pub fn status_text(scheduler: &str, mode: SchedMode, args: &[String]) -> String {
    if !is_scheduler_running(scheduler) {
        NO_SCHEDULER_TEXT.into()
    } else if args.is_empty() {
        format!("{scheduler} ({})", mode.label())
    } else {
        format!("{scheduler} (custom args)")
    }
}

/// Describes how the running scheduler was configured: its mode, or the arguments it was given.
pub fn mode_text(mode: SchedMode, args: &[String]) -> String {
    if args.is_empty() {
        mode.label().into()
    } else {
        format!("Custom ({})", join_args(args))
    }
}

/// Splits typed arguments as a shell would, honouring quotes and backslashes (nothing is
/// expanded). Returns `None` while a quote is unclosed or a backslash is left dangling.
pub fn split_args(input: &str) -> Option<Vec<String>> {
    let mut args = Vec::new();
    // `Some` once an argument has begun, so that `""` still counts as one.
    let mut current: Option<String> = None;
    let mut quote = None;
    let mut chars = input.chars();

    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            // Inside double quotes a backslash only escapes a quote or another backslash.
            (Some('"'), '\\') => {
                let next = chars.next()?;
                let arg = current.get_or_insert_default();
                if !matches!(next, '"' | '\\') {
                    arg.push('\\');
                }
                arg.push(next);
            }
            (Some(_), _) => current.get_or_insert_default().push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                current.get_or_insert_default();
            }
            (None, '\\') => current.get_or_insert_default().push(chars.next()?),
            (None, _) if c.is_whitespace() => args.extend(current.take()),
            (None, _) => current.get_or_insert_default().push(c),
        }
    }
    args.extend(current);
    quote.is_none().then_some(args)
}

/// The arguments `input` holds, if it is complete and not blank.
pub fn usable_args(input: &str) -> Option<Vec<String>> {
    split_args(input).filter(|args| !args.is_empty())
}

/// Joins arguments for display, quoting any that `split_args` would otherwise change.
pub fn join_args(args: &[String]) -> String {
    let quoted: Vec<String> = args
        .iter()
        .map(|arg| {
            let special = |c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '\\');
            if arg.is_empty() || arg.contains(special) {
                format!("\"{}\"", arg.replace('\\', "\\\\").replace('"', "\\\""))
            } else {
                arg.clone()
            }
        })
        .collect();
    quoted.join(" ")
}

/// What switches the auto-enabled scheduler on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoTrigger {
    Off,
    GameMode,
    PowerProfile,
    Governor,
}

impl AutoTrigger {
    pub const ALL: [Self; 4] = [Self::Off, Self::GameMode, Self::PowerProfile, Self::Governor];

    /// Name shown in the picker.
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::GameMode => "GameMode",
            Self::PowerProfile => "Power profile",
            Self::Governor => "CPU governor",
        }
    }

    /// Short name stored in the settings file.
    pub fn key(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::GameMode => "gamemode",
            Self::PowerProfile => "power_profile",
            Self::Governor => "governor",
        }
    }

    /// Finds the trigger matching a saved key.
    pub fn from_key(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.key() == value)
    }
}

impl std::fmt::Display for AutoTrigger {
    /// Displays the trigger by its label.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// Which auto-enable triggers this system can provide.
#[derive(Debug, Clone, Default)]
pub struct TriggerAvailability {
    pub gamemode: bool,
    /// Power profiles the daemon offers; empty without one.
    pub profiles: Vec<String>,
    /// CPU governors that can be selected; empty without cpufreq.
    pub governors: Vec<String>,
}

impl TriggerAvailability {
    /// Whether `trigger` can work on this system (Off always can).
    pub fn has(&self, trigger: AutoTrigger) -> bool {
        match trigger {
            AutoTrigger::Off => true,
            AutoTrigger::GameMode => self.gamemode,
            AutoTrigger::PowerProfile => !self.profiles.is_empty(),
            AutoTrigger::Governor => !self.governors.is_empty(),
        }
    }
}

/// How much detail the main window shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiMode {
    Minimal,
    Advanced,
}

impl UiMode {
    pub const ALL: [Self; 2] = [Self::Minimal, Self::Advanced];

    /// Display name of the mode, also used as the saved value.
    pub fn label(self) -> &'static str {
        match self {
            Self::Minimal => "Minimal",
            Self::Advanced => "Advanced",
        }
    }

    /// Finds the mode matching a saved label (case-insensitive).
    pub fn from_label(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|m| m.label().eq_ignore_ascii_case(value))
    }
}

impl std::fmt::Display for UiMode {
    /// Displays the mode by its label.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum SchedMode {
    Auto = 0,
    Gaming = 1,
    PowerSave = 2,
    LowLatency = 3,
    Server = 4,
}

impl SchedMode {
    pub const ALL: [Self; 5] = [
        Self::Auto,
        Self::Gaming,
        Self::PowerSave,
        Self::LowLatency,
        Self::Server,
    ];

    /// Converts the loader's numeric mode to a `SchedMode` (unknown values become Auto).
    pub fn from_u32(v: u32) -> Self {
        match v {
            1 => Self::Gaming,
            2 => Self::PowerSave,
            3 => Self::LowLatency,
            4 => Self::Server,
            _ => Self::Auto,
        }
    }

    /// Display name of the mode.
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Gaming => "Gaming",
            Self::PowerSave => "PowerSave",
            Self::LowLatency => "LowLatency",
            Self::Server => "Server",
        }
    }
}

impl std::fmt::Display for SchedMode {
    /// Displays the mode by its label.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

#[derive(Debug, Clone, Default)]
pub struct KernelExtStatus {
    pub state: String,
    pub root_ops: String,
    pub switch_all: bool,
}

#[derive(Debug, Clone)]
pub struct AppSnapshot {
    pub connected: bool,
    pub error_banner: Option<String>,
    pub current_scheduler: String,
    pub current_mode: SchedMode,
    /// Arguments the running scheduler was started with; empty when it runs a preset mode.
    pub current_args: Vec<String>,
    /// Default scheduler from the loader's config file, or "unknown" when none is set.
    pub default_scheduler: String,
    pub default_mode: SchedMode,
    pub supported_schedulers: Arc<Vec<String>>,
    pub configured_modes: Vec<SchedMode>,
    pub mode_args: Vec<(SchedMode, Vec<String>)>,
    /// The scheduler that `configured_modes` and `mode_args` were read for.
    pub inspected: Option<String>,
    pub kernel_status: KernelExtStatus,
}

impl AppSnapshot {
    /// Whether a scheduler is currently running.
    pub fn is_running(&self) -> bool {
        is_scheduler_running(&self.current_scheduler)
    }

    /// Whether the loader's config file names a default scheduler.
    pub fn has_default(&self) -> bool {
        is_scheduler_running(&self.default_scheduler)
    }
}

impl Default for AppSnapshot {
    /// Starting snapshot, before anything has been read.
    fn default() -> Self {
        Self {
            connected: false,
            error_banner: None,
            current_scheduler: NO_SCHEDULER.into(),
            current_mode: SchedMode::Auto,
            current_args: Vec::new(),
            default_scheduler: NO_SCHEDULER.into(),
            default_mode: SchedMode::Auto,
            supported_schedulers: Arc::new(Vec::new()),
            configured_modes: vec![SchedMode::Auto],
            mode_args: Vec::new(),
            inspected: None,
            kernel_status: KernelExtStatus::default(),
        }
    }
}

/// Named custom arguments saved for one scheduler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preset {
    pub scheduler: String,
    pub name: String,
    /// As typed, to be split like the args field.
    pub args: String,
}

#[derive(Debug, Clone)]
pub enum BackendCmd {
    Start { scheduler: String, mode: SchedMode },
    StartWithArgs { scheduler: String, args: Vec<String> },
    Switch { scheduler: String, mode: SchedMode },
    SwitchWithArgs { scheduler: String, args: Vec<String> },
    Stop,
    /// Stop the running scheduler and start it again as it was.
    Restart,
    /// Load the scheduler and mode set as the default in the loader's config.
    RestoreDefault,
}

impl BackendCmd {
    /// Refits a command that had to wait to what is running now; `None` if it no longer applies.
    pub fn refit(self, running: bool) -> Option<Self> {
        match self {
            Self::Start { scheduler, mode } | Self::Switch { scheduler, mode } => {
                Some(Self::launch(running, scheduler, mode))
            }
            Self::StartWithArgs { scheduler, args } | Self::SwitchWithArgs { scheduler, args } => {
                Some(Self::launch_with_args(running, scheduler, args))
            }
            Self::Stop | Self::Restart => running.then_some(self),
            Self::RestoreDefault => Some(self),
        }
    }

    /// Switch to `scheduler` if one is already running, otherwise start it.
    pub fn launch(running: bool, scheduler: String, mode: SchedMode) -> Self {
        if running {
            Self::Switch { scheduler, mode }
        } else {
            Self::Start { scheduler, mode }
        }
    }

    /// Like [`Self::launch`], with explicit scheduler arguments instead of a mode.
    pub fn launch_with_args(running: bool, scheduler: String, args: Vec<String>) -> Self {
        if running {
            Self::SwitchWithArgs { scheduler, args }
        } else {
            Self::StartWithArgs { scheduler, args }
        }
    }
}

/// What the tray service reports about the desktop's tray host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayHost {
    Online,
    /// No host; the tray registers by itself when one appears.
    Gone,
    /// A host is there but would not take the icon, so the tray has to be started again.
    Failed,
}

#[derive(Debug, Clone)]
pub enum TrayAction {
    Host(TrayHost),
    Cmd(BackendCmd),
    ToggleWindow,
    Quit,
}