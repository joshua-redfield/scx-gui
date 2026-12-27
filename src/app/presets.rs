//! Argument presets: saving, picking and the page that manages them.

use super::{Message, Page, ScxApp};
use crate::state::{Preset, split_args};
use iced::widget::{button, column, pick_list, row, rule, text, text_input};
use iced::{Element, Length, Task};

/// The picker entry for arguments typed by hand; no preset can take this name.
const NO_PRESET: &str = "None";

impl ScxApp {
    /// Opens the Presets page, filled in from whichever args field it was opened from.
    pub(super) fn open_presets(&mut self) -> Task<Message> {
        let (scheduler, args) = if self.page == Page::Settings {
            (&self.auto_scheduler, &self.auto_args_input)
        } else {
            (&self.selected_scheduler, &self.custom_args_input)
        };
        self.preset_scheduler = scheduler.clone();
        self.preset_args = args.clone();
        self.preset_name.clear();
        self.presets_back = self.page;
        self.change_view(|s| s.page = Page::Presets)
    }

    /// The saved args of the named preset for `scheduler`.
    fn preset_args_for(&self, scheduler: &str, name: &str) -> Option<String> {
        self.presets
            .iter()
            .find(|p| p.scheduler == scheduler && p.name == name)
            .map(|p| p.args.clone())
    }

    /// What an args field holding `current` should change to for a picker choice, if anything.
    pub(super) fn picked_args(&self, scheduler: &str, name: &str, current: &str) -> Option<String> {
        if name != NO_PRESET {
            return self.preset_args_for(scheduler, name);
        }
        // Clears a preset's arguments, but never ones typed by hand.
        let current = split_args(current);
        self.presets
            .iter()
            .any(|p| p.scheduler == scheduler && split_args(&p.args) == current)
            .then(String::new)
    }

    /// Whether the form on the Presets page holds a preset that can be saved.
    fn can_save_preset(&self) -> bool {
        !self.preset_scheduler.is_empty()
            && !self.preset_name.trim().is_empty()
            && !self.preset_name.trim().eq_ignore_ascii_case(NO_PRESET)
            && split_args(&self.preset_args).is_some_and(|args| !args.is_empty())
    }

    /// Saves the form, replacing a preset of the same name for that scheduler.
    pub(super) fn save_preset(&mut self) {
        if !self.can_save_preset() {
            return;
        }
        let preset = Preset {
            scheduler: self.preset_scheduler.clone(),
            // Tabs separate the fields in the settings file.
            name: self.preset_name.trim().replace('\t', " "),
            args: self.preset_args.trim().replace(['\t', '\n', '\r'], " "),
        };
        self.presets
            .retain(|p| (&p.scheduler, &p.name) != (&preset.scheduler, &preset.name));
        self.presets.push(preset);
        self.presets
            .sort_by(|a, b| (&a.scheduler, &a.name).cmp(&(&b.scheduler, &b.name)));
        self.preset_name.clear();
        self.presets_changed();
    }

    /// Removes the named preset of the scheduler shown on the Presets page.
    pub(super) fn delete_preset(&mut self, name: &str) {
        self.presets
            .retain(|p| p.scheduler != self.preset_scheduler || p.name != name);
        self.presets_changed();
    }

    /// Writes the presets to disk and updates the tray menu.
    fn presets_changed(&mut self) {
        self.save_settings();
        self.sync_tray(&self.snapshot, self.applied_fetch);
    }

    /// The preset picker shown under an args field, with the way to the Presets page.
    pub(super) fn preset_row<'a>(
        &'a self,
        scheduler: &str,
        args: &str,
        on_pick: fn(String) -> Message,
    ) -> Element<'a, Message> {
        let own = || self.presets.iter().filter(|p| p.scheduler == scheduler);
        let names: Vec<String> = std::iter::once(NO_PRESET.to_string())
            .chain(own().map(|p| p.name.clone()))
            .collect();
        // Shows a preset's name only while the field still holds its arguments.
        let current = split_args(args);
        let picked = own()
            .find(|p| split_args(&p.args) == current)
            .map_or_else(|| NO_PRESET.to_string(), |p| p.name.clone());

        row![
            text("Preset:"),
            pick_list(names, Some(picked), on_pick),
            button("Manage presets").on_press(Message::OpenPresets),
        ]
        .spacing(10)
        .align_y(iced::Alignment::Center)
        .into()
    }

    /// The Presets page: one scheduler's presets, and a form to add another.
    pub(super) fn presets_view(&self) -> Element<'_, Message> {
        let header = row![
            button("← Back").on_press(Message::ClosePresets),
            text("Argument Presets").size(20),
        ]
        .spacing(10)
        .align_y(iced::Alignment::Center);

        let selected = (!self.preset_scheduler.is_empty()).then_some(&self.preset_scheduler);
        let scheduler_row = row![
            text("Scheduler:"),
            pick_list(
                self.snapshot.supported_schedulers.as_slice(),
                selected,
                Message::PresetSchedulerSelected,
            )
            .placeholder("Select scheduler..."),
        ]
        .spacing(10)
        .align_y(iced::Alignment::Center);

        let mut list = column![].spacing(8);
        let mut empty = true;
        for preset in self.presets.iter().filter(|p| p.scheduler == self.preset_scheduler) {
            empty = false;
            list = list.push(
                row![
                    column![text(&preset.name), text(&preset.args).size(13)]
                        .spacing(2)
                        .width(Length::Fill),
                    button("Delete")
                        .style(button::danger)
                        .on_press(Message::DeletePreset(preset.name.clone())),
                ]
                .spacing(10)
                .align_y(iced::Alignment::Center),
            );
        }
        if empty {
            list = list.push(text("No presets saved for this scheduler.").size(13));
        }

        let replaces = self
            .preset_args_for(&self.preset_scheduler, self.preset_name.trim())
            .is_some();
        let mut save_row = row![
            button(if replaces { "Replace" } else { "Save" })
                .on_press_maybe(self.can_save_preset().then_some(Message::SavePreset)),
        ]
        .spacing(10)
        .align_y(iced::Alignment::Center);
        if split_args(&self.preset_args).is_none() {
            save_row = save_row.push(text("Unclosed quote").size(13));
        }

        column![
            header,
            rule::horizontal(1),
            scheduler_row,
            list,
            rule::horizontal(1),
            text("New preset").size(15),
            text_input("Name", &self.preset_name).on_input(Message::PresetNameChanged),
            text_input("Arguments, e.g. -k -c 0", &self.preset_args)
                .on_input(Message::PresetArgsChanged),
            save_row,
        ]
        .spacing(10)
        .padding(16)
        .into()
    }
}