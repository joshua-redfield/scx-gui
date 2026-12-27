mod auto;
mod presets;
mod subscriptions;
mod ui;
mod windowing;


use crate::dbus::{Instance, claim_instance, execute_cmd, fetch_snapshot, probe_triggers};
use crate::journal::read_loader_journal;
use crate::kernel::{governor_is, mismatch, read_kernel_status};
use crate::settings::{Settings, autostart_enabled, set_autostart};
use crate::state::{
    Preset, 
    AppSnapshot, AutoTrigger, BackendCmd, SchedMode, TrayAction, TriggerAvailability, UiMode,
    split_args, status_text,
};
use crate::tray::ScxTray;
use auto::AutoSession;
use iced::theme::Mode;
use iced::widget::text_editor;
use iced::{Task, Theme, daemon, window};
use ksni::TrayMethods;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use subscriptions::{SHOW_RX, TRAY_RX};
use tokio::sync::mpsc as tokio_mpsc;
use windowing::{open_main_window, window_limits};

/// Numbers tray updates, which are spawned and can arrive out of order.
static TRAY_SEQ: AtomicU64 = AtomicU64::new(1);

/// Counts fetches as they start, so results can be told apart by age.
static FETCH_SEQ: AtomicU64 = AtomicU64::new(0);

/// How long the kernel and loader must disagree before warning, to ride out switches.
const MISMATCH_GRACE: Duration = Duration::from_secs(5);

/// How long typing must pause before it is saved.
const SAVE_DELAY: Duration = Duration::from_millis(500);

/// Longest a command may take before it is reported as failed.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

/// Longest the read after a command may take.
const READBACK_TIMEOUT: Duration = Duration::from_secs(5);

/// Longest quitting waits for a command that is already running.
const QUIT_DEADLINE: Duration = Duration::from_secs(10);

/// Longest the app waits on quit for the previous scheduler to be restored.
const QUIT_RESTORE_TIMEOUT: Duration = Duration::from_secs(5);

/// Set when the app is launched with `--minimized` (as the start-at-login entry does).
static START_MINIMIZED: AtomicBool = AtomicBool::new(false);

/// Loads a fresh snapshot, with modes/args for `inspected` (or the running scheduler).
fn fetch_task(inspected: Option<String>) -> Task<Message> {
    Task::perform(
        async move {
            // Numbered when it starts: a later-started fetch always outranks an earlier one.
            let seq = FETCH_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
            (seq, fetch_snapshot(inspected.as_deref()).await)
        },
        |(seq, snap)| Message::SnapshotReceived(seq, snap),
    )
}

/// Starts the iced daemon.
pub fn run() -> iced::Result {
    START_MINIMIZED.store(std::env::args().any(|a| a == "--minimized"), Ordering::Relaxed);

    // Only one copy runs: a second launch asks the first to show its window, then exits.
    let (show_tx, show_rx) = tokio_mpsc::unbounded_channel::<()>();
    let _instance = match claim_instance(show_tx) {
        Ok(Instance::Primary(conn)) => Some(conn),
        Ok(Instance::AlreadyRunning) => return Ok(()),
        // No usable session bus: run anyway, just without the single-instance check.
        Err(_) => None,
    };
    let _ = SHOW_RX.set(Mutex::new(Some(show_rx)));

    daemon(ScxApp::new, ScxApp::update, ScxApp::view)
        .title(ScxApp::title)
        .subscription(ScxApp::subscription)
        .theme(ScxApp::theme)
        .run()
}

