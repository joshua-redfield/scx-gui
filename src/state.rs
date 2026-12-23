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
        format!("Custom ({})", args.join(" "))
    }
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
            Self::GameMode => "GameMode is active",
            Self::PowerProfile => "Power profile is Performance",
            Self::Governor => "CPU governor is performance",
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
#[derive(Debug, Clone, Copy, Default)]
pub struct TriggerAvailability {
    pub gamemode: bool,
    pub power_profile: bool,
    pub governor: bool,
}

impl TriggerAvailability {
    /// Whether `trigger` can work on this system (Off always can).
    pub fn has(&self, trigger: AutoTrigger) -> bool {
        match trigger {
            AutoTrigger::Off => true,
            AutoTrigger::GameMode => self.gamemode,
            AutoTrigger::PowerProfile => self.power_profile,
            AutoTrigger::Governor => self.governor,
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
            kernel_status: KernelExtStatus::default(),
        }
    }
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

#[derive(Debug, Clone)]
pub enum TrayAction {
    Cmd(BackendCmd),
    ToggleWindow,
    Quit,
}