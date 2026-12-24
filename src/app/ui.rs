//! The views: main window, error page, and settings page.

use super::{Message, Page, ScxApp};
use crate::state::{AutoTrigger, SchedMode, UiMode, join_args, mode_text, split_args};
use iced::widget::{
    button, checkbox, column, container, pick_list, radio, row, rule, text, text_editor,
    text_input,
};
use iced::{Element, Length, window};

/// Renders a "Label: value" row for the status card.
fn status_line(label: &str, value: impl std::fmt::Display) -> Element<'static, Message> {
    text(format!("{label}: {value}")).into()
}

impl ScxApp {
    /// Builds the window layout for the current page.
    pub(super) fn view(&self, _id: window::Id) -> Element<'_, Message> {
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
        // Shares the button row, so the window needs no extra height.
        if self.use_custom_args && split_args(&self.custom_args_input).is_none() {
            actions = actions.push(text("Unclosed quote").size(13));
        }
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
                    join_args(args)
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
        let can_control = is_running && !self.busy;
        // Start and Apply need a scheduler, and args too when custom args are on.
        let can_launch = has_selection && !self.args_missing() && !self.busy;

        let mut buttons = row![
            button("Start")
                .on_press_maybe((can_launch && !is_running).then_some(Message::StartClicked)),
            button("Apply")
                .on_press_maybe((can_launch && is_running).then_some(Message::SwitchClicked)),
            button("Stop").on_press_maybe(can_control.then_some(Message::StopClicked)),
            button("Restart").on_press_maybe(can_control.then_some(Message::RestartClicked)),
        ]
        .spacing(8);
        // Hidden unless the loader's config names a default scheduler.
        if self.snapshot.has_default() {
            buttons = buttons.push(
                button("Default")
                    .on_press_maybe(
                        (self.snapshot.connected && !self.busy).then_some(Message::DefaultClicked),
                    ),
            );
        }
        buttons.into()
    }

    /// The current error: a failed action, or the loader being unreachable.
    pub(super) fn current_error(&self) -> Option<&str> {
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
}