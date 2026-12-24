//! Auto-enable: starts a chosen scheduler while a trigger is on and puts the old one back.

use super::{Message, ScxApp};
use crate::state::{AutoTrigger, BackendCmd, SchedMode, split_args};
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
}

impl ScxApp {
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
            let args = split_args(&self.auto_args_input).unwrap_or_default();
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

    /// Ends any auto-enable and returns the command that undoes it, if one is needed.
    pub(super) fn end_auto_session(&mut self) -> Option<BackendCmd> {
        let session = self.auto_session.take()?;
        // With the loader gone there is nothing to undo, and a call would start it again.
        // If the user switched schedulers meanwhile, leave their choice alone.
        if !self.snapshot.connected
            || !self.running_is(&session.scheduler, session.mode, session.use_args)
        {
            return None;
        }
        self.restore_cmd(session.previous)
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
            (false, true) => self
                .end_auto_session()
                .map_or_else(Task::none, |cmd| self.run_backend_cmd(cmd)),
            _ => Task::none(),
        }
    }

    /// One line saying what auto-enable is doing right now.
    pub(super) fn auto_status(&self) -> String {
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
        if self.auto_use_args && split_args(&self.auto_args_input).is_none() {
            return "Close the quote in the custom arguments.".into();
        }
        match (self.trigger_state, &self.auto_session) {
            (None, _) => "Checking the trigger...".into(),
            (Some(false), _) => "Waiting for the trigger.".into(),
            (Some(true), Some(_)) => format!("Trigger is on: {} is enabled.", self.auto_scheduler),
            (Some(true), None) => "Trigger is on: waiting for the loader.".into(),
        }
    }
}