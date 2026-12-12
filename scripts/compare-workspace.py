"""Compare the reference workspace switch with Windows Graphics Capture. Python 3.10+."""
import argparse
import csv
import itertools
import json
import os
from pathlib import Path
import re
from statistics import median
import subprocess as sp
import tempfile

ROOT = Path(__file__).resolve().parents[1]


def test_executable():
    result = sp.check_output([
        "cargo", "test", "--locked", "--release", "-p", "caelestia-shell",
        "--no-run", "--message-format=json",
    ], text=True, cwd=ROOT)
    builds = map(json.loads, result.splitlines())
    return next(b["executable"] for b in builds if b.get("executable")
                and b["profile"]["test"] and b["target"]["name"] == "caelestia-shell")


def frames(source, filters, width, height, test=None):
    # Keep the capture thread free of Python processing. Use the original PTS,
    # never a constant-rate transcode that duplicates or discards samples.
    command = ["ffmpeg", "-hide_banner", "-nostats", *source, "-vf",
               filters + ",format=bgra,showinfo", "-fps_mode", "passthrough",
               "-f", "rawvideo", "-"]
    with tempfile.TemporaryFile() as raw, tempfile.TemporaryFile() as log:
        with sp.Popen(command, stdout=raw, stderr=log, stdin=sp.PIPE) as ff:
            try:
                if test:
                    output, _ = test.communicate(timeout=30)
                    if test.returncode:
                        raise RuntimeError(output[-1000:])
                    if ff.poll() is None:
                        try:
                            ff.communicate(b"q\n", timeout=3)
                        except sp.TimeoutExpired:
                            ff.kill()
                else:
                    ff.wait(timeout=30)
            finally:
                if ff.poll() is None:
                    ff.kill()
        log.seek(0)
        info = log.read().decode(errors="replace")
        timestamps = re.findall(r"pts_time:\s*([0-9.eE+-]+)", info)
        if not timestamps or (not test and ff.returncode):
            raise RuntimeError(info[-1000:])
        raw.seek(0)
        size = 4 * width * height
        for stamp in timestamps:
            data = raw.read(size)
            if len(data) != size:
                break
            yield float(stamp) * 1000, data


def reference(path):
    # First downward switch in the original 1920x1080 demo. Sample the red
    # highlight through its center, ignoring the white icon and dark text.
    source = ["-ss", "5.05", "-i", str(path), "-t", "0.70"]
    for t, frame in frames(source, "crop=20:228:20:40", 20, 228):
        rows = []
        for y in range(228):
            row = frame[y*80:(y+1)*80]
            if sum(85 < r < 192 and r-g > 32
                   for r, g in zip(row[2::4], row[1::4])) >= 6:
                rows.append(y+40)
        if len(rows) > 4:
            yield t, rows[0], rows[-1]


def capture(exe, monitor):
    env = dict(os.environ, CAELESTIA_MOTION_MONITOR=str(monitor),
               CAELESTIA_MOTION_TEST="1", CAELESTIA_COMPARE_WORKSPACE="1")
    with sp.Popen([exe, "motion_tests::visible_motion", "--exact", "--ignored",
                   "--nocapture"], env=env, cwd=ROOT, text=True, stdout=sp.PIPE,
                  stderr=sp.STDOUT) as test:
        for line in test.stdout:
            if line.startswith("CAPTURE "):
                _, hwnd, bar, scale = line.split()
                break
        else:
            raise RuntimeError(f"No test window on monitor {monitor}. Check the index.")
        scale = float(scale)
        w, h = int(bar), round(150*scale)
        source = ["-f", "lavfi", "-i",
                  f"gfxcapture=hwnd={hwnd}:max_framerate=240:capture_cursor=0:"
                  f"width={w}:height={h}:resize_mode=crop:premultiplied=1"]
        # The default compact bar starts with workspaces instead of a logo.
        compact = w / scale < 50
        first = round((16 if compact else 54)*scale)
        radius = round(9*scale)
        for t, frame in frames(source, "hwdownload", w, h, test):
            offset = 4*(4*w+4)
            blue, green = frame[offset:offset+2]
            if abs(green-229) > 3 or min(abs(blue-26), abs(blue-66)) > 3:
                continue
            rows = []
            for y in range(first, h):
                i = 4*(y*w + w//2 - radius)
                # Require a broad band of bright pixels to exclude small glyphs.
                if sum(r > 145 for r in frame[i+2:i+8*radius:4]) >= radius:
                    rows.append(y)
            if len(rows) > 4:
                yield blue > 46, (t, rows[0], rows[-1])


def analyze(name, samples, writer):
    if len(samples) < 10 or samples[-1][0]-samples[0][0] < 400:
        raise ValueError(f"{name} has insufficient coverage")
    centers = [(a+b)/2 for _, a, b in samples]
    start, end = median(centers[:3]), median(centers[-3:])
    if end-start < 10:
        raise ValueError(f"{name} has no clear downward motion. Check the video and crop.")
    times = [s[0] for s in samples]
    progress = [(y-start)/(end-start) for y in centers]

    def crossing(p):
        i = next(j for j, v in enumerate(progress) if v >= p)
        if not i:
            raise ValueError(f"{name} missing start of motion")
        portion = (p-progress[i-1])/(progress[i]-progress[i-1])
        return times[i-1] + portion*(times[i]-times[i-1]), i

    t10, lo = crossing(.1)
    t90, hi = crossing(.9)
    gap = max(b-a for a, b in itertools.pairwise(times[lo-1:hi+1]))
    for i, ((t, a, b), p) in enumerate(zip(samples, progress)):
        interval = round(t-times[i-1], 3) if i else ""
        writer.writerow([name, round(t, 3), round(t-t10, 3), a, b, round(p, 5), interval])
    warning = "  sparse capture" if gap > 1000/60+0.1 else ""
    print(f"{name:14} 10-90% {t90-t10:6.1f} ms   max sample gap {gap:5.1f} ms{warning}")
    return t90-t10, gap


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("video", type=Path, help="Original 1920x1080 Caelestia demo")
    parser.add_argument("--monitor", type=int, default=0)
    args = parser.parse_args()
    original = list(reference(args.video))
    exe = test_executable()
    samples = list(capture(exe, args.monitor))
    groups = [(target, [s for _, s in group]) for target, group in
              itertools.groupby(samples, key=lambda item: item[0])]
    if len(groups) != 10 or groups[0][0]:
        raise RuntimeError("Incomplete capture. Expected warmup and nine target changes.")
    path = ROOT / "target" / "motion" / f"comparison-{args.monitor}.csv"
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("w", newline="") as out:
        writer = csv.writer(out)
        writer.writerow(["switch", "pts_ms", "ms_from_10pct", "top_px", "bottom_px",
                         "progress", "interval_ms"])
        ref, _ = analyze("original", original, writer)
        results = []
        for i in range(1, len(groups), 2):
            # Include the resting position immediately before each switch.
            sequence = groups[i-1][1][-5:] + groups[i][1]
            results.append(analyze(f"switch-{i//2+1}", sequence, writer))
    duration = median(t for t, _ in results)
    print(f"Median {duration:.1f} ms, difference from reference {duration-ref:+.1f} ms")
    print("Crossings are interpolated. Capture gaps do not establish display drops.")
    print(path)


if __name__ == "__main__":
    main()
