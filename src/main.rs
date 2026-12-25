mod app;
mod dbus;
mod journal;
mod kernel;
mod settings;
mod state;
mod tray;

/// Starts the app.
pub fn main() -> iced::Result {
    app::run()
}