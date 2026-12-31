//! Auto-enable: starts a chosen scheduler while a trigger is on and puts the old one back.

use super::{Message, ScxApp};
use crate::kernel::governor_is;
use crate::state::{AppSnapshot, AutoTrigger, BackendCmd, SchedMode, split_args, usable_args};
use iced::Task;

/// What was running before auto-enable took over, so it can be put back.
#[derive(Debug, Clone, PartialEq)]
struct Previous {
    scheduler: String,
    mode: SchedMode,
    args: Vec<String>,
}

/// An auto-enable that is in effect: what it applied, and what it replaced.
pub(super) struct AutoSession {
    /// `None` when no scheduler was running before.
    previous: Option<Previous>,
    scheduler: String,
    mode: SchedMode,
    use_args: bool,
    /// The loader went away with this applied, so it has to be applied again.
    interrupted: bool,
}

impl ScxApp {
    /// Whether the selected trigger is on; `None` while its state is still unknown.
    fn trigger_wanted(&self) -> Option<bool> {
        match self.auto_trigger {
            AutoTrigger::Off => Some(false),
            _ => self.trigger_state,
        }
    }

    /// The values the selected trigger can watch for, and the one picked.
    pub(super) fn trigger_values(&self) -> Option<(&[String], &String)> {
        match self.auto_trigger {
            AutoTrigger::PowerProfile => Some((&self.triggers.profiles, &self.auto_profile)),
            AutoTrigger::Governor => Some((&self.triggers.governors, &self.auto_governor)),
            AutoTrigger::Off | AutoTrigger::GameMode => None,
        }
    }

    /// The command that applies the auto-enable choice, or `None` if the choice is incomplete.
    fn auto_apply_cmd(&self) -> Option<BackendCmd> {
        if self.auto_scheduler.is_empty() {
            return None;
        }
        let running = self.snapshot.is_running();
        if self.auto_use_args {
            usable_args(&self.auto_args_input)
                .map(|args| BackendCmd::launch_with_args(running, self.auto_scheduler.clone(), args))
        } else {
            Some(BackendCmd::launch(running, self.auto_scheduler.clone(), self.auto_mode))
        }
    }

    /// Whether what `snap` shows running is what the current auto-enable asked for.
    pub(super) fn run_by_trigger(&self, snap: &AppSnapshot) -> bool {
        self.auto_session.as_ref().is_some_and(|a| {
            !a.interrupted && Self::running_is(snap, &a.scheduler, a.mode, a.use_args)
        })
    }

    /// Whether `s` shows `scheduler` running with `mode`, or with any custom args.
    fn running_is(s: &AppSnapshot, scheduler: &str, mode: SchedMode, use_args: bool) -> bool {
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

    /// Ends any auto-enable and returns the command that undoes it, if one is needed.
    pub(super) fn end_auto_session(&mut self) -> Option<BackendCmd> {
        let session = self.auto_session.take()?;
        // With the loader gone there is nothing to undo, and a call would start it again.
        // If the user switched schedulers meanwhile, leave their choice alone.
        if !self.snapshot.connected
            || !Self::running_is(
                &self.snapshot,
                &session.scheduler,
                session.mode,
                session.use_args,
            )
        {
            return None;
        }
        self.restore_cmd(session.previous)
    }

    /// Marks an auto-enable for reapplying, as the loader is gone and its scheduler with it.
    pub(super) fn interrupt_auto_session(&mut self) {
        // A scheduler the user switched to is not marked, so the takeover rule still holds.
        if let Some(a) = &mut self.auto_session
            && Self::running_is(&self.snapshot, &a.scheduler, a.mode, a.use_args)
        {
            a.interrupted = true;
        }
    }

    /// Short auto-enable status for the Settings header.
    pub(super) fn settings_status(&self) -> String {
        if let Some(err) = &self.autostart_error {
            return err.clone();
        }
        if self.auto_trigger == AutoTrigger::Off {
            return "Auto-enable is off".into();
        }
        // A saved profile or governor may not exist here (e.g. after a driver change).
        let missing = self
            .trigger_values()
            .is_some_and(|(offered, picked)| !offered.contains(picked));
        if !self.triggers.has(self.auto_trigger) || missing {
            return "Trigger unavailable".into();
        }
        if self.auto_scheduler.is_empty() {
            return "Choose a scheduler".into();
        }
        if self.auto_use_args {
            match split_args(&self.auto_args_input) {
                None => return "Unclosed quote".into(),
                Some(args) if args.is_empty() => return "Arguments needed".into(),
                Some(_) => {}
            }
        }
        match (self.trigger_state, &self.auto_session) {
            (None, _) => "Checking trigger...".into(),
            (Some(false), _) => "Trigger off".into(),
            (Some(true), Some(a)) if !a.interrupted => {
                // What is running, which the picker may have moved on from.
                format!("Trigger on: {}", a.scheduler)
            }
            (Some(true), _) => "Waiting for loader".into(),
        }
    }

    /// Starts or ends an auto-enable to match the trigger, once both it and the loader have been read.
    pub(super) fn reconcile_auto(&mut self) -> Task<Message> {
        // While a command runs the snapshot is out of date, so this is called again after it.
        // While quitting, a trigger that is still on must not undo the restore.
        if self.busy || self.quitting {
            return Task::none();
        }
        let Some(wanted) = self.trigger_wanted() else {
            return Task::none();
        };
        if !self.snapshot.connected {
            return Task::none();
        }
        let interrupted = self.auto_session.as_ref().map(|a| a.interrupted);
        match (wanted, interrupted) {
            // Not applied yet, or lost when the loader went away.
            (true, None | Some(true)) => {
                let Some(cmd) = self.auto_apply_cmd() else {
                    return Task::none();
                };
                let already = Self::running_is(
                    &self.snapshot,
                    &self.auto_scheduler,
                    self.auto_mode,
                    self.auto_use_args,
                );
                let snap = &self.snapshot;
                // After a loader restart, keep what was running before the first apply.
                let previous = match self.auto_session.take() {
                    Some(lost) => lost.previous,
                    None => snap.is_running().then(|| Previous {
                        scheduler: snap.current_scheduler.clone(),
                        mode: snap.current_mode,
                        args: snap.current_args.clone(),
                    }),
                };
                self.auto_session = Some(AutoSession {
                    previous,
                    scheduler: self.auto_scheduler.clone(),
                    mode: self.auto_mode,
                    use_args: self.auto_use_args,
                    interrupted: false,
                });
                // With nothing to launch, no new snapshot will come to recolor the tray.
                self.sync_tray(&self.snapshot, self.applied_fetch);
                if already { Task::none() } else { self.run_backend_cmd(cmd) }
            }
            (false, Some(_)) => {
                let restore = self.end_auto_session();
                self.sync_tray(&self.snapshot, self.applied_fetch);
                restore.map_or_else(Task::none, |cmd| self.run_backend_cmd(cmd))
            }
            _ => Task::none(),
        }
    }

    /// Handles the auto-enable and trigger messages.
    pub(super) fn update_auto(&mut self, message: Message) -> Task<Message> {
        match message {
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
            Message::TriggerChanged(active) => {
                self.trigger_state = Some(active);
                self.reconcile_auto()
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
            // `update` only passes on the messages listed above.
            _ => Task::none(),
        }
    }
}