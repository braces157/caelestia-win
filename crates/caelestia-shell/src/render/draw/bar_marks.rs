//! Bar brand marks and compact bar widgets (logos, signal bars, battery gauge, mini sysmon/media/notifs).
use super::*;
use caelestia_core::config::LogoStyle;

#[inline]
fn sanitize_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 { scale } else { 1.0 }
}

/// Returns `(hot, warm, cool, glow)` colors for bar brand marks.
/// Supported keys: `"default"`, `"theme"`, `"white"`, `"gold"`, `"ice"`, `"rose"`, `"violet"`.
pub(crate) fn logo_palette(color_key: &str, pal: &M3DarkPalette) -> (Rgba, Rgba, Rgba, Rgba) {
    let key = color_key.trim();
    if key.eq_ignore_ascii_case("theme") {
        return (mix_rgba(pal.primary, pal.on_surface, 0.35), pal.primary, pal.tertiary, pal.primary);
    }
    const PRESETS: [(&str, u32, u32, u32, u32); 5] = [
        ("white",  0xffffff, 0xe8eef7, 0xb8c4d8, 0xdfe8f8),
        ("gold",   0xfff8e0, 0xffc857, 0xe68a2e, 0xffb842),
        ("ice",    0xf0fcff, 0x7cd9ff, 0x528bff, 0x63caff),
        ("rose",   0xfff0f5, 0xff8fb8, 0xc85ca8, 0xff78ad),
        ("violet", 0xf6f0ff, 0xc29bff, 0x6f4aff, 0xaa7dff),
    ];
    let rgb = |h: u32| Rgba::from_rgb(((h >> 16) & 0xff) as u8, ((h >> 8) & 0xff) as u8, (h & 0xff) as u8);
    PRESETS
        .iter()
        .find(|(name, ..)| key.eq_ignore_ascii_case(name))
        .map_or(
            (rgb(0xfff6e4), rgb(0xffb35c), rgb(0xa46bff), rgb(0xff9d4d)),
            |&(_, h, w, c, g)| (rgb(h), rgb(w), rgb(c), rgb(g)),
        )
}

#[inline]
fn is_default_or_theme(color_key: &str) -> bool {
    let key = color_key.trim();
    key.is_empty()
        || key.eq_ignore_ascii_case("default")
        || key.eq_ignore_ascii_case("theme")
}

#[inline]
pub(super) fn logo_accent(color_key: &str, pal: &M3DarkPalette) -> Rgba {
    if is_default_or_theme(color_key) {
        pal.primary
    } else {
        logo_palette(color_key, pal).1
    }
}

/// Linux logos wear their own color unless one was picked.
pub(super) fn distro_color(color_key: &str, brand: u32, pal: &M3DarkPalette) -> Rgba {
    let key = color_key.trim();
    if key.is_empty() || key.eq_ignore_ascii_case("default") {
        Rgba::from_rgb((brand >> 16) as u8, (brand >> 8) as u8, brand as u8)
    } else {
        logo_accent(key, pal)
    }
}

/// Draws a logo character so that its ink, not its cell, is `size` large and
/// centered. These characters overhang their cells by different amounts.
pub(super) fn draw_distro(
    dc: &ID2D1DeviceContext, fonts: &FontEngine, glyph: char, color: Rgba, size: f32, bounds: RectF,
) -> Result<()> {
    let text = glyph.to_string();
    let room = size * 4.0;
    let ink = |px: f32| -> Result<(windows::Win32::Graphics::DirectWrite::IDWriteTextLayout, RectF)> {
        let format = fonts.create_format(FAMILY_MONO, px, FontEngine::weight_normal(), DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, false)?;
        let layout = fonts.layout(&format, &text, room, room)?;
        let over = unsafe { layout.GetOverhangMetrics()? };
        Ok((layout, RectF::new(-over.left, -over.top, room + over.left + over.right, room + over.top + over.bottom)))
    };
    let (_, first) = ink(size)?;
    let px = size * size / first.w.max(first.h).max(1.0);
    let (layout, r) = ink(px)?;
    let at = Vector2::new(bounds.x + bounds.w * 0.5 - (r.x + r.w * 0.5), bounds.y + bounds.h * 0.5 - (r.y + r.h * 0.5));
    let ink = brush(dc, color)?;
    unsafe { dc.DrawTextLayout(at, &layout, &ink, windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_NONE) };
    Ok(())
}

/// Draws the configured bar logo mark centered inside `bounds`.
pub(crate) fn draw_bar_logo(
    dc: &ID2D1DeviceContext,
    cache: &RenderCache,
    fonts: &FontEngine,
    bounds: RectF,
    scale: f32,
    compact: bool,
    style: LogoStyle,
    color_key: &str,
    pal: &M3DarkPalette,
) -> Result<()> {
    if bounds.w <= 1.0 || bounds.h <= 1.0 {
        return Ok(());
    }
    let scale = sanitize_scale(scale);
    match style {
        LogoStyle::Windows => draw_windows_mark(dc, cache, bounds, scale, compact, color_key, pal),
        LogoStyle::BlackHole => draw_black_hole_mark(dc, cache, bounds, scale, compact, color_key, pal),
        LogoStyle::Moon => draw_moon_mark(dc, cache, bounds, scale, compact, color_key, pal),
        LogoStyle::Sparkles => draw_sparkles_mark(dc, fonts, bounds, scale, compact, color_key, pal),
        LogoStyle::Apps => draw_apps_mark(dc, cache, bounds, scale, compact, color_key, pal),
        distro => {
            let Some((glyph, brand)) = distro.distro() else { return Ok(()) };
            let size = ((if compact { 17.0 } else { 21.0 }) * scale).min(bounds.w.min(bounds.h) * 0.96);
            draw_distro(dc, fonts, glyph, distro_color(color_key, brand, pal), size, bounds)
        }
    }
}

