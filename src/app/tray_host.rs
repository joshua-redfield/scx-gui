//! Keeping a tray icon: starting it, retrying, and coping while there is none.

use super::{Message, ScxApp};
use crate::state::{TrayAction, TrayHost};
use crate::tray::ScxTray;
use iced::Task;
use ksni::TrayMethods;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

/// Time between attempts to start the tray.
const RETRY_DELAY: Duration = Duration::from_secs(5);

/// How long a hidden window waits for a tray before showing itself.
const GRACE: Duration = Duration::from_secs(10);

/// Starts the tray service after `delay` and leaves its handle in `slot`.
pub(super) fn start_tray(
    actions: UnboundedSender<TrayAction>,
    slot: Arc<Mutex<Option<ksni::Handle<ScxTray>>>>,
    delay: Duration,
) -> Task<Message> {
    Task::perform(
        async move {
            tokio::time::sleep(delay).await;
            // Without a host yet (early in a login), wait for one instead of giving up.
            let Ok(handle) = ScxTray::new(actions).assume_sni_available(true).spawn().await else {
                return false;
            };
            slot.lock().map(|mut guard| *guard = Some(handle)).is_ok()
        },
        Message::TrayReady,
    )
}

impl ScxApp {
    /// Whether there is a tray icon that can bring a hidden window back.
    pub(super) fn tray_ok(&self) -> bool {
        self.tray_up && !self.tray_host_missing
    }

    /// Fills a newly started tray, or tries again if it did not start.
    pub(super) fn tray_ready(&mut self, ok: bool) -> Task<Message> {
        self.tray_up = ok;
        if ok {
            // The first snapshot may have arrived before the tray existed.
            self.sync_tray(&self.snapshot, self.applied_fetch);
            return Task::none();
        }
        let retry = start_tray(self.tray_tx.clone(), Arc::clone(&self.tray_handle), RETRY_DELAY);
        Task::batch([retry, self.wait_for_tray()])
    }

    /// Follows the tray host going away, coming back or refusing the icon.
    pub(super) fn tray_host_changed(&mut self, host: TrayHost) -> Task<Message> {
        self.tray_host_missing = host != TrayHost::Online;
        match host {
            TrayHost::Online => Task::none(),
            TrayHost::Gone => self.wait_for_tray(),
            TrayHost::Failed => {
                // The service won't register again by itself, so replace it.
                let old = self.tray_handle.lock().ok().and_then(|mut g| g.take());
                let actions = self.tray_tx.clone();
                let slot = Arc::clone(&self.tray_handle);
                // Several reports can arrive for one service; only the first replaces it.
                let Some(old) = old else {
                    return Task::none();
                };
                self.tray_up = false;
                self.tray_host_missing = false;
                let restart = Task::future(async move { old.shutdown().await })
                    .discard()
                    .chain(start_tray(actions, slot, RETRY_DELAY));
                Task::batch([restart, self.wait_for_tray()])
            }
        }
    }

    /// Gives the tray a moment to come back before a hidden window shows itself.
    pub(super) fn wait_for_tray(&mut self) -> Task<Message> {
        self.tray_waits += 1;
        let wait = self.tray_waits;
        Task::perform(tokio::time::sleep(GRACE), move |()| Message::TrayGrace(wait))
    }

    /// Shows a hidden window if the tray is still missing.
    pub(super) fn tray_wait_over(&mut self, wait: u64) -> Task<Message> {
        if wait == self.tray_waits && !self.tray_ok() && self.main_window.is_none() {
            self.show_window()
        } else {
            Task::none()
        }
    }
}