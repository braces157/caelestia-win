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

## Check motion on a display

The opt-in motion test draws a temporary click-through overlay using sample data. It exercises workspace switches, popouts, dashboard slides and reversals, notifications, and volume feedback without changing workspaces. Set the monitor index to `0` for the primary display or `1` for the second display.

```powershell
$env:CAELESTIA_MOTION_TEST = '1'
$env:CAELESTIA_MOTION_MONITOR = '0'
try {
    cargo test --release --locked -p caelestia-shell visible_motion -- --ignored --nocapture
} finally {
    Remove-Item Env:CAELESTIA_MOTION_TEST, Env:CAELESTIA_MOTION_MONITOR
}
```

Each `FRAME` row reports the frame number, scene, step and three cumulative timings in milliseconds. They measure elapsed time through rendering, message dispatch and the wait for the compositor clock. For an independent check of displayed motion, record the test window. A small color marker at the upper left changes with each submission.

### Compare the workspace highlight with the reference video

With Python 3.10+ and FFmpeg with the Windows `gfxcapture` filter, run the following from the repository root. Supply the original 1920×1080 demo. The script looks for the red highlight in the first downward switch around 5.3 seconds.

```powershell
python scripts/compare-workspace.py "$HOME\Downloads\452581252-0840f496-575c-4ca6-83a8-87bb01a85c5f.mp4" --monitor 0
```

The script builds the release test, captures only the test window's upper sidebar and writes measurements to `target/motion/comparison-0.csv`. Use `--monitor 1` for the second display. It measures five downward switches using the default layout on each display. The compact layout has equal-height slots. The full layout moves from a shorter slot to a taller one.

Timing is the estimated time for the highlight center to cover 10% to 90% of its travel, interpolated between captured timestamps. The CSV includes both edges, normalized position and the interval since the previous sample. A gap over roughly 16.7 ms during the measured movement flags sparse capture. Such a gap can come from the recorder or the app. This check measures timing for one transition and cannot certify physical display refreshes.

## Report a problem

Include your Windows build, GPU, monitor scaling and refresh rates, and the shortest steps that reproduce the problem. Mention whether GlazeWM is running. For animation issues, distinguish first opening from repeated openings and note whether media was playing.

Remove window titles, notification text, network names and location data from any recording or configuration you share.