fn draw_windows_mark(
    dc: &ID2D1DeviceContext,
    cache: &RenderCache,
    bounds: RectF,
    scale: f32,
    compact: bool,
    color_key: &str,
    pal: &M3DarkPalette,
) -> Result<()> {
    let size = ((if compact { 15.0 } else { 18.0 }) * scale).min(bounds.w.min(bounds.h) * 0.88).max(4.0);
    let gap = ((if compact { 1.6 } else { 2.0 }) * scale).min(size * 0.16);
    let pane = (size - gap) * 0.5;
    let radius = (if compact { 1.1 } else { 1.35 }) * scale;
    let (x0, y0) = (bounds.x + (bounds.w - size) * 0.5, bounds.y + (bounds.h - size) * 0.5);
    let (tl, br_col) = if is_default_or_theme(color_key) {
        let (hot, warm, cool, _) = logo_palette("theme", pal);
        (mix_rgba(warm, hot, 0.40), mix_rgba(warm, cool, 0.35))
    } else {
        let (hot, warm, cool, _) = logo_palette(color_key, pal);
        (mix_rgba(warm, hot, 0.38), mix_rgba(warm, cool, 0.48))
    };
    let grad = linear_brush(dc, cache, Vector2::new(x0, y0), Vector2::new(x0 + size, y0 + size), &[
        D2D1_GRADIENT_STOP { position: 0.0, color: col(tl) },
        D2D1_GRADIENT_STOP { position: 1.0, color: col(br_col) },
    ])?;
    for row in 0..2 {
        for c in 0..2 {
            fill_rr_with(dc, RectF::new(x0 + c as f32 * (pane + gap), y0 + row as f32 * (pane + gap), pane, pane), radius, &grad.cast()?);
        }
    }
    Ok(())
}

