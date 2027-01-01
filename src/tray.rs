use crate::state::{
    APP_NAME, BackendCmd, NO_SCHEDULER, NO_SCHEDULER_TEXT, Preset, SchedMode, TrayAction,
    TrayHost, is_scheduler_running, split_args, status_text,
};
use ksni::Icon;
use ksni::menu::*;
use tokio::sync::mpsc::UnboundedSender;

pub struct ScxTray {
    pub current_scheduler: String,
    pub current_mode: SchedMode,
    /// Arguments the running scheduler was started with; empty for a preset mode.
    pub current_args: Vec<String>,
    /// Default scheduler from the loader's config, or "unknown" when none is set.
    pub default_scheduler: String,
    pub default_mode: SchedMode,
    pub supported_schedulers: Vec<String>,
    /// Whether the loader answered the last read.
    pub connected: bool,
    /// Saved argument presets, sorted by scheduler and name.
    pub presets: Vec<Preset>,
    /// Set on every other blink while there is an error, to turn the icon red.
    pub flash_red: bool,
    /// Whether an auto-enable trigger is what has the scheduler running.
    pub by_trigger: bool,
    /// Snapshot and update numbers of the newest sync applied; older ones are ignored.
    pub synced: (u64, u64),
    action_tx: UnboundedSender<TrayAction>,
}

impl std::fmt::Debug for ScxTray {
    /// Debug output for the tray, leaving out the channel sender.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScxTray")
            .field("current_scheduler", &self.current_scheduler)
            .field("current_mode", &self.current_mode)
            .finish()
    }
}

impl ScxTray {
    /// Creates the tray in its initial "nothing running" state.
    pub fn new(action_tx: UnboundedSender<TrayAction>) -> Self {
        Self {
            current_scheduler: NO_SCHEDULER.into(),
            current_mode: SchedMode::Auto,
            current_args: Vec::new(),
            default_scheduler: NO_SCHEDULER.into(),
            default_mode: SchedMode::Auto,
            supported_schedulers: Vec::new(),
            connected: false,
            presets: Vec::new(),
            flash_red: false,
            by_trigger: false,
            synced: (0, 0),
            action_tx,
        }
    }

    /// Whether a scheduler is currently running.
    fn has_active_scheduler(&self) -> bool {
        is_scheduler_running(&self.current_scheduler)
    }

    /// Whether the loader's config names a default scheduler.
    fn has_default(&self) -> bool {
        is_scheduler_running(&self.default_scheduler)
    }

    /// Sends an action to the app.
    fn send(&self, action: TrayAction) {
        let _ = self.action_tx.send(action);
    }

    /// Builds a 24x24 ARGB32 icon (network byte order: [A, R, G, B] per pixel).
    fn build_icon_pixmap(&self) -> Vec<Icon> {
        const SIZE: i32 = 24;
        let active = self.has_active_scheduler();

        // Accent color: bright blue when a trigger is running the scheduler, emerald green
        // when otherwise active, slate blue-gray when idle/unknown
        let (accent_r, accent_g, accent_b) = if self.flash_red {
            (235_u8, 60_u8, 60_u8)
        } else if active && self.by_trigger {
            (45_u8, 135_u8, 255_u8)
        } else if active {
            (72_u8, 204_u8, 128_u8)
        } else {
            (130_u8, 155_u8, 195_u8)
        };
        let (body_r, body_g, body_b) = (32_u8, 37_u8, 46_u8);
        let (pin_r, pin_g, pin_b) = (195_u8, 206_u8, 224_u8);

        let mut data = Vec::with_capacity((SIZE * SIZE * 4) as usize);

        for y in 0..SIZE {
            for x in 0..SIZE {
                let is_pin = (x == 6 || x == 11 || x == 16) && (y == 1 || y == 2 || y == 21 || y == 22)
                    || (y == 6 || y == 11 || y == 16) && (x == 1 || x == 2 || x == 21 || x == 22);

                let in_chip = (4..=19).contains(&x) && (4..=19).contains(&y);
                let in_core = (8..=15).contains(&x) && (8..=15).contains(&y);

                let (a, r, g, b) = if is_pin {
                    (255, pin_r, pin_g, pin_b)
                } else if in_core {
                    (255, accent_r, accent_g, accent_b)
                } else if in_chip {
                    (255, body_r, body_g, body_b)
                } else {
                    (0, 0, 0, 0)
                };

                // StatusNotifierItem expects ARGB32 in network byte order
                data.push(a);
                data.push(r);
                data.push(g);
                data.push(b);
            }
        }

        vec![Icon {
            width: SIZE,
            height: SIZE,
            data,
        }]
    }
}

impl ksni::Tray for ScxTray {
    /// Identifier the tray registers with the host.
    fn id(&self) -> String {
        "org.scx.Gui".into()
    }

    /// Theme icon name, chosen by whether a scheduler is running.
    fn icon_name(&self) -> String {
        if self.has_active_scheduler() {
            "preferences-system-performance".into()
        } else {
            "cpu".into()
        }
    }

    /// Custom pixel icon (see `build_icon_pixmap`).
    fn icon_pixmap(&self) -> Vec<Icon> {
        self.build_icon_pixmap()
    }

    /// Tray title (just the app name).
    fn title(&self) -> String {
        // Just the app name: the live status goes in `tool_tip()`, and hosts
        // show both, so repeating it here would duplicate it.
        APP_NAME.into()
    }

