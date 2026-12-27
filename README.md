# scx-gui

A small desktop app for managing [sched_ext](https://docs.kernel.org/scheduler/sched-ext.html) CPU schedulers on Linux. It talks to the `scx_loader` D-Bus service, so you can start, switch, and stop schedulers from a window or straight from the system tray.

Minimal Mode               |  Advanced Mode            |  Settings
:-------------------------:|:-------------------------:|:-------------------------:
![scx-gui minimal](assets/min.png) |  ![scx-gui advanced](assets/adv.png) | ![scx-gui settings](assets/set.png)

Built with Rust, [iced](https://iced.rs), [zbus](https://github.com/z-galaxy/zbus), and [ksni](https://github.com/iovxw/ksni).

## Features

- **Scheduler control**: start, apply, stop and restart any scheduler `scx_loader` supports, or load the default from its config.
- **Modes and arguments**: choose Auto, Gaming, PowerSave, LowLatency or Server (`*` marks configured modes), or pass your own arguments. Quote values with spaces (`--name "my value"`); variables and `~` are not expanded.
- **Argument presets**: save named arguments for each scheduler and pick them in the window, for auto-enable or from the tray menu.
- **System tray**: control schedulers from the menu. The icon turns green while one is running, blue when auto-enable started it, and blinks red on errors.
- **Status and troubleshooting**: shows loader and kernel state, warns when the two disagree, and has a viewer for the `scx_loader` journal.
- **Stays in sync**: picks up changes from other clients, and reconnects when the loader returns without restarting one you stopped.
- **Auto-enable**: switches to your chosen scheduler while a trigger is on, then restores the previous one.
- **Desktop integration**: follows the system theme, can keep running in the tray and can start at login.
- **Two layouts**: Minimal or Advanced.

## Requirements

- Linux with **sched_ext** support.
- **`scx_loader`** on the system D-Bus, plus its schedulers. Older versions may lack Default, Restart and argument display.
- **StatusNotifierItem** tray support (built into KDE Plasma; GNOME needs an AppIndicator extension).
- For auto-enable, one of: GameMode, power-profiles-daemon (or compatible), or cpufreq.
- For the journal viewer, permission to read the system journal.
- A recent stable Rust toolchain to build.

## Building and running

```sh
git clone https://github.com/joshua-redfield/scx-gui
cd scx-gui
cargo run --release
```

## Usage

Pick a scheduler, choose a mode or enter custom arguments, and press **Start** (**Apply** if one is already running). Left-click the tray icon to show or hide the window.

### Auto-enable

In **Settings**, choose a trigger (GameMode, a power profile or a CPU governor), the profile or governor to watch for, a scheduler, and a mode or arguments. The app must be running, so consider enabling start at login.

- A manual switch while the trigger is on is left in place.
- Quitting, `kill` and Ctrl+C restore the previous scheduler; `kill -9` cannot.
- The CPU governor trigger takes a second or two to react.

## Project layout

| File | Purpose |
| --- | --- |
| `src/main.rs` | Entry point |
| `src/app/mod.rs` | App state and update logic |
| `src/app/ui.rs` | Views |
| `src/app/auto.rs` | Auto-enable logic |
| `src/app/presets.rs` | Argument presets |
| `src/app/windowing.rs` | Window sizes and page changes |
| `src/app/subscriptions.rs` | Background event sources |
| `src/dbus.rs` | All D-Bus code |
| `src/journal.rs` | Journal reading |
| `src/kernel.rs` | Kernel status and CPU governor |
| `src/tray.rs` | Tray icon and menu |
| `src/state.rs` | Shared types |
| `src/settings.rs` | Settings and login entry |

## License

Released under the [MIT License](LICENSE).