/// Oyasumi's 5-layer Gargantua black hole: outer glow, lensing halo, back disk, shadow + photon ring, front disk.
fn draw_black_hole_mark(
    dc: &ID2D1DeviceContext,
    cache: &RenderCache,
    bounds: RectF,
    scale: f32,
    compact: bool,
    color_key: &str,
    pal: &M3DarkPalette,
) -> Result<()> {
    let size = ((if compact { 22.0 } else { 28.0 }) * scale).min(bounds.w.min(bounds.h) * 1.12);
    let (cx, cy) = (bounds.x + bounds.w * 0.5, bounds.y + bounds.h * 0.5);
    let center = Vector2::new(cx, cy);
    let (shadow_r, disk_r, glow_r, tilt_y) = (size * 0.16, size * 0.47, size * 0.65, 0.22_f32);
    let (hot, warm, cool, glow) = logo_palette(color_key, pal);

    let glow_br = radial_brush(dc, cache, center, glow_r, &[
        D2D1_GRADIENT_STOP { position: 0.0, color: col(glow.with_alpha(0.32)) },
        D2D1_GRADIENT_STOP { position: 0.38, color: col(glow.with_alpha(0.11)) },
        D2D1_GRADIENT_STOP { position: 1.0, color: col(glow.with_alpha(0.0)) },
    ])?;
    unsafe { dc.FillEllipse(&D2D1_ELLIPSE { point: center, radiusX: glow_r, radiusY: glow_r }, &glow_br) };

    let ri = (shadow_r * 1.35) / disk_r;
    let disk_br = radial_brush(dc, cache, center, disk_r, &[
        D2D1_GRADIENT_STOP { position: 0.0, color: col(hot.with_alpha(0.0)) },
        D2D1_GRADIENT_STOP { position: (ri * 0.85).clamp(0.05, 0.85), color: col(hot.with_alpha(0.0)) },
        D2D1_GRADIENT_STOP { position: ri.clamp(0.1, 0.9), color: col(hot.with_alpha(0.95)) },
        D2D1_GRADIENT_STOP { position: (ri + (1.0 - ri) * 0.22).min(0.95), color: col(warm.with_alpha(0.82)) },
        D2D1_GRADIENT_STOP { position: (ri + (1.0 - ri) * 0.58).min(0.98), color: col(cool.with_alpha(0.38)) },
        D2D1_GRADIENT_STOP { position: 1.0, color: col(cool.with_alpha(0.0)) },
    ])?;

    let mut prev = Matrix3x2::default();
    unsafe { dc.GetTransform(&mut prev) };
    let res = (|| -> Result<()> {
        let hole_xf = Matrix3x2::translation(-cx, -cy) * Matrix3x2::rotation(-9.0) * Matrix3x2::translation(cx, cy) * prev;
        let squash_xf = Matrix3x2::translation(-cx, -cy) * Matrix3x2::scale(1.0, tilt_y) * Matrix3x2::translation(cx, cy) * hole_xf;
        unsafe { dc.SetTransform(&hole_xf) };

        for i in 0..3 {
            let fi = i as f32;
            let rr = shadow_r * 1.12 + fi * size * 0.022;
            let halo_br = linear_brush(dc, cache, Vector2::new(cx, cy - rr), Vector2::new(cx, cy + rr), &[
                D2D1_GRADIENT_STOP { position: 0.0, color: col(hot.with_alpha((0.85 - fi * 0.25).max(0.0))) },
                D2D1_GRADIENT_STOP { position: 0.45, color: col(warm.with_alpha((0.45 - fi * 0.12).max(0.0))) },
                D2D1_GRADIENT_STOP { position: 1.0, color: col(cool.with_alpha((0.35 - fi * 0.10).max(0.0))) },
            ])?;
            unsafe { dc.DrawEllipse(&D2D1_ELLIPSE { point: center, radiusX: rr, radiusY: rr }, &halo_br, (size * (0.036 - fi * 0.008)).max(0.6 * scale), None) };
        }
        unsafe {
            dc.SetTransform(&squash_xf);
            dc.FillEllipse(&D2D1_ELLIPSE { point: center, radiusX: disk_r, radiusY: disk_r }, &disk_br);
            dc.SetTransform(&hole_xf);
        }
        fill_ellipse(dc, cx, cy, shadow_r, shadow_r, Rgba::from_rgb(0, 0, 0))?;
        let photon = brush(dc, hot.with_alpha(0.88))?;
        unsafe {
            dc.DrawEllipse(&D2D1_ELLIPSE { point: center, radiusX: shadow_r, radiusY: shadow_r }, &photon, (size * 0.022).max(0.75 * scale), None);
            dc.PushAxisAlignedClip(&D2D_RECT_F { left: cx - disk_r, top: cy, right: cx + disk_r, bottom: cy + disk_r }, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            dc.SetTransform(&squash_xf);
            dc.FillEllipse(&D2D1_ELLIPSE { point: center, radiusX: disk_r, radiusY: disk_r }, &disk_br);
            dc.SetTransform(&hole_xf);
            dc.PopAxisAlignedClip();
        }
        Ok(())
    })();
    unsafe { dc.SetTransform(&prev) };
    res
}

fn draw_unit_geometry(
    dc: &ID2D1DeviceContext,
    geo: &ID2D1PathGeometry,
    cx: f32,
    cy: f32,
    scale: f32,
    fill: &windows::Win32::Graphics::Direct2D::ID2D1Brush,
) {
    let mut prev = Matrix3x2::default();
    unsafe {
        dc.GetTransform(&mut prev);
        let xf = Matrix3x2::scale(scale, scale) * Matrix3x2::translation(cx, cy) * prev;
        dc.SetTransform(&xf);
        dc.FillGeometry(geo, fill, None);
        dc.SetTransform(&prev);
    }
}

fn draw_four_point_star(
    dc: &ID2D1DeviceContext,
    cache: &RenderCache,
    cx: f32,
    cy: f32,
    r: f32,
    fill: &ID2D1SolidColorBrush,
) -> Result<()> {
    let geo = cache.unit_star(dc)?;
    draw_unit_geometry(dc, geo, cx, cy, r, &fill.cast()?);
    Ok(())
}

/// Luminous crescent moon mark with soft radial glow, excluded-circle crescent, and 2 tiny sparkles.
fn draw_moon_mark(
    dc: &ID2D1DeviceContext,
    cache: &RenderCache,
    bounds: RectF,
    scale: f32,
    compact: bool,
    color_key: &str,
    pal: &M3DarkPalette,
) -> Result<()> {
    let size = ((if compact { 17.5 } else { 21.5 }) * scale).min(bounds.w.min(bounds.h) * 0.96);
    let cx = bounds.x + bounds.w * 0.5;
    let cy = bounds.y + bounds.h * 0.5;
    let center = Vector2::new(cx, cy);
    let (hot, warm, cool, glow) = logo_palette(color_key, pal);

    // 1. Soft atmospheric radial glow behind the crescent.
    let glow_r = size * 0.68;
    let glow_br = radial_brush(dc, cache, center, glow_r, &[
        D2D1_GRADIENT_STOP { position: 0.0, color: col(glow.with_alpha(0.30)) },
        D2D1_GRADIENT_STOP { position: 0.45, color: col(cool.with_alpha(0.11)) },
        D2D1_GRADIENT_STOP { position: 1.0, color: col(cool.with_alpha(0.0)) },
    ])?;
    unsafe { dc.FillEllipse(&D2D1_ELLIPSE { point: center, radiusX: glow_r, radiusY: glow_r }, &glow_br) };

    // 2. Crisp cached crescent geometry (transformed into place with zero per-frame allocations).
    let moon_r = size * 0.42;
    let crescent = cache.unit_crescent(dc)?;
    let moon_br = linear_brush(dc, cache, Vector2::new(-1.0, -1.0), Vector2::new(0.8, 1.0), &[
        D2D1_GRADIENT_STOP { position: 0.0, color: col(hot) },
        D2D1_GRADIENT_STOP { position: 0.55, color: col(warm) },
        D2D1_GRADIENT_STOP { position: 1.0, color: col(cool) },
    ])?;
    draw_unit_geometry(dc, crescent, cx, cy, moon_r, &moon_br.cast()?);

    // 3. Two tiny 4-point star sparkles nestled inside the upper-right arc.
    let star_hot = brush(dc, hot.with_alpha(0.95))?;
    let star_soft = brush(dc, mix_rgba(hot, warm, 0.35).with_alpha(0.84))?;
    draw_four_point_star(dc, cache, cx + moon_r * 0.56, cy - moon_r * 0.42, (size * 0.14).max(1.8 * scale), &star_hot)?;
    draw_four_point_star(dc, cache, cx + moon_r * 0.88, cy + moon_r * 0.02, (size * 0.085).max(1.2 * scale), &star_soft)?;
    Ok(())
}

fn draw_sparkles_mark(
    dc: &ID2D1DeviceContext,
    fonts: &FontEngine,
    bounds: RectF,
    scale: f32,
    compact: bool,
    color_key: &str,
    pal: &M3DarkPalette,
) -> Result<()> {
    let icon_sz = ((if compact { 16.5 } else { 19.5 }) * scale).min(bounds.w.min(bounds.h) * 0.9);
    draw_icon(dc, fonts, "auto_awesome", icon_sz, bounds, logo_accent(color_key, pal))
}

fn draw_apps_mark(
    dc: &ID2D1DeviceContext,
    cache: &RenderCache,
    bounds: RectF,
    scale: f32,
    compact: bool,
    color_key: &str,
    pal: &M3DarkPalette,
) -> Result<()> {
    let size = ((if compact { 14.5 } else { 17.0 }) * scale).min(bounds.w.min(bounds.h) * 0.85).max(6.0);
    let dot = (size * 0.24).max(1.4);
    let step = (size - dot) * 0.5;
    let (x0, y0) = (bounds.x + (bounds.w - size) * 0.5, bounds.y + (bounds.h - size) * 0.5);
    let (tl, br_col) = if is_default_or_theme(color_key) {
        (mix_rgba(pal.primary, pal.on_surface, 0.16), pal.primary)
    } else {
        let (hot, warm, cool, _) = logo_palette(color_key, pal);
        (mix_rgba(warm, hot, 0.30), mix_rgba(warm, cool, 0.35))
    };
    let grad = linear_brush(dc, cache, Vector2::new(x0, y0), Vector2::new(x0 + size, y0 + size), &[
        D2D1_GRADIENT_STOP { position: 0.0, color: col(tl) },
        D2D1_GRADIENT_STOP { position: 1.0, color: col(br_col) },
    ])?;
    for row in 0..3 {
        for c in 0..3 {
            fill_rr_with(dc, RectF::new(x0 + c as f32 * step, y0 + row as f32 * step, dot, dot), dot * 0.36, &grad.cast()?);
        }
    }
    Ok(())
}

/// Renders 4 crisp ascending rounded signal bars centered inside `bounds`.
pub(crate) fn draw_signal_bars(
    dc: &ID2D1DeviceContext,
    bounds: RectF,
    scale: f32,
    connected: bool,
    signal_pct: u8,
    active_col: Rgba,
    dim_col: Rgba,
) -> Result<()> {
    if bounds.w <= 1.0 || bounds.h <= 1.0 {
        return Ok(());
    }
    let scale = sanitize_scale(scale);
    const BARS: usize = 4;
    let base_w = 2.2 * scale;
    let base_gap = 2.2 * scale;
    let base_total_w = BARS as f32 * base_w + (BARS - 1) as f32 * base_gap;
    let base_max_h = (4.0 + (BARS - 1) as f32 * 2.8) * scale;
    let fit_x = (bounds.w * 0.90) / base_total_w;
    let fit_y = (bounds.h * 0.85) / base_max_h;
    let fit = fit_x.min(fit_y).min(1.0);

    let bw = (base_w * fit).max(1.0);
    let bgap = base_gap * fit;
    let total_w = BARS as f32 * bw + (BARS - 1) as f32 * bgap;
    let max_h = base_max_h * fit;
    let bx0 = bounds.x + (bounds.w - total_w) * 0.5;
    let base_y = bounds.y + (bounds.h + max_h) * 0.5;

    let active_bars = if !connected {
        0
    } else {
        (signal_pct.min(100) as usize).div_ceil(25).clamp(1, BARS)
    };
    let on_br = brush(dc, active_col)?;
    let off_br = brush(dc, dim_col)?;

    for b in 0..BARS {
        let bh = ((4.0 + b as f32 * 2.8) * scale * fit).max(bw);
        let bx = bx0 + b as f32 * (bw + bgap);
        let br = if b < active_bars { &on_br } else { &off_br };
        unsafe {
            dc.FillRoundedRectangle(
                &rrect(RectF::new(bx, base_y - bh, bw, bh), bw * 0.5),
                br,
            );
        }
    }
    Ok(())
}

fn draw_charging_bolt(
    dc: &ID2D1DeviceContext,
    cache: &RenderCache,
    cx: f32,
    cy: f32,
    h: f32,
    fill_col: Rgba,
) -> Result<()> {
    let geo = cache.unit_bolt(dc)?;
    let br = brush(dc, fill_col)?;
    draw_unit_geometry(dc, geo, cx, cy, h, &br.cast()?);
    Ok(())
}

/// Oyasumi glowing capsule battery track (`22dp x 8.5dp`, rounded pill with `pal.primary` or
/// `pal.error` fill, tiny bolt indicator if charging) plus optional `"42%"` readout in `FAMILY_SANS`
/// (side-by-side when `horizontal`, stacked when vertical).
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_battery_gauge(
    dc: &ID2D1DeviceContext,
    cache: &RenderCache,
    fonts: &FontEngine,
    bounds: RectF,
    scale: f32,
    horizontal: bool,
    percent: u8,
    charging: bool,
    show_pct: bool,
    pal: &M3DarkPalette,
    bright_text: bool,
) -> Result<()> {
    if bounds.w <= 1.0 || bounds.h <= 1.0 {
        return Ok(());
    }
    let scale = sanitize_scale(scale);
    let dp = |v: f32| v * scale;
    let pct = percent.min(100);
    let low = pct <= 20 && !charging;
    let fill_col = if low { pal.error } else { pal.primary };
    let track_col = pal.on_surface.with_alpha(if bright_text { 0.22 } else { 0.16 });
    let text_col = pal.on_surface.with_alpha(if bright_text { 0.96 } else { 0.88 });

    let pct_str = stack_fmt!(8, "{pct}%");
    let font_sz = dp(9.5);

    let (cap_r, text_r) = if !show_pct {
        let gw = dp(22.0).min(bounds.w - dp(2.0)).max(dp(8.0));
        let gh = dp(8.5).min(bounds.h - dp(2.0)).max(dp(4.0));
        let gx = bounds.x + (bounds.w - gw) * 0.5;
        let gy = bounds.y + (bounds.h - gh) * 0.5;
        (RectF::new(gx, gy, gw, gh), None)
    } else if horizontal {
        let gw = dp(22.0).min((bounds.w * 0.48).max(dp(12.0)));
        let gh = dp(8.5).min(bounds.h - dp(2.0)).max(dp(4.0));
        let gap = dp(4.0);
        let tw = dp(30.0).min((bounds.w - gw - gap).max(dp(16.0)));
        let total_w = gw + gap + tw;
        let gx = bounds.x + ((bounds.w - total_w) * 0.5).max(0.0);
        let gy = bounds.y + (bounds.h - gh) * 0.5;
        let tr = RectF::new(gx + gw + gap, bounds.y, tw, bounds.h);
        (RectF::new(gx, gy, gw, gh), Some((tr, DWRITE_TEXT_ALIGNMENT_LEADING)))
    } else {
        let gw = dp(22.0).min(bounds.w - dp(4.0)).max(dp(10.0));
        let gh = dp(8.5).min(bounds.h * 0.38).max(dp(4.0));
        let gap = dp(2.5);
        let th = dp(12.0).min((bounds.h - gh - gap).max(0.0));
        let total_h = gh + gap + th;
        let gx = bounds.x + (bounds.w - gw) * 0.5;
        let gy = bounds.y + ((bounds.h - total_h) * 0.5).max(0.0);
        let tr = RectF::new(bounds.x, gy + gh + gap, bounds.w, th);
        (RectF::new(gx, gy, gw, gh), Some((tr, DWRITE_TEXT_ALIGNMENT_CENTER)))
    };

    let rad = cap_r.h * 0.5;
    let frac = pct as f32 / 100.0;
    let fill_w = if pct == 0 {
        0.0
    } else {
        (cap_r.w * frac).max(cap_r.h.min(cap_r.w))
    };

    // Subtle outer glow around the active capsule segment (Oyasumi look).
    if fill_w > 0.0 {
        let pad = dp(1.5);
        let glow_r = RectF::new(cap_r.x - pad, cap_r.y - pad, fill_w + pad * 2.0, cap_r.h + pad * 2.0);
        let glow_br = brush(dc, fill_col.with_alpha(0.22))?;
        unsafe { dc.FillRoundedRectangle(&rrect(glow_r, rad + pad), &glow_br) };
    }

    // Track pill.
    let track_br = brush(dc, track_col)?;
    unsafe { dc.FillRoundedRectangle(&rrect(cap_r, rad), &track_br) };

    // Active fill pill.
    if fill_w > 0.0 {
        let fill_br = brush(dc, fill_col)?;
        unsafe {
            dc.FillRoundedRectangle(
                &rrect(RectF::new(cap_r.x, cap_r.y, fill_w, cap_r.h), rad),
                &fill_br,
            );
        }
    }

    // Charging bolt centered inside the capsule.
    if charging {
        let on_fill = fill_w >= cap_r.w * 0.55;
        let bolt_col = if on_fill {
            if low { pal.on_error } else { pal.on_primary }
        } else {
            pal.on_surface.with_alpha(0.95)
        };
        draw_charging_bolt(
            dc,
            cache,
            cap_r.x + cap_r.w * 0.5,
            cap_r.y + cap_r.h * 0.5,
            cap_r.h * 0.88,
            bolt_col,
        )?;
    }

    if let Some((tr, h_align)) = text_r
        && tr.w > dp(8.0)
        && tr.h > dp(6.0)
    {
        draw_text(
            dc, fonts, pct_str.as_str(), FAMILY_SANS, font_sz, FontEngine::weight_medium(),
            h_align, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, tr, text_col, false,
        )?;
    }
    Ok(())
}

/// Compact rounded keycap-style badge showing the active input language code (e.g. `EN`, `VI`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_keyboard_layout_badge(
    dc: &ID2D1DeviceContext,
    fonts: &FontEngine,
    bounds: RectF,
    scale: f32,
    label: &str,
    pal: &M3DarkPalette,
    island_tone: bool,
    active: bool,
) -> Result<()> {
    if label.is_empty() || bounds.w <= 2.0 || bounds.h <= 2.0 {
        return Ok(());
    }
    let scale = sanitize_scale(scale);
    let dp = |v: f32| v * scale;

    let badge_h = dp(17.5).min(bounds.h);
    let pref_w = dp(if label.len() >= 3 { 30.0 } else { 25.0 });
    let badge_w = bounds.w.min(pref_w).max(dp(18.0).min(bounds.w));
    let badge_r = RectF::new(
        bounds.x + (bounds.w - badge_w) * 0.5,
        bounds.y + (bounds.h - badge_h) * 0.5,
        badge_w,
        badge_h,
    );
    let rad = dp(5.5).min(badge_r.h * 0.45);

    let (fill_col, border_col, text_col) = if active {
        (
            pal.primary_container.with_alpha(0.92),
            pal.primary.with_alpha(0.55),
            pal.on_primary_container,
        )
    } else if island_tone {
        (
            pal.on_surface.with_alpha(0.11),
            pal.on_surface.with_alpha(0.18),
            pal.on_surface.with_alpha(0.96),
        )
    } else {
        (
            pal.surface_container_high.with_alpha(0.78),
            pal.on_surface.with_alpha(0.14),
            pal.secondary,
        )
    };

    let fill_br = brush(dc, fill_col)?;
    let border_br = brush(dc, border_col)?;
    let rr = rrect(badge_r, rad);
    unsafe {
        dc.FillRoundedRectangle(&rr, &fill_br);
        dc.DrawRoundedRectangle(&rr, &border_br, dp(0.85), None);
    }

    let font_sz = dp(if label.len() >= 3 { 8.5 } else { 9.5 });
    draw_text(
        dc,
        fonts,
        label,
        FAMILY_SANS,
        font_sz,
        FontEngine::weight_semibold(),
        DWRITE_TEXT_ALIGNMENT_CENTER,
        DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        badge_r,
        text_col,
        false,
    )?;
    Ok(())
}

