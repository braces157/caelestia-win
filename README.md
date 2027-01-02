<div align="center">

# Caelestia Win

**A native Windows 11 desktop bar, dashboard and live audio visualizer, inspired by [Caelestia Shell](https://github.com/caelestia-dots/shell).**

[![Windows build](https://github.com/braces157/caelestia-win/actions/workflows/windows.yml/badge.svg)](https://github.com/braces157/caelestia-win/actions/workflows/windows.yml)
[![Latest release](https://img.shields.io/github/v/release/braces157/caelestia-win?color=c9b3f5&label=Windows%20x64)](https://github.com/braces157/caelestia-win/releases/latest)
[![License](https://img.shields.io/badge/license-GPL--3.0-a8d8c2)](LICENSE)

[**Download for Windows x64**](https://github.com/braces157/caelestia-win/releases/latest/download/caelestia-win-x64.zip) · [Screenshots](#screenshots) · [Start with Windows](#start-with-windows) · [Customize](#customize) · [Build](#build-from-source)

![Caelestia Win sidebar and dashboard cycling through the overview, media player, performance graphs and five-day forecast](docs/media/dashboard.gif)

<sub>Rendered by the app with sample data. The classic Frame sidebar and dashboard are shown together for the demo.</sub>

</div>

Anchor a translucent bar to any screen edge—or float it as a capsule, split pills or notch—and reveal a bento dashboard with your calendar, now playing, weather and system meters. Hover over bar modules for audio devices, network details, notifications or a live window preview. With MotionWM (or GlazeWM) running, switch workspaces straight from the bar.

- **7 bar styles × 4 edges** — Switch live between `frame`, `island`, `floating`, `edge`, `islands`, `pills` and `notch` on the `left`, `right`, `top` or `bottom` edge, with full or compact layouts per monitor.
- **Standalone Settings Hub** — A frosted-glass configuration window with 6 one-click presets (`Caelestia`, `Oyasumi`, `Focus`, `Minimal`, `Everything`, `Taskbar`), live previews for every style, module toggles and geometry sliders—released from memory when closed.
- **8 live audio visualizers** — Native WASAPI loopback spectrum (`cava`, `mirror`, `ribbon`, `led`, `matrix`, `dual`, `pulse`, `waveform`) with 6 color modes and 3 reactivity curves, running smoothly at your display refresh rate inside the bar's `media` pill, a standalone `visualizer` module, or the Media dashboard.
- **Workspaces & bar marks** — 7 workspace styles (`apps`, `single`, `dots`, `numbers`, `letters`, `pacman`, `lines`) with smooth/bouncy/snappy motion curves, plus 5 leading logo marks (`windows`, `blackhole`, `moon`, `sparkles`, `apps`) in 7 accent colors.
- **Taskbar** — Pinned and running apps with dock-style icons, unread badges, window lists and live previews. Group windows, show titles, pick a running mark, reorder the bar, and hide the Windows taskbar. No window manager needed.
- **Media, networks & notifications** — Control and seek playback with synced lyrics, pick audio output devices, join Wi-Fi networks, connect Bluetooth headsets with battery readouts, and manage grouped notifications with quick toggles.
- **Appearance** — Pick `caelestia`, `sakura` or `light`, pin a custom hex seed, or extract a Material You HCT dark scheme from your wallpaper behind live Windows Composition blur.
- **Native rendering** — Rust, Direct2D 1.1, DirectWrite and Windows Composition with embedded fonts and Material Symbols.

## Screenshots

### Bar styles

![Horizontal bar styles: Island, Islands, Floating, Pills, Notch and Edge rendered by Caelestia Win](docs/media/bar-styles.png)

<sub>Horizontal bar styles rendered offscreen by Caelestia Win. Every style also supports left, right and bottom placement (with the 4-edge concave `frame` on the left edge).</sub>

### Standalone Settings Hub

![Caelestia Win standalone Settings Hub showing Quick Presets, Bar position and live Bar Style previews](docs/media/settings-hub.png)

<details>
<summary><b>More screenshots</b> · Visualizer styles, Workspaces, Modules, Light theme, quick controls and notifications</summary>

#### Live audio visualizer (8 styles × 6 color modes, horizontal & vertical)

| Settings Hub — Visualizer | Horizontal & Vertical showcase |
| :---: | :---: |
| ![Settings Hub Visualizer page with live preview, 8 styles and 6 color modes](docs/media/settings-visualizer.png) | ![All 8 visualizer styles rendered in horizontal and vertical bar orientations](docs/media/visualizer-styles.png) |

#### Workspaces & Bar Modules

| Workspaces (7 styles & motion curves) | Modules, Logo marks & Colors |
| :---: | :---: |
| ![Settings Hub Workspaces page showing all 7 workspace styles and live animation feel curves](docs/media/settings-workspaces.png) | ![Settings Hub Modules and Bar page showing module toggles, 5 logo marks and 7 color swatches](docs/media/settings-modules.png) |

#### Light theme, quick controls & notifications

![Light dashboard](docs/media/light.png)

| Quick controls | Notification center |
| :---: | :---: |
| ![Volume and microphone controls](docs/media/audio.png)<br>![Wi-Fi network details](docs/media/network.png) | ![Notification center with sample messages](docs/media/notifications.png) |

</details>

## Install

1. Download the [Windows x64 ZIP](https://github.com/braces157/caelestia-win/releases/latest/download/caelestia-win-x64.zip) and extract the entire folder to a permanent location.
2. Run **`caelestia-shell.exe`**. Windows 11 and a Direct3D 11-capable graphics adapter are required. MotionWM is optional.
3. Press **Alt + Shift + D** to open the dashboard, or **right-click the bar logo** to open the Settings Hub. The shell reserves space along the bar edge by default; run `.\caelestia-shell.exe --no-appbar` for an overlay without reserving space.

The portable build is unsigned. The [release page](https://github.com/braces157/caelestia-win/releases/latest) includes a SHA-256 checksum. Weather uses automatic IP-based location by default. You can turn that off and choose a place in **Settings → Behavior → Weather**; see [Weather, lyrics and privacy](#weather-lyrics-and-privacy).

## Start with Windows

Turn on **Start with Windows** in Settings (**Behavior → Interaction & Startup**), or run from PowerShell in the extracted folder:

```powershell
.\caelestia-shell.exe --install-startup
.\caelestia-shell.exe --startup-status
```

By default, Caelestia registers a per-user Windows Startup entry (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`) so it launches at sign-in at normal priority, including on battery, and appears in Task Manager's Startup apps. Windows may delay `Run` entries behind Explorer.

For immediate sign-in launch, enable **Fast sign-in startup** in Settings (**Behavior → Interaction & Startup**) or pass `--fast` (alias `--task-scheduler`):

```powershell
.\caelestia-shell.exe --install-startup --fast
```

This registers a per-user Task Scheduler logon task directly via COM (no script, no admin) that launches alongside Explorer at normal priority and on battery, and does not appear in Task Manager's Startup apps. Both modes leave other bars and their startup settings alone. Enable startup again if you move the folder.

To disable automatic startup, turn off the switch in Settings or run `.\caelestia-shell.exe --uninstall-startup`. This leaves the current session running and removes both the Task Scheduler task (including any older `Caelestia Win - ...` task) and the `HKCU\...\Run` entry.

## Controls

| Action | Shortcut or gesture |
| --- | --- |
| Open Settings Hub | Right-click the bar logo, click your avatar on the dashboard, or click Settings in the notification center |
| Dashboard | **Alt + Shift + D**, click the logo or clock, or hover at the top center |
| Media / Performance / Weather tabs | Click the `media`, `sysmon`, or `weather` module on the bar (right-click `media` to play/pause) |
| Notification center | **Alt + Shift + N**, right-click the clock, or click/hover the `notifications` bell |
| Session menu | **Alt + Shift + P** or click the power icon |
| Toggle bar on/off | **Alt + Shift + B**, Windows taskbar tray icon click/menu, Session menu, Settings Hub → Behavior, or CLI (`--toggle`, `--hide`/`--off`, `--show`/`--on`) |
| Restart / Exit bar | Session menu, Settings Hub → Behavior, Windows taskbar tray icon menu, or CLI (`--restart`, `--exit`/`--quit`) |
| Refresh tray icons | Windows taskbar tray icon menu, Settings Hub → Behavior, or CLI (`--refresh-tray`) |
| Switch to, minimize or start an app | Click its button. Clicking a group again moves to its next window |
| Find and start an app | **Alt + Shift + Space** once the launcher is on. Arrows or Ctrl + N / P select, Enter starts, Esc closes |
| Rearrange app buttons | Drag a button along the bar. The order is saved, also for apps that are not pinned |
| Open a file with an app | Drag it from Explorer onto the app's button |
| Pin, close or open another window | Hover over or right-click an app button |
| Open a new window (or close, or nothing) | Middle-click an app button; choose the action in Settings → Taskbar |
| Switch MotionWM workspaces | Click a workspace or scroll over the workspace list |
| Change volume | Scroll on the upper half (vertical bar) or left half (horizontal bar), outside workspaces |
| Mute or unmute | Right-click the speaker icon |
| Change display brightness | Scroll on the lower half (vertical bar) or right half (horizontal bar), on supported displays |
| Set the volume of one app | Hover or click the speaker icon and open **App volumes**. Click an app's icon to mute it. Scroll when there are more than eight |
| Choose speakers or headphones | Hover or click the speaker icon and pick a device |
| Jump within a song | Click the arc around the cover, or the progress bar on the Media page |
| Read the whole song | Click the lyrics on the Media page; click a line to jump to it |
| Turn Wi-Fi or Bluetooth on or off | Hover or click its icon and use the switch |
| Join a saved network or connect a headset | Click it in the Wi-Fi or Bluetooth popup |
| Switch Windows power mode | Hover or click the battery icon and pick Saver, Balanced or Performance |
| Keep the PC and screen awake | Use the switch in the session menu or notification center; click the cup on the bar to stop |

The brightness popup also appears when you use the brightness keys or the Windows slider on displays that report changes to Windows.

The session menu includes keep awake, lock, sleep, sign-out, restart and shutdown, plus quick actions to hide, restart or exit the bar. Save your work before selecting a power action. Keep awake ends when Caelestia closes.

When the bar is turned off, Caelestia releases its reserved screen space and hands system tray ownership back to Windows Explorer while keeping the tray icon, **Alt + Shift + B** and CLI controls active. Launching `caelestia-shell.exe` again turns the bar back on.

Choosing an output device moves calls too, unless you picked a separate device for calls in Windows. Seeking works with players that support it.

## Customize

The **Settings Hub** (right-click the bar logo, or click your avatar on the dashboard) lets you switch presets, bar style, screen edge, workspace style, visualizer style/colors, modules, logo mark, theme, blur and geometry live. It writes changes back to your config file in place while preserving your comments and layout.

On first launch, Caelestia writes `%APPDATA%\caelestia-win\config.toml`. Edit that file directly (or click **Edit config.toml** in Settings) for per-monitor overrides, custom module ordering, hotkeys, weather and MotionWM settings. If `config.json` is present in the same folder, it takes precedence.

```toml
[appearance]
profile_name = "Alex"
theme = "caelestia"          # caelestia | sakura | light
dynamic_wallpaper = false
surface_opacity = 0.95
layer_opacity = 0.92
blur_sigma_dp = 22.0

[bar]
style = "island"             # frame | island | floating | edge | islands | pills | notch
position = "top"             # left | right | top | bottom
width_dp = 46.0
logo_style = "blackhole"     # windows | blackhole | moon | sparkles | apps
logo_color = "default"       # default | theme | white | gold | ice | rose | violet
workspace_style = "dots"     # apps | single | dots | numbers | letters | pacman | lines
workspace_anim = "bouncy"    # smooth | bouncy | snappy
clock_pill = true
show_date = true
show_battery_pct = true
show_signal_bars = true
modules = ["logo", "workspaces", "clock", "weather", "media", "status_icons", "power"]

# Live audio visualizer (shown in the `media` pill or standalone `visualizer` module)
viz_style = "cava"           # cava | mirror | ribbon | led | matrix | dual | pulse | waveform
viz_color = "theme"          # theme | gradient | spectrum | album | heat | mono
viz_reactivity = "balanced"  # calm | balanced | punchy
viz_bars = 12                # 4..=24
viz_hide_when_silent = false

[interaction]
hover_dashboard = true
hover_popouts = true
hover_close_delay_ms = 280
hide_on_fullscreen = true
```

- **Presets** — Pick **Caelestia** (classic left frame), **Oyasumi** (top island with black hole mark), **Focus** (three split floating pills), **Minimal** (dots & clock), **Everything** (full-width floating bar with all modules), or **Taskbar** (bottom bar with dock-style app buttons and popups that grow out of it) from Settings.
- **Modules** — Supported module names are `logo`, `workspaces`, `spacer`, `active_window`, `tasks`, `search`, `media`, `visualizer`, `weather`, `sysmon`, `tray`, `clock`, `notifications`, `status_icons` and `power`. Add `"visualizer"` in `config.toml` for a standalone bar visualizer alongside or instead of `"media"`.
- **Bar order** — Move modules and gaps with the arrows in **Settings → Taskbar → Bar Order**, or edit `modules` directly.
- **Linux touches** — Pick a logo of 9 distributions or Hyprland (`logo_style = "arch"` and so on), and set `profile_style = "fetch"` under `[appearance]` to list the system on the dashboard like fastfetch.
- **Launcher** — Turn on **Settings → Taskbar → App launcher**, or set `mode = "builtin"` under `[launcher]` and a key under `[hotkeys]`. Type to search every app in the Start menu, or to run a command. The `search` module adds a button for it next to the logo, which works without these settings too.
- **Themes & glass** — Choose `caelestia`, `sakura` or `light`, set `pinned_seed = "#a8627b"` for a fixed Material You accent, or enable `dynamic_wallpaper = true` for a wallpaper-derived dark palette. `surface_opacity` controls the bar/popup backdrop, `layer_opacity` controls pills and cards, and `blur_sigma_dp = 0` disables backdrop blur.
- **Portrait** — Place a square `profile.png` beside the config and restart. Without a picture the profile card shows a moon.
- **Displays** — Edit the generated `monitors` entries. The default for `DISPLAY2` is a compact bar. Set `compact = false` to use the full layout, or supply per-monitor `modules` and `bar_width_dp`.
- **MotionWM** — Workspaces come from MotionWM's `[bar_compat]` server at `ws://127.0.0.1:6123`; change the address under `[motionwm]`. MotionWM already leaves Caelestia's windows alone. GlazeWM speaks the same protocol, so it works too.
- **Reloading** — Bar styles, modules, visualizer settings and themes hot-reload on save. Restart for changes to the portrait, weather provider settings or MotionWM connection.

See the [configuration definitions and defaults](crates/caelestia-core/src/config.rs) for the complete field list.

### Taskbar

Add app buttons with the **Taskbar** preset, with **Settings → Taskbar → Show app buttons**, or by listing `"tasks"` in `modules`. Window tracking uses Windows itself, so it works without MotionWM. Workspaces still need MotionWM or GlazeWM.

```toml
[taskbar]
pinned = ['C:\Program Files\Mozilla Firefox\firefox.exe']  # or 'shell:AppsFolder\<app id>' for Store apps
order = []                    # filled in when you drag buttons
group = true                  # one button per app
show_labels = false           # window titles on top and bottom bars
label_width_dp = 120.0
icon_size_dp = 22.0           # 14..=40
spacing_dp = 4.0              # 0..=16
indicator = "dot"             # dot | line | pill | none
mark_color = "theme"          # theme | white | gold | ice | rose | violet
button_rounding_dp = 8.0      # 0..=20
hover_zoom = 1.35             # 1..=1.6, 1 turns growth off
show_badges = true
max_items = 14                # 3..=30, the rest go into a "more" popup
this_monitor_only = false     # each bar lists only the windows on its screen
hover_preview = true
middle_click = "new"          # new | close | none
logo_action = "dashboard"     # dashboard | start_menu | launcher
windows_key = "start_menu"    # start_menu | dashboard | launcher
hide_windows_taskbar = false
```

These settings are under `[bar]`. `connected_popups` and `auto_hide` do not apply to the classic left frame:

```toml
[bar]
connected_popups = false      # popups grow out of edge and frame bars; the Taskbar preset turns it on
auto_hide = false             # touch the screen edge to bring the bar back
auto_hide_delay_ms = 500
dashboard_position = "center"  # button | left | center | right
popup_position = "button"      # same choices; top and bottom on vertical bars
clock_action = "dashboard"     # dashboard | calendar (a popup of its own)
```

- Joined popups that reach the end of the bar grow out of the screen edge as well. The session menu, notifications and volume display grow out of the side edge.
- **Badges** count waiting Windows notifications per app, or the number an app puts in its title, such as `(3) Discord`. Apps that flash their taskbar button hop and bring back a hidden bar.
- **Icon position** puts app icons on the left (or top) or in the center by moving `"tasks"` between the gaps in `modules`.
- **Import Windows taskbar pins** copies desktop apps. Pin Store apps from their button instead. A shortcut that passes arguments, such as a browser profile or a web app, is kept as its own pin. Its windows get a button beside it, because they belong to the program behind it.
- Compact bars (`DISPLAY2` by default) use `compact_modules`. Turn on **Also on compact bars**, or add `"tasks"` there, for app buttons on that screen.
- **Hide the Windows taskbar** hides it on every screen without closing Explorer. It returns with its old auto-hide setting when the bar is turned off or exits. A small guard process also restores it after a crash. If it ever stays hidden, start Caelestia and turn the option off, or restart `explorer.exe`.

- **Windows key** opens the dashboard or the launcher instead of the Start menu when pressed alone. With the dashboard open you can type right away to search, as in the Start menu. Shortcuts such as Win + E stay the same, and Ctrl + Esc still opens Start. While a program that runs as administrator has the focus, Windows does not tell Caelestia about the key, so Start opens.

### Weather, lyrics and privacy

Weather uses [ipwho.is](https://ipwho.is/) to estimate your location and sends coordinates to [Open-Meteo](https://open-meteo.com/) for the forecast. To choose the place yourself, turn off **Location from IP address** in **Settings → Behavior → Weather**, click the search field, type or paste a district or city and press Enter. The search text goes to Open-Meteo's place search, and ipwho.is is no longer asked. The same can be set as `auto_location = false` with `latitude`, `longitude` and `city` under `[weather]`; while `auto_location` is on, those coordinates are not used. To disable weather requests entirely, set the following before starting the app:

```toml
[weather]
enabled = false
```

While the Media page is open, Caelestia asks [LRCLIB](https://lrclib.net/) for lyrics, sending the song's title, artist and album. Turn this off in **Settings → Behavior**, or with:

```toml
[media]
lyrics = false
```

The audio visualizer reads your PC's playback mix locally via WASAPI loopback only while the Media page is open or an active bar `media` / `visualizer` module is shown. Audio is processed in memory for FFT bands only—nothing is recorded or sent over the network. Windows lists nearby Wi-Fi networks only to apps allowed to use your location.

The window preview captures the focused window locally. Notifications depend on Windows granting listener access. Check previews, titles, locations and notifications before sharing a screenshot.

## Troubleshooting

- **No bar on one monitor?** Exit fullscreen or set `hide_on_fullscreen = false`. Check that the monitor is enabled in the config.
- **Two bars appear after sign-in?** Check the startup settings of any other bar you have installed.
- **No processor temperature on the Performance page?** Windows only gives it to drivers. Caelestia reads it from MSI Afterburner (turn on **CPU temperature** under Monitoring) or Core Temp while one of them runs.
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

Without Visual Studio, the `x86_64-pc-windows-gnu` toolchain also works. Put [MinGW-w64](https://winlibs.com/) (`gcc` and `windres`) and Cargo on PATH, then run the same commands.

The [core crate](crates/caelestia-core) handles layout, color, animation, presets and state. The [shell crate](crates/caelestia-shell) connects Windows services to the Direct2D/DirectComposition renderer. See [Contributing](CONTRIBUTING.md) for visual checks and demo generation.

## Credits and license

Caelestia Win is an independent Windows project inspired by [Caelestia](https://github.com/caelestia-dots/shell). Original code is licensed under [GPL-3.0](LICENSE). See [third-party notices](THIRD_PARTY.md) for the fonts, Material Symbols, color utilities, weather and lyrics attribution.
