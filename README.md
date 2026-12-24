# scx-gui

A small desktop app for managing [sched_ext](https://docs.kernel.org/scheduler/sched-ext.html) CPU schedulers on Linux. It talks to the `scx_loader` D-Bus service, so you can start, switch, and stop schedulers from a window or straight from the system tray.

Minimal Mode               |  Advanced Mode            |  Settings
:-------------------------:|:-------------------------:|:-------------------------:
![scx-gui minimal](assets/min.png) |  ![scx-gui minimal](assets/adv.png) | ![scx-gui settings](assets/set.png)

Built with Rust, [iced](https://iced.rs), [zbus](https://github.com/z-galaxy/zbus), and [ksni](https://github.com/iovxw/ksni).

## Features

- **Start, switch, and stop** any scheduler that `scx_loader` reports as supported.
- **Restart**: stops the running scheduler and starts it again with the same mode or arguments it was started with. Disabled when nothing is running.
- **Default**: loads the default scheduler and mode set in the `scx_loader` config file. The button only appears when the config names a default.
- **Profile modes**: Auto, Gaming, PowerSave, LowLatency, and Server. Modes marked with `*` are configured for the selected scheduler, and the resolved arguments for each mode are listed in the window.
- **Custom CLI arguments**: pass your own arguments to a scheduler instead of a profile mode. Quote a value that contains spaces, as in `--name "my value"`; variables and `~` are not expanded. While a scheduler runs with custom arguments, the window title and tray tooltip say so, and Live Status lists the arguments.
- **Live status**: shows the loader's current scheduler and mode (or the custom arguments it was started with), plus kernel state from `/sys/kernel/sched_ext` (state, root ops, switch-all).
- **System tray**: a tray icon that turns green while a scheduler is running. The menu lets you pick a scheduler, change the mode, stop or restart the scheduler, load the configured default, show or hide the window, and quit.
- **Stays in sync**: changes made elsewhere (the tray, `scxctl`, another client) are picked up automatically through D-Bus property signals. If the bus or the service goes away, the app shows it as disconnected and reconnects when it returns, without restarting a loader you stopped. **Refresh** starts it again.
- **One command at a time**: the action buttons are disabled while a command runs. A request made from the tray meanwhile runs afterwards, and only the latest one is kept.
- **Follows your system theme**: light or dark, matching the desktop.
- **Optional background mode**: closing the window can keep the app running in the tray (on by default, toggled in the window).
- **Auto-enable**: switches to a scheduler you choose while a trigger is on, and puts back what was running when it ends. The trigger can be **GameMode is active**, **Power profile is Performance** (through power-profiles-daemon), or **CPU governor is performance** (for systems without either). Only the triggers your system can provide are listed. For the scheduler you pick a profile mode or custom arguments. If you switch schedulers yourself while auto-enable is on, it leaves your choice alone when the trigger ends. Quitting the app also puts back what was running (logging out, shutting down, or killing the app does not). It only works while the app is running, so pair it with the tray and start at login.
- **Start at login**: an option that adds a login entry so the app starts hidden in the system tray (it launches with `--minimized`).
- **Settings**: window and app settings are saved between runs. The Settings window holds the interface mode (Minimal or Advanced), the tray behavior, start at login, and the auto-enable options.

## Requirements

- A Linux kernel with **sched_ext** support. Without `/sys/kernel/sched_ext` the app still runs, but reports the kernel as unsupported.
- **`scx_loader`** running on the system D-Bus and exposing `org.scx.Loader`, along with the schedulers it manages (for example from the `scx` package of your distribution). Restart, Default, and the custom-argument display rely on newer `scx_loader` properties and methods; with an older loader the Default button stays hidden and Restart reports an error.
- A desktop that supports **StatusNotifierItem** tray icons. KDE Plasma works out of the box. GNOME needs an AppIndicator/KStatusNotifierItem extension.
- Optional, for auto-enable: **GameMode** (`gamemoded`) for the GameMode trigger, **power-profiles-daemon** (or a compatible one such as tuned-ppd) with a Performance profile for the power profile trigger, or a kernel with cpufreq for the CPU governor trigger.
- A recent stable **Rust toolchain** to build from source.

## Building and running

```sh
git clone https://github.com/joshua-redfield/scx-gui
cd scx-gui
cargo run --release
```

Or build the binary and run it directly:

```sh
cargo build --release
./target/release/scx-gui
```

## Usage

1. Launch the app. The header shows whether `org.scx.Loader` is connected.
2. Choose a scheduler from the picker.
3. Pick a profile mode, or tick **Pass custom CLI arguments** and enter arguments such as `-k -c 0`.
4. Press **Start**. If a scheduler is already running, the button becomes **Apply**, and **Stop** unloads it. **Restart** relaunches the running scheduler as it was, and **Default** loads the scheduler and mode from your `scx_loader` config.

Closing the window hides it to the tray when **Keep running in system tray when window is closed** is checked in Settings. Left-click the tray icon to show or hide the window, or use the tray menu to quit.

### Auto-enable

1. Open **Settings** and find the **Auto-enable** section.
2. Under **Enable when**, choose a trigger: GameMode, the Performance power profile, or the Performance CPU governor.
3. Choose the scheduler to enable, then a profile mode or custom arguments.
4. Leave the app running (ideally in the tray). Tick **Start at login, minimized to the tray** so it is there after a reboot.

The status line under the options shows whether the trigger is on. The CPU governor trigger checks once a second and acts after two matching readings, so expect a delay of a second or two. The GameMode and power profile triggers react immediately.

## Project layout

| File | Purpose |
| --- | --- |
| `src/main.rs` | Entry point: declares the modules and starts the app |
| `src/app/mod.rs` | iced application: state, messages, startup, and update logic |
| `src/app/ui.rs` | Views: the main window, error page, and settings page |
| `src/app/auto.rs` | Auto-enable: starts the chosen scheduler while a trigger is on and restores the previous one |
| `src/app/windowing.rs` | Window sizes, opening, and page changes |
| `src/app/subscriptions.rs` | Background event sources: timers, D-Bus listener, tray, theme, and auto-enable triggers |
| `src/dbus.rs` | `org.scx.Loader` proxy, shared system-bus connection, change listener, snapshot fetching, and the GameMode and power profile watchers for auto-enable |
| `src/kernel.rs` | Reads sched_ext status from `/sys/kernel/sched_ext` and the CPU governor |
| `src/tray.rs` | System tray icon, tooltip, and menu |
| `src/state.rs` | Shared types: scheduler modes, app snapshot, backend commands, and auto-enable triggers |
| `src/settings.rs` | Saved settings (window, interface mode, auto-enable) and the start-at-login entry |

## License

Released under the [MIT License](LICENSE).