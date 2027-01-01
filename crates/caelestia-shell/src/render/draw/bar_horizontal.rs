//! Horizontal (top/bottom) bar renderer supporting all 7 bar styles:
//! `frame`, `island`, `floating`, `edge`, `islands`, `pills`, and `notch`.

use super::*;
use caelestia_core::config::{BarPosition, BarStyle};
use windows::Win32::Graphics::DirectWrite::IDWriteTextLayout;

const MAX_ZONE_MODS: usize = 16;

#[derive(Clone)]
struct CachedText {
    layout: Option<IDWriteTextLayout>,
    width: f32,
    max_w: f32,
    max_h: f32,
    leading: bool,
}

impl CachedText {
    fn draw(
        &self,
        dc: &ID2D1DeviceContext,
        fonts: &FontEngine,
        text: &str,
        family: PCWSTR,
        size_px: f32,
        weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
        h_align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
        r: RectF,
        c: Rgba,
    ) -> Result<()> {
        if let Some(layout) = &self.layout
            && (r.h - self.max_h).abs() < 0.5
            && r.w >= self.width - 0.5
        {
            if self.leading {
                let draw_x = if h_align == DWRITE_TEXT_ALIGNMENT_CENTER {
                    r.x + ((r.w - self.width) * 0.5).max(0.0)
                } else {
                    r.x
                };
                let br = brush(dc, c)?;
                unsafe { dc.DrawTextLayout(Vector2::new(draw_x, r.y), layout, &br, D2D1_DRAW_TEXT_OPTIONS_CLIP) };
                return Ok(());
            } else if (r.w - self.max_w).abs() < 0.5 {
                let br = brush(dc, c)?;
                unsafe { dc.DrawTextLayout(Vector2::new(r.x, r.y), layout, &br, D2D1_DRAW_TEXT_OPTIONS_CLIP) };
                return Ok(());
            }
        }
        draw_text(dc, fonts, text, family, size_px, weight, h_align, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, r, c, false)
    }
}

