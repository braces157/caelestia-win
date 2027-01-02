//! Compact weather tile and full five-day forecast.
use super::*;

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

fn landscape(ui: &Panel, weather: &WeatherState, cache: &RenderCache) -> Result<()> {
    let w = ui.width();
    let h = ui.height();
    let p = ui.p;
    let night = weather.night;
    let wet = weather.wmo_code >= 45;
    let accent = if wet { Rgba::from_rgb(132, 173, 208) } else { p.primary };
    let ink = Rgba::from_rgb(24, 22, 46);
    let sky = mix(ink, accent, if night { 0.10 } else { 0.22 });
    let glow = if night || wet { mix(ink, accent, 0.7) } else { mix(Rgba::from_rgb(249, 161, 125), accent, 0.42) };
    let stops = [
        D2D1_GRADIENT_STOP { position: 0., color: col(sky) },
        D2D1_GRADIENT_STOP { position: 0.52, color: col(mix(sky, glow, 0.25)) },
        D2D1_GRADIENT_STOP { position: 1., color: col(glow) },
    ];
    let b = ui.bounds;
    let stops = cache.ramp(ui.dc, &stops)?;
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
        ui.fill(r(cx - radius * 0.50, cy - radius * 1.25, radius * 1.8, radius * 1.8), radius, mix(sky, glow, 0.24))?;
        for (x, y) in [(0.56, 0.18), (0.64, 0.32), (0.94, 0.14), (0.72, 0.11), (0.91, 0.49), (0.63, 0.54)] {
            ui.fill(r(x * w, y * h, 2., 2.), 1., light.with_alpha(0.7))?;
        }
    }
    if weather.wmo_code > 0 {
        for (x, y, k) in [(0.72, 0.5, 0.86), (0.93, 0.32, 0.58)] {
            let rad = radius * k;
            let cloud_col = mix(glow, light, 0.65);
            for (dx, dy, f) in [(-0.82, 0., 0.47), (0., -0.21, 0.74), (0.8, 0., 0.5)] {
                ui.fill(
                    r(w * x + rad * (dx - f), h * y + rad * (dy - f), 2. * rad * f, rad * (f - dy + 0.50)),
                    rad * f,
                    cloud_col,
                )?;
            }
            ui.fill(r(w * x - 1.25 * rad, h * y, 2.51 * rad, rad * 0.53), rad * 0.26, cloud_col)?;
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
        mix(sky, glow, 0.42),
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
        mix(sky, glow, 0.18),
    )?;
    ridge(
        ui,
        &[(0., 0.81), (0.17, 0.85), (0.43, 0.92), (0.52, 0.87), (0.67, 0.83), (0.81, 0.74), (0.93, 0.76), (1., 0.69)],
        sky,
    )?;
    static FOREST: std::sync::OnceLock<[(f32, f32); 192]> = std::sync::OnceLock::new();
    let forest = FOREST.get_or_init(|| {
        std::array::from_fn(|idx| {
            let i = idx / 3;
            let x = i as f32 / 64.;
            let base = 0.81 + 0.16 * (x * 3.2).sin();
            match idx % 3 {
                0 => (x, base),
                1 => {
                    let height = 0.018 + 0.084 * ((i * 37 % 17) as f32 / 17.) * (2. * x - 1.).abs();
                    (x + 0.007, base - height)
                }
                _ => (x + 0.016, base),
            }
        })
    });
    ridge(ui, forest, ink)?;
    let pad = 16.;
    let white = Rgba::from_rgb(255, 250, 255);
    ui.icon(r(pad - 2., pad, 18., 20.), "location_on", 16., white)?;
    ui.text(r(pad + 21., pad, w * 0.55, 20.), &weather.city, 12.5, white, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
    let temp = stack_fmt!(12, "{:.0}°C", weather.temp_c);
    ui.text(r(pad - 2., 36., w * 0.56, 36.), temp.as_str(), 30., white, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
    ui.text(r(pad, 69., w * 0.58, 22.), &weather.description, 12., white, DWRITE_TEXT_ALIGNMENT_LEADING, false)
}

fn scene(ui: &Panel, snap: &RenderSnapshot<'_>, cache: &RenderCache) -> Result<()> {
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
    let result = landscape(ui, snap.weather, cache);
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
    cache: &RenderCache,
) -> Result<()> {
    let ui = Panel::new(dc, fonts, snap.palette, bounds, scale);
    if snap.weather.loaded {
        return scene(&ui, snap, cache);
    }
    let (w, h) = (ui.width(), ui.height());
    ui.fill(r(0., 0., w, h), 20., layered(snap).surface_container)?;
    let status = if !snap.config.weather.enabled {
        "Weather is off"
    } else if !snap.config.weather.has_location() {
        "Choose a location in Settings"
    } else if snap.weather.unavailable {
        "Weather unavailable"
    } else {
        "Updating weather…"
    };
    ui.icon(r(0., h / 2. - 36., w, 38.), "partly_cloudy_day", 30., ui.p.primary)?;
    ui.text(r(0., h / 2. + 8., w, 21.), status, 14., ui.p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_CENTER, false)
}

fn current(ui: &Panel, data: &WeatherState, cache: &RenderCache) -> Result<()> {
    let (w, h) = (ui.width(), ui.height());
    let dc = ui.dc;
    if cache.mountains.get().is_none() {
        let bytes = include_bytes!("../../../../../../assets/mountains.jpg");
        if let Some((width, height, pixels)) = crate::services::media::decode_texture(bytes, 853, 637) {
            let bitmap = upload_bitmap(dc, width, height, &pixels)?;
            cache.mountains.get_or_init(|| bitmap);
        }
    }
    if let Some(bitmap) = cache.mountains.get() {
        // Crop around the sun so it stays round as the dashboard changes aspect ratio.
        let image = unsafe { bitmap.GetSize() };
        let factor = (image.width / w).min(image.height / h);
        let source = r((image.width - w * factor) * 0.75, (image.height - h * factor) * 0.4, w * factor, h * factor);
        unsafe {
            dc.DrawBitmap(
                bitmap,
                Some(&rect_d2d(ui.bounds)),
                1.,
                D2D1_INTERPOLATION_MODE_LINEAR,
                Some(&rect_d2d(source)),
                None,
            );
        }
        let shade = if data.night {
            0.38
        } else if data.wmo_code >= 3 {
            0.22
        } else {
            0.
        };
        if shade > 0. {
            ui.fill(r(0., 0., w, h), 0., Rgba::from_rgb(13, 24, 57).with_alpha(shade))?;
        }
    } else {
        ui.fill(r(0., 0., w, h), 0., Rgba::from_rgb(44, 37, 65))?;
    }

    let white = Rgba::from_rgb(249, 245, 255);
    let pad = w * 0.075;
    let location_y = h * 0.16;
    ui.symbol(r(pad, location_y - 12., 16., 24.), "location_on", 17., white)?;
    ui.text(
        r(pad + 22., location_y - 13., w - 2. * pad - 22., 26.),
        &data.city,
        16.,
        white,
        DWRITE_TEXT_ALIGNMENT_LEADING,
        false,
    )?;

    let temp_buf = stack_fmt!(12, "{}", data.temp_c.round() as i32);
    let temp = temp_buf.as_str();
    let base = (h * 0.41).min(w * 0.32);
    let size = base * ((w * 0.5) / (ui.text_width(temp, base)? + base * 0.42)).min(1.);
    let digits = ui.text_width(temp, size)?;
    let y = h * 0.47;
    let x = pad - size * 0.04;
    ui.text(r(x, y - size * 0.7, digits + 3., size * 1.4), temp, size, white, DWRITE_TEXT_ALIGNMENT_LEADING, false)?;
    ui.text(
        r(x + digits + 3., y - size * 0.47, size * 0.56, size * 0.52),
        "°C",
        size * 0.37,
        white,
        DWRITE_TEXT_ALIGNMENT_LEADING,
        false,
    )?;
    let icon = match (data.night, data.wmo_code) {
        (true, 0) => "nightlight",
        (true, 1 | 2) => "partly_cloudy_night",
        _ => wmo_icon(data.wmo_code),
    };
    let y = h * 0.79 - 15.;
    ui.symbol(r(pad, y, 24., 30.), icon, 23., mix(ui.p.tertiary, white, 0.28))?;
    ui.text(
        r(pad + 32., y, w - 2. * pad - 32., 30.),
        &data.description,
        19.,
        white,
        DWRITE_TEXT_ALIGNMENT_LEADING,
        false,
    )
}

pub(in crate::render::draw) fn draw_weather(
    dc: &ID2D1DeviceContext,
    fonts: &FontEngine,
    snap: &RenderSnapshot<'_>,
    bounds: RectF,
    scale: f32,
    cache: &RenderCache,
) -> Result<()> {
    let p = snap.palette;
    let data = snap.weather;
    let ui = Panel::new(dc, fonts, p, bounds, scale);
    let (w, h) = (ui.width(), ui.height());
    if !data.loaded {
        return draw_weather_tile(dc, fonts, snap, ui.px(r(14., 14., w - 28., h - 28.)), scale, cache);
    }
    let left = (w * 0.446 * scale).round() / scale;
    let hero_h = (h * 0.65 * scale).round() / scale;
    let hero = Panel::new(dc, fonts, p, ui.px(r(0., 0., left, hero_h)), scale);
    current(&hero, data, cache)?;
    let divider = p.outline.with_alpha(0.25);
    ui.fill(r(left, 0., 1. / scale, h), 0., divider)?;
    ui.line(0., hero_h, left)?;
    let (b0, b1, b2) = (
        stack_fmt!(12, "{}°C", data.feels_like_c.round() as i32),
        stack_fmt!(8, "{}%", data.humidity_pct),
        stack_fmt!(16, "{:.0} km/h", data.wind_kph),
    );
    let metrics = [("thermostat", "Feels like", b0.as_str()), ("water_drop", "Humidity", b1.as_str()), ("air", "Wind", b2.as_str())];
    let span = (left - 18.) / 3.;
    let cy = (h + hero_h) * 0.5;
    for (i, (icon, label, value)) in metrics.into_iter().enumerate() {
        let x = 9. + span * i as f32;
        if i > 0 {
            ui.fill(r(x, cy - 39., 1. / scale, 78.), 0., divider)?;
        }
        ui.symbol(r(x, cy - 43., span, 24.), icon, 19., p.primary)?;
        let size = (22. * (span - 10.) / ui.text_width(value, 22.)?).min(22.);
        ui.text(r(x, cy - 10., span, 31.), value, size, p.on_surface, DWRITE_TEXT_ALIGNMENT_CENTER, true)?;
        ui.text(r(x, cy + 23., span, 21.), label, 12., p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_CENTER, false)?;
    }

    let pad = w * 0.035;
    let x = left + pad;
    let right = w - pad;
    let width = right - x;
    ui.text(r(x, 25., width - 35., 30.), "5-day forecast", 18., p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
    ui.text(r(right - 35., 25., 35., 30.), "°C", 14., p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_TRAILING, false)?;
    if data.forecast.is_empty() {
        return ui.sub(r(x, 65., width, 28.), "Forecast unavailable");
    }

    let days = &data.forecast[..data.forecast.len().min(5)];
    let low = days.iter().map(|d| d.temp_min_c).fold(f32::INFINITY, f32::min);
    let high = days.iter().map(|d| d.temp_max_c).fold(f32::NEG_INFINITY, f32::max);
    let row_top = h * 0.22;
    let row = h / 7.;
    let icon_x = x + width * 0.245;
    let rain_x = x + width * 0.333;
    let low_x = x + width * 0.52;
    let start = low_x + 34.;
    let span = right - 40. - start;
    for (label, at, col_w, align) in [
        ("Day", x, 60., DWRITE_TEXT_ALIGNMENT_LEADING),
        ("Precip.", rain_x, 60., DWRITE_TEXT_ALIGNMENT_LEADING),
        ("Low", low_x - 20., 40., DWRITE_TEXT_ALIGNMENT_CENTER),
        ("High", right - 40., 40., DWRITE_TEXT_ALIGNMENT_TRAILING),
    ] {
        ui.text(r(at, row_top - 28., col_w, 21.), label, 11.5, p.on_surface_variant, align, false)?;
    }
    let bar_grad = gradient(dc, cache, Vector2::new(0., 0.), Vector2::new(1., 0.), p.primary, p.tertiary)?;
    for (i, day) in days.iter().enumerate() {
        let y = row_top + i as f32 * row;
        ui.line(x, y, width)?;
        let today = i == 0;
        ui.text(
            r(x, y, icon_x - x - 14., row),
            &day.day_label,
            14.,
            if today { p.primary } else { p.on_surface },
            DWRITE_TEXT_ALIGNMENT_LEADING,
            today,
        )?;
        ui.symbol(r(icon_x - 13., y, 26., row), wmo_icon(day.wmo_code), 20., p.primary)?;
        ui.symbol(r(rain_x - 6., y, 12., row), "water_drop", 12., p.on_surface_variant)?;
        ui.text(r(rain_x + 9., y, 37., row), stack_fmt!(8, "{}%", day.rain_prob_pct).as_str(), 13., p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, false)?;
        ui.text(r(low_x - 20., y, 40., row), stack_fmt!(8, "{}°", day.temp_min_c.round() as i32).as_str(), 14., p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_CENTER, false)?;
        ui.text(r(right - 39., y, 39., row), stack_fmt!(8, "{}°", day.temp_max_c.round() as i32).as_str(), 14., p.on_surface, DWRITE_TEXT_ALIGNMENT_TRAILING, true)?;

        let (offset, length) = temperature_range(low, high, day.temp_min_c, day.temp_max_c, span);
        let track = r(start, y + row * 0.5 - 2.25, span, 4.5);
        ui.fill(track, 2.25, p.surface_container_highest)?;
        let bar = ui.px(r(track.x + offset, track.y, length, track.h));
        unsafe {
            bar_grad.SetStartPoint(Vector2::new(bar.x, bar.y));
            bar_grad.SetEndPoint(Vector2::new(bar.right(), bar.y));
            dc.FillRoundedRectangle(&rrect(bar, bar.h * 0.5), &bar_grad);
        }
    }
    Ok(())
}

// Use the same scale across rows and keep a single-temperature day visible as a dot.
fn temperature_range(low: f32, high: f32, min: f32, max: f32, span: f32) -> (f32, f32) {
    let dot = 4.5;
    if high <= low {
        return ((span - dot) * 0.5, dot);
    }
    let scale = span / (high - low);
    let length = ((max - min) * scale).clamp(dot, span);
    let offset = (((min + max) * 0.5 - low) * scale - length * 0.5).clamp(0., span - length);
    (offset, length)
}

#[test]
fn ranges_share_a_scale_and_flat_days_stay_visible() {
    assert_eq!(temperature_range(-5., 5., -5., 5., 100.), (0., 100.));
    assert_eq!(temperature_range(-5., 5., -3., 2., 100.), (20., 50.));
    for (low, high, value) in [(3., 3., 3.), (-5., 5., -5.), (-5., 5., 5.)] {
        let (offset, length) = temperature_range(low, high, value, value, 100.);
        assert!(length > 0. && offset >= 0. && offset + length <= 100.);
    }
}
