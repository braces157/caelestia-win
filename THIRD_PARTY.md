# Credits and notices

Caelestia Win is an independent Windows project inspired by [Caelestia Shell](https://github.com/caelestia-dots/shell). The upstream project has its own maintainers and license. This distribution uses a native Rust renderer and does not bundle the upstream QML shell.

## Color and typography

The original code in this repository is distributed under the [GNU General Public License v3.0](LICENSE). The following components retain their own terms. Font files are embedded in the Windows executable.

| Component | Attribution | Terms |
| --- | --- | --- |
| [Material Color Utilities](https://github.com/material-foundation/material-color-utilities) | Copyright 2022 Google LLC. The HCT reference math was adapted to Rust in `crates/caelestia-core/src/color.rs`. | [Apache 2.0](licenses/Apache-2.0.txt) |
| [Material Symbols Rounded and Outlined](https://github.com/google/material-design-icons) | Copyright 2026 Google LLC | [Apache 2.0](licenses/Apache-2.0.txt) |
| [Google Sans Flex](https://github.com/googlefonts/googlesans-flex) | Copyright 2015 Google LLC and The Google Sans Flex Authors | [SIL OFL 1.1](licenses/GoogleSansFlex-OFL.txt) |
| [Rubik](https://github.com/googlefonts/rubik) | Copyright 2015 The Rubik Project Authors | [SIL OFL 1.1](licenses/Rubik-OFL.txt) |
| [JetBrains Mono](https://github.com/JetBrains/JetBrainsMono) NF | Copyright 2020 The JetBrains Mono Project Authors. Patched by [Nerd Fonts](https://github.com/ryanoasis/nerd-fonts/tree/v3.4.0). | [SIL OFL 1.1](licenses/JetBrainsMono-OFL.txt) and [Nerd Fonts notices](licenses/NerdFonts.md) |

The Outlined font is a dashboard icon subset from Google Fonts.

The Linux distribution and Hyprland logos come from the Font Logos set in Nerd Fonts. They are trademarks of their projects, which do not endorse Caelestia Win.

## Integrations

- Workspace data and commands use MotionWM's local WebSocket server, which follows the [GlazeWM](https://github.com/glzr-io/glazewm) protocol.
- Weather data by [Open-Meteo](https://open-meteo.com/), available under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). The dashboard formats temperatures, dates and icons for display. Automatic location uses [ipwho.is](https://ipwho.is/).
- Synced lyrics are fetched from [LRCLIB](https://lrclib.net/) while the Media page is open.
- The README demo uses sample data rendered by Caelestia Win. No desktop recording is included.

The Rust dependency versions are pinned in [Cargo.lock](https://github.com/braces157/caelestia-win/blob/main/Cargo.lock).
