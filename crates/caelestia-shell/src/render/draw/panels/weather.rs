//! Palette-tinted mountain scene, shared by the compact tile and the forecast.
use super::*;
use windows::Win32::Graphics::Direct2D::{
    Common::D2D1_GRADIENT_STOP, D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    ID2D1RenderTarget,
};

fn blend(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Rgba::from_rgb(mix(a.r, b.r), mix(a.g, b.g), mix(a.b, b.b))
}

fn ridge(ui: &Panel, points: &[(f32, f32)], color: Rgba) -> Result<()> {
    let path = unsafe { ui.dc.GetFactory()?.CreatePathGeometry()? };
    let sink = unsafe { path.Open()? };
    let point = |x: f32, y: f32| Vector2::new(ui.bounds.x + x * ui.bounds.w, ui.bounds.y + y * ui.bounds.h);
    unsafe {
        sink.BeginFigure(point(0., 1.), D2D1_FIGURE_BEGIN_FILLED);
        for &(x, y) in points {
            sink.AddLine(point(x, y));
        }
        sink.AddLine(point(1., 1.));
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
        ui.dc.FillGeometry(&path, &brush(ui.dc, color)?, None);
    }
    Ok(())
}

fn landscape(ui: &Panel, weather: &WeatherState, compact: bool) -> Result<()> {
    let w = ui.width();
    let h = ui.height();
    let p = ui.p;
    let night = weather.night;
    let wet = weather.wmo_code >= 45;
    let accent = if wet { Rgba::from_rgb(132, 173, 208) } else { p.primary };
    let ink = Rgba::from_rgb(24, 22, 46);
    let sky = blend(ink, accent, if night { 0.10 } else { 0.22 });
    let glow = if night || wet { blend(ink, accent, 0.7) } else { blend(Rgba::from_rgb(249, 161, 125), accent, 0.42) };
    let stops = [
        D2D1_GRADIENT_STOP { position: 0., color: col(sky) },
        D2D1_GRADIENT_STOP { position: 0.52, color: col(blend(sky, glow, 0.25)) },
        D2D1_GRADIENT_STOP { position: 1., color: col(glow) },
    ];
    let b = ui.bounds;
    let stops = unsafe {
        ID2D1RenderTarget::CreateGradientStopCollection(ui.dc, &stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?
    };
    let gradient = unsafe {
        ui.dc.CreateLinearGradientBrush(
            &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: Vector2::new(b.x + b.w * 0.32, b.y),
                endPoint: Vector2::new(b.right(), b.bottom() - b.h * 0.18),
            },
            None,
            &stops,
        )?
    };
    unsafe { ui.dc.FillRectangle(&rect_d2d(b), &gradient) };
    let light = Rgba::from_rgb(255, 242, 220);
    let cx = w * 0.79;
    let cy = h * 0.39;
    let radius = h * 0.138;
    for (k, alpha) in [(2.1, 0.05), (1.65, 0.08), (1.3, 0.12), (1., 0.97)] {
        let rad = radius * k;
        ui.fill(r(cx - rad, cy - rad, 2. * rad, 2. * rad), rad, light.with_alpha(alpha))?;
    }
    if night {
        ui.fill(r(cx - radius * 0.50, cy - radius * 1.25, radius * 1.8, radius * 1.8), radius, blend(sky, glow, 0.24))?;
        for (x, y) in [(0.56, 0.18), (0.64, 0.32), (0.94, 0.14), (0.72, 0.11), (0.91, 0.49), (0.63, 0.54)] {
            ui.fill(r(x * w, y * h, 2., 2.), 1., light.with_alpha(0.7))?;
        }
    }
    if weather.wmo_code > 0 {
        for (x, y, k) in [(0.72, 0.5, 0.86), (0.93, 0.32, 0.58)] {
            let rad = radius * k;
            for (dx, dy, f) in [(-0.82, 0., 0.47), (0., -0.21, 0.74), (0.8, 0., 0.5)] {
                ui.fill(
                    r(w * x + rad * (dx - f), h * y + rad * (dy - f), 2. * rad * f, rad * (f - dy + 0.50)),
                    rad * f,
                    blend(glow, light, 0.65),
                )?;
            }
            ui.fill(r(w * x - 1.25 * rad, h * y, 2.51 * rad, rad * 0.53), rad * 0.26, blend(glow, light, 0.65))?;
        }
    }
    ridge(
        ui,
        &[
            (0., 0.66),
            (0.14, 0.71),
            (0.27, 0.79),
            (0.47, 0.63),
            (0.51, 0.65),
            (0.64, 0.53),
            (0.8, 0.72),
            (0.90, 0.60),
            (1., 0.56),
        ],
        blend(sky, glow, 0.42),
    )?;
    ridge(
        ui,
        &[
            (0., 0.76),
            (0.15, 0.66),
            (0.36, 0.81),
            (0.51, 0.74),
            (0.56, 0.77),
            (0.79, 0.58),
            (0.86, 0.66),
            (0.91, 0.64),
            (1., 0.72),
        ],
        blend(sky, glow, 0.18),
    )?;
    ridge(
        ui,
        &[(0., 0.81), (0.17, 0.85), (0.43, 0.92), (0.52, 0.87), (0.67, 0.83), (0.81, 0.74), (0.93, 0.76), (1., 0.69)],
        sky,
    )?;
    let mut forest = Vec::with_capacity(192);
    for i in 0..64 {
        let x = i as f32 / 64.;
        let base = 0.81 + 0.16 * (x * 3.2).sin();
        let height = 0.018 + 0.084 * ((i * 37 % 17) as f32 / 17.) * (2. * x - 1.).abs();
        forest.extend([(x, base), (x + 0.007, base - height), (x + 0.016, base)]);
    }
    ridge(ui, &forest, ink)?;
    let pad = if compact { 16. } else { 24. };
    let white = Rgba::from_rgb(255, 250, 255);
    ui.icon(r(pad - 2., pad, 18., 20.), "location_on", 16., white)?;
    ui.text(
        r(pad + 21., pad, w * 0.55, 20.),
        &weather.city,
        if compact { 12.5 } else { 15. },
        white,
        DWRITE_TEXT_ALIGNMENT_LEADING,
        true,
    )?;
    ui.text(
        r(pad - 2., if compact { 36. } else { 52. }, w * 0.56, if compact { 36. } else { 70. }),
        &format!("{:.0}°C", weather.temp_c),
        if compact { 30. } else { 54. },
        white,
        DWRITE_TEXT_ALIGNMENT_LEADING,
        true,
    )?;
    ui.text(
        r(pad, if compact { 69. } else { 125. }, w * 0.58, 22.),
        &weather.description,
        if compact { 12. } else { 15. },
        white,
        DWRITE_TEXT_ALIGNMENT_LEADING,
        false,
    )
}

