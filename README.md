# scx-gui

A small desktop app for managing [sched_ext](https://docs.kernel.org/scheduler/sched-ext.html) CPU schedulers on Linux. It talks to the `scx_loader` D-Bus service, so you can start, switch, and stop schedulers from a window or straight from the system tray.

**Minimal mode:**

![scx-gui minimal](assets/min.png)

**Advanced mode:**

![scx-gui minimal](assets/adv.png)

Built with Rust, [iced](https://iced.rs), [zbus](https://github.com/z-galaxy/zbus), and [ksni](https://github.com/iovxw/ksni).

## Features

- **Start, switch, and stop** any scheduler that `scx_loader` reports as supported.
- **Restart**: stops the running scheduler and starts it again with the same mode or arguments it was started with. Disabled when nothing is running.
- **Default**: loads the default scheduler and mode set in the `scx_loader` config file. The button only appears when the config names a default.
- **Profile modes**: Auto, Gaming, PowerSave, LowLatency, and Server. Modes marked with `*` are configured for the selected scheduler, and the resolved arguments for each mode are listed in the window.
- **Custom CLI arguments**: pass your own arguments to a scheduler instead of a profile mode. While a scheduler runs with custom arguments, the window title and tray tooltip say so, and Live Status lists the arguments.
- **Live status**: shows the loader's current scheduler and mode (or the custom arguments it was started with), plus kernel state from `/sys/kernel/sched_ext` (state, root ops, switch-all).
- **System tray**: a tray icon that turns green while a scheduler is running. The menu lets you pick a scheduler, change the mode, stop or restart the scheduler, load the configured default, show or hide the window, and quit.
- **Stays in sync**: changes made elsewhere (the tray, `scxctl`, another client) are picked up automatically through D-Bus property signals. If the bus or the service goes away, the app reconnects on its own.
- **Follows your system theme**: light or dark, matching the desktop.
- **Optional background mode**: closing the window can keep the app running in the tray (on by default, toggled in the window).
- **Settings**: Various application window settings are now saved. There is also a new settings Window to toggle between a minimal or advanced mode.

## Requirements

- A Linux kernel with **sched_ext** support. Without `/sys/kernel/sched_ext` the app still runs, but reports the kernel as unsupported.
- **`scx_loader`** running on the system D-Bus and exposing `org.scx.Loader`, along with the schedulers it manages (for example from the `scx` package of your distribution). Restart, Default, and the custom-argument display rely on newer `scx_loader` properties and methods; with an older loader the Default button stays hidden and Restart reports an error.
- A desktop that supports **StatusNotifierItem** tray icons. KDE Plasma works out of the box. GNOME needs an AppIndicator/KStatusNotifierItem extension.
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

Closing the window hides it to the tray when **Keep running in system tray when window is closed** is checked. Left-click the tray icon to show or hide the window, or use the tray menu to quit.

## Project layout

| File | Purpose |
| --- | --- |
| `src/main.rs` | iced application: window, state, update logic, and subscriptions |
| `src/dbus.rs` | `org.scx.Loader` proxy, shared system-bus connection, change listener, and snapshot fetching |
| `src/kernel.rs` | Reads sched_ext status from `/sys/kernel/sched_ext` |
| `src/tray.rs` | System tray icon, tooltip, and menu |
| `src/state.rs` | Shared types: scheduler modes, app snapshot, and backend commands |
| `src/settings.rs` | Window elements save previous states and a settings page |

## License

Released under the [MIT License](LICENSE.md).