#[derive(Debug, Clone)]
enum Message {
    TrayReady(bool),
    WindowClosed(window::Id),
    ToggleWindow,
    ShowWindow,
    Quit,
    OpenPresets,
    ClosePresets,
    /// The scheduler whose presets the Presets page shows.
    PresetSchedulerSelected(String),
    PresetNameChanged(String),
    PresetArgsChanged(String),
    SavePreset,
    DeletePreset(String),
    /// A preset was picked for the main args field.
    PresetSelected(String),
    /// A preset was picked for the auto-enable args field.
    AutoPresetSelected(String),
    /// The height a page's content wants, for the mode it was measured in.
    ContentSized(Page, UiMode, f32),
    SnapshotReceived(u64, AppSnapshot),
    SysfsTick,
    SchedulerSelected(String),
    ModeSelected(SchedMode),
    ToggleCustomArgs(bool),
    CustomArgsChanged(String),
    ToggleMinimizeToTray(bool),
    OpenSettings,
    CloseSettings,
    /// Open the Error page with the current error.
    OpenError,
    /// Return from the Error page to the main page.
    CloseError,
    /// A cursor or selection action in the read-only error text box.
    ErrorEditorAction(text_editor::Action),
    /// Clears the failed command being shown on the error page.
    DismissError,
    /// Copy the full error text to the clipboard.
    CopyError,
    /// Open the Journal page and read the loader's journal.
    OpenJournal,
    /// Return to the page the Journal was opened from.
    CloseJournal,
    ReloadJournal,
    JournalLoaded(String),
    /// A cursor or selection action in the read-only journal text box.
    JournalEditorAction(text_editor::Action),
    CopyJournal,
    UiModeSelected(UiMode),
    StartClicked,
    SwitchClicked,
    StopClicked,
    RestartClicked,
    DefaultClicked,
    ReconnectClicked,
    /// The loader appeared or changed (`true`), or stopped (`false`).
    LoaderChanged(bool),
    TrayCmd(BackendCmd),
    /// A command finished, with the numbered state read back after it, if that answered.
    CommandDone(Result<(), String>, Option<(u64, AppSnapshot)>),
    SystemThemeChanged(Mode),
    /// The system's available auto-enable triggers were checked.
    TriggersProbed(TriggerAvailability),
    AutoTriggerSelected(AutoTrigger),
    /// The profile or governor that should turn auto-enable on was picked.
    AutoValueSelected(String),
    AutoSchedulerSelected(String),
    AutoModeSelected(SchedMode),
    AutoToggleArgs(bool),
    AutoArgsChanged(String),
    /// The selected trigger turned on (`true`) or off (`false`).
    TriggerChanged(bool),
    /// The active power profile changed (empty without a daemon).
    ProfileChanged(String),
    /// Time to re-read the CPU governor.
    GovernorTick,
    /// Time to alternate the tray icon between red and its usual color.
    BlinkTick,
    ToggleAutostart(bool),
    /// Typing paused long enough to save, unless a newer keystroke replaced this one.
    SaveDue(u64),
}

/// Which page the window is showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Main,
    Settings,
    Error,
    Journal,
    Presets,
}

struct ScxApp {
    main_window: Option<window::Id>,
    snapshot: AppSnapshot,
    /// Number of the newest fetch applied so far; older results are dropped.
    applied_fetch: u64,
    selected_scheduler: String,
    selected_mode: SchedMode,
    use_custom_args: bool,
    custom_args_input: String,
    minimize_to_tray: bool,
    ui_mode: UiMode,
    page: Page,
    /// Measured content heights, so a page seen before opens at the right size.
    heights: Vec<(Page, UiMode, f32)>,
    presets: Vec<Preset>,
    /// The Presets page form, and the page its Back button returns to.
    preset_scheduler: String,
    preset_name: String,
    preset_args: String,
    presets_back: Page,
    tray_handle: Arc<Mutex<Option<ksni::Handle<ScxTray>>>>,
    /// A kernel/loader disagreement not yet old enough to report, and when it was first seen.
    mismatch_seen: Option<(String, Instant)>,
    /// Set once the kernel has disagreed with the loader for long enough.
    kernel_warning: Option<String>,
    /// Whether the tray icon is currently in the red half of its blink.
    tray_red: bool,
    system_mode: Mode,
    action_error: Option<String>,
    /// Read-only text of the error shown on the Error page.
    error_content: text_editor::Content,
    /// Read-only text shown on the Journal page.
    journal_content: text_editor::Content,
    /// The page the Journal's Back button returns to.
    journal_back: Page,
    tray_ok: bool,
    auto_trigger: AutoTrigger,
    auto_profile: String,
    auto_governor: String,
    /// The last power profile reported while that trigger is selected.
    active_profile: Option<String>,
    auto_scheduler: String,
    auto_mode: SchedMode,
    auto_use_args: bool,
    auto_args_input: String,
    /// Whether the selected trigger is on; `None` until its watcher first reports.
    trigger_state: Option<bool>,
    /// Previous governor reading; a change must show up twice before it counts.
    governor_last: Option<bool>,
    /// Set while auto-enable has taken over from what was running.
    auto_session: Option<AutoSession>,
    /// Whether typed text is still waiting to be saved.
    unsaved: bool,
    /// Number of the newest delayed save; older ones do nothing.
    save_generation: u64,
    /// Set while a command is running, until the state it left has been read.
    busy: bool,
    /// The latest command asked for while another was running.
    pending_cmd: Option<BackendCmd>,
    /// Set once the app has started to quit.
    quitting: bool,
    /// Which triggers this system can provide.
    triggers: TriggerAvailability,
    /// Whether the start-at-login entry exists.
    autostart: bool,
    /// Why the start-at-login entry could not be changed, if it could not.
    autostart_error: Option<String>,
}