fn scene(ui: &Panel, snap: &RenderSnapshot<'_>, compact: bool) -> Result<()> {
    let mask = unsafe { ui.dc.GetFactory()?.CreateRoundedRectangleGeometry(&rrect(ui.bounds, 20. * ui.scale))? };
    let mut params = D2D1_LAYER_PARAMETERS1 {
        contentBounds: rect_d2d(ui.bounds),
        geometricMask: std::mem::ManuallyDrop::new(Some(mask.into())),
        maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        maskTransform: Matrix3x2::identity(),
        opacity: 1.,
        opacityBrush: std::mem::ManuallyDrop::new(None),
        layerOptions: D2D1_LAYER_OPTIONS1_NONE,
    };
    unsafe { ui.dc.PushLayer(&params, None) };
    let result = landscape(ui, snap.weather, compact);
    unsafe {
        ui.dc.PopLayer();
        std::mem::ManuallyDrop::drop(&mut params.geometricMask);
    }
    result
}

pub(in crate::render::draw) fn draw_weather_tile(
    dc: &ID2D1DeviceContext,
    fonts: &FontEngine,
    snap: &RenderSnapshot<'_>,
    bounds: RectF,
    scale: f32,
) -> Result<()> {
    let ui = Panel::new(dc, fonts, snap.palette, bounds, scale);
    if snap.weather.loaded {
        return scene(&ui, snap, true);
    }
    let (w, h) = (ui.width(), ui.height());
    ui.fill(r(0., 0., w, h), 20., ui.p.surface_container)?;
    let status = if !snap.config.weather.enabled {
        "Weather is off"
    } else if snap.weather.unavailable {
        "Weather unavailable"
    } else {
        "Updating weather…"
    };
    ui.icon(r(0., h / 2. - 36., w, 38.), "partly_cloudy_day", 30., ui.p.primary)?;
    ui.text(r(0., h / 2. + 8., w, 21.), status, 14., ui.p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_CENTER, false)
}

