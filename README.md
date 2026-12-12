<div align="center">

# Caelestia Win

**A native Windows 11 sidebar and dashboard, inspired by [Caelestia Shell](https://github.com/caelestia-dots/shell).**

[![Windows build](https://github.com/braces157/caelestia-win/actions/workflows/windows.yml/badge.svg)](https://github.com/braces157/caelestia-win/actions/workflows/windows.yml)
[![Latest release](https://img.shields.io/github/v/release/braces157/caelestia-win?color=c9b3f5&label=Windows%20x64)](https://github.com/braces157/caelestia-win/releases/latest)
[![License](https://img.shields.io/badge/license-MIT-a8d8c2)](LICENSE)

[**Download for Windows x64**](https://github.com/braces157/caelestia-win/releases/latest/download/caelestia-win-x64.zip) · [Start with Windows](#start-with-windows) · [Customize](#customize) · [Build](#build-from-source)

![Caelestia Win sidebar and dashboard cycling through the overview, media player, performance graphs and five-day forecast](docs/media/dashboard.gif)

<sub>Rendered by the app with sample data. The sidebar and dashboard are shown together for the demo.</sub>

</div>

Move the pointer to the top center of your screen to see your calendar, now playing, weather and system meters. Hover over the left bar for audio controls, network details or a window preview. With [GlazeWM](https://github.com/glzr-io/glazewm) running, you can also switch workspaces from the bar.

- **Across monitors** — Choose a full or compact layout, reorder modules, and adjust the width and frame on each display.
- **Media and system controls** — Control playback, adjust volume, mute the microphone and view a live audio visualizer.
- **Appearance** — Pick a fixed palette or derive one from your wallpaper. Rounded panels slide out of a translucent desktop frame.
- **Native rendering** — Rust, Direct2D, DirectWrite and Windows Composition. Fonts and icons ship inside the executable.

<details>
<summary><b>More screenshots</b> · Light theme, quick controls and notifications</summary>

![Light dashboard](docs/media/light.png)

| Quick controls | Notification center |
| :---: | :---: |
| ![Volume and microphone controls](docs/media/audio.png)<br>![Wi-Fi network details](docs/media/network.png) | ![Notification center with sample messages](docs/media/notifications.png) |

</details>

## Install

1. Download the [Windows x64 ZIP](https://github.com/braces157/caelestia-win/releases/latest/download/caelestia-win-x64.zip) and extract the entire folder to a permanent location.
2. Run **`caelestia-shell.exe`**. Windows 11 and a Direct3D 11-capable graphics adapter are required. GlazeWM is optional.
3. Press **Alt + Shift + D** to open the dashboard. The shell reserves space around the desktop. Run `.\caelestia-shell.exe --no-appbar` for an overlay without reserving space.

The portable build is unsigned. The [release page](https://github.com/braces157/caelestia-win/releases/latest) includes a SHA-256 checksum. Weather uses automatic IP-based location by default. See [Weather and privacy](#weather-and-privacy) for the opt-out settings.

## Start with Windows

Open PowerShell in the extracted folder or the source checkout. Run the first command once to enable startup for your account.

```powershell
.\scripts\install-startup.ps1
.\scripts\install-startup.ps1 -Status
```

Caelestia starts at Windows sign-in, including on battery. The script creates a standard-user logon task and falls back to a Startup shortcut if registration fails. It leaves other bars and their startup settings alone. Run the installer again if you move the folder.

To disable automatic startup, run `.\scripts\install-startup.ps1 -Uninstall`. This leaves the current session running.

## Controls

| Action | Shortcut or gesture |
| --- | --- |
| Dashboard | **Alt + Shift + D**, click the logo or clock, or hover at the top center |
| Notification center | **Alt + Shift + N** or right-click the clock |
| Session menu | **Alt + Shift + P** or click the power icon |
| Switch GlazeWM workspaces | Click a workspace or scroll over the workspace list |
| Change volume | Scroll on the upper half of the bar, outside the workspaces |
| Mute or unmute | Right-click the speaker |
| Change display brightness | Scroll on the lower half of the bar, on supported displays |

The brightness popup also appears when you use the brightness keys or the Windows slider on displays that report changes to Windows.

The session menu includes sign-out, restart and shutdown. Save your work before selecting a power action.

## Customize

On first launch, Caelestia writes `%APPDATA%\caelestia-win\config.toml`. Edit the existing sections in that file. If `config.json` is present in the same folder, it takes precedence.

```toml
[appearance]
profile_name = "Alex"
theme = "sakura"
dynamic_wallpaper = false
surface_opacity = 0.95
blur_sigma_dp = 22.0

[bar]
width_dp = 60.0
modules = ["logo", "workspaces", "spacer", "active_window", "spacer", "tray", "clock", "status_icons", "power"]
clock_24h = true

[interaction]
hover_dashboard = true
hover_popouts = true
hover_close_delay_ms = 280
hide_on_fullscreen = true
```

- **Themes** — Choose `caelestia`, `sakura` or `light`. Set `dynamic_wallpaper = true` for a wallpaper-derived dark palette.
- **Portrait** — Place a square `profile.png` beside the config and restart. Without a picture the profile card shows a moon.
- **Displays** — Edit the generated `monitors` entries. The default for `DISPLAY2` is a compact bar. Set `compact = false` to use the full layout.
- **GlazeWM** — The default endpoint is `ws://127.0.0.1:6123`. See the [window rule and gaps example](scripts/glazewm-snippet.yaml).
- **Reloading** — Layout and theme changes reload on save. Restart for changes to the portrait, weather provider settings or GlazeWM connection.

See the [configuration definitions and defaults](crates/caelestia-core/src/config.rs) for the complete field list.

### Weather and privacy

Weather uses [ipwho.is](https://ipwho.is/) to estimate your location and sends coordinates to [Open-Meteo](https://open-meteo.com/) for the forecast. For a manual location, set `auto_location = false` and supply `latitude`, `longitude` and `city` under `[weather]`. To disable weather requests entirely, use the following setting before starting the app.

```toml
[weather]
enabled = false
```

The window preview captures the focused window locally. Notifications depend on Windows granting listener access. Check previews, titles, locations and notifications before sharing a screenshot.

## Troubleshooting

- **No bar on one monitor?** Exit fullscreen or set `hide_on_fullscreen = false`. Check that the monitor is enabled in the config.
- **Two bars appear after sign-in?** Check the startup settings of any other bar you have installed.
- **No media controls or notifications?** Use an app that exposes a Windows media session. Notification access varies by Windows installation.
- **Updating or removing Caelestia?** Disable startup first if removing it. End `caelestia-shell.exe` in Task Manager, then replace or remove the extracted folder. Settings stay in `%APPDATA%\caelestia-win`.

## Build from source

Install [Rust stable for Windows](https://rustup.rs/) and [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) with Desktop development with C++ and the Windows SDK.

```powershell
git clone https://github.com/braces157/caelestia-win.git
cd caelestia-win
cargo test --workspace --locked
cargo build --release --locked
.\target\release\caelestia-shell.exe
```

The [core crate](crates/caelestia-core) handles layout, color, animation and state. The [shell crate](crates/caelestia-shell) connects Windows services to the renderer. See [Contributing](CONTRIBUTING.md) for visual checks and demo generation.

## Credits and license

Caelestia Win is an independent Windows project inspired by [Caelestia](https://github.com/caelestia-dots/shell). Original code is [MIT licensed](LICENSE). See [third-party notices](THIRD_PARTY.md) for the fonts, Material Symbols, color utilities and weather attribution.
