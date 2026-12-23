mod dbus;
mod kernel;
mod settings;
mod state;
mod tray;

use dbus::{Instance, claim_instance, execute_cmd, fetch_snapshot, probe_triggers};
use futures_util::SinkExt;
use iced::widget::{
    button, checkbox, column, container, pick_list, radio, row, rule, text, text_editor,
    text_input,
};
use iced::theme::Mode;
use iced::{Element, Length, Subscription, Task, Theme, daemon, stream, window};
use kernel::{governor_is_performance, read_kernel_status};
use ksni::TrayMethods;
use settings::{Settings, autostart_enabled, set_autostart};
use state::{
    AppSnapshot, AutoTrigger, BackendCmd, SchedMode, TrayAction, TriggerAvailability, UiMode,
    mode_text, status_text,
};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::mpsc as tokio_mpsc;
use tray::ScxTray;

/// A channel receiver parked in a static until its subscription takes it.
type RxSlot<T> = OnceLock<Mutex<Option<tokio_mpsc::UnboundedReceiver<T>>>>;

/// Counts fetches as they start, so results can be told apart by age.
static FETCH_SEQ: AtomicU64 = AtomicU64::new(0);

/// Set when the app is launched with `--minimized` (as the start-at-login entry does).
static START_MINIMIZED: AtomicBool = AtomicBool::new(false);

static SHOW_RX: RxSlot<()> = OnceLock::new();
static TRAY_RX: RxSlot<TrayAction> = OnceLock::new();

/// Window size and minimum size that fit a page in the given interface mode.
fn window_limits(page: Page, ui_mode: UiMode) -> (iced::Size, iced::Size) {
    let ((w, h), (min_w, min_h)) = match (page, ui_mode) {
        (Page::Main, UiMode::Advanced) => ((620.0, 635.0), (620.0, 635.0)),
        (Page::Main, UiMode::Minimal) => ((620.0, 275.0), (620.0, 275.0)),
        (Page::Settings, _) => ((560.0, 370.0), (560.0, 370.0)),
        (Page::Error, _) => ((560.0, 300.0), (560.0, 300.0)),
    };
    (iced::Size::new(w, h), iced::Size::new(min_w, min_h))
}

/// Opens the main window, sized for the page and mode, and returns its id and open task.
fn open_main_window(page: Page, ui_mode: UiMode) -> (window::Id, Task<Message>) {
    let (size, min_size) = window_limits(page, ui_mode);
    let (id, task) = window::open(window::Settings {
        size,
        min_size: Some(min_size),
        max_size: Some(size),
        ..Default::default()
    });
    (id, task.discard())
}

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

/// Renders a "Label: value" row for the status card.
fn status_line(label: &str, value: impl std::fmt::Display) -> Element<'static, Message> {
    text(format!("{label}: {value}")).into()
}

/// Starts the iced daemon.
pub fn main() -> iced::Result {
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
    /// Copy the full error text to the clipboard.
    CopyError,
    UiModeSelected(UiMode),
    StartClicked,
    SwitchClicked,
    StopClicked,
    RestartClicked,
    DefaultClicked,
    RefreshClicked,
    RefreshRequested,
    TrayCmd(BackendCmd),
    ActionDone(Result<(), String>),
    SystemThemeChanged(Mode),
    /// The system's available auto-enable triggers were checked.
    TriggersProbed(TriggerAvailability),
    AutoTriggerSelected(AutoTrigger),
    AutoSchedulerSelected(String),
    AutoModeSelected(SchedMode),
    AutoToggleArgs(bool),
    AutoArgsChanged(String),
    /// The selected trigger turned on (`true`) or off (`false`).
    TriggerChanged(bool),
    /// Time to re-read the CPU governor.
    GovernorTick,
    ToggleAutostart(bool),
}

/// Which page the window is showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Main,
    Settings,
    Error,
}