pub(in crate::render::draw) fn draw_weather(
    dc: &ID2D1DeviceContext,
    fonts: &FontEngine,
    snap: &RenderSnapshot<'_>,
    bounds: RectF,
    scale: f32,
) -> Result<()> {
    if !snap.weather.loaded {
        return draw_weather_tile(dc, fonts, snap, bounds, scale);
    }
    let p = snap.palette;
    let data = snap.weather;
    let ui = Panel::new(dc, fonts, p, bounds, scale);
    let (w, h) = (ui.width(), ui.height());
    let left = (w * 0.40).min(350.);
    let hero = Panel::new(dc, fonts, p, ui.px(r(0., 0., left, h - 126.)), scale);
    scene(&hero, snap, false)?;
    let y = h - 114.;
    ui.fill(r(0., y, left, 114.), 20., p.surface_container)?;
    let metrics = [
        ("thermostat", "Feels like", format!("{:.0}°C", data.feels_like_c)),
        ("water_drop", "Humidity", format!("{}%", data.humidity_pct)),
        ("air", "Wind", format!("{:.0} km/h", data.wind_kph)),
    ];
    for (i, (icon, label, value)) in metrics.into_iter().enumerate() {
        let span = left / 3.;
        let x = span * i as f32;
        if i > 0 {
            ui.fill(r(x, y + 26., 1. / scale, 62.), 0., p.outline.with_alpha(0.33))?;
        }
        ui.icon(r(x, y + 14., span, 24.), icon, 20., p.primary)?;
        ui.text(r(x, y + 42., span, 29.), &value, 20., p.on_surface, DWRITE_TEXT_ALIGNMENT_CENTER, true)?;
        ui.text(r(x, y + 74., span, 21.), label, 13., p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_CENTER, false)?;
    }
    let x = left + 12.;
    ui.fill(r(x, 0., w - x, h), 20., p.surface_container)?;
    let x = x + 23.;
    ui.text(r(x, 15., w - x - 30., 30.), "5-day forecast", 18., p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
    if data.forecast.is_empty() {
        return ui.sub(r(x, 60., w - x - 28., 28.), "Forecast unavailable");
    }
    let low = data.forecast.iter().map(|d| d.temp_min_c).fold(f32::INFINITY, f32::min);
    let high = data.forecast.iter().map(|d| d.temp_max_c).fold(f32::NEG_INFINITY, f32::max);
    let range = (high - low).max(1.);
    let row = (h - 66.) / 5.;
    for (i, d) in data.forecast.iter().take(5).enumerate() {
        let y = 55. + i as f32 * row;
        ui.line(x, y, w - x - 23.)?;
        ui.text(
            r(x, y, 96., row),
            &d.day_label,
            14.,
            if i == 0 { p.primary } else { p.on_surface },
            DWRITE_TEXT_ALIGNMENT_LEADING,
            true,
        )?;
        ui.icon(r(x + 95., y, 36., row), wmo_icon(d.wmo_code), 23., p.primary)?;
        ui.icon(r(x + 139., y, 15., row), "water_drop", 12., p.on_surface_variant)?;
        ui.text(
            r(x + 157., y, 40., row),
            &format!("{}%", d.rain_prob_pct),
            13.,
            p.on_surface_variant,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            false,
        )?;
        ui.text(
            r(x + 188., y, 46., row),
            &format!("{:.0}°", d.temp_min_c),
            14.,
            p.on_surface_variant,
            DWRITE_TEXT_ALIGNMENT_TRAILING,
            false,
        )?;
        let sx = x + 250.;
        let span = w - sx - 78.;
        let f = ((d.temp_min_c - low) / range).clamp(0., 0.94);
        let t = ((d.temp_max_c - low) / range).clamp(f + 0.06, 1.);
        ui.fill(r(sx, y + row * 0.5 - 3., span, 6.), 3., p.surface_container_highest)?;
        ui.fill(r(sx + span * f, y + row * 0.5 - 3., span * (t - f), 6.), 3., blend(p.primary, p.tertiary, 0.45))?;
        ui.text(
            r(w - 69., y, 46., row),
            &format!("{:.0}°", d.temp_max_c),
            15.,
            p.on_surface,
            DWRITE_TEXT_ALIGNMENT_TRAILING,
            true,
        )?;
    }
    Ok(())
}