enum ModKind<'a> {
    Logo,
    Search,
    Workspaces,
    ActiveWindow { title: &'a str, icon: &'static str, text: CachedText },
    Clock {
        date: Option<(StackBuf<20>, CachedText)>,
        time: StackBuf<12>,
        time_text: CachedText,
        use_pill: bool,
        show_cal_icon: bool,
    },
    Weather { glyph: &'static str, temp: StackBuf<12>, text: CachedText },
    Media { embed_viz: bool, viz_w: f32, title: Option<&'a str>, text: Option<CachedText> },
    Visualizer { viz_w: f32 },
    Sysmon,
    Notifications { unread_count: usize },
    Tray { inline: usize, overflow: bool },
    Tasks(task_buttons::TaskStrip<'a>),
    KeyboardLayout,
    StatusIcons { ids: [&'static str; MAX_STATUS_ICONS], widths: [f32; MAX_STATUS_ICONS], len: u8 },
    Power,
}

struct MeasuredMod<'a> {
    kind: ModKind<'a>,
    width: f32,
    /// Minimum width when horizontal space is tight (only `ActiveWindow` / `Media` / `Tasks` shrink).
    min_width: f32,
    /// True when the module draws a subtle tonal container in `Frame`/`Floating`/`Edge`.
    tonal_group: bool,
}

impl MeasuredMod<'_> {
    /// Gives up to `excess` pixels back and returns how many it did.
    fn shrink(&mut self, excess: f32) -> f32 {
        if self.width <= self.min_width {
            return 0.0;
        }
        let before = self.width;
        match &mut self.kind {
            ModKind::ActiveWindow { .. } | ModKind::Media { .. } => self.width = (before - excess).max(self.min_width),
            // Whole buttons at a time, so this can free more than asked.
            ModKind::Tasks(strip) => {
                strip.fit(before - excess);
                self.width = strip.length();
            }
            _ => {}
        }
        before - self.width
    }
}

fn measure_text_layout(
    fonts: &FontEngine,
    text: &str,
    family: PCWSTR,
    size_px: f32,
    weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
    h_align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
    max_w: f32,
    h: f32,
) -> CachedText {
    let leading = h_align == DWRITE_TEXT_ALIGNMENT_LEADING;
    if text.is_empty() {
        return CachedText { layout: None, width: 0.0, max_w, max_h: h, leading };
    }
    let mw = max_w.max(1.0);
    let mh = h.max(1.0);
    let Ok(fmt) = fonts.create_format(
        family,
        size_px,
        weight,
        h_align,
        DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        false,
    ) else {
        return CachedText {
            layout: None,
            width: text.chars().count() as f32 * size_px * 0.6,
            max_w: mw,
            max_h: mh,
            leading,
        };
    };
    let Ok(layout) = fonts.layout(&fmt, text, mw, mh) else {
        return CachedText {
            layout: None,
            width: text.chars().count() as f32 * size_px * 0.6,
            max_w: mw,
            max_h: mh,
            leading,
        };
    };
    let mut metrics = Default::default();
    let width = if unsafe { layout.GetMetrics(&mut metrics) }.is_ok() {
        metrics.widthIncludingTrailingWhitespace.max(metrics.width).ceil()
    } else {
        text.chars().count() as f32 * size_px * 0.6
    };
    CachedText { layout: Some(layout), width, max_w: mw, max_h: mh, leading }
}

#[allow(clippy::too_many_arguments)]
fn measure_module<'a>(
    id: &str,
    fonts: &FontEngine,
    snap: &'a RenderSnapshot<'_>,
    monitor: Option<&MotionWmMonitorState>,
    workspace: &mut Option<WorkspaceInk>,
    style: BarStyle,
    scale: f32,
    compact: bool,
    content_h: f32,
    has_standalone_viz: bool,
    has_standalone_kb_layout: bool,
    local_time: &windows::Win32::Foundation::SYSTEMTIME,
    device: &'a str,
) -> Option<MeasuredMod<'a>> {
    let dp = |v: f32| v * scale;
    let is_island = matches!(style, BarStyle::Island);
    match id {
        "logo" | "search" => Some(MeasuredMod {
            kind: if id == "logo" { ModKind::Logo } else { ModKind::Search },
            width: dp(if compact { 24.0 } else { 28.0 }),
            min_width: dp(20.0),
            tonal_group: false,
        }),
        "workspaces" => {
            let ws_cross = (content_h - dp(2.0)).clamp(dp(26.0), dp(36.0));
            let ink = monitor.and_then(|m| {
                WorkspaceInk::layout_styled(
                    m,
                    true,
                    compact,
                    ws_cross,
                    scale,
                    snap.config.bar.ws_style(),
                    snap.config.bar.workspace_max_icons,
                    snap.config.bar.ws_anim(),
                    snap.palette,
                )
            })?;
            let w = ink.bounds.w;
            *workspace = Some(ink);
            Some(MeasuredMod {
                kind: ModKind::Workspaces,
                width: w,
                min_width: w,
                tonal_group: true,
            })
        }
        "active_window" => {
            if is_island {
                return None;
            }
            let focused = snap.motionwm.focused_window.as_ref();
            let title = focused
                .map(|fw| fw.title.as_str())
                .filter(|t| !t.is_empty())
                .unwrap_or("Desktop");
            let icon = focused.map_or("desktop_windows", |fw| {
                window_category_icon(&fw.process_name, &fw.title, &fw.class_name)
            });
            let max_title_w = dp(match style {
                BarStyle::Frame | BarStyle::Floating | BarStyle::Edge => 220.0,
                _ => 150.0,
            });
            let pad_x = dp(4.0);
            let icon_sz = dp(if compact { 15.0 } else { 17.0 });
            let gap = dp(5.0);
            let mut text = measure_text_layout(
                fonts,
                title,
                FAMILY_SANS,
                dp(if compact { 11.0 } else { 12.0 }),
                FontEngine::weight_medium(),
                DWRITE_TEXT_ALIGNMENT_LEADING,
                max_title_w,
                content_h,
            );
            text.width = text.width.min(max_title_w);
            let natural = pad_x + icon_sz + gap + text.width + pad_x;
            Some(MeasuredMod {
                kind: ModKind::ActiveWindow { title, icon, text },
                width: natural,
                min_width: pad_x + icon_sz + pad_x,
                tonal_group: false,
            })
        }
        "clock" => {
            let time = fmt_clock_time(local_time, snap.config.bar.clock_24h, snap.config.bar.clock_show_seconds);
            let use_pill = snap.config.bar.clock_pill || matches!(style, BarStyle::Island | BarStyle::Notch);
            let show_date = snap.config.bar.show_date && !compact;
            let show_cal_icon = snap.config.bar.clock_show_icon && !compact && !use_pill;
            let date = show_date.then(|| {
                let d = fmt_month_day(local_time, true);
                let ct = measure_text_layout(fonts, d.as_str(), FAMILY_SANS, dp(11.5), FontEngine::weight_medium(), DWRITE_TEXT_ALIGNMENT_LEADING, dp(140.0), content_h);
                (d, ct)
            });
            let time_sz = dp(if use_pill { if compact { 10.5 } else { 11.5 } } else if compact { 11.5 } else { 12.5 });
            let time_h = if use_pill { (content_h - dp(8.0)).clamp(dp(20.0), dp(25.0)) } else { content_h };
            let time_text = measure_text_layout(fonts, time.as_str(), FAMILY_SANS, time_sz, FontEngine::weight_semibold(), DWRITE_TEXT_ALIGNMENT_LEADING, dp(100.0), time_h);
            let mut w = dp(4.0) + time_text.width + if use_pill { dp(16.0) } else { dp(4.0) };
            if show_cal_icon { w += dp(19.0); }
            if let Some((_, dt)) = &date { w += dt.width + dp(7.0); }
            Some(MeasuredMod { kind: ModKind::Clock { date, time, time_text, use_pill, show_cal_icon }, width: w, min_width: w, tonal_group: false })
        }
        "weather" => {
            if !snap.weather.loaded { return None; }
            let glyph = weather_glyph(snap.weather);
            let temp = fmt_temp(snap.weather.temp_c);
            let text = measure_text_layout(fonts, temp.as_str(), FAMILY_SANS, dp(if compact { 11.0 } else { 12.0 }), FontEngine::weight_medium(), DWRITE_TEXT_ALIGNMENT_LEADING, dp(50.0), content_h);
            let w = dp(23.0) + text.width;
            Some(MeasuredMod { kind: ModKind::Weather { glyph, temp, text }, width: w, min_width: w, tonal_group: false })
        }
        "media" => {
            if !snap.media.active {
                return None;
            }
            let show_title = !compact && !is_island && !snap.media.title.is_empty();
            let title = show_title.then_some(snap.media.title.as_str());
            let text = title.map(|t| {
                let mut ct = measure_text_layout(
                    fonts,
                    t,
                    FAMILY_SANS,
                    dp(11.5),
                    FontEngine::weight_medium(),
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    dp(110.0),
                    content_h,
                );
                ct.width = ct.width.min(dp(110.0));
                ct
            });
            let use_tonal = matches!(style, BarStyle::Frame | BarStyle::Floating | BarStyle::Edge);
            let pad_x = dp(if use_tonal { 8.0 } else { 3.0 });
            let embed_viz = !has_standalone_viz && snap.media.playing;
            let viz_w = if embed_viz {
                dp(if compact {
                    snap.config.bar.viz_width_dp.clamp(28.0, 48.0)
                } else if is_island {
                    snap.config.bar.viz_width_dp.clamp(28.0, 68.0)
                } else {
                    snap.config.bar.viz_width_dp.clamp(28.0, 120.0)
                })
            } else {
                dp(17.0)
            };
            let title_gap = dp(7.0);
            let min_w = pad_x + viz_w + pad_x;
            let w = min_w + text.as_ref().map_or(0.0, |ct| title_gap + ct.width);
            Some(MeasuredMod {
                kind: ModKind::Media { embed_viz, viz_w, title, text },
                width: w,
                min_width: min_w,
                tonal_group: true,
            })
        }
        "visualizer" => {
            let has_audio =
                snap.media.playing || snap.spectrum.iter().any(|&v| v.is_finite() && v > 0.012);
            if snap.config.bar.viz_hide_when_silent && !has_audio {
                return None;
            }
            let use_tonal = matches!(style, BarStyle::Frame | BarStyle::Floating | BarStyle::Edge);
            let pad_x = dp(if use_tonal { 7.0 } else { 3.0 });
            let viz_w = dp(if compact {
                snap.config.bar.viz_width_dp.clamp(28.0, 52.0)
            } else if is_island {
                snap.config.bar.viz_width_dp.clamp(36.0, 96.0)
            } else {
                snap.config.bar.viz_width_dp.clamp(36.0, 180.0)
            });
            let w = pad_x + viz_w + pad_x;
            Some(MeasuredMod {
                kind: ModKind::Visualizer { viz_w },
                width: w,
                min_width: (pad_x * 2.0 + dp(28.0)).min(w),
                tonal_group: true,
            })
        }
        "sysmon" => {
            let pad_x = dp(2.0);
            let icon_w = dp(16.0);
            let gap = dp(3.0);
            let meter_w = dp(if compact { 26.0 } else { 32.0 });
            let w = pad_x + icon_w + gap + meter_w + pad_x;
            Some(MeasuredMod {
                kind: ModKind::Sysmon,
                width: w,
                min_width: w,
                tonal_group: false,
            })
        }
        "notifications" => {
            let w = dp(24.0);
            Some(MeasuredMod {
                kind: ModKind::Notifications {
                    unread_count: snap.notifications.len(),
                },
                width: w,
                min_width: w,
                tonal_group: false,
            })
        }
        "tray" => {
            let inline = snap.tray_icons.len().min(HORIZ_TRAY_LIMIT);
            if inline == 0 {
                return None;
            }
            let overflow = snap.tray_icons.len() > HORIZ_TRAY_LIMIT;
            let count = inline + usize::from(overflow);
            let item_sz = dp(if compact { 17.0 } else { 19.0 });
            let gap = dp(4.0);
            let pad = dp(5.0);
            let w = pad * 2.0 + count as f32 * item_sz + count.saturating_sub(1) as f32 * gap;
            Some(MeasuredMod {
                kind: ModKind::Tray { inline, overflow },
                width: w,
                min_width: w,
                tonal_group: true,
            })
        }
        "tasks" => {
            let strip = task_buttons::TaskStrip::measure(snap, device, content_h, scale, true)?;
            Some(MeasuredMod {
                width: strip.length(),
                min_width: strip.min_length(),
                kind: ModKind::Tasks(strip),
                tonal_group: false,
            })
        }
        "keyboard_layout" => {
            if snap.keyboard_layout.short_label.is_empty() {
                return None;
            }
            let badge_w = dp(if snap.keyboard_layout.short_label.len() >= 3 { 32.0 } else { 28.0 });
            let pad = dp(match style {
                BarStyle::Island | BarStyle::Pills => 1.0,
                BarStyle::Islands | BarStyle::Notch => 2.0,
                _ => 3.0,
            });
            let w = badge_w + pad * 2.0;
            Some(MeasuredMod {
                kind: ModKind::KeyboardLayout,
                width: w,
                min_width: badge_w,
                tonal_group: false,
            })
        }
        "status_icons" => {
            let mut ids = [""; MAX_STATUS_ICONS];
            let len = collect_visible_status(snap, has_standalone_kb_layout, &mut ids);
            if len == 0 {
                return None;
            }
            let show_batt_pct = snap.config.bar.show_battery_pct || matches!(style, BarStyle::Island);
            let batt_pct_w = if snap.battery.present && show_batt_pct {
                let p = stack_fmt!(8, "{}%", snap.battery.percent.min(100));
                measure_text_layout(fonts, p.as_str(), FAMILY_SANS, dp(if compact { 10.5 } else { 11.2 }), FontEngine::weight_medium(), DWRITE_TEXT_ALIGNMENT_LEADING, dp(44.0), content_h).width
            } else {
                0.0
            };
            let mut widths = [0.0f32; MAX_STATUS_ICONS];
            let mut sum_w = 0.0f32;
            for i in 0..len {
                let sw = match ids[i] {
                    "battery" => {
                        if show_batt_pct {
                            dp(22.0) + dp(4.5) + batt_pct_w + dp(2.0)
                        } else {
                            dp(24.0)
                        }
                    }
                    "network" if snap.config.bar.show_signal_bars && !snap.network.is_ethernet => {
                        dp(19.0)
                    }
                    "keyboard_layout" => {
                        dp(if snap.keyboard_layout.short_label.len() >= 3 { 30.0 } else { 25.0 })
                    }
                    _ => dp(if compact { 18.0 } else { 20.0 }),
                };
                widths[i] = sw;
                sum_w += sw;
            }
            let gap = dp(if compact { 5.0 } else { 6.5 });
            let pad = dp(match style {
                BarStyle::Island | BarStyle::Pills => 1.0,
                BarStyle::Islands | BarStyle::Notch => 4.0,
                _ => 8.0,
            });
            let total = pad * 2.0 + sum_w + len.saturating_sub(1) as f32 * gap;
            Some(MeasuredMod {
                kind: ModKind::StatusIcons { ids, widths, len: len as u8 },
                width: total,
                min_width: total,
                tonal_group: true,
            })
        }
        "power" => Some(MeasuredMod {
            kind: ModKind::Power,
            width: dp(if compact { 22.0 } else { 26.0 }),
            min_width: dp(20.0),
            tonal_group: false,
        }),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_module<'a>(
    dc: &ID2D1DeviceContext,
    fonts: &FontEngine,
    cache: &RenderCache,
    snap: &RenderSnapshot<'_>,
    monitor: Option<&MotionWmMonitorState>,
    workspace: &mut Option<WorkspaceInk>,
    has_layers: bool,
    module: &MeasuredMod<'a>,
    x: f32,
    w: f32,
    pill_y: f32,
    pill_h: f32,
    bar_h_px: f32,
    scale: f32,
    compact: bool,
    style: BarStyle,
    pill_bg: Rgba,
    ws_trail: &mut WorkspaceTrailAnim,
    highlights: &mut Vec<(RectF, Rgba)>,
    visualizer_rect: &mut Option<RectF>,
    out_hits: &mut Vec<HitRegion>,
    mon_w_px: f32,
) -> Result<()> {
    let dp = |v: f32| v * scale;
    let pal = snap.palette;
    let use_tonal = module.tonal_group
        && matches!(style, BarStyle::Frame | BarStyle::Floating | BarStyle::Edge);
    let rect = RectF::new(x, pill_y, w, pill_h);
    let inner_h = (pill_h - dp(8.0)).clamp(dp(22.0), dp(32.0));
    let inner_y = pill_y + (pill_h - inner_h) * 0.5;
    if use_tonal {
        let bg = brush(dc, pill_bg)?;
        unsafe {
            dc.FillRoundedRectangle(
                &rrect(RectF::new(x, inner_y, w, inner_h), inner_h * 0.5),
                &bg,
            );
        }
    }

    let mut push_hit = |rx: f32, rw: f32, action: BarHitAction| {
        let hx = rx.clamp(0.0, mon_w_px);
        let hr = RectF::new(hx, 0.0, (rx + rw).clamp(hx, mon_w_px) - hx, bar_h_px);
        out_hits.push(HitRegion { rect: hr, action, center_y: hr.y + hr.h * 0.5 });
    };

    // Cleanly inset hover highlight capsule so it floats inside the bar rim with even padding.
    let hov_h = (pill_h - dp(10.0)).clamp(dp(20.0), dp(26.0));
    let hov_y = pill_y + (pill_h - hov_h) * 0.5;
    let hov_pill = |rx: f32, rw: f32, pad: f32| -> RectF {
        let final_w = (rw + pad * 2.0).max(hov_h).min((mon_w_px - dp(4.0)).max(1.0));
        let hx = (rx + rw * 0.5 - final_w * 0.5).clamp(dp(2.0), (mon_w_px - dp(2.0) - final_w).max(dp(2.0)));
        RectF::new(hx, hov_y, final_w, hov_h)
    };

    match &module.kind {
        ModKind::Logo => {
            highlights.push((hov_pill(x, w, dp(2.0)), pal.primary));
            bar_marks::draw_bar_logo(dc, cache, fonts, rect, scale, compact, snap.config.bar.logo_kind(), &snap.config.bar.logo_color, pal)?;
            push_hit(x, w, BarHitAction::Logo);
        }
        ModKind::Search => {
            highlights.push((hov_pill(x, w, dp(2.0)), pal.primary));
            draw_icon(dc, fonts, "search", dp(if compact { 18.0 } else { 20.0 }), rect, pal.on_surface_variant)?;
            push_hit(x, w, BarHitAction::Search);
        }
        ModKind::Workspaces => {
            if let (Some(ink), Some(m)) = (workspace.as_mut(), monitor) {
                let active = m.active_workspace_idx.min(m.workspaces.len().saturating_sub(1));
                ink.place(rect, active, ws_trail, snap.config.bar.workspace_trail);
                ink.draw_base(dc, fonts, pal, (!has_layers).then_some(active))?;
                for (i, slot_rect) in ink.slots().enumerate() {
                    highlights.push((hov_pill(slot_rect.x, slot_rect.w, dp(1.5)), pal.primary));
                    push_hit(slot_rect.x, slot_rect.w, BarHitAction::Workspace(m.workspaces[i].name.clone()));
                }
            }
        }
        ModKind::ActiveWindow { title, icon, text } => {
            highlights.push((hov_pill(x, w, dp(2.0)), pal.primary));
            let (pad_x, icon_sz, gap) = (dp(4.0), dp(if compact { 15.0 } else { 17.0 }), dp(5.0));
            let ir = RectF::new(x + pad_x, pill_y + (pill_h - icon_sz) * 0.5, icon_sz, icon_sz);
            if !draw_active_icon(dc, cache, snap, ir) {
                draw_icon(dc, fonts, icon, dp(if compact { 15.0 } else { 16.5 }), ir, pal.on_surface_variant)?;
            }
            let (tx, tw) = (ir.right() + gap, (x + w - ir.right() - gap - pad_x).max(0.0));
            if tw > dp(12.0) {
                text.draw(dc, fonts, title, FAMILY_SANS, dp(if compact { 11.0 } else { 12.0 }), FontEngine::weight_medium(), DWRITE_TEXT_ALIGNMENT_LEADING, RectF::new(tx, pill_y, tw, pill_h), pal.on_surface_variant)?;
            }
            push_hit(x, w, BarHitAction::ActiveWindow);
        }
        ModKind::Clock { date, time, time_text, use_pill, show_cal_icon } => {
            highlights.push((hov_pill(x, w, dp(5.0)), pal.primary));
            let pad_x = dp(2.0);
            let mut cx = x + pad_x;
            if *show_cal_icon {
                draw_icon(dc, fonts, "calendar_month", dp(14.5), RectF::new(cx, pill_y, dp(16.0), pill_h), pal.secondary)?;
                cx += dp(19.0);
            }
            if let Some((d, dt)) = date {
                dt.draw(dc, fonts, d.as_str(), FAMILY_SANS, dp(11.5), FontEngine::weight_medium(), DWRITE_TEXT_ALIGNMENT_LEADING, RectF::new(cx, pill_y, dt.width + dp(1.0), pill_h), pal.on_surface.with_alpha(0.88))?;
                cx += dt.width + dp(7.0);
            }
            if *use_pill {
                let ph = (pill_h - dp(8.0)).clamp(dp(20.0), dp(25.0));
                let pr = RectF::new(cx, pill_y + (pill_h - ph) * 0.5, (time_text.width + dp(16.0)).min((x + w - cx - pad_x).max(dp(24.0))), ph);
                fill_rr(dc, pr, ph * 0.5, pal.primary)?;
                time_text.draw(dc, fonts, time.as_str(), FAMILY_SANS, dp(if compact { 10.5 } else { 11.5 }), FontEngine::weight_semibold(), DWRITE_TEXT_ALIGNMENT_CENTER, pr, pal.on_primary)?;
            } else {
                time_text.draw(dc, fonts, time.as_str(), FAMILY_SANS, dp(if compact { 11.5 } else { 12.5 }), FontEngine::weight_semibold(), DWRITE_TEXT_ALIGNMENT_CENTER, RectF::new(cx, pill_y, (x + w - cx - pad_x).max(dp(12.0)), pill_h), pal.on_surface)?;
            }
            push_hit(x, w, BarHitAction::Clock);
        }
        ModKind::Weather { glyph, temp, text } => {
            highlights.push((hov_pill(x, w, dp(4.0)), pal.primary));
            let ir = RectF::new(x + dp(2.0), pill_y, dp(16.0), pill_h);
            draw_icon(dc, fonts, glyph, dp(if compact { 14.5 } else { 16.0 }), ir, pal.primary)?;
            text.draw(dc, fonts, temp.as_str(), FAMILY_SANS, dp(if compact { 11.0 } else { 12.0 }), FontEngine::weight_medium(), DWRITE_TEXT_ALIGNMENT_LEADING, RectF::new(ir.right() + dp(3.0), pill_y, (text.width + dp(1.0)).min((x + w - ir.right() - dp(3.0)).max(0.0)), pill_h), pal.on_surface)?;
            push_hit(x, w, BarHitAction::Weather);
        }
        ModKind::Media { embed_viz, viz_w, title, text } => {
            highlights.push((hov_pill(x, w, dp(3.0)), pal.primary));
            let pad_x = dp(if use_tonal { 8.0 } else { 3.0 });
            let viz_h = (pill_h - dp(12.0)).clamp(dp(16.0), dp(24.0));
            let mut cx = x + pad_x;
            let slot = RectF::new(cx, pill_y + (pill_h - viz_h) * 0.5, (*viz_w).min((x + w - cx - pad_x).max(0.0)), viz_h);
            if *embed_viz {
                bar_visualizer::draw_viz_slot(dc, cache, slot, scale, true, snap, has_layers, visualizer_rect)?;
            } else {
                bar_marks::draw_mini_media_eq(dc, fonts, slot, scale, false, &[], pal)?;
            }
            cx += slot.w + dp(7.0);
            if let (Some(t), Some(ct)) = (title, text) {
                let avail = ct.width.min((x + w - cx - pad_x).max(0.0));
                if avail > dp(10.0) {
                    ct.draw(dc, fonts, t, FAMILY_SANS, dp(11.5), FontEngine::weight_medium(), DWRITE_TEXT_ALIGNMENT_LEADING, RectF::new(cx, pill_y, avail, pill_h), pal.on_surface.with_alpha(0.88))?;
                }
            }
            push_hit(x, w, BarHitAction::Media);
        }
        ModKind::Visualizer { viz_w } => {
            highlights.push((hov_pill(x, w, dp(3.0)), pal.primary));
            let pad_x = dp(if use_tonal { 7.0 } else { 3.0 });
            let viz_h = (pill_h - dp(12.0)).clamp(dp(16.0), dp(24.0));
            let avail_w = (w - pad_x * 2.0).max(dp(12.0)).min(*viz_w);
            let slot = RectF::new(x + (w - avail_w) * 0.5, pill_y + (pill_h - viz_h) * 0.5, avail_w, viz_h);
            bar_visualizer::draw_viz_slot(dc, cache, slot, scale, true, snap, has_layers, visualizer_rect)?;
            push_hit(x, w, BarHitAction::Media);
        }
        ModKind::Sysmon => {
            highlights.push((hov_pill(x, w, dp(4.5)), pal.primary));
            let pad_x = dp(2.0);
            let ir = RectF::new(x + pad_x, pill_y, dp(16.0), pill_h);
            draw_icon(dc, fonts, "memory", dp(14.5), ir, pal.on_surface_variant)?;
            let meter_x = ir.right() + dp(3.0);
            bar_marks::draw_mini_sysmon(dc, fonts, RectF::new(meter_x, pill_y, (x + w - meter_x - pad_x).max(dp(14.0)), pill_h), scale, true, snap.gauges.cpu_pct, ram_pct(snap.gauges), pal)?;
            push_hit(x, w, BarHitAction::Sysmon);
        }
        ModKind::Notifications { unread_count } => {
            highlights.push((hov_pill(x, w, dp(3.0)), pal.primary));
            let island_tone = matches!(style, BarStyle::Island | BarStyle::Islands | BarStyle::Pills | BarStyle::Notch);
            bar_marks::draw_notif_bell(dc, fonts, rect, scale, *unread_count, pal, island_tone)?;
            push_hit(x, w, BarHitAction::Notifications);
        }
        ModKind::Tray { inline, overflow } => {
            let (item_sz, gap, mut tx) = (dp(if compact { 17.0 } else { 19.0 }), dp(4.0), x + dp(5.0));
            let ty = pill_y + (pill_h - item_sz) * 0.5;
            for (i, icon) in snap.tray_icons.iter().take(*inline).enumerate() {
                let ir = RectF::new(tx, ty, item_sz, item_sz);
                highlights.push((hov_pill(tx, item_sz, dp(2.5)), pal.primary));
                if let Some(source) = &icon.icon_bgra {
                    let pad = dp(1.5);
                    let _ = cache.icon(dc, source).and_then(|bmp| draw_bitmap(dc, &bmp, RectF::new(ir.x + pad, ir.y + pad, ir.w - pad * 2.0, ir.h - pad * 2.0)));
                }
                push_hit(tx, item_sz, BarHitAction::TrayIcon(i));
                tx += item_sz + gap;
            }
            if *overflow {
                highlights.push((hov_pill(tx, item_sz, dp(2.5)), pal.primary));
                draw_icon(dc, fonts, "more_horiz", dp(14.0), RectF::new(tx, ty, item_sz, item_sz), pal.on_surface_variant)?;
                push_hit(tx, item_sz, BarHitAction::TrayOverflow);
            }
        }
        ModKind::Tasks(strip) => {
            strip.draw(dc, fonts, cache, snap, (x, pill_y), pill_h, scale, true, |at, len, action| {
                highlights.push((hov_pill(at, len, 0.0), pal.primary));
                push_hit(at, len, action);
            })?;
        }
        ModKind::KeyboardLayout => {
            let island_tone = matches!(style, BarStyle::Island | BarStyle::Islands | BarStyle::Pills | BarStyle::Notch);
            highlights.push((hov_pill(x, w, dp(2.0)), pal.primary));
            bar_marks::draw_keyboard_layout_badge(dc, fonts, rect, scale, &snap.keyboard_layout.short_label, pal, island_tone, false)?;
            push_hit(x, w, BarHitAction::Status(PopoutKind::KeyboardLayout));
        }
        ModKind::StatusIcons { ids, widths, len } => {
            let pad = dp(match style { BarStyle::Island | BarStyle::Pills => 1.0, BarStyle::Islands | BarStyle::Notch => 4.0, _ => 8.0 });
            let (gap, mut sx) = (dp(if compact { 5.0 } else { 6.5 }), x + pad);
            let island_tone = matches!(style, BarStyle::Island | BarStyle::Islands | BarStyle::Pills | BarStyle::Notch);
            for (&sid, &sw) in ids[..*len as usize].iter().zip(widths[..*len as usize].iter()) {
                let ir = RectF::new(sx, pill_y, sw, pill_h);
                highlights.push((hov_pill(sx, sw, dp(3.5)), pal.primary));
                let (glyph, pop, ic_col) = status_icon_meta(sid, snap, island_tone);
                if sid == "battery" {
                    bar_marks::draw_battery_gauge(dc, cache, fonts, ir, scale, true, snap.battery.percent, snap.battery.charging, snap.config.bar.show_battery_pct || matches!(style, BarStyle::Island), pal, island_tone)?;
                } else if sid == "network" && snap.config.bar.show_signal_bars && !snap.network.is_ethernet {
                    bar_marks::draw_signal_bars(dc, ir, scale, snap.network.connected, snap.network.signal_pct, if island_tone { pal.on_surface } else { pal.secondary }, pal.on_surface.with_alpha(0.24))?;
                } else if sid == "keyboard_layout" {
                    bar_marks::draw_keyboard_layout_badge(dc, fonts, ir, scale, &snap.keyboard_layout.short_label, pal, island_tone, false)?;
                } else {
                    draw_icon(dc, fonts, glyph, dp(if compact { 15.0 } else { 16.5 }), ir, ic_col)?;
                }
                push_hit(sx, sw, if sid == "keep_awake" { BarHitAction::KeepAwake } else { BarHitAction::Status(pop) });
                sx += sw + gap;
            }
        }
        ModKind::Power => {
            highlights.push((hov_pill(x, w, dp(2.0)), pal.error));
            draw_icon(dc, fonts, "power_settings_new", dp(if compact { 16.0 } else { 17.5 }), rect, pal.error)?;
            push_hit(x, w, BarHitAction::Power);
        }
    }
    Ok(())
}

struct Zones<'a> {
    buf: [[&'a str; MAX_ZONE_MODS]; 3],
    lens: [usize; 3],
}

fn split_zones<'a>(modules: &'a [String]) -> Zones<'a> {
    let mut z = Zones { buf: [[""; MAX_ZONE_MODS]; 3], lens: [0; 3] };
    let spacers = modules.iter().filter(|m| m.as_str() == "spacer").count();
    let mut seen = 0usize;
    for m in modules {
        if m == "spacer" {
            seen += 1;
            continue;
        }
        let target = if spacers == 0 {
            1
        } else if seen == 0 {
            0
        } else if seen == spacers {
            2
        } else {
            1
        };
        if z.lens[target] < MAX_ZONE_MODS {
            z.buf[target][z.lens[target]] = m.as_str();
            z.lens[target] += 1;
        }
    }
    z
}

