//! Background event sources and the channels that feed them.

use super::{Message, ScxApp};
use crate::dbus;
use crate::state::{AutoTrigger, TrayAction};
use futures_util::SinkExt;
use iced::{Subscription, stream, window};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::mpsc as tokio_mpsc;

/// Time the tray icon spends in each half of its error blink.
const BLINK_INTERVAL: Duration = Duration::from_millis(700);

/// A channel receiver parked in a static until its subscription takes it.
pub(super) type RxSlot<T> = OnceLock<Mutex<Option<tokio_mpsc::UnboundedReceiver<T>>>>;

pub(super) static SHOW_RX: RxSlot<()> = OnceLock::new();

pub(super) static TRAY_RX: RxSlot<TrayAction> = OnceLock::new();

impl ScxApp {
    /// Collects the background event sources (timer, window, D-Bus, tray, theme).
    pub(super) fn subscription(&self) -> Subscription<Message> {
        // Polled even with the window closed, so the tray can warn of a kernel mismatch.
        let sysfs_sub = iced::time::every(Duration::from_secs(1)).map(|_| Message::SysfsTick);
        // Also runs one tick past the error, so the icon is never left red.
        let blink_sub = if self.current_error().is_some() || self.tray_red {
            iced::time::every(BLINK_INTERVAL).map(|_| Message::BlinkTick)
        } else {
            Subscription::none()
        };
        let window_sub = window::close_events().map(Message::WindowClosed);
        let dbus_sub = Subscription::run(|| {
            stream::channel(16, |output| dbus::run_listener(output, Message::LoaderChanged))
        });
        let tray_sub = Subscription::run(|| {
            stream::channel(16, |output| forward_channel(&TRAY_RX, output, tray_message))
        });
        let show_sub = Subscription::run(|| {
            stream::channel(16, |output| {
                forward_channel(&SHOW_RX, output, |()| Message::ShowWindow)
            })
        });

        let signal_sub = Subscription::run(|| stream::channel(4, forward_signals));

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
                    dbus::watch_power_profile(output, Message::ProfileChanged)
                })
            }),
            AutoTrigger::Governor => {
                iced::time::every(Duration::from_secs(1)).map(|_| Message::GovernorTick)
            }
        };

        Subscription::batch([
            sysfs_sub,
            blink_sub,
            window_sub,
            dbus_sub,
            tray_sub,
            show_sub,
            signal_sub,
            theme_sub,
            trigger_sub,
        ])
    }
}

/// Turns logout, `kill`, Ctrl+C and a closed terminal into a normal quit.
async fn forward_signals(mut output: iced::futures::channel::mpsc::Sender<Message>) {
    let (Ok(mut term), Ok(mut int), Ok(mut hup)) = (
        signal(SignalKind::terminate()),
        signal(SignalKind::interrupt()),
        signal(SignalKind::hangup()),
    ) else {
        return;
    };
    loop {
        tokio::select! {
            _ = term.recv() => {}
            _ = int.recv() => {}
            _ = hup.recv() => {}
        }
        if output.send(Message::Quit).await.is_err() {
            break;
        }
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
        TrayAction::Host(host) => Message::TrayHost(host),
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