impl ScxApp {
    /// Builds the initial state and starts the tray, snapshot and theme tasks.
    fn new() -> (Self, Task<Message>) {
        let settings = Settings::load();

        let (tray_tx, tray_rx) = tokio_mpsc::unbounded_channel::<TrayAction>();
        let _ = TRAY_RX.set(Mutex::new(Some(tray_rx)));

        let tray_handle = Arc::new(Mutex::new(None));

        // Started with --minimized (at login): stay in the tray, no window.
        let (main_window, open_task) = if START_MINIMIZED.load(Ordering::Relaxed) {
            (None, Task::none())
        } else {
            let (id, task) = open_main_window(window_limits(Page::Main, settings.ui_mode));
            (Some(id), task)
        };

        let handle_slot = Arc::clone(&tray_handle);
        let init_tray = Task::perform(
            async move {
                let Ok(handle) = ScxTray::new(tray_tx).spawn().await else {
                    return false;
                };
                match handle_slot.lock() {
                    Ok(mut guard) => {
                        *guard = Some(handle);
                        true
                    }
                    Err(_) => false,
                }
            },
            Message::TrayReady,
        );

        // Load modes/args for the remembered scheduler right away, if there is one.
        let init_snap = fetch_task((!settings.scheduler.is_empty()).then(|| settings.scheduler.clone()));

        let app = Self {
            main_window,
            snapshot: AppSnapshot {
                kernel_status: read_kernel_status(),
                ..Default::default()
            },
            applied_fetch: 0,
            selected_scheduler: settings.scheduler,
            selected_mode: settings.mode,
            use_custom_args: settings.use_custom_args,
            custom_args_input: settings.custom_args,
            minimize_to_tray: settings.minimize_to_tray,
            ui_mode: settings.ui_mode,
            page: Page::Main,
            heights: Vec::new(),
            presets: settings.presets,
            preset_scheduler: String::new(),
            preset_name: String::new(),
            preset_args: String::new(),
            presets_back: Page::Main,
            tray_handle,
            mismatch_seen: None,
            kernel_warning: None,
            tray_red: false,
            system_mode: Mode::None,
            action_error: None,
            error_content: text_editor::Content::new(),
            journal_content: text_editor::Content::new(),
            journal_back: Page::Main,
            tray_ok: true,
            auto_trigger: settings.auto_trigger,
            auto_profile: settings.auto_profile,
            auto_governor: settings.auto_governor,
            active_profile: None,
            auto_scheduler: settings.auto_scheduler,
            auto_mode: settings.auto_mode,
            auto_use_args: settings.auto_use_args,
            auto_args_input: settings.auto_args,
            trigger_state: None,
            governor_last: None,
            auto_session: None,
            unsaved: false,
            save_generation: 0,
            busy: false,
            pending_cmd: None,
            quitting: false,
            triggers: TriggerAvailability::default(),
            autostart: autostart_enabled(),
            autostart_error: None,
        };

        (
            app,
            Task::batch([
                open_task,
                init_tray,
                init_snap,
                Task::perform(probe_triggers(), Message::TriggersProbed),
                iced::system::theme().map(Message::SystemThemeChanged),
            ]),
        )
    }

    /// Picks the light or dark theme from the system mode.
    fn theme(&self, _id: window::Id) -> Theme {
        match self.system_mode {
            Mode::Dark => Theme::Dark,
            _ => Theme::Light,
        }
    }

    /// Window title showing the running scheduler and mode.
    fn title(&self, _id: window::Id) -> String {
        format!(
            "scx-gui — {}",
            status_text(
                &self.snapshot.current_scheduler,
                self.snapshot.current_mode,
                &self.snapshot.current_args
            )
        )
    }

    /// Splits the custom-args text into separate arguments.
    fn parse_args(&self) -> Vec<String> {
        split_args(&self.custom_args_input).unwrap_or_default()
    }

