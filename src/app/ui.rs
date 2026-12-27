//! The views: main window, error, journal and settings pages.

use super::{Message, Page, ScxApp};
use crate::state::{AutoTrigger, SchedMode, UiMode, join_args, mode_text, split_args};
use iced::widget::{
    button, checkbox, column, container, pick_list, radio, row, rule, scrollable, sensor, text, text_editor, text_input,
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
            // These three size the window; the others fill whatever size it has.
            Page::Main => self.fitted(self.main_view()),
            Page::Settings => self.fitted(self.settings_view()),
            Page::Presets => self.fitted(self.presets_view()),
            Page::Error => self.error_view(),
            Page::Journal => self.journal_view(),
        }
    }

    /// Measures a page's natural height, scrolling it if the window cannot match.
    fn fitted<'a>(&self, content: Element<'a, Message>) -> Element<'a, Message> {
        let (page, ui_mode) = (self.page, self.ui_mode);
        let measured = move |size: iced::Size| Message::ContentSized(page, ui_mode, size.height);
        // The scrollable lets the content be taller than the window while it is measured,
        // and the key makes a new page or mode report even if its height is unchanged.
        scrollable(
            sensor(content)
                .key((page, ui_mode))
                .on_show(measured)
                .on_resize(measured),
        )
        .into()
    }

    /// The main page: status, scheduler controls and actions.
    fn main_view(&self) -> Element<'_, Message> {
        let mut body = column![self.header_row(), rule::horizontal(1)]
            .spacing(12)
            .padding(16);
        if self.ui_mode == UiMode::Advanced {
            body = body.push(self.status_card()).push(rule::horizontal(1));
        }
        body = body.push(self.control_card());
        body.into()
    }

    /// Title row with the connection state and Settings, plus Reconnect when disconnected.
    fn header_row(&self) -> Element<'_, Message> {
        let conn_label = if self.snapshot.connected {
            text("● Connected")
        } else {
            text("● Disconnected")
        };

        let mut header = row![
            text("sched_ext Manager").size(20),
            iced::widget::Space::new().width(Length::Fill),
            conn_label,
        ]
        .spacing(10)
        .align_y(iced::Alignment::Center);
        // Connected, the app keeps itself up to date, so there is nothing to press.
        if !self.snapshot.connected {
            header = header.push(button("Reconnect").on_press(Message::ReconnectClicked));
        }
        // Advanced only, to keep Minimal uncluttered.
        if self.ui_mode == UiMode::Advanced {
            header = header.push(button("Journal").on_press(Message::OpenJournal));
        }
        header.push(button("Settings").on_press(Message::OpenSettings)).into()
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
        // No top or bottom padding: the dividers around it already set it apart.
        .padding(iced::Padding::ZERO.left(12).right(12))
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
            column![
                text_input("Required, e.g. -k -c 0", &self.custom_args_input)
                    .on_input(Message::CustomArgsChanged),
                self.preset_row(
                    &self.selected_scheduler,
                    &self.custom_args_input,
                    Message::PresetSelected,
                ),
            ]
            .spacing(8)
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

        let control_col = column![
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

        // The card always follows a divider, so it needs no top padding of its own. Minimal
        // drops the bottom too: the window margin is enough, and the args field needs the room.
        let mut padding = iced::Padding::new(12.0).top(0);
        if self.ui_mode == UiMode::Minimal {
            padding.bottom = 0.0;
        }
        if self.ui_mode != UiMode::Advanced || self.snapshot.mode_args.is_empty() {
            return container(control_col).padding(padding).width(Length::Fill).into();
        }

        let mut resolved = column![text("Resolved Mode Arguments:").size(13)].spacing(8);
        for (mode, args) in &self.snapshot.mode_args {
            let args_str = if args.is_empty() {
                "(default)".to_string()
            } else {
                join_args(args)
            };
            resolved = resolved.push(text(format!("  {}: {}", mode.label(), args_str)));
        }

        // The divider sits between the two, outside their padding, to match the others.
        column![
            container(control_col).padding(padding.bottom(0)).width(Length::Fill),
            rule::horizontal(1),
            container(resolved).padding(padding.top(0)).width(Length::Fill),
        ]
        .spacing(12)
        .into()
    }

    /// One radio button per mode, with a `*` on modes a connected loader has configured.
    fn mode_radios(&self) -> Element<'_, Message> {
        SchedMode::ALL
            .iter()
            .fold(row![].spacing(10), |acc, &mode| {
                // Without a loader the list is a placeholder or out of date, so nothing is marked.
                let configured =
                    self.snapshot.connected && self.snapshot.configured_modes.contains(&mode);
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

    /// The current error: a failed action, an unreachable loader, or a kernel mismatch.
    pub(super) fn current_error(&self) -> Option<&str> {
        self.action_error
            .as_deref()
            .or(self.snapshot.error_banner.as_deref())
            .or(self.kernel_warning.as_deref())
    }

    /// The error page: the full message in a read-only, copyable text box.
    fn error_view(&self) -> Element<'_, Message> {
        let header = row![
            button("← Back").on_press(Message::CloseError),
            text("Error").size(20),
        ]
        .spacing(10)
        .align_y(iced::Alignment::Center);

        let mut buttons = row![
            button("Copy").on_press(Message::CopyError),
            button("Journal").on_press(Message::OpenJournal),
        ]
        .spacing(10);
        // Only a failed command can be dismissed, and only while it is the text on screen.
        let shown = self.error_content.text();
        if self
            .action_error
            .as_deref()
            .is_some_and(|e| e.trim_end() == shown.trim_end())
        {
            buttons = buttons.push(button("Dismiss").on_press(Message::DismissError));
        }

        column![
            header,
            rule::horizontal(1),
            // Read-only (edits are ignored in update); fills the page so long messages scroll.
            text_editor(&self.error_content)
                .on_action(Message::ErrorEditorAction)
                .height(Length::Fill),
            buttons,
        ]
        .spacing(12)
        .padding(16)
        .into()
    }

    /// The journal page: the loader's newest log lines in a read-only text box.
    fn journal_view(&self) -> Element<'_, Message> {
        let header = row![
            button("← Back").on_press(Message::CloseJournal),
            text("scx_loader Journal").size(20),
        ]
        .spacing(10)
        .align_y(iced::Alignment::Center);

        column![
            header,
            rule::horizontal(1),
            text_editor(&self.journal_content)
                .on_action(Message::JournalEditorAction)
                .font(iced::Font::MONOSPACE)
                .size(12)
                .height(Length::Fill),
            row![
                button("Reload").on_press(Message::ReloadJournal),
                button("Copy").on_press(Message::CopyJournal),
            ]
            .spacing(10),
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
            // Like the main header: status on the right, and no added window height.
            text(format!("● {}", self.settings_status()))
                .width(Length::Fill)
                .align_x(iced::alignment::Horizontal::Right),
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

    /// The auto-enable controls: when to switch, and what to enable.
    fn auto_section(&self) -> Element<'_, Message> {
        // Offer what this system can provide, plus the saved choice so it never vanishes.
        let options: Vec<AutoTrigger> = AutoTrigger::ALL
            .into_iter()
            .filter(|t| self.triggers.has(*t) || *t == self.auto_trigger)
            .collect();
        let mut trigger_row = row![
            text("Enable when:"),
            pick_list(options, Some(self.auto_trigger), Message::AutoTriggerSelected),
        ]
        .spacing(10)
        .align_y(iced::Alignment::Center);

        // Shares the row, so the window needs no extra height.
        if let Some((values, picked)) = self.trigger_values() {
            trigger_row = trigger_row.push(text("is")).push(pick_list(
                values,
                Some(picked),
                Message::AutoValueSelected,
            ));
        } else if self.auto_trigger == AutoTrigger::GameMode {
            trigger_row = trigger_row.push(text("is active"));
        }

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
            column![
                text_input("Required, e.g. -k -c 0", &self.auto_args_input)
                    .on_input(Message::AutoArgsChanged),
                self.preset_row(
                    &self.auto_scheduler,
                    &self.auto_args_input,
                    Message::AutoPresetSelected,
                ),
            ]
            .spacing(10)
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
        ]
        .spacing(10)
        .into()
    }
}