/// What was running before auto-enable took over, so it can be put back.
#[derive(Debug, Clone, PartialEq)]
struct Previous {
    scheduler: String,
    mode: SchedMode,
    args: Vec<String>,
}

/// An auto-enable that is in effect: what it applied, and what it replaced.
struct AutoSession {
    /// `None` when no scheduler was running before.
    previous: Option<Previous>,
    scheduler: String,
    mode: SchedMode,
    use_args: bool,
}

/// Splits an arguments string into separate arguments.
fn split_args(input: &str) -> Vec<String> {
    input.split_whitespace().map(ToString::to_string).collect()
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
    tray_handle: Arc<Mutex<Option<ksni::Handle<ScxTray>>>>,
    system_mode: Mode,
    action_error: Option<String>,
    /// Read-only text of the error shown on the Error page.
    error_content: text_editor::Content,
    tray_ok: bool,
    auto_trigger: AutoTrigger,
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
            let (id, task) = open_main_window(Page::Main, settings.ui_mode);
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
            tray_handle,
            system_mode: Mode::None,
            action_error: None,
            error_content: text_editor::Content::new(),
            tray_ok: true,
            auto_trigger: settings.auto_trigger,
            auto_scheduler: settings.auto_scheduler,
            auto_mode: settings.auto_mode,
            auto_use_args: settings.auto_use_args,
            auto_args_input: settings.auto_args,
            trigger_state: None,
            governor_last: None,
            auto_session: None,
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
        split_args(&self.custom_args_input)
    }

    /// Whether custom args are enabled but still blank, which would launch with no flags.
    fn args_missing(&self) -> bool {
        self.use_custom_args && self.custom_args_input.trim().is_empty()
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
    fn save_settings(&self) {
        Settings {
            minimize_to_tray: self.minimize_to_tray,
            ui_mode: self.ui_mode,
            scheduler: self.selected_scheduler.clone(),
            mode: self.selected_mode,
            use_custom_args: self.use_custom_args,
            custom_args: self.custom_args_input.clone(),
            auto_trigger: self.auto_trigger,
            auto_scheduler: self.auto_scheduler.clone(),
            auto_mode: self.auto_mode,
            auto_use_args: self.auto_use_args,
            auto_args: self.auto_args_input.clone(),
        }
        .save();
    }

    /// Applies a settings change, saves the settings, and needs no follow-up task.
    fn set_and_save(&mut self, change: impl FnOnce(&mut Self)) -> Task<Message> {
        change(self);
        self.save_settings();
        Task::none()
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

    /// Opens the main window and records its id straight away.
    fn show_window(&mut self) -> Task<Message> {
        let (id, open_task) = open_main_window(Page::Main, self.ui_mode);
        // Record the id right away so a rapid second request sees the
        // window as open instead of opening another one.
        self.main_window = Some(id);
        self.page = Page::Main;
        // The poll was paused while hidden; show current values at once.
        self.snapshot.kernel_status = read_kernel_status();
        open_task
    }

    /// Resizes the open window to fit the current page and interface mode.
    fn fit_window(&self) -> Task<Message> {
        let Some(id) = self.main_window else {
            return Task::none();
        };
        let (size, min_size) = window_limits(self.page, self.ui_mode);
        // On Wayland a plain resize request is invisible to iced, but a window that is
        // outside its size limits is resized by the compositor, which iced does see.
        // So cap the window at the new size. The cap is lifted first so the minimum
        // never exceeds the maximum while the limits are being changed.
        window::set_max_size(id, None)
            .chain(window::set_min_size(id, Some(min_size)))
            .chain(window::set_max_size(id, Some(size)))
            .chain(window::resize(id, size))
    }

    /// Applies a page or mode change, resizing the window only if its size changes.
    fn change_view(&mut self, change: impl FnOnce(&mut Self)) -> Task<Message> {
        let before = window_limits(self.page, self.ui_mode);
        change(self);
        if window_limits(self.page, self.ui_mode) == before {
            Task::none()
        } else {
            self.fit_window()
        }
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
            tokio::spawn(async move {
                handle
                    .update(move |t| {
                        // Updates are spawned separately and can arrive out of order.
                        if seq < t.synced_seq {
                            return;
                        }
                        t.synced_seq = seq;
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

    /// Runs a command, then refreshes the snapshot.
    fn run_backend_cmd(&self, cmd: BackendCmd) -> Task<Message> {
        let inspected = self.inspected_scheduler();

        Task::perform(
            async move { execute_cmd(cmd).await },
            Message::ActionDone,
        )
        .chain(fetch_task(inspected))
    }

    /// Whether the selected trigger is on; `None` while its state is still unknown.
    fn trigger_wanted(&self) -> Option<bool> {
        match self.auto_trigger {
            AutoTrigger::Off => Some(false),
            _ => self.trigger_state,
        }
    }

    /// The command that applies the auto-enable choice, or `None` if the choice is incomplete.
    fn auto_apply_cmd(&self) -> Option<BackendCmd> {
        if self.auto_scheduler.is_empty() {
            return None;
        }
        let running = self.snapshot.is_running();
        if self.auto_use_args {
            let args = split_args(&self.auto_args_input);
            (!args.is_empty())
                .then(|| BackendCmd::launch_with_args(running, self.auto_scheduler.clone(), args))
        } else {
            Some(BackendCmd::launch(running, self.auto_scheduler.clone(), self.auto_mode))
        }
    }

    /// Whether the running scheduler is `scheduler` with `mode`, or with any custom args.
    fn running_is(&self, scheduler: &str, mode: SchedMode, use_args: bool) -> bool {
        let s = &self.snapshot;
        s.is_running()
            && s.current_scheduler == scheduler
            && if use_args {
                !s.current_args.is_empty()
            } else {
                s.current_args.is_empty() && s.current_mode == mode
            }
    }

    /// Whether the running scheduler is exactly what `previous` describes.
    fn running_matches(&self, previous: &Previous) -> bool {
        let s = &self.snapshot;
        s.is_running()
            && s.current_scheduler == previous.scheduler
            && s.current_args == previous.args
            && (!previous.args.is_empty() || s.current_mode == previous.mode)
    }

    /// The command that puts back what auto-enable replaced, or `None` if nothing needs doing.
    fn restore_cmd(&self, previous: Option<Previous>) -> Option<BackendCmd> {
        match previous {
            Some(p) if self.running_matches(&p) => None,
            Some(p) if p.args.is_empty() => Some(BackendCmd::launch(true, p.scheduler, p.mode)),
            Some(p) => Some(BackendCmd::launch_with_args(true, p.scheduler, p.args)),
            // Nothing was running before, so stop what auto-enable started.
            None => self.snapshot.is_running().then_some(BackendCmd::Stop),
        }
    }

    /// Starts or ends an auto-enable to match the trigger, once both it and the loader have been read.
    fn reconcile_auto(&mut self) -> Task<Message> {
        let Some(wanted) = self.trigger_wanted() else {
            return Task::none();
        };
        if !self.snapshot.connected {
            return Task::none();
        }
        match (wanted, self.auto_session.is_some()) {
            (true, false) => {
                let Some(cmd) = self.auto_apply_cmd() else {
                    return Task::none();
                };
                let already =
                    self.running_is(&self.auto_scheduler, self.auto_mode, self.auto_use_args);
                let snap = &self.snapshot;
                let previous = snap.is_running().then(|| Previous {
                    scheduler: snap.current_scheduler.clone(),
                    mode: snap.current_mode,
                    args: snap.current_args.clone(),
                });
                self.auto_session = Some(AutoSession {
                    previous,
                    scheduler: self.auto_scheduler.clone(),
                    mode: self.auto_mode,
                    use_args: self.auto_use_args,
                });
                if already { Task::none() } else { self.run_backend_cmd(cmd) }
            }
            (false, true) => {
                let Some(session) = self.auto_session.take() else {
                    return Task::none();
                };
                // If the user switched schedulers meanwhile, leave their choice alone.
                if !self.running_is(&session.scheduler, session.mode, session.use_args) {
                    return Task::none();
                }
                self.restore_cmd(session.previous)
                    .map_or_else(Task::none, |cmd| self.run_backend_cmd(cmd))
            }
            _ => Task::none(),
        }
    }

    /// One line saying what auto-enable is doing right now.
    fn auto_status(&self) -> String {
        if let Some(err) = &self.autostart_error {
            return err.clone();
        }
        if self.auto_trigger == AutoTrigger::Off {
            return "Auto-enable is off.".into();
        }
        if !self.triggers.has(self.auto_trigger) {
            return "This trigger isn't available on this system.".into();
        }
        if self.auto_scheduler.is_empty() {
            return "Choose a scheduler to enable.".into();
        }
        if self.auto_use_args && self.auto_args_input.trim().is_empty() {
            return "Enter the custom arguments to use.".into();
        }
        match (self.trigger_state, &self.auto_session) {
            (None, _) => "Checking the trigger...".into(),
            (Some(false), _) => "Waiting for the trigger.".into(),
            (Some(true), Some(_)) => format!("Trigger is on: {} is enabled.", self.auto_scheduler),
            (Some(true), None) => "Trigger is on: waiting for the loader.".into(),
        }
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
                        return iced::exit();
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
            Message::Quit => iced::exit(),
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
                let refetch = self.follow_snapshot(&snap);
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
                Task::none()
            }
            Message::SchedulerSelected(sched) => {
                self.selected_scheduler.clone_from(&sched);
                self.save_settings();
                fetch_task(Some(sched))
            }
            Message::ModeSelected(mode) => self.set_and_save(|s| s.selected_mode = mode),
            Message::ToggleCustomArgs(enabled) => {
                self.set_and_save(|s| s.use_custom_args = enabled)
            }
            Message::CustomArgsChanged(val) => self.set_and_save(|s| s.custom_args_input = val),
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
            Message::RefreshClicked | Message::RefreshRequested => {
                fetch_task(self.inspected_scheduler())
            }
            Message::ActionDone(res) => {
                self.action_error = res.err();
                Task::none()
            }
            Message::TriggersProbed(found) => {
                self.triggers = found;
                Task::none()
            }
            Message::AutoTriggerSelected(trigger) => {
                self.auto_trigger = trigger;
                // The new trigger has not reported yet; hold until it does.
                self.trigger_state = None;
                self.governor_last = None;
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
            Message::AutoSchedulerSelected(sched) => self.set_and_save(|s| s.auto_scheduler = sched),
            Message::AutoModeSelected(mode) => self.set_and_save(|s| s.auto_mode = mode),
            Message::AutoToggleArgs(on) => self.set_and_save(|s| s.auto_use_args = on),
            Message::AutoArgsChanged(val) => self.set_and_save(|s| s.auto_args_input = val),
            Message::TriggerChanged(active) => {
                self.trigger_state = Some(active);
                self.reconcile_auto()
            }
            Message::GovernorTick => {
                let now = governor_is_performance().unwrap_or(false);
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

    /// Builds the window layout for the current page.
    fn view(&self, _id: window::Id) -> Element<'_, Message> {
        match self.page {
            Page::Main => self.main_view(),
            Page::Settings => self.settings_view(),
            Page::Error => self.error_view(),
        }
    }

    /// The main page: status, scheduler controls and actions.
    fn main_view(&self) -> Element<'_, Message> {
        let mut body = column![self.header_row(), rule::horizontal(1)]
            .spacing(12)
            .padding(16);
        if self.ui_mode == UiMode::Advanced {
            body = body.push(self.status_card());
        }
        body = body.push(self.control_card());
        body.into()
    }

    /// Title row with the connection state and the Refresh / Settings buttons.
    fn header_row(&self) -> Element<'_, Message> {
        let conn_label = if self.snapshot.connected {
            text("● org.scx.Loader Connected")
        } else {
            text("● D-Bus Disconnected")
        };

        row![
            text("sched_ext Manager").size(20),
            iced::widget::Space::new().width(Length::Fill),
            conn_label,
            button("Refresh").on_press(Message::RefreshClicked),
            button("Settings").on_press(Message::OpenSettings),
        ]
        .spacing(10)
        .align_y(iced::Alignment::Center)
        .into()
    }

    /// The Live Status card (shown in Advanced mode).
    fn status_card(&self) -> Element<'_, Message> {
        container(
            column![
                text("Live Status").size(15),
                status_line(
                    "Loader Scheduler",
                    // The loader reports "unknown" when nothing is running; show "none".
                    if self.snapshot.is_running() {
                        self.snapshot.current_scheduler.as_str()
                    } else {
                        "none"
                    },
                ),
                status_line(
                    "Loader Mode",
                    mode_text(self.snapshot.current_mode, &self.snapshot.current_args),
                ),
                status_line("Kernel State", &self.snapshot.kernel_status.state),
                status_line("Kernel Root Ops", &self.snapshot.kernel_status.root_ops),
                status_line("Switch All", self.snapshot.kernel_status.switch_all),
            ]
            .spacing(4),
        )
        .padding(12)
        .width(Length::Fill)
        .into()
    }

    /// The Scheduler Control card: picker, mode or args, actions, resolved args.
    fn control_card(&self) -> Element<'_, Message> {
        let has_selection = !self.selected_scheduler.is_empty();
        let selected_option = has_selection.then_some(&self.selected_scheduler);

        let sched_picker = pick_list(
            self.snapshot.supported_schedulers.as_slice(),
            selected_option,
            Message::SchedulerSelected,
        )
        .placeholder("Select scheduler...");

        let args_or_mode: Element<'_, Message> = if self.use_custom_args {
            text_input("Required, e.g. -k -c 0", &self.custom_args_input)
                .on_input(Message::CustomArgsChanged)
                .into()
        } else {
            self.mode_radios()
        };

        // The button row stays a fixed height; errors get their own page instead of
        // growing the window, so the "View error" button only appears when needed.
        let mut actions = row![self.action_buttons(has_selection)]
            .spacing(12)
            .align_y(iced::Alignment::Center);
        if self.current_error().is_some() {
            actions = actions.push(
                button("View error")
                    .style(button::danger)
                    .on_press(Message::OpenError),
            );
        }

        let mut control_col = column![
            text("Scheduler Control").size(15),
            row![text("Scheduler:"), sched_picker]
                .spacing(10)
                .align_y(iced::Alignment::Center),
            checkbox(self.use_custom_args)
                .label("Pass custom CLI arguments instead of profile mode")
                .on_toggle(Message::ToggleCustomArgs),
            args_or_mode,
            actions,
        ]
        .spacing(8);

        if self.ui_mode == UiMode::Advanced && !self.snapshot.mode_args.is_empty() {
            control_col = control_col.push(text("Resolved Mode Arguments:").size(13));
            for (mode, args) in &self.snapshot.mode_args {
                let args_str = if args.is_empty() {
                    "(default)".to_string()
                } else {
                    args.join(" ")
                };
                control_col = control_col.push(text(format!("  {}: {}", mode.label(), args_str)));
            }
        }

        container(control_col).padding(12).width(Length::Fill).into()
    }

    /// One radio button per mode, with a `*` on modes the loader has configured.
    fn mode_radios(&self) -> Element<'_, Message> {
        SchedMode::ALL
            .iter()
            .fold(row![].spacing(10), |acc, &mode| {
                let configured = self.snapshot.configured_modes.contains(&mode);
                let label = if configured {
                    format!("{} *", mode.label())
                } else {
                    mode.label().to_string()
                };
                acc.push(radio(label, mode, Some(self.selected_mode), Message::ModeSelected))
            })
            .into()
    }

    /// The Start / Apply / Stop / Restart buttons, plus Default when the loader has one.
    fn action_buttons(&self, has_selection: bool) -> Element<'_, Message> {
        let is_running = self.snapshot.is_running();
        // Start and Apply need a scheduler, and args too when custom args are on.
        let can_launch = has_selection && !self.args_missing();

        let mut buttons = row![
            button("Start")
                .on_press_maybe((can_launch && !is_running).then_some(Message::StartClicked)),
            button("Apply")
                .on_press_maybe((can_launch && is_running).then_some(Message::SwitchClicked)),
            button("Stop").on_press_maybe(is_running.then_some(Message::StopClicked)),
            button("Restart").on_press_maybe(is_running.then_some(Message::RestartClicked)),
        ]
        .spacing(8);
        // Hidden unless the loader's config names a default scheduler.
        if self.snapshot.has_default() {
            buttons = buttons.push(
                button("Default")
                    .on_press_maybe(self.snapshot.connected.then_some(Message::DefaultClicked)),
            );
        }
        buttons.into()
    }

    /// The current error: a failed action, or the loader being unreachable.
    fn current_error(&self) -> Option<&str> {
        self.action_error
            .as_deref()
            .or(self.snapshot.error_banner.as_deref())
    }

    /// The error page: the full message in a read-only, copyable text box.
    fn error_view(&self) -> Element<'_, Message> {
        let header = row![
            button("← Back").on_press(Message::CloseError),
            text("Error").size(20),
        ]
        .spacing(10)
        .align_y(iced::Alignment::Center);

        column![
            header,
            rule::horizontal(1),
            // Read-only (edits are ignored in update); fills the page so long messages scroll.
            text_editor(&self.error_content)
                .on_action(Message::ErrorEditorAction)
                .height(Length::Fill),
            button("Copy").on_press(Message::CopyError),
        ]
        .spacing(12)
        .padding(16)
        .into()
    }

    /// The settings page: interface mode, tray and login behavior, and auto-enable.
    fn settings_view(&self) -> Element<'_, Message> {
        let header = row![
            button("← Back").on_press(Message::CloseSettings),
            text("Settings").size(20),
        ]
        .spacing(10)
        .align_y(iced::Alignment::Center);

        let ui_mode_picker = pick_list(UiMode::ALL, Some(self.ui_mode), Message::UiModeSelected);

        column![
            header,
            rule::horizontal(1),
            row![text("Interface mode:"), ui_mode_picker]
                .spacing(10)
                .align_y(iced::Alignment::Center),
            text("Minimal hides the Live Status and Resolved Mode Arguments sections.").size(13),
            checkbox(self.minimize_to_tray)
                .label("Keep running in system tray when window is closed")
                .on_toggle(Message::ToggleMinimizeToTray),
            checkbox(self.autostart)
                .label("Start at login, minimized to the tray")
                .on_toggle(Message::ToggleAutostart),
            self.auto_section(),
        ]
        .spacing(10)
        .padding(16)
        .into()
    }

    /// The auto-enable controls: when to switch, what to enable, and a status line.
    fn auto_section(&self) -> Element<'_, Message> {
        // Offer what this system can provide, plus the saved choice so it never vanishes.
        let options: Vec<AutoTrigger> = AutoTrigger::ALL
            .into_iter()
            .filter(|t| self.triggers.has(*t) || *t == self.auto_trigger)
            .collect();
        let trigger_row = row![
            text("Enable when:"),
            pick_list(options, Some(self.auto_trigger), Message::AutoTriggerSelected),
        ]
        .spacing(10)
        .align_y(iced::Alignment::Center);

        let selected = (!self.auto_scheduler.is_empty()).then_some(&self.auto_scheduler);
        let scheduler_row = row![
            text("Scheduler:"),
            pick_list(
                self.snapshot.supported_schedulers.as_slice(),
                selected,
                Message::AutoSchedulerSelected,
            )
            .placeholder("Select scheduler..."),
            checkbox(self.auto_use_args)
                .label("Custom args")
                .on_toggle(Message::AutoToggleArgs),
        ]
        .spacing(10)
        .align_y(iced::Alignment::Center);

        let args_or_mode: Element<'_, Message> = if self.auto_use_args {
            text_input("Required, e.g. -k -c 0", &self.auto_args_input)
                .on_input(Message::AutoArgsChanged)
                .into()
        } else {
            SchedMode::ALL
                .iter()
                .fold(row![].spacing(10), |acc, &mode| {
                    acc.push(radio(
                        mode.label(),
                        mode,
                        Some(self.auto_mode),
                        Message::AutoModeSelected,
                    ))
                })
                .into()
        };

        column![
            text("Auto-enable").size(15),
            trigger_row,
            scheduler_row,
            args_or_mode,
            text(self.auto_status()).size(13),
        ]
        .spacing(10)
        .into()
    }

    /// Collects the background event sources (timer, window, D-Bus, tray, theme).
    fn subscription(&self) -> Subscription<Message> {
        // The kernel status is only shown in the window, so only poll while it is open.
        let sysfs_sub = if self.main_window.is_some() {
            iced::time::every(Duration::from_secs(1)).map(|_| Message::SysfsTick)
        } else {
            Subscription::none()
        };
        let window_sub = window::close_events().map(Message::WindowClosed);
        let dbus_sub = Subscription::run(|| {
            stream::channel(16, |output| dbus::run_listener(output, Message::RefreshRequested))
        });
        let tray_sub = Subscription::run(|| {
            stream::channel(16, |output| forward_channel(&TRAY_RX, output, tray_message))
        });
        let show_sub = Subscription::run(|| {
            stream::channel(16, |output| {
                forward_channel(&SHOW_RX, output, |()| Message::ShowWindow)
            })
        });

        let theme_sub = iced::system::theme_changes().map(Message::SystemThemeChanged);

        // Only the selected trigger is watched, and it keeps running with the window hidden.
        let trigger_sub = match self.auto_trigger {
            AutoTrigger::Off => Subscription::none(),
            AutoTrigger::GameMode => Subscription::run(|| {
                stream::channel(16, |output| {
                    dbus::watch_gamemode(output, Message::TriggerChanged)
                })
            }),
            AutoTrigger::PowerProfile => Subscription::run(|| {
                stream::channel(16, |output| {
                    dbus::watch_power_profile(output, Message::TriggerChanged)
                })
            }),
            AutoTrigger::Governor => {
                iced::time::every(Duration::from_secs(1)).map(|_| Message::GovernorTick)
            }
        };

        Subscription::batch([
            sysfs_sub, window_sub, dbus_sub, tray_sub, show_sub, theme_sub, trigger_sub,
        ])
    }
}

/// Maps a tray menu action to the message that carries it.
fn tray_message(action: TrayAction) -> Message {
    // D-Bus work is handed to `update()` so the listener never blocks on it
    // and refreshes respect the scheduler currently selected in the UI.
    match action {
        TrayAction::ToggleWindow => Message::ToggleWindow,
        TrayAction::Quit => Message::Quit,
        TrayAction::Cmd(cmd) => Message::TrayCmd(cmd),
    }
}

/// Takes the receiver parked in `slot` and forwards each item to the app as a message.
async fn forward_channel<T: Send + 'static>(
    slot: &'static RxSlot<T>,
    mut output: iced::futures::channel::mpsc::Sender<Message>,
    to_message: fn(T) -> Message,
) {
    let Some(lock) = slot.get() else {
        return;
    };
    let maybe_rx = lock.lock().ok().and_then(|mut g| g.take());
    if let Some(mut rx) = maybe_rx {
        while let Some(item) = rx.recv().await {
            if output.send(to_message(item)).await.is_err() {
                break;
            }
        }
    }
}