/// Compact 2-bar CPU (`pal.primary`) + RAM (`pal.tertiary`) mini meter.
/// Renders stacked horizontal rails when `horizontal`, or vertical bars side-by-side when vertical.
pub(crate) fn draw_mini_sysmon(
    dc: &ID2D1DeviceContext,
    fonts: &FontEngine,
    bounds: RectF,
    scale: f32,
    horizontal: bool,
    cpu_pct: f32,
    ram_pct: f32,
    pal: &M3DarkPalette,
) -> Result<()> {
    if bounds.w <= 1.0 || bounds.h <= 1.0 {
        return Ok(());
    }
    let scale = sanitize_scale(scale);
    let dp = |v: f32| v * scale;
    let norm = |v: f32| if v.is_finite() { (v / 100.0).clamp(0.0, 1.0) } else { 0.0 };
    let cpu = norm(cpu_pct);
    let ram = norm(ram_pct);

    let track_br = brush(dc, pal.on_surface.with_alpha(0.16))?;
    let cpu_br = brush(dc, pal.primary)?;
    let ram_br = brush(dc, pal.tertiary)?;

    if horizontal {
        let rail_h = dp(3.8).min((bounds.h - dp(5.0)) * 0.4).max(dp(2.5));
        let gap = dp(3.6).min((bounds.h - rail_h * 2.0).max(dp(1.5)));
        let total_h = rail_h * 2.0 + gap;
        let y0 = bounds.y + (bounds.h - total_h) * 0.5;
        let rad = rail_h * 0.5;
        let show_labels = bounds.w >= dp(42.0) && dp(7.5) >= 7.0;
        let label_w = if show_labels { dp(9.0) } else { 0.0 };
        let rail_w = (bounds.w - dp(4.0) - label_w).clamp(dp(12.0), dp(30.0));
        let block_w = label_w + rail_w;
        let x0 = bounds.x + ((bounds.w - block_w) * 0.5).max(0.0);
        let rx = x0 + label_w;

        for (idx, (frac, br, label, label_col)) in [
            (cpu, &cpu_br, "C", pal.primary),
            (ram, &ram_br, "R", pal.tertiary),
        ]
        .into_iter()
        .enumerate()
        {
            let ry = y0 + idx as f32 * (rail_h + gap);
            if show_labels {
                draw_text(
                    dc,
                    fonts,
                    label,
                    FAMILY_SANS,
                    dp(7.5),
                    FontEngine::weight_semibold(),
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    RectF::new(x0, ry - dp(3.0), label_w, rail_h + dp(6.0)),
                    label_col.with_alpha(0.9),
                    false,
                )?;
            }
            unsafe {
                dc.FillRoundedRectangle(&rrect(RectF::new(rx, ry, rail_w, rail_h), rad), &track_br);
            }
            if frac > 0.0 {
                let fw = (rail_w * frac).max(rail_h.min(rail_w));
                unsafe {
                    dc.FillRoundedRectangle(&rrect(RectF::new(rx, ry, fw, rail_h), rad), br);
                }
            }
        }
    } else {
        let bw = dp(4.4).min((bounds.w - dp(6.0)) * 0.42).max(dp(2.5));
        let gap = dp(3.6).min((bounds.w - bw * 2.0).max(dp(2.0)));
        let total_w = bw * 2.0 + gap;
        let bh = (bounds.h - dp(6.0)).clamp(dp(10.0), dp(24.0));
        let x0 = bounds.x + (bounds.w - total_w) * 0.5;
        let y0 = bounds.y + (bounds.h - bh) * 0.5;
        let rad = bw * 0.5;

        for (idx, (frac, br)) in [(cpu, &cpu_br), (ram, &ram_br)].into_iter().enumerate() {
            let bx = x0 + idx as f32 * (bw + gap);
            unsafe {
                dc.FillRoundedRectangle(&rrect(RectF::new(bx, y0, bw, bh), rad), &track_br);
            }
            if frac > 0.0 {
                let fh = (bh * frac).max(bw.min(bh));
                unsafe {
                    dc.FillRoundedRectangle(
                        &rrect(RectF::new(bx, y0 + bh - fh, bw, fh), rad),
                        br,
                    );
                }
            }
        }
    }
    Ok(())
}

