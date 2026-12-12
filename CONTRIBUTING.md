# Contributing to Caelestia Win

Use a Windows 11 machine with the stable Rust MSVC toolchain and the Windows SDK. Run commands from the repository root.

## Before opening a pull request

- Run `cargo test --workspace --locked` and `cargo build --release --locked`.
- For layout or input changes, check both regular and high-DPI displays. Verify click targets after opening, closing and reversing a tab transition.
- For rendering changes, run the hidden compositor test on a desktop with a Direct3D 11 adapter.

```powershell
cargo test --locked -p caelestia-shell hidden_compositor_reveal -- --ignored
```

## Reproduce the demo

With FFmpeg available on PATH, run `.\scripts\render-demo.ps1`. This draws the sidebar and four tabs offscreen using sample data. It writes the README GIF and screenshots to `docs/media` and a video to `target/demo/dashboard.mp4`. The clock and calendar use the local date and time.

To inspect all sample panels without re-encoding the demo, run the following in PowerShell.

```powershell
$env:SHELL_RENDER_DIR = (New-Item -ItemType Directory -Force target/previews).FullName
cargo test --locked -p caelestia-shell render_shell
Remove-Item Env:SHELL_RENDER_DIR
```

The offscreen tests leave the desktop and tray untouched. The separate `--verify` executable mode runs live desktop services and captures the monitors. Keep those files private unless you have reviewed them.

## Report a problem

Include your Windows build, GPU, monitor scaling and refresh rates, and the shortest steps that reproduce the problem. Mention whether GlazeWM is running. For animation issues, distinguish first opening from repeated openings and note whether media was playing.

Remove window titles, notification text, network names and location data from any recording or configuration you share.