    /// Whether custom args are enabled but blank or unfinished, so there is nothing to launch with.
    fn args_missing(&self) -> bool {
        self.use_custom_args && self.parse_args().is_empty()
    }

    /// Start or switch to the selected scheduler, with custom args if enabled.
    fn launch_cmd(&self) -> BackendCmd {
        let running = self.snapshot.is_running();
        let scheduler = self.selected_scheduler.clone();
        if self.use_custom_args {
            BackendCmd::launch_with_args(running, scheduler, self.parse_args())
        } else {
            BackendCmd::launch(running, scheduler, self.selected_mode)
        }
    }

    /// Scheduler whose modes and args should be loaded (the picked one, if any).
    fn inspected_scheduler(&self) -> Option<String> {
        (!self.selected_scheduler.is_empty()).then(|| self.selected_scheduler.clone())
    }

    /// Writes the current settings to disk.
    fn save_settings(&mut self) {
        self.unsaved = false;
        Settings {
            minimize_to_tray: self.minimize_to_tray,
            ui_mode: self.ui_mode,
            scheduler: self.selected_scheduler.clone(),
            mode: self.selected_mode,
            use_custom_args: self.use_custom_args,
            custom_args: self.custom_args_input.clone(),
            auto_trigger: self.auto_trigger,
            auto_profile: self.auto_profile.clone(),
            auto_governor: self.auto_governor.clone(),
            auto_scheduler: self.auto_scheduler.clone(),
            auto_mode: self.auto_mode,
            auto_use_args: self.auto_use_args,
            auto_args: self.auto_args_input.clone(),
            presets: self.presets.clone(),
        }
        .save();
    }

    /// Applies a settings change, saves the settings, and needs no follow-up task.
    fn set_and_save(&mut self, change: impl FnOnce(&mut Self)) -> Task<Message> {
        change(self);
        self.save_settings();
        Task::none()
    }

    /// Applies a typed change and saves it once typing pauses.
    fn set_and_save_later(&mut self, change: impl FnOnce(&mut Self)) -> Task<Message> {
        change(self);
        self.unsaved = true;
        self.save_generation += 1;
        let generation = self.save_generation;
        Task::perform(tokio::time::sleep(SAVE_DELAY), move |()| {
            Message::SaveDue(generation)
        })
    }

    /// Writes out any typed change that has not been saved yet.
    fn flush_settings(&mut self) {
        if self.unsaved {
            self.save_settings();
        }
    }

    /// Warns once the kernel and the loader have disagreed for a few seconds.
    fn check_kernel(&mut self) {
        let snap = &self.snapshot;
        // While a command runs the two are expected to differ.
        let found = if self.busy || !snap.connected {
            None
        } else {
            let loader = snap.is_running().then_some(snap.current_scheduler.as_str());
            mismatch(loader, &snap.kernel_status)
        };
        let Some(found) = found else {
            self.mismatch_seen = None;
            self.kernel_warning = None;
            return;
        };
        match &self.mismatch_seen {
            Some((seen, since)) if *seen == found => {
                if since.elapsed() >= MISMATCH_GRACE {
                    self.kernel_warning = Some(found);
                }
            }
            _ => {
                self.mismatch_seen = Some((found, Instant::now()));
                self.kernel_warning = None;
            }
        }
    }

    /// Flips the tray between red and its usual color, settling on usual once the error is gone.
    fn blink_tray(&mut self) {
        self.tray_red = !self.tray_red && self.current_error().is_some();
        let flash_red = self.tray_red;
        let handle = self.tray_handle.lock().ok().and_then(|g| g.clone());
        if let Some(handle) = handle {
            tokio::spawn(async move {
                handle.update(move |t| t.flash_red = flash_red).await;
            });
        }
    }