/// When `playing`, draws 4 crisp pill visualizer bars driven by `spectrum` (with graceful static
/// fallback heights if `spectrum` is empty) in `pal.primary`. When paused, draws a crisp
/// `"music_note"` glyph in `FAMILY_ICONS`.
pub(crate) fn draw_mini_media_eq(
    dc: &ID2D1DeviceContext,
    fonts: &FontEngine,
    bounds: RectF,
    scale: f32,
    playing: bool,
    spectrum: &[f32],
    pal: &M3DarkPalette,
) -> Result<()> {
    if bounds.w <= 1.0 || bounds.h <= 1.0 {
        return Ok(());
    }
    let scale = sanitize_scale(scale);
    if !playing {
        let icon_sz = (16.5 * scale).min(bounds.w.min(bounds.h) * 0.88);
        return draw_icon(dc, fonts, "music_note", icon_sz, bounds, pal.on_surface_variant);
    }

    const BARS: usize = 4;
    const FALLBACK: [f32; BARS] = [0.42, 0.94, 0.62, 0.36];
    let mut levels = FALLBACK;
    if !spectrum.is_empty() {
        // Focus on the musical bass-to-presence range (~80 Hz - 10 kHz) so all 4 bars move lively.
        let usable = ((spectrum.len() * 3) / 4).max(BARS).min(spectrum.len());
        for (b, slot) in levels.iter_mut().enumerate() {
            let start = (b * usable) / BARS;
            let end = (((b + 1) * usable) / BARS).max(start + 1).min(usable);
            let mut sum = 0.0f32;
            let mut count = 0usize;
            for &v in &spectrum[start..end] {
                if v.is_finite() {
                    sum += v.clamp(0.0, 1.0);
                    count += 1;
                }
            }
            if count > 0 {
                *slot = ((sum / count as f32) * 1.35).clamp(0.24, 1.0);
            }
        }
    }

    let base_w = 2.6 * scale;
    let base_gap = 2.1 * scale;
    let base_total_w = BARS as f32 * base_w + (BARS - 1) as f32 * base_gap;
    let fit_x = (bounds.w * 0.96) / base_total_w;
    let fit = fit_x.min(1.0);
    let bw = (base_w * fit).max(1.2);
    let gap = base_gap * fit;
    let total_w = BARS as f32 * bw + (BARS - 1) as f32 * gap;
    let max_h = (14.5 * scale).min((bounds.h - 3.0 * scale).max(bw * 1.5));
    let x0 = bounds.x + (bounds.w - total_w) * 0.5;
    let cy = bounds.y + bounds.h * 0.5;

    let br = brush(dc, pal.primary)?;
    for (i, &lvl) in levels.iter().enumerate() {
        let bh = (max_h * lvl).max(bw);
        let bx = x0 + i as f32 * (bw + gap);
        let by = cy - bh * 0.5;
        unsafe {
            dc.FillRoundedRectangle(&rrect(RectF::new(bx, by, bw, bh), bw * 0.5), &br);
        }
    }
    Ok(())
}

