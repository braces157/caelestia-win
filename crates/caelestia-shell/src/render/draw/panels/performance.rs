//! Full-width resource dials and live hardware, throughput and power readings.
use super::*;

pub(in crate::render::draw) fn draw_performance(
    dc: &ID2D1DeviceContext,
    fonts: &FontEngine,
    snap: &RenderSnapshot<'_>,
    bounds: RectF,
    scale: f32,
    stroke: &ID2D1StrokeStyle,
    usage: [f32; 3],
) -> Result<()> {
    let p = snap.palette;
    let ui = Panel::new(dc, fonts, p, bounds, scale);
    let (w, h) = (ui.width(), ui.height());
    let g = snap.gauges;
    let split = h * 0.588;
    let radius = (w * 0.102).min(split * 0.33);
    let metrics = [
        ("Memory", "memory_alt", p.tertiary, format!("{:.1} / {:.0} GiB", g.ram_used_gb, g.ram_total_gb)),
        ("Processor", "memory", p.primary, "CPU usage".into()),
        ("Storage", "hard_drive", p.secondary, format!("{:.0} / {:.0} GiB", g.disk_used_gb, g.disk_total_gb)),
    ];
    for (i, (label, icon, color, detail)) in metrics.into_iter().enumerate() {
        let x = w * (i as f32 + 0.5) / 3.;
        let y = split * 0.53;
        let pct = usage[i].clamp(0., 100.);
        let center = ui.px(r(x, y, radius, radius));
        draw_m3_segmented_arc(
            dc,
            stroke,
            center.x,
            center.y,
            center.w,
            center.w * 0.073,
            135.,
            270.,
            pct / 100.,
            color,
            p.surface_container_highest,
        )?;
        ticks(&ui, center, pct, color)?;
        let band = |offset: f32, height: f32| r(x - radius, y + offset * radius, radius * 2., height * radius);
        ui.text(band(-0.57, 0.26), label, 14., color, DWRITE_TEXT_ALIGNMENT_CENTER, true)?;
        percent(&ui, x, y - radius * 0.04, pct.round() as u8, radius * 0.56)?;
        ui.text(band(0.31, 0.24), &detail, 12.5, p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_CENTER, false)?;
        ui.symbol(band(0.72, 0.27), icon, 18., color)?;
    }

    ui.line(0., split, w)?;
    let pad = w * 0.033;
    let top = split + (h - split) * 0.15;
    let bottom = h - (top - split);
    let hardware_end = if snap.battery.present { w / 3. } else { w * 0.44 };
    let network_end = if snap.battery.present { w * 0.727 } else { w };
    let section = |left: f32, right: f32, label: &str| -> Result<RectF> {
        if left > 0. {
            ui.fill(r(left, top, 1. / scale, bottom - top), 0., p.outline.with_alpha(0.25))?;
        }
        let x = left + pad;
        let width = right - x - pad;
        ui.text(r(x, top, width, 22.), label, 16., p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
        Ok(r(x, top + 33., width, bottom - top - 33.))
    };
    let hw = section(0., hardware_end, "Hardware")?;
    for (i, (icon, label, name)) in
        [("memory", "Processor", &g.cpu_name), ("desktop_windows", "Graphics", &g.gpu_name)].into_iter().enumerate()
    {
        let y = hw.y + i as f32 * (hw.h - 38.);
        ui.symbol(r(hw.x, y, 17., 38.), icon, 17., p.primary)?;
        ui.text(
            r(hw.x + 25., y, hw.w - 25., 16.),
            label,
            11.,
            p.on_surface_variant,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            false,
        )?;
        let name = name.replace("(R)", "").replace("(TM)", "");
        let size = (13. * (hw.w - 25.) / ui.text_width(&name, 13.)?).clamp(11., 13.);
        ui.text(
            r(hw.x + 25., y + 16., hw.w - 25., 22.),
            &name,
            size,
            p.on_surface,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            false,
        )?;
    }
    network(&ui, section(hardware_end, network_end, "Network")?, g)?;
    if snap.battery.present {
        battery(&ui, section(network_end, w, "Battery")?, snap.battery)?;
    }
    Ok(())
}

fn ticks(ui: &Panel, center: RectF, pct: f32, accent: Rgba) -> Result<()> {
    let active = brush(ui.dc, accent)?;
    let inactive = brush(ui.dc, ui.p.outline.with_alpha(0.45))?;
    for i in 0..=50 {
        let major = i % 5 == 0;
        let angle = (135. + 270. * i as f32 / 50.).to_radians();
        let tick = |k: f32| Vector2::new(center.x + k * center.w * angle.cos(), center.y + k * center.w * angle.sin());
        let ink = if pct > 0. && i as f32 * 2. <= pct { &active } else { &inactive };
        unsafe {
            ink.SetOpacity(if major { 1. } else { 0.55 });
            ui.dc.DrawLine(
                tick(1.11),
                tick(if major { 1.2 } else { 1.155 }),
                ink,
                ui.scale * if major { 1.15 } else { 0.8 },
                None,
            );
        }
    }
    Ok(())
}

// Center the pair as a unit, including one- and three-digit values.
fn percent(ui: &Panel, cx: f32, cy: f32, value: u8, size: f32) -> Result<()> {
    let digits = value.to_string();
    let width = ui.text_width(&digits, size)?;
    let unit = size * 0.51;
    let x = cx - (width + ui.text_width("%", unit)? + 2.) / 2.;
    ui.text(
        r(x, cy - size * 0.7, width + 2., size * 1.4),
        &digits,
        size,
        ui.p.on_surface,
        DWRITE_TEXT_ALIGNMENT_LEADING,
        false,
    )?;
    ui.text(
        r(x + width + 2., cy - size * 0.17, size, unit * 1.4),
        "%",
        unit,
        ui.p.on_surface,
        DWRITE_TEXT_ALIGNMENT_LEADING,
        false,
    )
}

fn battery(ui: &Panel, b: RectF, batt: &BatteryState) -> Result<()> {
    let p = ui.p;
    let (icon, status) = if batt.charging {
        ("bolt", "Charging")
    } else if batt.plugged_in {
        ("power", "Plugged in")
    } else {
        ("battery_full", "On battery")
    };
    let size = (b.w * if batt.percent >= 100 { 0.185 } else { 0.22 }).min(40.);
    let width = ui.text_width(status, 12.)?;
    let cy = b.y + b.h * 0.32;
    let pct = batt.percent.min(100);
    percent(ui, b.x + (b.w - width - 26.) * 0.46, cy, pct, size)?;
    ui.symbol(r(b.right() - width - 22., cy - 7., 17., 24.), icon, 16., p.primary)?;
    ui.text(
        r(b.right() - width, cy - 7., width + 2., 24.),
        status,
        12.,
        p.on_surface_variant,
        DWRITE_TEXT_ALIGNMENT_LEADING,
        false,
    )?;
    let step = b.w / 40.;
    let on = brush(ui.dc, if pct <= 15 && !batt.plugged_in { p.error } else { p.primary })?;
    let off = brush(ui.dc, p.surface_container_highest)?;
    let filled = (pct as f32 * 0.4).round() as usize;
    for i in 0..40 {
        let bar = r(b.x + step * i as f32, b.bottom() - 24., step * 0.61, 21.);
        unsafe { ui.dc.FillRoundedRectangle(&rrect(ui.px(bar), 1.2 * ui.scale), if i < filled { &on } else { &off }) };
    }
    Ok(())
}

fn network(ui: &Panel, b: RectF, g: &SysGaugesState) -> Result<()> {
    let p = ui.p;
    let first = b.w * 0.54;
    for (offset, width, icon, label, value, accent) in [
        (0., first, "arrow_downward", "Download", g.net_down_bps, p.tertiary),
        (first, b.w - first, "arrow_upward", "Upload", g.net_up_bps, p.primary),
    ] {
        let x = b.x + offset;
        let speed = format_net_speed(value);
        let size =
            ((width - 22.) * 11. / (ui.text_width(label, 11.)? + ui.text_width(&speed, 12.)? + 7.)).clamp(9., 11.);
        let label_w = ui.text_width(label, size)?;
        ui.symbol(r(x, b.y, 15., 20.), icon, 15., accent)?;
        ui.text(
            r(x + 18., b.y, label_w + 2., 20.),
            label,
            size,
            p.on_surface_variant,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            false,
        )?;
        ui.text(
            r(x + label_w + 25., b.y, width - label_w - 24., 20.),
            &speed,
            size + 1.,
            p.on_surface,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            false,
        )?;
    }
    let plot = r(b.x, b.y + 33., b.w, b.h - 37.);
    if g.net_down_hist.len().max(g.net_up_hist.len()) < 2 {
        return ui.text(plot, "Collecting data…", 12., p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_CENTER, false);
    }
    let grid = brush(ui.dc, p.outline.with_alpha(0.4))?;
    for y in [plot.y, plot.y + plot.h / 2., plot.bottom()] {
        for i in 0..(plot.w / 5.) as usize {
            let dash = ui.px(r(plot.x + i as f32 * 5., y, 2., 1. / ui.scale));
            unsafe { ui.dc.FillRectangle(&rect_d2d(dash), &grid) };
        }
    }
    let peak = g.net_down_hist.iter().chain(&g.net_up_hist).copied().fold(1024., f32::max);
    series(ui, ui.px(plot), &g.net_down_hist, peak, p.tertiary)?;
    series(ui, ui.px(plot), &g.net_up_hist, peak, p.primary)
}

fn series(ui: &Panel, plot: RectF, values: &[f32], peak: f32, color: Rgba) -> Result<()> {
    if values.len() < 2 {
        return Ok(());
    }
    let dc = ui.dc;
    let points: Vec<_> = values
        .iter()
        .enumerate()
        .map(|(i, v)| {
            Vector2::new(
                plot.x + plot.w * i as f32 / (values.len() - 1) as f32,
                plot.bottom() - plot.h * (v / peak).clamp(0., 1.),
            )
        })
        .collect();
    let ink = brush(dc, color)?;
    let fill = gradient(
        dc,
        Vector2::new(plot.x, plot.y),
        Vector2::new(plot.x, plot.bottom()),
        color.with_alpha(0.36),
        color.with_alpha(0.02),
    )?;
    let last = points[points.len() - 1];
    unsafe {
        let path = dc.GetFactory()?.CreatePathGeometry()?;
        let sink = path.Open()?;
        sink.BeginFigure(Vector2::new(plot.x, plot.bottom()), D2D1_FIGURE_BEGIN_FILLED);
        sink.AddLines(&points);
        sink.AddLine(Vector2::new(plot.right(), plot.bottom()));
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
        dc.FillGeometry(&path, &fill, None);
        let line = dc.GetFactory()?.CreatePathGeometry()?;
        let sink = line.Open()?;
        sink.BeginFigure(points[0], D2D1_FIGURE_BEGIN_HOLLOW);
        sink.AddLines(&points[1..]);
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        sink.Close()?;
        dc.DrawGeometry(&line, &ink, 1.6 * ui.scale, None);
        let dot = D2D1_ELLIPSE { point: last, radiusX: 2.7 * ui.scale, radiusY: 2.7 * ui.scale };
        dc.FillEllipse(&dot, &ink);
        dc.DrawEllipse(&dot, &brush(dc, ui.p.surface)?, ui.scale, None);
    }
    Ok(())
}

fn format_net_speed(bps: f32) -> String {
    if bps >= 1024.0 * 1024.0 * 1024.0 {
        format!("{:.1} GB/s", bps / (1024.0 * 1024.0 * 1024.0))
    } else if bps >= 1024.0 * 1024.0 {
        format!("{:.1} MB/s", bps / (1024.0 * 1024.0))
    } else if bps >= 1024.0 {
        format!("{:.0} KB/s", bps / 1024.0)
    } else {
        format!("{:.0} B/s", bps.max(0.0))
    }
}