    /// Makes the picker follow a new snapshot; returns a scheduler to reload modes for.
    fn follow_snapshot(&mut self, snap: &AppSnapshot) -> Option<String> {
        let mut refetch: Option<String> = None;
        // A remembered scheduler may no longer be installed.
        let stale = snap.connected
            && !snap.supported_schedulers.is_empty()
            && snap.current_scheduler != self.selected_scheduler
            && !snap.supported_schedulers.contains(&self.selected_scheduler);
        if self.selected_scheduler.is_empty() || stale {
            if snap.is_running() {
                self.selected_scheduler
                    .clone_from(&snap.current_scheduler);
            } else if let Some(first) = snap.supported_schedulers.first() {
                self.selected_scheduler.clone_from(first);
            }
            self.selected_mode = snap.current_mode;
            // The modes in this snapshot were loaded for a different selection.
            if !self.selected_scheduler.is_empty() {
                refetch = Some(self.selected_scheduler.clone());
            }
        } else if snap.connected
            && snap.is_running()
            && (snap.current_scheduler != self.snapshot.current_scheduler
                || snap.current_mode != self.snapshot.current_mode)
        {
            // What is running changed (e.g. a switch made from the tray),
            // so make the picker follow it. A snapshot where nothing
            // changed leaves the user's own selection alone.
            self.selected_mode = snap.current_mode;
            if snap.current_scheduler != self.selected_scheduler {
                self.selected_scheduler
                    .clone_from(&snap.current_scheduler);
                refetch = Some(self.selected_scheduler.clone());
            }
        }
        refetch
    }

    /// Pushes a snapshot to the tray; `seq` is its fetch number, so late updates are ignored.
    fn sync_tray(&self, snap: &AppSnapshot, seq: u64) {
        let handle_opt = self.tray_handle.lock().ok().and_then(|g| g.clone());
        if let Some(handle) = handle_opt {
            let sched = snap.current_scheduler.clone();
            let mode = snap.current_mode;
            let args = snap.current_args.clone();
            let default_sched = snap.default_scheduler.clone();
            let default_mode = snap.default_mode;
            let supported = Arc::clone(&snap.supported_schedulers);
            let by_trigger = self.run_by_trigger(snap);
            let connected = snap.connected;
            let presets = self.presets.clone();
            // Two syncs can share a snapshot, so each is also numbered itself.
            let order = (seq, TRAY_SEQ.fetch_add(1, Ordering::Relaxed));
            tokio::spawn(async move {
                handle
                    .update(move |t| {
                        // Updates are spawned separately and can arrive out of order.
                        if order < t.synced {
                            return;
                        }
                        t.synced = order;
                        t.by_trigger = by_trigger;
                        t.connected = connected;
                        t.presets.clone_from(&presets);
                        t.current_scheduler.clone_from(&sched);
                        t.current_mode = mode;
                        t.current_args.clone_from(&args);
                        t.default_scheduler.clone_from(&default_sched);
                        t.default_mode = default_mode;
                        t.supported_schedulers = (*supported).clone();
                    })
                    .await;
            });
        }
    }

    /// Runs a command and then reads the state it left; one that arrives meanwhile waits.
    fn run_backend_cmd(&mut self, cmd: BackendCmd) -> Task<Message> {
        if self.quitting {
            return Task::none();
        }
        if self.busy {
            // Only the latest request matters.
            self.pending_cmd = Some(cmd);
            return Task::none();
        }
        self.busy = true;
        let inspected = self.inspected_scheduler();

        Task::perform(
            async move {
                // Both steps are bounded, so a hung loader cannot block later commands.
                let res = tokio::time::timeout(COMMAND_TIMEOUT, execute_cmd(cmd))
                    .await
                    .unwrap_or_else(|_| Err("scx_loader did not answer in time".into()));
                let seq = FETCH_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
                let snap =
                    tokio::time::timeout(READBACK_TIMEOUT, fetch_snapshot(inspected.as_deref()))
                        .await
                        .ok();
                (res, snap.map(|snap| (seq, snap)))
            },
            |(res, snap)| Message::CommandDone(res, snap),
        )
    }

    /// Takes in a finished command, then starts whatever was waiting for it.
    fn finish_command(
        &mut self,
        res: Result<(), String>,
        snap: Option<(u64, AppSnapshot)>,
    ) -> Task<Message> {
        self.action_error = res.err();
        // Applied while still busy, so auto-enable only acts once the queue is settled.
        let applied = snap.map_or_else(Task::none, |(seq, snap)| {
            self.update(Message::SnapshotReceived(seq, snap))
        });
        self.busy = false;
        if self.quitting {
            return self.restore_and_exit();
        }
        let running = self.snapshot.is_running();
        let next = match self.pending_cmd.take().and_then(|cmd| cmd.refit(running)) {
            Some(cmd) => self.run_backend_cmd(cmd),
            None => self.reconcile_auto(),
        };
        Task::batch([applied, next])
    }