/// Crisp `"notifications"` glyph in `FAMILY_ICONS` with a small `pal.primary` unread dot (count == 1)
/// or compact badge pill (`"2"`..`"9+"`) in the top-right corner when `unread_count > 0`.
pub(crate) fn draw_notif_bell(
    dc: &ID2D1DeviceContext,
    fonts: &FontEngine,
    bounds: RectF,
    scale: f32,
    unread_count: usize,
    pal: &M3DarkPalette,
    bright_ink: bool,
) -> Result<()> {
    if bounds.w <= 1.0 || bounds.h <= 1.0 {
        return Ok(());
    }
    let scale = sanitize_scale(scale);
    let dp = |v: f32| v * scale;
    let icon_sz = dp(17.5).min(bounds.w.min(bounds.h) * 0.86);
    let ink = if unread_count > 0 || bright_ink {
        pal.on_surface
    } else {
        pal.on_surface_variant
    };
    draw_icon(dc, fonts, "notifications", icon_sz, bounds, ink)?;

    if unread_count == 0 {
        return Ok(());
    }

    let (anchor_x, anchor_y) = (bounds.x + bounds.w * 0.5 + icon_sz * 0.28, bounds.y + bounds.h * 0.5 - icon_sz * 0.28);
    if unread_count == 1 {
        let r = dp(2.8).min(bounds.w.min(bounds.h) * 0.14).max(1.8);
        let (dx, dy) = (anchor_x.clamp(bounds.x + r, bounds.right() - r), anchor_y.clamp(bounds.y + r, bounds.bottom() - r));
        let pad = dp(1.1);
        fill_ellipse(dc, dx, dy, r + pad, r + pad, pal.surface)?;
        fill_ellipse(dc, dx, dy, r, r, pal.primary)?;
    } else {
        let label = if unread_count >= 10 { stack_fmt!(4, "9+") } else { stack_fmt!(4, "{unread_count}") };
        let bh = dp(10.5).min(bounds.h * 0.48).max(dp(8.0));
        let bw = if label.as_str().len() > 1 { dp(14.5) } else { bh }.min(bounds.w * 0.58).max(bh);
        let bx = (anchor_x - bw * 0.45).clamp(bounds.x + dp(0.5), (bounds.right() - bw - dp(0.5)).max(bounds.x));
        let by = (anchor_y - bh * 0.45).clamp(bounds.y + dp(0.5), (bounds.bottom() - bh - dp(0.5)).max(bounds.y));
        let (badge_r, rad, pad) = (RectF::new(bx, by, bw, bh), bh * 0.5, dp(1.0));
        fill_rr(dc, RectF::new(bx - pad, by - pad, bw + pad * 2.0, bh + pad * 2.0), rad + pad, pal.surface)?;
        fill_rr(dc, badge_r, rad, pal.primary)?;
        draw_centered_text(dc, fonts, label.as_str(), FAMILY_SANS, dp(7.0).min(bh * 0.72), FontEngine::weight_bold(), badge_r, pal.on_primary)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct2D::{
        D2D1CreateFactory, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES,
        ID2D1Factory1,
    };
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmap, IWICImagingFactory,
        WICBitmapCacheOnLoad, WICBitmapLockRead,
    };
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    };

    const COLOR_KEYS: [&str; 7] = ["default", "theme", "white", "gold", "ice", "rose", "violet"];
    const LOGO_STYLES: [LogoStyle; 5] = [
        LogoStyle::Windows,
        LogoStyle::BlackHole,
        LogoStyle::Moon,
        LogoStyle::Sparkles,
        LogoStyle::Apps,
    ];

    struct Offscreen {
        bmp: IWICBitmap,
        dc: ID2D1DeviceContext,
        fonts: FontEngine,
        cache: RenderCache,
    }

    impl Offscreen {
        fn new(w: u32, h: u32) -> Result<Self> {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                let wic: IWICImagingFactory =
                    CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
                let factory: ID2D1Factory1 =
                    D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
                let bmp = wic.CreateBitmap(w, h, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
                let target =
                    factory.CreateWicBitmapRenderTarget(&bmp, &D2D1_RENDER_TARGET_PROPERTIES::default())?;
                let dc: ID2D1DeviceContext = target.cast()?;
                let fonts = FontEngine::new()?;
                Ok(Self { bmp, dc, fonts, cache: RenderCache::default() })
            }
        }

        fn paint<F>(&self, f: F) -> Result<usize>
        where
            F: FnOnce(&ID2D1DeviceContext, &RenderCache, &FontEngine) -> Result<()>,
        {
            let _brushes = BrushScope::enter(&self.dc);
            unsafe {
                self.dc.BeginDraw();
                self.dc.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                self.dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
                self.dc.SetTransform(&Matrix3x2::identity());
                self.dc.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
            }
            let draw_res = f(&self.dc, &self.cache, &self.fonts);
            unsafe {
                self.dc.EndDraw(None, None)?;
            }
            draw_res?;
            self.opaque_pixels()
        }

        fn opaque_pixels(&self) -> Result<usize> {
            let mut w = 0u32;
            let mut h = 0u32;
            unsafe { self.bmp.GetSize(&mut w, &mut h)? };
            let lock = unsafe {
                self.bmp.Lock(
                    &windows::Win32::Graphics::Imaging::WICRect {
                        X: 0,
                        Y: 0,
                        Width: w as i32,
                        Height: h as i32,
                    },
                    WICBitmapLockRead.0 as u32,
                )?
            };
            let mut size = 0u32;
            let mut ptr = std::ptr::null_mut();
            unsafe { lock.GetDataPointer(&mut size, &mut ptr)? };
            let bytes = unsafe { std::slice::from_raw_parts(ptr, size as usize) };
            Ok(bytes.as_chunks::<4>().0.iter().filter(|px| px[3] > 0).count())
        }
    }

    #[test]
    fn logo_palette_covers_all_named_keys_and_falls_back() {
        let pal = M3DarkPalette::caelestia_default();
        let def = logo_palette("default", &pal);
        assert_eq!(logo_palette("unknown", &pal), def);
        assert_eq!(logo_palette("  GOLD ", &pal), logo_palette("gold", &pal));
        let theme = logo_palette("theme", &pal);
        assert_eq!(theme.1, pal.primary);
        assert_eq!(theme.2, pal.tertiary);
        assert_ne!(logo_palette("ice", &pal), logo_palette("rose", &pal));
        assert_ne!(logo_palette("violet", &pal), logo_palette("white", &pal));
    }

    #[test]
    fn all_bar_logos_render_across_styles_and_colors() -> Result<()> {
        let canvas = Offscreen::new(64, 64)?;
        let pal = M3DarkPalette::caelestia_default();
        let bounds = RectF::new(10.0, 10.0, 44.0, 44.0);
        for style in LOGO_STYLES {
            for compact in [false, true] {
                for key in COLOR_KEYS {
                    let px = canvas.paint(|dc, cache, fonts| {
                        draw_bar_logo(dc, cache, fonts, bounds, 1.5, compact, style, key, &pal)
                    })?;
                    assert!(px > 0, "expected pixels for {style:?} compact={compact} color={key}");
                }
            }
        }
        Ok(())
    }

    #[test]
    fn signal_bars_render_all_levels() -> Result<()> {
        let canvas = Offscreen::new(48, 32)?;
        let pal = M3DarkPalette::caelestia_default();
        let bounds = RectF::new(8.0, 4.0, 32.0, 24.0);
        for (connected, pct) in [(false, 0), (true, 10), (true, 45), (true, 70), (true, 100)] {
            let px = canvas.paint(|dc, _, _| {
                draw_signal_bars(
                    dc,
                    bounds,
                    1.25,
                    connected,
                    pct,
                    pal.on_surface,
                    pal.on_surface.with_alpha(0.24),
                )
            })?;
            assert!(px > 0, "expected pixels for connected={connected} pct={pct}");
        }
        Ok(())
    }

    #[test]
    fn battery_gauge_renders_orientations_and_states() -> Result<()> {
        let canvas = Offscreen::new(80, 56)?;
        let pal = M3DarkPalette::caelestia_default();
        for (horizontal, bounds, pct, charging, show_pct, bright) in [
            (true, RectF::new(4.0, 12.0, 72.0, 32.0), 72, false, true, true),
            (true, RectF::new(4.0, 12.0, 72.0, 32.0), 12, false, true, false),
            (true, RectF::new(4.0, 12.0, 72.0, 32.0), 42, true, true, true),
            (true, RectF::new(4.0, 12.0, 72.0, 32.0), 0, true, false, false),
            (false, RectF::new(16.0, 4.0, 48.0, 48.0), 85, false, true, true),
            (false, RectF::new(16.0, 4.0, 48.0, 48.0), 15, false, true, false),
            (false, RectF::new(16.0, 4.0, 48.0, 48.0), 50, true, true, true),
            (false, RectF::new(16.0, 4.0, 48.0, 48.0), 100, false, false, true),
        ] {
            let px = canvas.paint(|dc, cache, fonts| {
                draw_battery_gauge(dc, cache, fonts, bounds, 1.25, horizontal, pct, charging, show_pct, &pal, bright)
            })?;
            assert!(
                px > 0,
                "expected pixels for h={horizontal} pct={pct} charging={charging} show_pct={show_pct}"
            );
        }
        Ok(())
    }

    #[test]
    fn mini_sysmon_renders_horizontal_and_vertical() -> Result<()> {
        let canvas = Offscreen::new(72, 48)?;
        let pal = M3DarkPalette::caelestia_default();
        for (horizontal, bounds, cpu, ram) in [
            (true, RectF::new(4.0, 8.0, 64.0, 32.0), 42.0, 68.0),
            (true, RectF::new(16.0, 8.0, 36.0, 28.0), 0.0, 100.0),
            (false, RectF::new(16.0, 4.0, 40.0, 40.0), 35.0, 82.0),
            (false, RectF::new(16.0, 4.0, 40.0, 40.0), f32::NAN, 140.0),
        ] {
            let px = canvas.paint(|dc, _, fonts| {
                draw_mini_sysmon(dc, fonts, bounds, 1.25, horizontal, cpu, ram, &pal)
            })?;
            assert!(px > 0, "expected pixels for sysmon h={horizontal} cpu={cpu} ram={ram}");
        }
        Ok(())
    }

    #[test]
    fn mini_media_eq_renders_playing_and_paused() -> Result<()> {
        let canvas = Offscreen::new(48, 48)?;
        let pal = M3DarkPalette::caelestia_default();
        let bounds = RectF::new(8.0, 8.0, 32.0, 32.0);
        let spectrum = [0.2, 0.45, 0.9, 0.75, 0.6, 0.3, 0.85, 0.5];
        for (playing, spec) in [
            (true, &spectrum[..]),
            (true, &[][..]),
            (true, &[f32::NAN, 0.0][..]),
            (false, &spectrum[..]),
        ] {
            let px = canvas.paint(|dc, _, fonts| {
                draw_mini_media_eq(dc, fonts, bounds, 1.25, playing, spec, &pal)
            })?;
            assert!(px > 0, "expected pixels for playing={playing} spec_len={}", spec.len());
        }
        Ok(())
    }

    #[test]
    fn notif_bell_renders_zero_dot_and_badges() -> Result<()> {
        let canvas = Offscreen::new(48, 48)?;
        let pal = M3DarkPalette::caelestia_default();
        let bounds = RectF::new(8.0, 8.0, 32.0, 32.0);
        for (unread, bright) in [(0, false), (0, true), (1, false), (5, true), (42, true)] {
            let px = canvas.paint(|dc, _, fonts| {
                draw_notif_bell(dc, fonts, bounds, 1.25, unread, &pal, bright)
            })?;
            assert!(px > 0, "expected pixels for unread={unread} bright={bright}");
        }
        Ok(())
    }

    #[test]
    fn degenerate_bounds_return_ok_without_panicking() -> Result<()> {
        let canvas = Offscreen::new(16, 16)?;
        let pal = M3DarkPalette::caelestia_default();
        let empty = RectF::new(0.0, 0.0, 0.0, 0.0);
        canvas.paint(|dc, cache, fonts| {
            draw_bar_logo(dc, cache, fonts, empty, 1.0, false, LogoStyle::BlackHole, "default", &pal)?;
            draw_signal_bars(dc, empty, 1.0, true, 50, pal.on_surface, pal.outline)?;
            draw_battery_gauge(dc, cache, fonts, empty, 1.0, true, 50, true, true, &pal, true)?;
            draw_mini_sysmon(dc, fonts, empty, 1.0, false, 50.0, 50.0, &pal)?;
            draw_mini_media_eq(dc, fonts, empty, 1.0, true, &[], &pal)?;
            draw_notif_bell(dc, fonts, empty, 1.0, 3, &pal, true)?;
            Ok(())
        })?;
        Ok(())
    }
}