    /// Hover text showing the running scheduler and mode.
    fn tool_tip(&self) -> ksni::ToolTip {
        // Hosts that show a tooltip read this property (and ksni announces
        // changes to it); relying on the title fallback can leave it stale.
        ksni::ToolTip {
            title: APP_NAME.into(),
            description: status_text(&self.current_scheduler, self.current_mode, &self.current_args),
            ..Default::default()
        }
    }

    /// A tray host has appeared after being away.
    fn watcher_online(&self) {
        self.send(TrayAction::Host(TrayHost::Online));
    }

    /// There is no tray host, or it refused the icon. Returning true keeps the service running.
    fn watcher_offline(&self, reason: ksni::OfflineReason) -> bool {
        let host = match reason {
            ksni::OfflineReason::No
            | ksni::OfflineReason::Error(ksni::Error::Watcher(zbus::fdo::Error::ServiceUnknown(
                _,
            ))) => TrayHost::Gone,
            _ => TrayHost::Failed,
        };
        self.send(TrayAction::Host(host));
        true
    }

    /// Left-clicking the tray icon toggles the window.
    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(TrayAction::ToggleWindow);
    }

    /// Builds the right-click menu.
    fn menu(&self) -> Vec<MenuItem<Self>> {
        let active_sched = self.current_scheduler.clone();
        let has_active = self.has_active_scheduler();
        let active_label = if has_active {
            format!("Active: {active_sched}")
        } else {
            NO_SCHEDULER_TEXT.to_string()
        };

        let mode_items: Vec<MenuItem<Self>> = SchedMode::ALL
            .iter()
            .map(|&mode| {
                let sched_clone = active_sched.clone();
                CheckmarkItem {
                    label: mode.label().into(),
                    checked: has_active && self.current_args.is_empty() && self.current_mode == mode,
                    enabled: has_active,
                    activate: Box::new(move |this: &mut Self| {
                        this.send(TrayAction::Cmd(BackendCmd::Switch {
                            scheduler: sched_clone.clone(),
                            mode,
                        }));
                    }),
                    ..Default::default()
                }
                .into()
            })
            .collect();

        let sched_items: Vec<MenuItem<Self>> = self
            .supported_schedulers
            .iter()
            .map(|sched| {
                let sched_name = sched.clone();
                let is_running = self.current_scheduler == sched_name;
                CheckmarkItem {
                    label: sched_name.clone(),
                    checked: is_running,
                    activate: Box::new(move |this: &mut Self| {
                        // Already running: relaunching it would drop any custom arguments.
                        if this.connected && this.current_scheduler == sched_name {
                            return;
                        }
                        let cmd = BackendCmd::launch(
                            this.has_active_scheduler(),
                            sched_name.clone(),
                            this.current_mode,
                        );
                        this.send(TrayAction::Cmd(cmd));
                    }),
                    ..Default::default()
                }
                .into()
            })
            .collect();

        let preset_items: Vec<MenuItem<Self>> = self
            .presets
            .iter()
            .filter(|p| self.supported_schedulers.contains(&p.scheduler))
            .map(|preset| {
                let scheduler = preset.scheduler.clone();
                let args = split_args(&preset.args).unwrap_or_default();
                CheckmarkItem {
                    // A lone underscore would be taken as a keyboard shortcut marker.
                    label: format!("{}: {}", preset.scheduler, preset.name).replace('_', "__"),
                    checked: self.current_scheduler == scheduler && self.current_args == args,
                    enabled: !args.is_empty(),
                    activate: Box::new(move |this: &mut Self| {
                        let cmd = BackendCmd::launch_with_args(
                            this.has_active_scheduler(),
                            scheduler.clone(),
                            args.clone(),
                        );
                        this.send(TrayAction::Cmd(cmd));
                    }),
                    ..Default::default()
                }
                .into()
            })
            .collect();

        let mut items: Vec<MenuItem<Self>> = vec![
            StandardItem {
                label: active_label,
                enabled: false,
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            SubMenu {
                label: "Schedulers".into(),
                submenu: sched_items,
                ..Default::default()
            }
            .into(),
            SubMenu {
                label: "Mode".into(),
                submenu: mode_items,
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Stop Scheduler".into(),
                enabled: has_active,
                activate: Box::new(|this: &mut Self| {
                    this.send(TrayAction::Cmd(BackendCmd::Stop));
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Restart Scheduler".into(),
                enabled: has_active,
                activate: Box::new(|this: &mut Self| {
                    this.send(TrayAction::Cmd(BackendCmd::Restart));
                }),
                ..Default::default()
            }
            .into(),
        ];

        // Sits with the other pickers, after Mode, once there is something to pick.
        if !preset_items.is_empty() {
            items.insert(
                4,
                SubMenu {
                    label: "Presets".into(),
                    submenu: preset_items,
                    ..Default::default()
                }
                .into(),
            );
        }

        // Only offered when the loader's config actually names a default.
        if self.has_default() {
            items.push(
                StandardItem {
                    label: format!(
                        "Load Default: {} ({})",
                        self.default_scheduler,
                        self.default_mode.label()
                    ),
                    activate: Box::new(|this: &mut Self| {
                        this.send(TrayAction::Cmd(BackendCmd::RestoreDefault));
                    }),
                    ..Default::default()
                }
                .into(),
            );
        }

        items.extend([
            MenuItem::Separator,
            StandardItem {
                label: "Show / Hide Window".into(),
                activate: Box::new(|this: &mut Self| {
                    this.send(TrayAction::ToggleWindow);
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Quit".into(),
                icon_name: "application-exit".into(),
                activate: Box::new(|this: &mut Self| {
                    this.send(TrayAction::Quit);
                }),
                ..Default::default()
            }
            .into(),
        ]);
        items
    }
}