    /// Starts quitting; a command still running is allowed to finish first.
    fn quit(&mut self) -> Task<Message> {
        // A second request must not cut off a restore already under way.
        if self.quitting {
            return Task::none();
        }
        self.quitting = true;
        self.flush_settings();
        self.pending_cmd = None;
        if !self.busy {
            return self.restore_and_exit();
        }
        // `finish_command` carries on from here; this only covers a command that hangs.
        Task::future(tokio::time::sleep(QUIT_DEADLINE))
            .discard()
            .chain(iced::exit())
    }

    /// Exits, first putting back what an active auto-enable replaced.
    fn restore_and_exit(&mut self) -> Task<Message> {
        // Something may have been typed while a command was finishing.
        self.flush_settings();
        let Some(cmd) = self.end_auto_session() else {
            return iced::exit();
        };
        Task::future(async move {
            // Bounded, so an unresponsive loader cannot keep the app open.
            let _ = tokio::time::timeout(QUIT_RESTORE_TIMEOUT, execute_cmd(cmd)).await;
        })
        .discard()
        .chain(iced::exit())
    }

    /// Handles every message and returns any follow-up task.
    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::TrayReady(ok) => {
                self.tray_ok = ok;
                // The first snapshot may have arrived before the tray existed.
                self.sync_tray(&self.snapshot, self.applied_fetch);
                // Started hidden but there is no tray to bring the window back: show it.
                if !ok && self.main_window.is_none() {
                    self.show_window()
                } else {
                    Task::none()
                }
            }
            Message::WindowClosed(id) => {
                // A tray "Hide" clears `main_window` before the close event
                // arrives, so only a close the user made (window still tracked)
                // can quit the app.
                if self.main_window == Some(id) {
                    self.main_window = None;
                    if !self.minimize_to_tray || !self.tray_ok {
                        return self.quit();
                    }
                }
                Task::none()
            }
            Message::ToggleWindow => {
                if let Some(id) = self.main_window {
                    self.main_window = None;
                    window::close(id)
                } else {
                    self.show_window()
                }
            }
            Message::ShowWindow => match self.main_window {
                // Already open: restore it if minimized and bring it to the front.
                Some(id) => window::minimize(id, false).chain(window::gain_focus(id)),
                None => self.show_window(),
            },
            Message::Quit => self.quit(),
            Message::OpenPresets => self.open_presets(),
            Message::ClosePresets => self.change_view(|s| s.page = s.presets_back),
            Message::PresetSchedulerSelected(sched) => {
                self.preset_scheduler = sched;
                Task::none()
            }
            Message::PresetNameChanged(name) => {
                self.preset_name = name;
                Task::none()
            }
            Message::PresetArgsChanged(args) => {
                self.preset_args = args;
                Task::none()
            }
            Message::SavePreset => {
                self.save_preset();
                Task::none()
            }
            Message::DeletePreset(name) => {
                self.delete_preset(&name);
                Task::none()
            }
            Message::PresetSelected(name) => {
                match self.picked_args(&self.selected_scheduler, &name, &self.custom_args_input) {
                    Some(args) => self.set_and_save(|s| s.custom_args_input = args),
                    None => Task::none(),
                }
            }
            Message::AutoPresetSelected(name) => {
                match self.picked_args(&self.auto_scheduler, &name, &self.auto_args_input) {
                    Some(args) => self.set_and_save(|s| s.auto_args_input = args),
                    None => Task::none(),
                }
            }
            Message::ContentSized(page, ui_mode, height) => {
                self.fit_content(page, ui_mode, height)
            }
            Message::SnapshotReceived(seq, mut snap) => {
                // A fetch that started earlier can finish later; never let it
                // overwrite a newer result.
                if seq < self.applied_fetch {
                    return Task::none();
                }
                self.applied_fetch = seq;
                // A failed fetch has no scheduler state. Keep the last known list and
                // running scheduler and mode, so the picker, title and tray don't
                // claim nothing is running just because the loader is unreachable.
                if !snap.connected {
                    snap.supported_schedulers = Arc::clone(&self.snapshot.supported_schedulers);
                    snap.current_scheduler
                        .clone_from(&self.snapshot.current_scheduler);
                    snap.current_mode = self.snapshot.current_mode;
                    snap.current_args.clone_from(&self.snapshot.current_args);
                    snap.default_scheduler
                        .clone_from(&self.snapshot.default_scheduler);
                    snap.default_mode = self.snapshot.default_mode;
                }
                // The picker may have changed while this was being read.
                let refetch = self.follow_snapshot(&snap).or_else(|| {
                    self.inspected_scheduler()
                        .filter(|s| snap.connected && snap.inspected.as_ref() != Some(s))
                });
                self.sync_tray(&snap, seq);
                self.snapshot = snap;
                let reconcile = self.reconcile_auto();
                // The modes and args in this snapshot belong to the old
                // selection, so load them for the new one.
                let reload = refetch.map_or_else(Task::none, |sched| fetch_task(Some(sched)));
                Task::batch([reload, reconcile])
            }
            Message::SysfsTick => {
                self.snapshot.kernel_status = read_kernel_status();
                self.check_kernel();
                Task::none()
            }
            Message::SchedulerSelected(sched) => {
                self.selected_scheduler.clone_from(&sched);
                self.save_settings();
                // Reading from a stopped loader would start it; Reconnect loads this later.
                if self.snapshot.connected {
                    fetch_task(Some(sched))
                } else {
                    Task::none()
                }
            }
            Message::ModeSelected(mode) => self.set_and_save(|s| s.selected_mode = mode),
            Message::ToggleCustomArgs(enabled) => {
                self.set_and_save(|s| s.use_custom_args = enabled)
            }
            Message::CustomArgsChanged(val) => {
                self.set_and_save_later(|s| s.custom_args_input = val)
            }
            Message::OpenSettings => {
                // Re-check what is installed, so a newly added trigger shows up.
                let probe = Task::perform(probe_triggers(), Message::TriggersProbed);
                Task::batch([self.change_view(|s| s.page = Page::Settings), probe])
            }
            Message::CloseSettings => self.change_view(|s| s.page = Page::Main),
            Message::OpenError => {
                // Show a copy taken now, so the text can't change while it is being read.
                let err = self.current_error().unwrap_or_default().to_owned();
                self.error_content = text_editor::Content::with_text(&err);
                self.change_view(|s| s.page = Page::Error)
            }
            Message::CloseError => self.change_view(|s| s.page = Page::Main),
            Message::ErrorEditorAction(action) => {
                // Read-only: allow selecting and scrolling, but not editing.
                if !action.is_edit() {
                    self.error_content.perform(action);
                }
                Task::none()
            }
            Message::CopyError => iced::clipboard::write(self.error_content.text()),
            Message::DismissError => {
                // The tray stops blinking by itself on its next tick.
                self.action_error = None;
                // An unreachable loader or a kernel mismatch still applies, so show that next.
                match self.current_error().map(str::to_owned) {
                    Some(err) => {
                        self.error_content = text_editor::Content::with_text(&err);
                        Task::none()
                    }
                    None => self.change_view(|s| s.page = Page::Main),
                }
            }
            Message::OpenJournal => {
                self.journal_back = self.page;
                self.journal_content = text_editor::Content::with_text("Reading the journal...");
                Task::batch([
                    self.change_view(|s| s.page = Page::Journal),
                    Task::perform(read_loader_journal(), Message::JournalLoaded),
                ])
            }
            Message::CloseJournal => self.change_view(|s| s.page = s.journal_back),
            Message::ReloadJournal => {
                Task::perform(read_loader_journal(), Message::JournalLoaded)
            }
            Message::JournalLoaded(journal) => {
                self.journal_content = text_editor::Content::with_text(&journal);
                // Newest entries are last, so start at the end.
                self.journal_content.perform(text_editor::Action::Move(
                    text_editor::Motion::DocumentEnd,
                ));
                Task::none()
            }
            Message::JournalEditorAction(action) => {
                if !action.is_edit() {
                    self.journal_content.perform(action);
                }
                Task::none()
            }
            Message::CopyJournal => iced::clipboard::write(self.journal_content.text()),
            Message::UiModeSelected(mode) => self.change_view(|s| {
                s.ui_mode = mode;
                s.save_settings();
            }),
            Message::ToggleMinimizeToTray(val) => {
                self.set_and_save(|s| s.minimize_to_tray = val)
            }
            Message::StartClicked | Message::SwitchClicked => {
                self.run_backend_cmd(self.launch_cmd())
            }
            Message::StopClicked => self.run_backend_cmd(BackendCmd::Stop),
            Message::RestartClicked => self.run_backend_cmd(BackendCmd::Restart),
            Message::DefaultClicked => self.run_backend_cmd(BackendCmd::RestoreDefault),
            Message::TrayCmd(cmd) => self.run_backend_cmd(cmd),
            Message::ReconnectClicked | Message::LoaderChanged(true) => {
                fetch_task(self.inspected_scheduler())
            }
            Message::LoaderChanged(false) => {
                // Checked against the last snapshot, before it is replaced.
                self.interrupt_auto_session();
                // Nothing is read here: any call to the loader would start it again.
                let snap = AppSnapshot {
                    error_banner: Some("scx_loader stopped. Press Reconnect to start it.".into()),
                    kernel_status: read_kernel_status(),
                    ..Default::default()
                };
                // Numbered like a fetch, so one still in flight cannot undo this.
                let seq = FETCH_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
                self.update(Message::SnapshotReceived(seq, snap))
            }
            Message::CommandDone(res, snap) => self.finish_command(res, snap),
            Message::TriggersProbed(found) => {
                self.triggers = found;
                Task::none()
            }
            Message::AutoTriggerSelected(trigger) => {
                // Picking the same one again must keep its state: its watcher won't repeat itself.
                if trigger == self.auto_trigger {
                    return Task::none();
                }
                self.auto_trigger = trigger;
                // The new trigger has not reported yet; hold until it does.
                self.trigger_state = None;
                self.governor_last = None;
                self.active_profile = None;
                // First use: start from what the main window has selected.
                if trigger != AutoTrigger::Off && self.auto_scheduler.is_empty() {
                    self.auto_scheduler.clone_from(&self.selected_scheduler);
                    self.auto_mode = self.selected_mode;
                    self.auto_use_args = self.use_custom_args;
                    self.auto_args_input.clone_from(&self.custom_args_input);
                }
                self.save_settings();
                self.reconcile_auto()
            }
            Message::AutoValueSelected(value) => {
                match self.auto_trigger {
                    AutoTrigger::PowerProfile => {
                        self.auto_profile = value;
                        // The active profile is already known, so compare right away.
                        self.trigger_state =
                            self.active_profile.as_ref().map(|p| *p == self.auto_profile);
                    }
                    AutoTrigger::Governor => {
                        self.auto_governor = value;
                        // Wait for fresh readings of the newly picked governor.
                        self.trigger_state = None;
                        self.governor_last = None;
                    }
                    AutoTrigger::Off | AutoTrigger::GameMode => return Task::none(),
                }
                self.save_settings();
                self.reconcile_auto()
            }
            Message::ProfileChanged(profile) => {
                self.trigger_state = Some(profile == self.auto_profile);
                self.active_profile = Some(profile);
                self.reconcile_auto()
            }
            Message::AutoSchedulerSelected(sched) => self.set_and_save(|s| s.auto_scheduler = sched),
            Message::AutoModeSelected(mode) => self.set_and_save(|s| s.auto_mode = mode),
            Message::AutoToggleArgs(on) => self.set_and_save(|s| s.auto_use_args = on),
            Message::AutoArgsChanged(val) => {
                self.set_and_save_later(|s| s.auto_args_input = val)
            }
            Message::SaveDue(generation) => {
                // A later keystroke has its own save on the way.
                if generation == self.save_generation {
                    self.flush_settings();
                }
                Task::none()
            }
            Message::TriggerChanged(active) => {
                self.trigger_state = Some(active);
                self.reconcile_auto()
            }
            Message::BlinkTick => {
                self.blink_tray();
                Task::none()
            }
            Message::GovernorTick => {
                let now = governor_is(&self.auto_governor).unwrap_or(false);
                // Only act on a reading that matches the one before it.
                let steady = self.governor_last == Some(now);
                self.governor_last = Some(now);
                if steady && self.trigger_state != Some(now) {
                    self.trigger_state = Some(now);
                    self.reconcile_auto()
                } else {
                    Task::none()
                }
            }
            Message::ToggleAutostart(on) => {
                match set_autostart(on) {
                    Ok(()) => {
                        self.autostart = on;
                        self.autostart_error = None;
                    }
                    Err(e) => self.autostart_error = Some(format!("Could not change autostart: {e}")),
                }
                Task::none()
            }
            Message::SystemThemeChanged(mode) => {
                // iced reports Mode::None when a freshly opened window has no theme.
                // That isn't a real preference change, so keep the last known mode.
                if mode != Mode::None {
                    self.system_mode = mode;
                }
                Task::none()
            }
        }
    }
}