struct ZoneMods<'a> {
    buf: [Option<MeasuredMod<'a>>; MAX_ZONE_MODS],
    len: usize,
}

impl<'a> ZoneMods<'a> {
    fn new() -> Self {
        Self { buf: [const { None }; MAX_ZONE_MODS], len: 0 }
    }
    #[inline] fn is_empty(&self) -> bool { self.len == 0 }
    fn push(&mut self, m: MeasuredMod<'a>) {
        if self.len < MAX_ZONE_MODS { self.buf[self.len] = Some(m); self.len += 1; }
    }
    fn iter(&self) -> impl Iterator<Item = &MeasuredMod<'a>> {
        self.buf[..self.len].iter().filter_map(Option::as_ref)
    }
    fn iter_mut(&mut self) -> impl Iterator<Item = &mut MeasuredMod<'a>> {
        self.buf[..self.len].iter_mut().filter_map(Option::as_mut)
    }
    fn width(&self, gap: f32) -> f32 {
        if self.len == 0 { 0.0 } else { self.iter().map(|m| m.width).sum::<f32>() + (self.len - 1) as f32 * gap }
    }
}

#[allow(clippy::too_many_arguments)]
fn measure_zone<'a>(
    zone: &[&str],
    fonts: &FontEngine,
    snap: &'a RenderSnapshot<'_>,
    monitor: Option<&MotionWmMonitorState>,
    workspace: &mut Option<WorkspaceInk>,
    style: BarStyle,
    scale: f32,
    compact: bool,
    content_h: f32,
    has_standalone_viz: bool,
    has_standalone_kb_layout: bool,
    local_time: &windows::Win32::Foundation::SYSTEMTIME,
    device: &'a str,
) -> ZoneMods<'a> {
    let mut out = ZoneMods::new();
    for id in zone {
        if let Some(m) = measure_module(id, fonts, snap, monitor, workspace, style, scale, compact, content_h, has_standalone_viz, has_standalone_kb_layout, local_time, device) {
            out.push(m);
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn measure_three_zones<'a>(
    modules: &[String],
    fonts: &FontEngine,
    snap: &'a RenderSnapshot<'_>,
    monitor: Option<&MotionWmMonitorState>,
    workspace: &mut Option<WorkspaceInk>,
    style: BarStyle,
    scale: f32,
    compact: bool,
    side_h: f32,
    center_h: f32,
    has_standalone_viz: bool,
    has_standalone_kb_layout: bool,
    local_time: &windows::Win32::Foundation::SYSTEMTIME,
    device: &'a str,
) -> [ZoneMods<'a>; 3] {
    let z = split_zones(modules);
    [
        measure_zone(&z.buf[0][..z.lens[0]], fonts, snap, monitor, workspace, style, scale, compact, side_h, has_standalone_viz, has_standalone_kb_layout, local_time, device),
        measure_zone(&z.buf[1][..z.lens[1]], fonts, snap, monitor, workspace, style, scale, compact, center_h, has_standalone_viz, has_standalone_kb_layout, local_time, device),
        measure_zone(&z.buf[2][..z.lens[2]], fonts, snap, monitor, workspace, style, scale, compact, side_h, has_standalone_viz, has_standalone_kb_layout, local_time, device),
    ]
}

#[inline]
fn center_zone_x(ideal: f32, cw: f32, lo: f32, hi: f32, min_x: f32, max_r: f32) -> f32 {
    if hi >= lo { ideal.clamp(lo, hi) } else { ideal.clamp(min_x, (max_r - cw).max(min_x)) }
}

/// Clamps emitted hit regions and their 1-to-1 hover highlight capsules against both
/// horizontal boundaries `[min_x, max_x]`, dropping entries fully outside the zone.
fn clamp_hits_and_highlights_x(
    out_hits: &mut Vec<HitRegion>,
    highlights: &mut Vec<(RectF, Rgba)>,
    start_idx: usize,
    min_x: f32,
    max_x: f32,
) {
    let aligned = out_hits.len() == highlights.len();
    let mut i = start_idx;
    while i < out_hits.len() {
        let r = &mut out_hits[i].rect;
        let left = r.x.max(min_x);
        let right = r.right().min(max_x);
        if right <= left + 0.5 {
            out_hits.remove(i);
            if aligned && i < highlights.len() {
                highlights.remove(i);
            }
        } else {
            r.x = left;
            r.w = right - left;
            if aligned && i < highlights.len() {
                let hr = &mut highlights[i].0;
                let hl = hr.x.max(min_x);
                let hrr = hr.right().min(max_x);
                hr.x = hl;
                hr.w = (hrr - hl).max(0.0);
            }
            i += 1;
        }
    }
}

/// Applies `[min_x, max_x]` compositor clip bounds to `WorkspaceInk` (when `clip_workspace`)
/// and `visualizer_rect` (when `clip_viz`) if a module overflows its horizontal budget.
fn bound_compositor_overlays_x(
    workspace: &mut Option<WorkspaceInk>,
    clip_workspace: bool,
    visualizer_rect: &mut Option<RectF>,
    clip_viz: bool,
    min_x: f32,
    max_x: f32,
    bar_h_px: f32,
) {
    let min_x = min_x.max(0.0);
    let max_x = max_x.max(min_x);
    if clip_workspace
        && let Some(ink) = workspace.as_mut()
        && (ink.bounds.x < min_x - 0.5 || ink.bounds.right() > max_x + 0.5)
    {
        ink.clip_bounds = Some(RectF::new(min_x, 0.0, max_x - min_x, bar_h_px));
    }
    if clip_viz && let Some(vr) = *visualizer_rect {
        let vl = vr.x.max(min_x);
        let vrr = vr.right().min(max_x);
        if vrr - vl < 4.0 {
            *visualizer_rect = None;
        } else if vl > vr.x + 0.1 || vrr < vr.right() - 0.1 {
            *visualizer_rect = Some(RectF::new(vl, vr.y, vrr - vl, vr.h));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_zone_mods<'a>(
    dc: &ID2D1DeviceContext,
    fonts: &FontEngine,
    cache: &RenderCache,
    snap: &RenderSnapshot<'_>,
    monitor: Option<&MotionWmMonitorState>,
    workspace: &mut Option<WorkspaceInk>,
    has_layers: bool,
    mods: &ZoneMods<'a>,
    start_x: f32,
    max_right: f32,
    gap: f32,
    pill_y: f32,
    pill_h: f32,
    bar_h_px: f32,
    scale: f32,
    compact: bool,
    style: BarStyle,
    pill_bg: Rgba,
    ws_trail: &mut WorkspaceTrailAnim,
    highlights: &mut Vec<(RectF, Rgba)>,
    visualizer_rect: &mut Option<RectF>,
    out_hits: &mut Vec<HitRegion>,
    mon_w_px: f32,
) -> Result<()> {
    let clipped = mods.width(gap) > (max_right - start_x) + 0.5;
    if clipped {
        unsafe {
            dc.PushAxisAlignedClip(
                &D2D_RECT_F { left: start_x, top: 0.0, right: max_right.max(start_x), bottom: bar_h_px },
                D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            );
        }
    }
    let res = (|| -> Result<()> {
        let mut cx = start_x;
        for m in mods.iter() {
            if cx >= max_right - 0.5 {
                break;
            }
            let hit_before = out_hits.len();
            let draw_w = m.width.min((max_right - cx).max(0.0));
            let mod_l = cx.max(start_x);
            let mod_r = (cx + draw_w).min(max_right).max(mod_l);
            let viz_was_some = visualizer_rect.is_some();
            draw_module(
                dc, fonts, cache, snap, monitor, workspace, has_layers, m, cx, draw_w, pill_y, pill_h,
                bar_h_px, scale, compact, style, pill_bg, ws_trail, highlights, visualizer_rect, out_hits, mon_w_px,
            )?;
            clamp_hits_and_highlights_x(out_hits, highlights, hit_before, mod_l, mod_r);
            let clip_ws = matches!(m.kind, ModKind::Workspaces);
            let clip_viz = !viz_was_some && visualizer_rect.is_some();
            if clip_ws || clip_viz {
                bound_compositor_overlays_x(
                    workspace,
                    clip_ws,
                    visualizer_rect,
                    clip_viz,
                    mod_l,
                    mod_r,
                    bar_h_px,
                );
            }
            cx += m.width + gap;
        }
        Ok(())
    })();
    if clipped {
        unsafe { dc.PopAxisAlignedClip() };
    }
    res
}

/// Computes strictly non-overlapping `(start_x, width)` budgets for left, center, and right
/// zones even when requested widths still exceed `max_r - min_x` at the 0.5 scale floor.
fn non_overlapping_zones(
    min_x: f32,
    max_r: f32,
    ideal_center_mid: f32,
    gap: f32,
    w: [f32; 3],
) -> [(f32, f32); 3] {
    let avail = (max_r - min_x).max(0.0);
    let active = w.iter().filter(|&&v| v > 0.0).count();
    let total_gaps = active.saturating_sub(1) as f32 * gap;
    let content_avail = (avail - total_gaps).max(0.0);
    let sum = w[0] + w[1] + w[2];
    let (lw, cw, rw) = if sum <= content_avail + 0.5 || sum <= 0.0 {
        (w[0], w[1], w[2])
    } else {
        let ratio = content_avail / sum;
        (w[0] * ratio, w[1] * ratio, w[2] * ratio)
    };
    let left_x = min_x;
    let right_x = if rw > 0.0 { (max_r - rw).max(min_x) } else { max_r };
    let lo = if lw > 0.0 { left_x + lw + gap } else { min_x };
    let hi_end = if rw > 0.0 { (right_x - gap).max(lo) } else { max_r };
    let cw = cw.min((hi_end - lo).max(0.0));
    let center_x = center_zone_x(ideal_center_mid - cw * 0.5, cw, lo, hi_end - cw, lo, hi_end);
    [(left_x, lw), (center_x, cw), (right_x, rw)]
}

fn shrink_active_window(zones: &mut [ZoneMods<'_>; 3], excess: f32) -> f32 {
    let mut remaining = excess;
    for z in zones.iter_mut() {
        for m in z.iter_mut() {
            if remaining <= 0.0 { return 0.0; }
            remaining -= m.shrink(remaining);
        }
    }
    remaining
}

pub(crate) fn draw_bar_horizontal(
    dc: &ID2D1DeviceContext,
    offset: POINT,
    fonts: &FontEngine,
    cache: &RenderCache,
    snap: &RenderSnapshot<'_>,
    device_name: &str,
    mon_w_px: f32,
    bar_h_px: f32,
    scale: f32,
    compact: bool,
    modules: &[String],
    ws_trail: &mut WorkspaceTrailAnim,
    layers: Option<&mut BarLayers>,
    out_hits: &mut Vec<HitRegion>,
) -> Result<()> {
    draw_bar_horizontal_inner(
        dc,
        offset,
        fonts,
        cache,
        snap,
        device_name,
        mon_w_px,
        bar_h_px,
        scale,
        compact,
        modules,
        ws_trail,
        layers,
        out_hits,
        0,
    )
}

#[allow(clippy::too_many_arguments)]
fn draw_bar_horizontal_inner(
    dc: &ID2D1DeviceContext,
    offset: POINT,
    fonts: &FontEngine,
    cache: &RenderCache,
    snap: &RenderSnapshot<'_>,
    device_name: &str,
    mon_w_px: f32,
    bar_h_px: f32,
    scale: f32,
    compact: bool,
    modules: &[String],
    ws_trail: &mut WorkspaceTrailAnim,
    layers: Option<&mut BarLayers>,
    out_hits: &mut Vec<HitRegion>,
    depth: u8,
) -> Result<()> {
    out_hits.clear();
    let pal = snap.palette;
    let dp = |v: f32| v * scale;
    let style = snap.config.bar.bar_style();
    let pos = snap.config.bar.bar_position();
    let has_layers = layers.is_some();
    let surface_opacity = snap.config.appearance.surface_opacity;
    let pill_bg = pal.layer_surface(
        pal.surface_container,
        surface_opacity,
        snap.config.appearance.layer_opacity,
        snap.wall_luminance,
    );

    let min_pill_h = dp(if compact { 28.0 } else { 32.0 }).min(bar_h_px);
    let gap_x = snap.config.bar.pill_gap_dp.max(0.0) * scale;
    let raw_gap_y = snap.config.bar.pill_gap_dp.clamp(0.0, 8.0) * scale;
    let gap_y = raw_gap_y.min(((bar_h_px - min_pill_h) * 0.5).max(0.0));
    let float_h = (bar_h_px - 2.0 * gap_y).max(min_pill_h);

    let monitor = snap
        .motionwm
        .monitors
        .get(device_name)
        .filter(|m| !m.workspaces.is_empty());
    let local_time = unsafe { GetLocalTime() };

    let mut glass_pills: Vec<(RectF, f32)> = Vec::new();
    let mut highlights: Vec<(RectF, Rgba)> = Vec::with_capacity(16);
    let mut island_capsule: Option<RectF> = None;
    let mut workspace: Option<WorkspaceInk> = None;
    let mut visualizer_rect: Option<RectF> = None;
    let has_standalone_viz = modules.iter().any(|m| m == "visualizer");
    let has_standalone_kb_layout = modules.iter().any(|m| m == "keyboard_layout");

    let _brushes = BrushScope::enter(dc);
    unsafe {
        dc.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        dc.SetTransform(&Matrix3x2::translation(offset.x as f32, offset.y as f32));
        dc.Clear(Some(&D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        }));
    }

    let has_ws = modules.iter().any(|m| m == "workspaces") && monitor.is_some();
    if !has_ws {
        ws_trail.reset();
    }

    match style {
        BarStyle::Island => {
            let mut flat = [""; MAX_ZONE_MODS];
            let mut flat_len = 0usize;
            for s in modules {
                let id = s.as_str();
                if id != "spacer" && id != "active_window" && flat_len < MAX_ZONE_MODS {
                    flat[flat_len] = id;
                    flat_len += 1;
                }
            }
            let mut mods = measure_zone(&flat[..flat_len], fonts, snap, monitor, &mut workspace, style, scale, compact, float_h, has_standalone_viz, has_standalone_kb_layout, &local_time, device_name);
            let mut h_pad = dp(if compact { 9.0 } else { 12.0 });
            let mut mod_gap = dp(if compact { 6.0 } else { 9.0 });
            let mut div_gap = dp(if compact { 5.0 } else { 7.0 });
            let div_w = dp(1.0);

            // Place subtle vertical dividers between major Oyasumi groups.
            let needs_divider = |prev: &ModKind<'_>, next: &ModKind<'_>| -> bool {
                matches!(
                    (prev, next),
                    (ModKind::Workspaces, ModKind::Clock { .. } | ModKind::Weather { .. } | ModKind::Media { .. } | ModKind::Visualizer { .. })
                        | (ModKind::Clock { .. } | ModKind::Weather { .. }, ModKind::KeyboardLayout | ModKind::StatusIcons { .. } | ModKind::Media { .. } | ModKind::Visualizer { .. } | ModKind::Sysmon | ModKind::Tray { .. } | ModKind::Notifications { .. })
                        | (ModKind::Media { .. } | ModKind::Visualizer { .. } | ModKind::Sysmon | ModKind::Notifications { .. } | ModKind::Tray { .. }, ModKind::KeyboardLayout | ModKind::StatusIcons { .. })
                        | (ModKind::Media { .. } | ModKind::Visualizer { .. }, ModKind::Power)
                )
            };

            let div_count = (1..mods.len)
                .filter(|&i| needs_divider(&mods.buf[i - 1].as_ref().unwrap().kind, &mods.buf[i].as_ref().unwrap().kind))
                .count();
            let plain_gap_count = mods.len.saturating_sub(1).saturating_sub(div_count);
            let gaps_width = |mg: f32, dg: f32| plain_gap_count as f32 * mg + div_count as f32 * (dg * 2.0 + div_w);
            let natural_mods_w = mods.width(0.0);
            let natural_gaps_w = gaps_width(mod_gap, div_gap);
            let natural_content_w = natural_mods_w + natural_gaps_w;
            let cap_w = (natural_content_w + 2.0 * h_pad).clamp(float_h, (mon_w_px - 2.0 * gap_x).max(float_h));
            let cap = RectF::new(((mon_w_px - cap_w) * 0.5).max(0.0), gap_y, cap_w, float_h);

            // Staged compression: tighten gaps & padding, then shrinkable text modules, then re-scale.
            let mut avail_inner = (cap.w - 2.0 * h_pad).max(0.0);
            if natural_content_w > avail_inner {
                let (min_mod_gap, min_div_gap) = (dp(2.5), dp(2.0));
                let min_gaps_w = gaps_width(min_mod_gap, min_div_gap);
                if natural_mods_w + min_gaps_w <= avail_inner && natural_gaps_w > min_gaps_w {
                    let t = ((avail_inner - natural_mods_w - min_gaps_w) / (natural_gaps_w - min_gaps_w)).clamp(0.0, 1.0);
                    mod_gap = min_mod_gap + (mod_gap - min_mod_gap) * t;
                    div_gap = min_div_gap + (div_gap - min_div_gap) * t;
                } else {
                    mod_gap = min_mod_gap;
                    div_gap = min_div_gap;
                    let need = (natural_mods_w + min_gaps_w - avail_inner).max(0.0);
                    h_pad -= (need * 0.5).min((h_pad - dp(7.0)).max(0.0));
                    avail_inner = (cap.w - 2.0 * h_pad).max(0.0);
                    let mut excess = natural_mods_w + min_gaps_w - avail_inner;
                    if excess > 0.0 {
                        for m in mods.iter_mut() {
                            if excess <= 0.0 { break; }
                            excess -= m.shrink(excess);
                        }
                    }
                    if excess > 0.0 {
                        let gap_slack = plain_gap_count as f32 * mod_gap + div_count as f32 * div_gap * 2.0;
                        let gs = if gap_slack > 0.0 { (1.0 - (excess / gap_slack)).clamp(0.0, 1.0) } else { 0.0 };
                        mod_gap *= gs;
                        div_gap *= gs;
                    }
                }
            }

            let cur_mods_w = mods.width(0.0);
            let cur_gaps_w = gaps_width(mod_gap, div_gap);
            let cur_total_w = cur_mods_w + cur_gaps_w;
            if depth < 4 && cur_total_w > avail_inner + 0.5 && cur_total_w > 0.0 {
                let next_scale = (scale * avail_inner / cur_total_w).max(0.45);
                if next_scale < scale * 0.995 {
                    return draw_bar_horizontal_inner(dc, offset, fonts, cache, snap, device_name, mon_w_px, bar_h_px, next_scale, compact, modules, ws_trail, layers, out_hits, depth + 1);
                }
            }

            draw_glass_pill(dc, cap, float_h * 0.5, pal, surface_opacity, scale, has_layers, &mut glass_pills)?;
            island_capsule = Some(cap);

            let fixed_ws_w: f32 = mods.iter().filter(|m| matches!(m.kind, ModKind::Workspaces)).map(|m| m.width).sum();
            let scalable_mods_w = (cur_mods_w - fixed_ws_w).max(0.0);
            let width_scale = if cur_total_w > avail_inner && scalable_mods_w > 0.0 {
                ((avail_inner - cur_gaps_w - fixed_ws_w).max(0.0) / scalable_mods_w).clamp(0.45, 1.0)
            } else {
                1.0
            };
            let placed_mods_w = fixed_ws_w + scalable_mods_w * width_scale;
            let inner_l = cap.x + h_pad;
            let inner_r = (cap.right() - h_pad).max(inner_l);
            let island_clipped = placed_mods_w + cur_gaps_w > avail_inner + 0.5;
            if island_clipped {
                unsafe {
                    dc.PushAxisAlignedClip(
                        &D2D_RECT_F { left: inner_l, top: 0.0, right: inner_r, bottom: bar_h_px },
                        D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    );
                }
            }
            let mut cx = inner_l + ((avail_inner - (placed_mods_w + cur_gaps_w)) * 0.5).max(0.0);
            let div_h = dp(14.0).min(float_h - dp(12.0)).max(dp(6.0));
            let div_y = cap.y + (cap.h - div_h) * 0.5;
            let div_br = brush(dc, pal.on_surface.with_alpha(0.14))?;

            let island_res = (|| -> Result<()> {
                for i in 0..mods.len {
                    let m = mods.buf[i].as_ref().unwrap();
                    if i > 0 {
                        if needs_divider(&mods.buf[i - 1].as_ref().unwrap().kind, &m.kind) {
                            if div_gap >= dp(1.0) && cx + div_gap < inner_r {
                                fill_rr_with(dc, RectF::new(cx + div_gap, div_y, div_w, div_h), div_w * 0.5, &div_br.cast()?);
                            }
                            cx += div_gap * 2.0 + div_w;
                        } else {
                            cx += mod_gap;
                        }
                    }
                    if cx >= inner_r - 0.5 {
                        break;
                    }
                    let mw = if matches!(m.kind, ModKind::Workspaces) { m.width } else { m.width * width_scale };
                    let draw_w = mw.min((inner_r - cx).max(0.0));
                    let mod_l = cx.max(inner_l);
                    let mod_r = (cx + draw_w).min(inner_r).max(mod_l);
                    let mod_clipped = draw_w < m.width - 0.5;
                    if mod_clipped {
                        unsafe {
                            dc.PushAxisAlignedClip(
                                &D2D_RECT_F { left: mod_l, top: 0.0, right: mod_r, bottom: bar_h_px },
                                D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                            );
                        }
                    }
                    let hit_before = out_hits.len();
                    let viz_was_some = visualizer_rect.is_some();
                    let mod_res = draw_module(dc, fonts, cache, snap, monitor, &mut workspace, has_layers, m, cx, draw_w, cap.y, cap.h, bar_h_px, scale, compact, style, pill_bg, ws_trail, &mut highlights, &mut visualizer_rect, out_hits, mon_w_px);
                    if mod_clipped {
                        unsafe { dc.PopAxisAlignedClip() };
                    }
                    mod_res?;
                    clamp_hits_and_highlights_x(out_hits, &mut highlights, hit_before, mod_l, mod_r);
                    let clip_ws = matches!(m.kind, ModKind::Workspaces);
                    let clip_viz = !viz_was_some && visualizer_rect.is_some();
                    if clip_ws || clip_viz {
                        bound_compositor_overlays_x(&mut workspace, clip_ws, &mut visualizer_rect, clip_viz, mod_l, mod_r, bar_h_px);
                    }
                    cx += mw;
                }
                Ok(())
            })();
            if island_clipped {
                unsafe { dc.PopAxisAlignedClip() };
            }
            island_res?;
        }
        BarStyle::Islands | BarStyle::Notch => {
            let is_notch = matches!(style, BarStyle::Notch);
            let mut zones = measure_three_zones(
                modules, fonts, snap, monitor, &mut workspace, style, scale, compact,
                float_h, if is_notch { bar_h_px } else { float_h }, has_standalone_viz, has_standalone_kb_layout, &local_time, device_name,
            );
            let (mod_gap, z_pad, zone_gap) = (dp(if compact { 5.0 } else { 7.0 }), dp(if compact { 7.0 } else { 9.0 }), dp(8.0));
            let pads = [z_pad, if is_notch { dp(if compact { 12.0 } else { 16.0 }) } else { z_pad }, z_pad];
            let (min_x, max_r) = (gap_x, (mon_w_px - gap_x).max(gap_x));
            let avail_w = max_r - min_x;
            let span = |z: &ZoneMods<'_>, pad: f32| if z.is_empty() { 0.0 } else { z.width(mod_gap) + pad * 2.0 };
            let active_zones = zones.iter().filter(|z| !z.is_empty()).count();
            let total_w = span(&zones[0], pads[0]) + span(&zones[1], pads[1]) + span(&zones[2], pads[2]) + active_zones.saturating_sub(1) as f32 * zone_gap;
            if total_w > avail_w { let _ = shrink_active_window(&mut zones, total_w - avail_w); }
            let post_w = span(&zones[0], pads[0]) + span(&zones[1], pads[1]) + span(&zones[2], pads[2]) + active_zones.saturating_sub(1) as f32 * zone_gap;
            if depth < 4 && post_w > avail_w + 0.5 && post_w > 0.0 {
                let next_scale = (scale * avail_w / post_w).max(0.5);
                if next_scale < scale * 0.995 {
                    return draw_bar_horizontal_inner(dc, offset, fonts, cache, snap, device_name, mon_w_px, bar_h_px, next_scale, compact, modules, ws_trail, layers, out_hits, depth + 1);
                }
            }

            let (lw, cw, rw) = (span(&zones[0], pads[0]), span(&zones[1], pads[1]), span(&zones[2], pads[2]));
            let [(lx, lw_b), (cx, cw_b), (rx, rw_b)] =
                non_overlapping_zones(min_x, max_r, mon_w_px * 0.5, zone_gap, [lw, cw, rw]);
            let left_r = (!zones[0].is_empty() && lw_b > 1.0).then(|| RectF::new(lx, gap_y, lw_b, float_h));
            let right_r = (!zones[2].is_empty() && rw_b > 1.0).then(|| RectF::new(rx, gap_y, rw_b, float_h));
            let center_r = (!zones[1].is_empty() && cw_b > 1.0).then(|| {
                if is_notch {
                    let h = (bar_h_px - gap_y * 0.35).max(float_h);
                    RectF::new(cx, if matches!(pos, BarPosition::Bottom) { bar_h_px - h } else { 0.0 }, cw_b, h)
                } else {
                    RectF::new(cx, gap_y, cw_b, float_h)
                }
            });

            for (idx, rect_opt) in [left_r, center_r, right_r].into_iter().enumerate() {
                let Some(r) = rect_opt else { continue };
                if is_notch && idx == 1 {
                    let inner_rad = dp(16.0).min(r.h * 0.55).min(r.w * 0.25);
                    if !has_layers {
                        let geo = build_notch_path(dc, r, inner_rad, pos, None)?;
                        let fill = brush(dc, pal.surface.with_alpha(surface_opacity))?;
                        unsafe { dc.FillGeometry(&geo, &fill, None) };
                    }
                    let rim_geo = build_notch_path(dc, r, inner_rad, pos, Some(0.5 * scale))?;
                    let rim = brush(dc, pal.on_surface.with_alpha(0.13))?;
                    unsafe { dc.DrawGeometry(&rim_geo, &rim, scale, None) };
                    let gy = if matches!(pos, BarPosition::Bottom) { r.y } else { r.y - inner_rad };
                    glass_pills.push((RectF::new(r.x, gy, r.w, r.h + inner_rad), inner_rad));
                } else {
                    draw_glass_pill(dc, r, float_h * 0.5, pal, surface_opacity, scale, has_layers, &mut glass_pills)?;
                }
                let inner_max_r = (r.right() - pads[idx]).max(r.x + pads[idx]);
                draw_zone_mods(dc, fonts, cache, snap, monitor, &mut workspace, has_layers, &zones[idx], r.x + pads[idx], inner_max_r, mod_gap, r.y, r.h, bar_h_px, scale, compact, style, pill_bg, ws_trail, &mut highlights, &mut visualizer_rect, out_hits, mon_w_px)?;
            }
        }
        BarStyle::Pills => {
            let mut zones = measure_three_zones(modules, fonts, snap, monitor, &mut workspace, style, scale, compact, float_h, float_h, has_standalone_viz, has_standalone_kb_layout, &local_time, device_name);
            let (pill_pad, pill_gap) = (dp(if compact { 6.0 } else { 7.5 }), dp(if compact { 4.5 } else { 6.0 }));
            let (min_x, max_r) = (gap_x, (mon_w_px - gap_x).max(gap_x));
            let avail_w = max_r - min_x;
            let pills_span = |z: &ZoneMods<'_>| if z.is_empty() { 0.0 } else { z.iter().map(|m| (m.width + pill_pad * 2.0).max(float_h)).sum::<f32>() + (z.len - 1) as f32 * pill_gap };
            let active_zones = zones.iter().filter(|z| !z.is_empty()).count();
            let inter_gaps = active_zones.saturating_sub(1) as f32 * pill_gap;
            let excess = pills_span(&zones[0]) + pills_span(&zones[1]) + pills_span(&zones[2]) + inter_gaps - avail_w;
            if excess > 0.0 { let _ = shrink_active_window(&mut zones, excess); }
            let post_w = pills_span(&zones[0]) + pills_span(&zones[1]) + pills_span(&zones[2]) + inter_gaps;
            if depth < 4 && post_w > avail_w + 0.5 && post_w > 0.0 {
                let next_scale = (scale * avail_w / post_w).max(0.5);
                if next_scale < scale * 0.995 {
                    return draw_bar_horizontal_inner(dc, offset, fonts, cache, snap, device_name, mon_w_px, bar_h_px, next_scale, compact, modules, ws_trail, layers, out_hits, depth + 1);
                }
            }

            let (lw, cw, rw) = (pills_span(&zones[0]), pills_span(&zones[1]), pills_span(&zones[2]));
            let spans = non_overlapping_zones(min_x, max_r, mon_w_px * 0.5, pill_gap, [lw, cw, rw]);

            for (z, (start_x, budget)) in zones.iter().zip(spans) {
                let zone_max_r = start_x + budget;
                let mut cx = start_x;
                for m in z.iter() {
                    let pw = (m.width + pill_pad * 2.0).max(float_h).min(budget);
                    if pw <= 1.0 || cx + pw > zone_max_r + 0.5 {
                        break;
                    }
                    let pr = RectF::new(cx, gap_y, pw, float_h);
                    draw_glass_pill(dc, pr, float_h * 0.5, pal, surface_opacity, scale, has_layers, &mut glass_pills)?;
                    let inner_l = pr.x + pill_pad.min(pr.w * 0.25);
                    let inner_r = (pr.right() - pill_pad.min(pr.w * 0.25)).max(inner_l);
                    let pill_clipped = m.width > (inner_r - inner_l) + 0.5;
                    if pill_clipped {
                        unsafe {
                            dc.PushAxisAlignedClip(
                                &D2D_RECT_F { left: inner_l, top: 0.0, right: inner_r, bottom: bar_h_px },
                                D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                            );
                        }
                    }
                    let mod_x = if pill_clipped { inner_l } else { pr.x + (pr.w - m.width) * 0.5 };
                    let mod_w = m.width.min((inner_r - mod_x).max(0.0));
                    let hit_before = out_hits.len();
                    let viz_was_some = visualizer_rect.is_some();
                    let mod_res = draw_module(dc, fonts, cache, snap, monitor, &mut workspace, has_layers, m, mod_x, mod_w, pr.y, pr.h, bar_h_px, scale, compact, style, pill_bg, ws_trail, &mut highlights, &mut visualizer_rect, out_hits, mon_w_px);
                    if pill_clipped {
                        unsafe { dc.PopAxisAlignedClip() };
                    }
                    mod_res?;
                    clamp_hits_and_highlights_x(out_hits, &mut highlights, hit_before, inner_l, inner_r);
                    let clip_ws = matches!(m.kind, ModKind::Workspaces);
                    let clip_viz = !viz_was_some && visualizer_rect.is_some();
                    if clip_ws || clip_viz {
                        bound_compositor_overlays_x(&mut workspace, clip_ws, &mut visualizer_rect, clip_viz, inner_l, inner_r, bar_h_px);
                    }
                    cx += pw + pill_gap;
                }
            }
        }
        BarStyle::Floating | BarStyle::Frame | BarStyle::Edge => {
            let bar_rect = if matches!(style, BarStyle::Floating) {
                RectF::new(gap_x, gap_y, (mon_w_px - 2.0 * gap_x).max(float_h), float_h)
            } else {
                RectF::new(0.0, 0.0, mon_w_px, bar_h_px)
            };
            if matches!(style, BarStyle::Floating) {
                draw_glass_pill(dc, bar_rect, dp(14.0).min(bar_rect.h * 0.5), pal, surface_opacity, scale, has_layers, &mut glass_pills)?;
            } else {
                if !has_layers {
                    let fill = brush(dc, pal.surface.with_alpha(surface_opacity))?;
                    unsafe { dc.FillRectangle(&rect_d2d(bar_rect), &fill) };
                }
                if matches!(style, BarStyle::Edge) && !snap.config.bar.popups_connect() {
                    let line_y = if matches!(pos, BarPosition::Bottom) { 0.5 * scale } else { bar_h_px - 0.5 * scale };
                    let div = brush(dc, pal.on_surface.with_alpha(0.12))?;
                    unsafe { dc.DrawLine(Vector2::new(0.0, line_y), Vector2::new(mon_w_px, line_y), &div, scale, None) };
                }
                glass_pills.push((bar_rect, 0.0));
            }

            let mut zones = measure_three_zones(modules, fonts, snap, monitor, &mut workspace, style, scale, compact, bar_rect.h, bar_rect.h, has_standalone_viz, has_standalone_kb_layout, &local_time, device_name);
            let (h_pad, mod_gap) = (dp(if compact { 10.0 } else { 14.0 }), dp(if compact { 6.0 } else { 10.0 }));
            let (inner_l, inner_r) = (bar_rect.x + h_pad, (bar_rect.right() - h_pad).max(bar_rect.x + h_pad));
            let total_w = zones[0].width(mod_gap) + zones[1].width(mod_gap) + zones[2].width(mod_gap) + mod_gap * 2.0;
            let avail_inner = inner_r - inner_l;
            if total_w > avail_inner { let _ = shrink_active_window(&mut zones, total_w - avail_inner); }
            let post_w = zones[0].width(mod_gap) + zones[1].width(mod_gap) + zones[2].width(mod_gap) + mod_gap * 2.0;
            if depth < 4 && post_w > avail_inner + 0.5 && post_w > 0.0 {
                let next_scale = (scale * avail_inner / post_w).max(0.5);
                if next_scale < scale * 0.995 {
                    return draw_bar_horizontal_inner(dc, offset, fonts, cache, snap, device_name, mon_w_px, bar_h_px, next_scale, compact, modules, ws_trail, layers, out_hits, depth + 1);
                }
            }

            let (lw, cw, rw) = (zones[0].width(mod_gap), zones[1].width(mod_gap), zones[2].width(mod_gap));
            let spans = non_overlapping_zones(inner_l, inner_r, bar_rect.x + bar_rect.w * 0.5, mod_gap, [lw, cw, rw]);
            for (z, (sx, budget)) in zones.iter().zip(spans) {
                if !z.is_empty() && budget > 1.0 {
                    draw_zone_mods(dc, fonts, cache, snap, monitor, &mut workspace, has_layers, z, sx, sx + budget, mod_gap, bar_rect.y, bar_rect.h, bar_h_px, scale, compact, style, pill_bg, ws_trail, &mut highlights, &mut visualizer_rect, out_hits, mon_w_px)?;
                }
            }
        }
    }

    if let Some(layers) = layers {
        layers.workspace = workspace;
        layers.highlights = highlights;
        layers.island_capsule = island_capsule;
        layers.glass_pills = glass_pills;
        layers.highlights_below_bar = !matches!(style, BarStyle::Frame | BarStyle::Floating | BarStyle::Edge);
        layers.visualizer_rect = visualizer_rect;
        layers.visualizer_horizontal = true;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use caelestia_core::motionwm::{MotionWmWindow, MotionWmWorkspace};
    use windows::Win32::Graphics::Direct2D::{
        D2D1CreateFactory, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES,
        ID2D1Factory1,
    };
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppPBGRA,
        IWICImagingFactory, WICBitmapCacheOnLoad, WICBitmapEncoderNoCache,
    };
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    };

    fn sample_modules() -> Vec<String> {
        vec![
            "logo".into(),
            "workspaces".into(),
            "active_window".into(),
            "spacer".into(),
            "clock".into(),
            "weather".into(),
            "media".into(),
            "spacer".into(),
            "sysmon".into(),
            "notifications".into(),
            "tray".into(),
            "status_icons".into(),
            "power".into(),
        ]
    }

    fn make_state() -> (
        M3DarkPalette,
        ShellConfig,
        MotionWmState,
        AudioState,
        MediaState,
        NetworkState,
        BluetoothState,
        BatteryState,
        LockKeysState,
        WeatherState,
        SysGaugesState,
        Vec<NotificationItem>,
        Vec<TrayIconInfo>,
        WifiList,
    ) {
        let pal = M3DarkPalette::caelestia_default();
        let mut cfg = ShellConfig::default();
        cfg.bar.position = "top".into();
        cfg.bar.logo_style = "blackhole".into();
        cfg.bar.clock_pill = true;
        cfg.bar.show_date = true;
        cfg.bar.show_battery_pct = true;
        cfg.bar.show_signal_bars = true;
        cfg.bar.workspace_style = "apps".into();
        cfg.bar.workspace_max_icons = 2;

        let mut ws1 = MotionWmWorkspace {
            id: "1".into(),
            name: "1".into(),
            has_focus: true,
            window_count: 1,
            window_processes: vec!["chrome".into()],
            ..Default::default()
        };
        ws1.windows.push(MotionWmWindow {
            id: "w1".into(),
            handle: 1,
            title: "Caelestia Shell — Visual Studio Code".into(),
            process_name: "Code".into(),
            class_name: "Chrome_WidgetWin_1".into(),
            has_focus: true,
            is_fullscreen: false,
        });
        let ws2 = MotionWmWorkspace {
            id: "2".into(),
            name: "2".into(),
            window_count: 1,
            window_processes: vec!["WindowsTerminal".into()],
            ..Default::default()
        };
        let ws3 = MotionWmWorkspace {
            id: "3".into(),
            name: "3".into(),
            ..Default::default()
        };
        let ws4 = MotionWmWorkspace {
            id: "4".into(),
            name: "4".into(),
            ..Default::default()
        };
        let focused_window = ws1.windows.first().cloned();
        let mon = MotionWmMonitorState {
            device_name: "TEST".into(),
            has_focus: true,
            workspaces: vec![ws1, ws2, ws3, ws4],
            active_workspace_name: "1".into(),
            active_workspace_idx: 0,
            has_fullscreen: false,
        };
        let mut mwm = MotionWmState::default();
        mwm.connected = true;
        mwm.focused_window = focused_window;
        mwm.monitors.insert("TEST".into(), mon);

        let audio = AudioState {
            apps: None,
            volume: 0.65,
            muted: false,
            mic_volume: 0.8,
            mic_muted: false,
            device_name: "Speakers".into(),
            outputs: Vec::new(),
        };
        let media = MediaState {
            active: true,
            playing: true,
            title: "Midnight City".into(),
            artist: "M83".into(),
            ..Default::default()
        };
        let network = NetworkState {
            connected: true,
            is_ethernet: false,
            ssid: "Home".into(),
            signal_pct: 82,
        };
        let bt = BluetoothState {
            available: true,
            powered: true,
            connected_count: 1,
        };
        let battery = BatteryState {
            present: true,
            percent: 42,
            charging: false,
            plugged_in: false,
            mode: Some(1),
        };
        let locks = LockKeysState::default();
        let weather = WeatherState {
            loaded: true,
            temp_c: 20.0,
            wmo_code: 0,
            night: false,
            ..Default::default()
        };
        let gauges = SysGaugesState {
            cpu_pct: 36.0,
            ram_used_gb: 11.2,
            ram_total_gb: 32.0,
            ..Default::default()
        };
        let notifs = vec![NotificationItem {
            id: 1,
            app_name: "Discord".into(),
            title: "New message".into(),
            body: "Check out the new island bar!".into(),
            time_label: "now".into(),
            icon: None,
        }];
        let tray = Vec::new();
        let wifi = WifiList::default();
        (pal, cfg, mwm, audio, media, network, bt, battery, locks, weather, gauges, notifs, tray, wifi)
    }

    fn save_png(
        wic: &IWICImagingFactory,
        bitmap: &windows::Win32::Graphics::Imaging::IWICBitmap,
        path: &std::path::Path,
        w: u32,
        h: u32,
    ) -> Result<()> {
        unsafe {
            let stream = wic.CreateStream()?;
            stream.InitializeFromFilename(
                &windows::core::HSTRING::from(path.as_os_str()),
                windows::Win32::Foundation::GENERIC_WRITE.0,
            )?;
            let encoder = wic.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
            encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
            let mut frame = None;
            encoder.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
            let frame = frame.unwrap();
            frame.Initialize(None)?;
            frame.SetSize(w, h)?;
            frame.WriteSource(bitmap, std::ptr::null())?;
            frame.Commit()?;
            encoder.Commit()?;
        }
        Ok(())
    }

    #[test]
    fn renders_all_horizontal_bar_styles_and_populates_layers() -> Result<()> {
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
            let wic: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let fonts = FontEngine::new()?;
            let cache = RenderCache::default();

            let (pal, mut cfg, mwm, audio, media, network, bt, battery, locks, weather, gauges, notifs, tray, wifi) =
                make_state();
            let kb = KeyboardLayoutState::default();
            let modules = sample_modules();
            let mon_w = 1920.0_f32;
            let bar_h = 52.0_f32;
            let scale = 1.0_f32;

            let styles = ["island", "islands", "pills", "notch", "frame", "floating", "edge"];
            for style_name in styles {
                cfg.bar.style = style_name.into();
                cfg.bar.position = if style_name == "edge" { "bottom" } else { "top" }.into();

                let snap = RenderSnapshot {
                    palette: &pal,
                    wall_luminance: 0.25,
                    config: &cfg,
                    motionwm: &mwm,
                    audio: &audio,
                    media: &media,
                    network: &network,
                    bluetooth: &bt,
                    battery: &battery,
                    lock_keys: &locks,
                    keyboard_layout: &kb,
                    weather: &weather,
                    gauges: &gauges,
                    notifications: &notifs,
                    tray_icons: &tray,
                    tasks: &Default::default(), active_icon: None,
                    active_preview: None,
                    brightness_pct: 0.8,
                    wifi_radio: Some(true),
                    keep_awake: false,
                    startup_enabled: false,
                    wifi: &wifi,
                    bluetooth_devices: &[],
                    lyrics: None,
                    spectrum: &[0.3, 0.7, 0.45, 0.85],
                };

                let mut trail = WorkspaceTrailAnim::new();
                let mut hits = Vec::new();
                let mut layers = BarLayers::default();

                let bitmap = wic.CreateBitmap(
                    mon_w as u32,
                    bar_h as u32,
                    &GUID_WICPixelFormat32bppPBGRA,
                    WICBitmapCacheOnLoad,
                )?;
                let target = factory.CreateWicBitmapRenderTarget(
                    &bitmap,
                    &D2D1_RENDER_TARGET_PROPERTIES::default(),
                )?;
                let dc: ID2D1DeviceContext = target.cast()?;

                dc.BeginDraw();
                let res = draw_bar_horizontal(
                    &dc,
                    POINT { x: 0, y: 0 },
                    &fonts,
                    &cache,
                    &snap,
                    "TEST",
                    mon_w,
                    bar_h,
                    scale,
                    false,
                    &modules,
                    &mut trail,
                    Some(&mut layers),
                    &mut hits,
                );
                dc.EndDraw(None, None)?;
                res?;

                assert!(!hits.is_empty(), "{style_name}: expected non-empty hit regions");
                for h in &hits {
                    assert!(
                        h.rect.x >= 0.0
                            && h.rect.y >= 0.0
                            && h.rect.right() <= mon_w + 0.01
                            && h.rect.bottom() <= bar_h + 0.01,
                        "{style_name}: hit {:?} out of bounds ({mon_w}x{bar_h})",
                        h.rect
                    );
                }

                match style_name {
                    "island" => {
                        assert_eq!(layers.glass_pills.len(), 1, "island should emit 1 glass pill");
                        let cap = layers.island_capsule.expect("island_capsule should be Some");
                        assert!(cap.w < mon_w * 0.85, "island capsule should hug content");
                    }
                    "islands" => {
                        assert_eq!(layers.glass_pills.len(), 3, "islands should emit 3 glass pills");
                    }
                    "pills" => {
                        assert!(
                            layers.glass_pills.len() >= 3,
                            "pills should emit >= 3 glass pills, got {}",
                            layers.glass_pills.len()
                        );
                    }
                    "notch" => {
                        assert_eq!(layers.glass_pills.len(), 3, "notch should emit 3 glass pills");
                    }
                    "floating" => {
                        assert_eq!(layers.glass_pills.len(), 1, "floating should emit 1 glass pill");
                    }
                    "frame" | "edge" => {
                        assert_eq!(layers.glass_pills.len(), 1, "{style_name} should emit 1 full-bar glass pill");
                    }
                    _ => {}
                }

                // Offscreen export fallback (layers = None)
                if let Some(dir) = std::env::var_os("SHELL_RENDER_DIR") {
                    let exp_bmp = wic.CreateBitmap(
                        mon_w as u32,
                        bar_h as u32,
                        &GUID_WICPixelFormat32bppPBGRA,
                        WICBitmapCacheOnLoad,
                    )?;
                    let exp_target = factory.CreateWicBitmapRenderTarget(
                        &exp_bmp,
                        &D2D1_RENDER_TARGET_PROPERTIES::default(),
                    )?;
                    let exp_dc: ID2D1DeviceContext = exp_target.cast()?;
                    let mut exp_hits = Vec::new();
                    let mut exp_trail = WorkspaceTrailAnim::new();
                    exp_dc.BeginDraw();
                    let exp_res = draw_bar_horizontal(
                        &exp_dc,
                        POINT { x: 0, y: 0 },
                        &fonts,
                        &cache,
                        &snap,
                        "TEST",
                        mon_w,
                        bar_h,
                        scale,
                        false,
                        &modules,
                        &mut exp_trail,
                        None,
                        &mut exp_hits,
                    );
                    exp_dc.EndDraw(None, None)?;
                    exp_res?;
                    let out_dir = std::path::Path::new(&dir);
                    if style_name == "island" {
                        save_png(&wic, &exp_bmp, &out_dir.join("horiz_island.png"), mon_w as u32, bar_h as u32)?;
                    }
                    save_png(
                        &wic,
                        &exp_bmp,
                        &out_dir.join(format!("audit_horiz_{style_name}.png")),
                        mon_w as u32,
                        bar_h as u32,
                    )?;
                }
            }
        }
        Ok(())
    }

    #[test]
    fn renders_key_vertical_bar_styles_and_exports_audit_pngs() -> Result<()> {
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
            let wic: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let fonts = FontEngine::new()?;
            let cache = RenderCache::default();

            let (pal, mut cfg, mwm, audio, media, network, bt, battery, locks, weather, gauges, notifs, tray, wifi) =
                make_state();
            let kb = KeyboardLayoutState::default();
            let modules = sample_modules();
            let bar_w = 56.0_f32;
            let mon_h = 900.0_f32;
            let scale = 1.0_f32;

            let cases = [
                ("island", "left"),
                ("islands", "left"),
                ("pills", "left"),
                ("floating", "left"),
                ("edge", "left"),
                ("frame", "left"),
                ("notch", "left"),
                ("notch_right", "right"),
            ];
            for (name, pos_name) in cases {
                let style_name = name.strip_suffix("_right").unwrap_or(name);
                cfg.bar.style = style_name.into();
                cfg.bar.position = pos_name.into();

                let snap = RenderSnapshot {
                    palette: &pal,
                    wall_luminance: 0.25,
                    config: &cfg,
                    motionwm: &mwm,
                    audio: &audio,
                    media: &media,
                    network: &network,
                    bluetooth: &bt,
                    battery: &battery,
                    lock_keys: &locks,
                    keyboard_layout: &kb,
                    weather: &weather,
                    gauges: &gauges,
                    notifications: &notifs,
                    tray_icons: &tray,
                    tasks: &Default::default(), active_icon: None,
                    active_preview: None,
                    brightness_pct: 0.8,
                    wifi_radio: Some(true),
                    keep_awake: false,
                    startup_enabled: false,
                    wifi: &wifi,
                    bluetooth_devices: &[],
                    lyrics: None,
                    spectrum: &[0.3, 0.7, 0.45, 0.85],
                };

                let bitmap = wic.CreateBitmap(
                    bar_w as u32,
                    mon_h as u32,
                    &GUID_WICPixelFormat32bppPBGRA,
                    WICBitmapCacheOnLoad,
                )?;
                let target = factory.CreateWicBitmapRenderTarget(
                    &bitmap,
                    &D2D1_RENDER_TARGET_PROPERTIES::default(),
                )?;
                let dc: ID2D1DeviceContext = target.cast()?;
                let mut hits = Vec::new();
                let mut trail = WorkspaceTrailAnim::new();
                dc.BeginDraw();
                let res = draw_bar(
                    &dc,
                    POINT { x: 0, y: 0 },
                    &fonts,
                    &cache,
                    &snap,
                    "TEST",
                    bar_w,
                    mon_h,
                    scale,
                    false,
                    &modules,
                    &mut trail,
                    None,
                    &mut hits,
                );
                dc.EndDraw(None, None)?;
                res?;
                assert!(!hits.is_empty(), "vertical {name}: expected non-empty hit regions");

                if let Some(dir) = std::env::var_os("SHELL_RENDER_DIR") {
                    save_png(
                        &wic,
                        &bitmap,
                        &std::path::Path::new(&dir).join(format!("audit_vert_{name}.png")),
                        bar_w as u32,
                        mon_h as u32,
                    )?;
                }
            }

            // Extra edge-case audit: vertical Island with a single module centers inside capsule.
            cfg.bar.style = "island".into();
            cfg.bar.position = "left".into();
            let few_mods = vec!["logo".into()];
            let snap_few = RenderSnapshot {
                palette: &pal,
                wall_luminance: 0.25,
                config: &cfg,
                motionwm: &mwm,
                audio: &audio,
                media: &media,
                network: &network,
                bluetooth: &bt,
                battery: &battery,
                lock_keys: &locks,
                keyboard_layout: &kb,
                weather: &weather,
                gauges: &gauges,
                notifications: &notifs,
                tray_icons: &tray,
                tasks: &Default::default(), active_icon: None,
                active_preview: None,
                brightness_pct: 0.8,
                wifi_radio: Some(true),
                keep_awake: false,
                startup_enabled: false,
                wifi: &wifi,
                bluetooth_devices: &[],
                lyrics: None,
                spectrum: &[],
            };
            let bitmap = wic.CreateBitmap(bar_w as u32, 220, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
            let target = factory.CreateWicBitmapRenderTarget(&bitmap, &D2D1_RENDER_TARGET_PROPERTIES::default())?;
            let dc: ID2D1DeviceContext = target.cast()?;
            let mut hits = Vec::new();
            let mut trail = WorkspaceTrailAnim::new();
            let mut layers = BarLayers::default();
            dc.BeginDraw();
            let res = draw_bar(&dc, POINT { x: 0, y: 0 }, &fonts, &cache, &snap_few, "TEST", bar_w, 220.0, scale, false, &few_mods, &mut trail, Some(&mut layers), &mut hits);
            dc.EndDraw(None, None)?;
            res?;
            let cap = layers.island_capsule.expect("island capsule");
            let logo_hit = hits.first().expect("logo hit");
            let cap_cy = cap.y + cap.h * 0.5;
            assert!((logo_hit.center_y - cap_cy).abs() < 1.0, "expected logo centered in island capsule: logo={} cap_cy={}", logo_hit.center_y, cap_cy);

            if let Some(dir) = std::env::var_os("SHELL_RENDER_DIR") {
                let exp = wic.CreateBitmap(bar_w as u32, 220, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
                let exp_t = factory.CreateWicBitmapRenderTarget(&exp, &D2D1_RENDER_TARGET_PROPERTIES::default())?;
                let exp_dc: ID2D1DeviceContext = exp_t.cast()?;
                exp_dc.BeginDraw();
                let r2 = draw_bar(&exp_dc, POINT { x: 0, y: 0 }, &fonts, &cache, &snap_few, "TEST", bar_w, 220.0, scale, false, &few_mods, &mut trail, None, &mut hits);
                exp_dc.EndDraw(None, None)?;
                r2?;
                save_png(&wic, &exp, &std::path::Path::new(&dir).join("audit_vert_island_few.png"), bar_w as u32, 220)?;
            }

            // Extra edge-case audits: horizontal paused media & narrow Island compression.
            let mut paused_media = media.clone();
            paused_media.playing = false;
            let mut cfg_paused = cfg.clone();
            cfg_paused.bar.style = "floating".into();
            cfg_paused.bar.position = "top".into();
            let snap_paused = RenderSnapshot {
                config: &cfg_paused,
                media: &paused_media,
                spectrum: &[],
                ..snap_few
            };
            let exp_p = wic.CreateBitmap(1920, 52, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
            let exp_pt = factory.CreateWicBitmapRenderTarget(&exp_p, &D2D1_RENDER_TARGET_PROPERTIES::default())?;
            let exp_pdc: ID2D1DeviceContext = exp_pt.cast()?;
            exp_pdc.BeginDraw();
            let rp = draw_bar_horizontal(&exp_pdc, POINT { x: 0, y: 0 }, &fonts, &cache, &snap_paused, "TEST", 1920.0, 52.0, scale, false, &modules, &mut trail, None, &mut hits);
            exp_pdc.EndDraw(None, None)?;
            rp?;
            if let Some(dir) = std::env::var_os("SHELL_RENDER_DIR") {
                save_png(&wic, &exp_p, &std::path::Path::new(&dir).join("audit_horiz_floating_paused.png"), 1920, 52)?;
            }

            let mut cfg_narrow = cfg.clone();
            cfg_narrow.bar.style = "island".into();
            cfg_narrow.bar.position = "top".into();
            let snap_narrow = RenderSnapshot {
                config: &cfg_narrow,
                spectrum: &[0.3, 0.7, 0.45, 0.85],
                ..snap_few
            };
            let exp_n = wic.CreateBitmap(520, 52, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
            let exp_nt = factory.CreateWicBitmapRenderTarget(&exp_n, &D2D1_RENDER_TARGET_PROPERTIES::default())?;
            let exp_ndc: ID2D1DeviceContext = exp_nt.cast()?;
            exp_ndc.BeginDraw();
            let rn = draw_bar_horizontal(&exp_ndc, POINT { x: 0, y: 0 }, &fonts, &cache, &snap_narrow, "TEST", 520.0, 52.0, scale, false, &modules, &mut trail, None, &mut hits);
            exp_ndc.EndDraw(None, None)?;
            rn?;
            assert!(!hits.is_empty(), "narrow island should emit hits");
            // Ensure hit regions don't overlap when gaps compress first.
            for pair in hits.windows(2) {
                assert!(pair[1].rect.x >= pair[0].rect.right() - 1.0, "narrow island hits overlapped: {:?} vs {:?}", pair[0].rect, pair[1].rect);
            }
            if let Some(dir) = std::env::var_os("SHELL_RENDER_DIR") {
                save_png(&wic, &exp_n, &std::path::Path::new(&dir).join("audit_horiz_island_narrow.png"), 520, 52)?;
            }
        }
        Ok(())
    }

    #[test]
    fn narrow_overflow_with_wide_workspaces_prevents_hit_and_indicator_overlap() -> Result<()> {
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
            let wic: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let fonts = FontEngine::new()?;
            let cache = RenderCache::default();

            let (pal, mut cfg, mut mwm, audio, media, network, bt, battery, locks, weather, gauges, notifs, tray, wifi) =
                make_state();
            let kb = KeyboardLayoutState::default();
            // Wide 8-workspace setup that exceeds zone budgets even at the 0.5 scale floor.
            let mut wide_ws = Vec::new();
            for i in 1..=8 {
                wide_ws.push(MotionWmWorkspace {
                    id: i.to_string(),
                    name: i.to_string(),
                    display_name: i.to_string(),
                    has_focus: i == 8,
                    is_displayed: i == 8,
                    window_count: 3,
                    window_processes: vec!["code.exe".into(), "chrome.exe".into(), "pwsh.exe".into()],
                    ..Default::default()
                });
            }
            if let Some(mon) = mwm.monitors.get_mut("TEST") {
                mon.workspaces = wide_ws;
                mon.active_workspace_idx = 7;
            }

            // Place workspaces in the center zone (bounded on both left & right) AND test left zone.
            let layouts: [&[&str]; 2] = [
                &["logo", "active_window", "spacer", "workspaces", "spacer", "clock", "status_icons", "power"],
                &["logo", "workspaces", "spacer", "clock", "media", "spacer", "status_icons", "power"],
            ];
            let styles = ["islands", "notch", "floating", "edge", "pills", "island"];
            let mon_w = 340u32;
            let bar_h = 48u32;
            let bitmap = wic.CreateBitmap(mon_w, bar_h, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
            let target = factory.CreateWicBitmapRenderTarget(&bitmap, &D2D1_RENDER_TARGET_PROPERTIES::default())?;
            let dc: ID2D1DeviceContext = target.cast()?;

            for style_name in styles {
                cfg.bar.style = style_name.into();
                cfg.bar.position = "top".into();
                cfg.bar.workspace_style = "apps".into();
                let snap = RenderSnapshot {
                    palette: &pal,
                    wall_luminance: 0.25,
                    config: &cfg,
                    motionwm: &mwm,
                    audio: &audio,
                    media: &media,
                    network: &network,
                    bluetooth: &bt,
                    battery: &battery,
                    lock_keys: &locks,
                    keyboard_layout: &kb,
                    weather: &weather,
                    gauges: &gauges,
                    notifications: &notifs,
                    tray_icons: &tray,
                    tasks: &Default::default(), active_icon: None,
                    active_preview: None,
                    brightness_pct: 0.8,
                    wifi_radio: Some(true),
                    keep_awake: false,
                    startup_enabled: false,
                    wifi: &wifi,
                    bluetooth_devices: &[],
                    lyrics: None,
                    spectrum: &[0.4, 0.8, 0.5, 0.7],
                };
                for layout in layouts {
                    let mods: Vec<String> = layout.iter().map(|s| (*s).into()).collect();
                    let mut hits = Vec::new();
                    let mut trail = WorkspaceTrailAnim::new();
                    let mut layers = BarLayers::default();
                    dc.BeginDraw();
                    let res = draw_bar_horizontal(
                        &dc,
                        POINT { x: 0, y: 0 },
                        &fonts,
                        &cache,
                        &snap,
                        "TEST",
                        mon_w as f32,
                        bar_h as f32,
                        1.0,
                        false,
                        &mods,
                        &mut trail,
                        Some(&mut layers),
                        &mut hits,
                    );
                    dc.EndDraw(None, None)?;
                    res?;

                    assert_eq!(
                        layers.highlights.len(),
                        hits.len(),
                        "{style_name}: highlights/hits desync"
                    );
                    // Every pair of hits must be strictly non-overlapping (both left & right bounds).
                    for i in 0..hits.len() {
                        assert!(hits[i].rect.x >= -0.5 && hits[i].rect.right() <= mon_w as f32 + 0.5);
                        for j in (i + 1)..hits.len() {
                            let a = hits[i].rect;
                            let b = hits[j].rect;
                            let disjoint = a.right() <= b.x + 0.5 || b.right() <= a.x + 0.5;
                            assert!(
                                disjoint,
                                "{style_name}: overlapping hits {:?} ({:?}) vs {:?} ({:?})",
                                hits[i].action, a, hits[j].action, b
                            );
                        }
                    }
                    // When workspaces overflow their zone, the compositor indicator must be clipped.
                    if let Some(ink) = &layers.workspace
                        && let Some(clip) = ink.clip_bounds
                    {
                        let mut settled = trail;
                        settled.step(1.0);
                        let ind = ink.clipped_indicator_rect(&settled, true);
                        assert!(
                            ind.w <= 0.5 || (ind.x >= clip.x - 0.5 && ind.right() <= clip.right() + 0.5),
                            "{style_name}: indicator {ind:?} escaped clip {clip:?}"
                        );
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn visualizer_before_workspaces_preserves_visualizer_rect() -> Result<()> {
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
            let wic: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let fonts = FontEngine::new()?;
            let cache = RenderCache::default();

            let (pal, mut cfg, mwm, audio, media, network, bt, battery, locks, weather, gauges, notifs, tray, wifi) =
                make_state();
            let kb = KeyboardLayoutState::default();
            let bitmap = wic.CreateBitmap(1920, 52, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
            let target = factory.CreateWicBitmapRenderTarget(&bitmap, &D2D1_RENDER_TARGET_PROPERTIES::default())?;
            let dc: ID2D1DeviceContext = target.cast()?;

            let layouts: [&[&str]; 2] = [
                &["visualizer", "workspaces", "spacer", "clock", "spacer", "status_icons", "power"],
                &["media", "spacer", "workspaces", "spacer", "clock", "power"],
            ];
            for style_name in ["island", "islands", "pills", "floating", "notch", "edge"] {
                cfg.bar.style = style_name.into();
                cfg.bar.position = "top".into();
                let snap = RenderSnapshot {
                    palette: &pal,
                    wall_luminance: 0.25,
                    config: &cfg,
                    motionwm: &mwm,
                    audio: &audio,
                    media: &media,
                    network: &network,
                    bluetooth: &bt,
                    battery: &battery,
                    lock_keys: &locks,
                    keyboard_layout: &kb,
                    weather: &weather,
                    gauges: &gauges,
                    notifications: &notifs,
                    tray_icons: &tray,
                    tasks: &Default::default(), active_icon: None,
                    active_preview: None,
                    brightness_pct: 0.8,
                    wifi_radio: Some(true),
                    keep_awake: false,
                    startup_enabled: false,
                    wifi: &wifi,
                    bluetooth_devices: &[],
                    lyrics: None,
                    spectrum: &[0.4, 0.8, 0.5, 0.7],
                };
                for layout in layouts {
                    let mods: Vec<String> = layout.iter().map(|s| (*s).into()).collect();
                    let mut hits = Vec::new();
                    let mut trail = WorkspaceTrailAnim::new();
                    let mut layers = BarLayers::default();
                    dc.BeginDraw();
                    let res = draw_bar_horizontal(
                        &dc,
                        POINT { x: 0, y: 0 },
                        &fonts,
                        &cache,
                        &snap,
                        "TEST",
                        1920.0,
                        52.0,
                        1.0,
                        false,
                        &mods,
                        &mut trail,
                        Some(&mut layers),
                        &mut hits,
                    );
                    dc.EndDraw(None, None)?;
                    res?;
                    let vr = layers.visualizer_rect.unwrap_or_else(|| {
                        panic!("{style_name} ({layout:?}): expected visualizer_rect to survive workspaces")
                    });
                    assert!(vr.w >= 24.0 && vr.h >= 12.0, "{style_name}: shrunken visualizer_rect {vr:?}");
                }
            }
        }
        Ok(())
    }

    #[test]
    fn keyboard_layout_status_and_standalone_dedupes_hits() -> Result<()> {
        use caelestia_core::state::KeyboardLayoutEntry;

        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
            let wic: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let fonts = FontEngine::new()?;
            let cache = RenderCache::default();

            let (pal, mut cfg, mwm, audio, media, network, bt, battery, locks, weather, gauges, notifs, tray, wifi) =
                make_state();
            cfg.bar.show_keyboard_layout = true;
            let kb = KeyboardLayoutState {
                active_hkl: 0x0409_0409,
                short_label: "EN".into(),
                language_name: "English (United States)".into(),
                layout_name: "US".into(),
                layouts: vec![
                    KeyboardLayoutEntry {
                        hkl: 0x0409_0409,
                        short_label: "EN".into(),
                        language_name: "English (United States)".into(),
                        layout_name: "US".into(),
                        locale_tag: "en-US".into(),
                    },
                    KeyboardLayoutEntry {
                        hkl: 0x042A_042A,
                        short_label: "VI".into(),
                        language_name: "Vietnamese".into(),
                        layout_name: "Vietnamese".into(),
                        locale_tag: "vi-VN".into(),
                    },
                ],
            };

            let mon_w = 1920.0_f32;
            let bar_h = 52.0_f32;
            let bitmap = wic.CreateBitmap(mon_w as u32, bar_h as u32, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
            let target = factory.CreateWicBitmapRenderTarget(&bitmap, &D2D1_RENDER_TARGET_PROPERTIES::default())?;
            let dc: ID2D1DeviceContext = target.cast()?;

            let status_only: Vec<String> = ["logo", "spacer", "clock", "spacer", "status_icons", "power"]
                .iter()
                .map(|s| (*s).into())
                .collect();
            let with_standalone: Vec<String> = ["logo", "spacer", "clock", "spacer", "keyboard_layout", "status_icons", "power"]
                .iter()
                .map(|s| (*s).into())
                .collect();

            for style_name in ["island", "islands", "pills", "notch", "frame", "floating", "edge"] {
                cfg.bar.style = style_name.into();
                cfg.bar.position = "top".into();
                let snap = RenderSnapshot {
                    palette: &pal,
                    wall_luminance: 0.25,
                    config: &cfg,
                    motionwm: &mwm,
                    audio: &audio,
                    media: &media,
                    network: &network,
                    bluetooth: &bt,
                    battery: &battery,
                    lock_keys: &locks,
                    keyboard_layout: &kb,
                    weather: &weather,
                    gauges: &gauges,
                    notifications: &notifs,
                    tray_icons: &tray,
                    tasks: &Default::default(), active_icon: None,
                    active_preview: None,
                    brightness_pct: 0.8,
                    wifi_radio: Some(true),
                    keep_awake: false,
                    startup_enabled: false,
                    wifi: &wifi,
                    bluetooth_devices: &[],
                    lyrics: None,
                    spectrum: &[],
                };

                for (label, mods) in [("status_only", &status_only), ("with_standalone", &with_standalone)] {
                    let mut hits = Vec::new();
                    let mut trail = WorkspaceTrailAnim::new();
                    let mut layers = BarLayers::default();
                    dc.BeginDraw();
                    let res = draw_bar_horizontal(
                        &dc,
                        POINT { x: 0, y: 0 },
                        &fonts,
                        &cache,
                        &snap,
                        "TEST",
                        mon_w,
                        bar_h,
                        1.0,
                        false,
                        mods,
                        &mut trail,
                        Some(&mut layers),
                        &mut hits,
                    );
                    dc.EndDraw(None, None)?;
                    res?;

                    let kb_hits: Vec<_> = hits
                        .iter()
                        .filter(|h| matches!(h.action, BarHitAction::Status(PopoutKind::KeyboardLayout)))
                        .collect();
                    assert_eq!(
                        kb_hits.len(),
                        1,
                        "{style_name} ({label}): expected exactly 1 KeyboardLayout hit, got {}",
                        kb_hits.len()
                    );
                    let hr = kb_hits[0].rect;
                    assert!(
                        hr.x >= 0.0 && hr.y >= 0.0 && hr.w > 18.0 && hr.h > 0.0 && hr.right() <= mon_w + 0.01 && hr.bottom() <= bar_h + 0.01,
                        "{style_name} ({label}): KeyboardLayout hit out of bounds: {hr:?}"
                    );
                }
            }
        }
        Ok(())
    }
}
