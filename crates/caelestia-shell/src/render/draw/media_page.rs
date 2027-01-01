//! The Media page: the visualizer scene beside the track, controls, and lyrics.
use super::*;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_PARAGRAPH_ALIGNMENT_FAR, DWRITE_TEXT_ALIGNMENT_TRAILING, IDWriteTextFormat,
    IDWriteTextLayout,
};

const INSTRUMENTAL_MARK: &str = "♪  •  •  •";

#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    dc: &ID2D1DeviceContext,
    fonts: &FontEngine,
    snap: &RenderSnapshot<'_>,
    card_r: RectF,
    card_bg: Rgba,
    card_rim: Rgba,
    scale: f32,
    cache: &RenderCache,
    playback: &PlaybackMotion,
    dashboard: &Dashboard,
    viz_phase: f32,
    audio_peak: f32,
    hovered_panel_idx: Option<usize>,
    out_hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    let dp = |v: f32| v * scale;
    fill_m3_card(dc, card_r, dp(26.0), card_bg, card_rim, scale)?;
    let scene = RectF::new(
        card_r.x + dp(8.0),
        card_r.y + dp(8.0),
        card_r.w * 0.43,
        card_r.h - dp(16.0),
    );
    media_scene::draw(dc, snap, scene, scale, cache, viz_phase, audio_peak)?;

    let lyrics = snap.lyrics.filter(|l| {
        snap.config.media.lyrics
            && snap.media.active
            && l.lines.iter().any(|line| !line.text.is_empty())
    });

    if let Some(lyrics) = lyrics
        && dashboard.lyrics_open
    {
        return draw_full_lyrics(
            dc,
            fonts,
            snap,
            card_r,
            scene,
            scale,
            lyrics,
            dashboard.lyrics_scroll,
            hovered_panel_idx,
            out_hits,
        );
    }

    draw_controls(
        dc,
        fonts,
        snap,
        card_r,
        scene,
        scale,
        cache,
        playback,
        lyrics,
        hovered_panel_idx,
        out_hits,
    )
}

#[allow(clippy::too_many_arguments)]
fn draw_controls(
    dc: &ID2D1DeviceContext,
    fonts: &FontEngine,
    snap: &RenderSnapshot<'_>,
    card_r: RectF,
    scene: RectF,
    scale: f32,
    cache: &RenderCache,
    playback: &PlaybackMotion,
    lyrics: Option<&Lyrics>,
    hovered_panel_idx: Option<usize>,
    out_hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    let pal = snap.palette;
    let dp = |v: f32| v * scale;
    let inner_h = card_r.h;
    let rx = scene.right() + dp(16.0);
    let rw = card_r.right() - rx - dp(24.0);
    let m_title = if snap.media.active { &snap.media.title } else { "Nothing playing" };
    let m_artist = if snap.media.active { &snap.media.artist } else { "Start playback in a media app" };
    let elapsed = snap.media.timeline.as_ref().map_or(0.0, media_timeline_elapsed);
    let has_switcher = snap.media.sessions.len() > 1;

    let (title_y, title_h, title_sz, artist_y, artist_h, artist_sz, prog_y, trans_y, vol_y) = match (lyrics, has_switcher) {
        (Some(l), true) if l.synced => {
            let (mid_top, vol_y) = (card_r.y + dp(108.0), card_r.bottom() - dp(74.0));
            let mid_h = (vol_y - mid_top - dp(4.0)).max(dp(180.0));
            draw_player_switcher(dc, fonts, pal, RectF::new(rx, card_r.y + dp(10.0), rw, dp(24.0)), scale, &snap.media.sessions, hovered_panel_idx, out_hits)?;
            (card_r.y + dp(38.0), dp(44.0), dp(20.0), card_r.y + dp(85.0), dp(20.0), dp(14.0), mid_top + mid_h * 0.38, mid_top + mid_h * 0.77, vol_y)
        }
        (Some(l), false) if l.synced => {
            let (mid_top, vol_y) = (card_r.y + dp(96.0), card_r.bottom() - dp(74.0));
            let mid_h = (vol_y - mid_top - dp(4.0)).max(dp(180.0));
            (card_r.y + dp(12.0), dp(56.0), dp(22.0), card_r.y + dp(72.0), dp(21.0), dp(14.5), mid_top + mid_h * 0.38, mid_top + mid_h * 0.77, vol_y)
        }
        (Some(_), true) => {
            draw_player_switcher(dc, fonts, pal, RectF::new(rx, card_r.y + dp(12.0), rw, dp(26.0)), scale, &snap.media.sessions, hovered_panel_idx, out_hits)?;
            (card_r.y + dp(44.0), dp(52.0), dp(22.0), card_r.y + dp(100.0), dp(21.0), dp(14.5), card_r.y + inner_h * 0.44, card_r.y + inner_h * 0.665, card_r.bottom() - dp(76.0))
        }
        (Some(_), false) => {
            let a = card_r.y + inner_h * 0.20;
            (a - dp(58.0), dp(58.0), dp(23.0), a + dp(5.0), dp(22.0), dp(14.5), card_r.y + inner_h * 0.435, card_r.y + inner_h * 0.66, card_r.bottom() - dp(76.0))
        }
        (None, true) => {
            draw_player_switcher(dc, fonts, pal, RectF::new(rx, card_r.y + dp(14.0), rw, dp(26.0)), scale, &snap.media.sessions, hovered_panel_idx, out_hits)?;
            let a = card_r.y + inner_h * 0.255;
            (a - dp(58.0), dp(58.0), dp(23.0), a + dp(5.0), dp(22.0), dp(15.0), card_r.y + inner_h * 0.43, card_r.y + inner_h * 0.65, card_r.bottom() - dp(78.0))
        }
        (None, false) => {
            let a = card_r.y + inner_h * 0.23;
            (a - dp(62.0), dp(62.0), dp(24.0), a + dp(6.0), dp(24.0), dp(15.0), card_r.y + inner_h * 0.415, card_r.y + inner_h * 0.645, card_r.bottom() - dp(78.0))
        }
    };
    for (txt, sz, weight, v_align, rect, col, wrap) in [
        (m_title, title_sz, FontEngine::weight_semibold(), DWRITE_PARAGRAPH_ALIGNMENT_FAR, RectF::new(rx, title_y, rw, title_h), pal.on_surface, true),
        (m_artist, artist_sz, FontEngine::weight_normal(), DWRITE_PARAGRAPH_ALIGNMENT_NEAR, RectF::new(rx, artist_y, rw, artist_h), pal.primary, false),
    ] {
        draw_text(dc, fonts, txt, FAMILY_SANS, sz, weight, DWRITE_TEXT_ALIGNMENT_CENTER, v_align, rect, col, wrap)?;
    }
    if let Some(l) = lyrics {
        if l.synced {
            let mid_top = card_r.y + dp(if has_switcher { 108.0 } else { 96.0 });
            let mid_h = (vol_y - mid_top - dp(4.0)).max(dp(180.0));
            let pill_r = RectF::new(rx + dp(8.0), mid_top + mid_h * if has_switcher { 0.02 } else { 0.03 }, rw - dp(16.0), dp(if has_switcher { 58.0 } else { 60.0 }));
            draw_synced_preview(dc, fonts, pal, pill_r, scale, l, elapsed, hovered_panel_idx, out_hits)?;
        } else {
            let chip_w = dp(86.0);
            let chip_y = if has_switcher { card_r.y + dp(126.0) } else { card_r.y + inner_h * 0.20 + dp(33.0) };
            draw_lyrics_chip(dc, fonts, pal, RectF::new(rx + (rw - chip_w) * 0.5, chip_y, chip_w, dp(28.0)), scale, hovered_panel_idx, out_hits)?;
        }
    }

    playback::transport(dc, cache, pal, playback, Vector2::new(rx + rw * 0.5, trans_y), scale, false, hovered_panel_idx, out_hits)?;

    if let Some(timeline) = &snap.media.timeline {
        let ratio = media_progress_frac(elapsed, timeline.duration);
        let track = RectF::new(rx + dp(24.0), prog_y, rw - dp(48.0), dp(6.0));
        let (rail, ink) = (brush(dc, pal.surface_container_highest)?, brush(dc, pal.primary)?);
        let fill = RectF::new(track.x, prog_y, track.w * ratio, track.h);
        let seekable = snap.media.can_seek && timeline.duration > 0.0;
        let thumb = if seekable && hovered_panel_idx == Some(out_hits.len()) { dp(8.5) } else { dp(6.0) };
        unsafe {
            dc.FillRoundedRectangle(&rrect(track, dp(3.0)), &rail);
            dc.FillRoundedRectangle(&rrect(fill, dp(3.0)), &ink);
            dc.FillEllipse(&D2D1_ELLIPSE { point: Vector2::new(fill.right(), prog_y + dp(3.0)), radiusX: thumb, radiusY: thumb }, &ink);
        }
        if seekable {
            out_hits.push(PanelHitRegion { rect: RectF::new(track.x, prog_y - dp(12.0), track.w, dp(30.0)), action: PanelClickAction::MediaSeek });
        }
        for (x, secs, align) in [(track.x, elapsed, DWRITE_TEXT_ALIGNMENT_LEADING), (track.right() - dp(64.0), timeline.duration, DWRITE_TEXT_ALIGNMENT_TRAILING)] {
            let t = secs as u64;
            let label = stack_fmt!(8, "{}:{:02}", t / 60, t % 60);
            draw_text(dc, fonts, label.as_str(), FAMILY_RUBIK, dp(13.0), FontEngine::weight_medium(), align, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, RectF::new(x, prog_y + dp(14.0), dp(64.0), dp(20.0)), pal.secondary, false)?;
        }
    } else if snap.media.active && !snap.media.album.is_empty() && lyrics.is_none() {
        draw_text(dc, fonts, &snap.media.album, FAMILY_SANS, dp(14.0), FontEngine::weight_medium(), DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, RectF::new(rx, card_r.y + inner_h * 0.39, rw, dp(28.0)), pal.secondary, false)?;
    }

    panels::media_slider(dc, fonts, snap, RectF::new(rx, vol_y, rw, dp(60.0)), scale, Hover { index: hovered_panel_idx, strength: 1.0 }, out_hits)
}

#[allow(clippy::too_many_arguments)]
fn draw_player_switcher(
    dc: &ID2D1DeviceContext,
    fonts: &FontEngine,
    pal: &M3DarkPalette,
    row_r: RectF,
    scale: f32,
    sessions: &[caelestia_core::state::MediaSessionInfo],
    hovered_panel_idx: Option<usize>,
    out_hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    let dp = |v: f32| v * scale;
    let rad = row_r.h * 0.5;
    if sessions.len() <= 3 {
        let gap = dp(6.0);
        let usable = (row_r.w - dp(12.0)).max(dp(120.0));
        let max_chip_w = ((usable - gap * (sessions.len() - 1) as f32) / sessions.len() as f32).max(dp(56.0));
        let fmt = fonts.create_format(FAMILY_SANS, dp(12.0), FontEngine::weight_semibold(), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, false)?;
        let mut widths = [0.0f32; 3];
        for (i, s) in sessions.iter().enumerate() {
            let layout = fonts.layout(&fmt, &s.name, max_chip_w, row_r.h)?;
            let mut m = Default::default();
            unsafe { layout.GetMetrics(&mut m)? };
            widths[i] = (m.width + dp(24.0) + if s.playing { dp(11.0) } else { 0.0 }).clamp(dp(64.0).min(max_chip_w), max_chip_w);
        }
        let total_w = widths[..sessions.len()].iter().sum::<f32>() + gap * (sessions.len() - 1) as f32;
        let mut x = row_r.x + (row_r.w - total_w) * 0.5;
        for (s, &cw) in sessions.iter().zip(&widths[..sessions.len()]) {
            let chip_r = RectF::new(x, row_r.y, cw, row_r.h);
            let hovered = hovered_panel_idx == Some(out_hits.len());
            let fill = if s.selected { pal.primary_container } else { pal.surface_container_high.with_alpha(0.82) };
            let rim = if s.selected { pal.primary.with_alpha(0.55) } else { pal.outline_variant.with_alpha(if hovered { 0.55 } else { 0.30 }) };
            panels::fill_and_stroke_rounded(dc, chip_r, rad, fill, Some(rim), dp(1.0).max(1.0))?;
            if hovered {
                unsafe { dc.FillRoundedRectangle(&rrect(chip_r, rad), &brush(dc, pal.primary.with_alpha(if s.selected { 0.08 } else { 0.14 }))?) };
            }
            let text_col = if s.selected { pal.on_primary_container } else if hovered { pal.primary } else { pal.on_surface_variant };
            let weight = if s.selected { FontEngine::weight_semibold() } else { FontEngine::weight_medium() };
            let (tx, tw) = if s.playing {
                let dot = brush(dc, if s.selected { pal.on_primary_container } else { pal.primary })?;
                unsafe { dc.FillEllipse(&D2D1_ELLIPSE { point: Vector2::new(chip_r.x + dp(11.5), chip_r.y + chip_r.h * 0.5), radiusX: dp(2.75), radiusY: dp(2.75) }, &dot) };
                (chip_r.x + dp(18.0), (chip_r.w - dp(25.0)).max(dp(16.0)))
            } else {
                (chip_r.x + dp(8.0), (chip_r.w - dp(16.0)).max(dp(16.0)))
            };
            draw_text(dc, fonts, &s.name, FAMILY_SANS, dp(12.0), weight, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, RectF::new(tx, chip_r.y, tw, chip_r.h), text_col, false)?;
            out_hits.push(PanelHitRegion {
                rect: chip_r,
                action: PanelClickAction::MediaSelectSession {
                    app_id: s.app_id.clone(),
                    occurrence: s.occurrence,
                },
            });
            x += cw + gap;
        }
        return Ok(());
    }

    // 4+ sessions: compact pill with previous / next cycle arrows.
    let pill_w = dp(224.0).min((row_r.w - dp(12.0)).max(dp(140.0)));
    let pill_r = RectF::new(row_r.x + (row_r.w - pill_w) * 0.5, row_r.y, pill_w, row_r.h);
    panels::fill_and_stroke_rounded(
        dc,
        pill_r,
        rad,
        pal.surface_container_high.with_alpha(0.84),
        Some(pal.outline_variant.with_alpha(0.32)),
        dp(1.0).max(1.0),
    )?;

    let arrow_w = dp(28.0);
    let prev_r = RectF::new(pill_r.x, pill_r.y, arrow_w, pill_r.h);
    let next_r = RectF::new(pill_r.right() - arrow_w, pill_r.y, arrow_w, pill_r.h);
    for (btn_r, glyph, delta) in [(prev_r, "chevron_left", -1i8), (next_r, "chevron_right", 1i8)] {
        let hovered = hovered_panel_idx == Some(out_hits.len());
        if hovered {
            let wash = brush(dc, pal.primary.with_alpha(0.16))?;
            unsafe { dc.FillRoundedRectangle(&rrect(btn_r, rad), &wash) };
        }
        draw_text(
            dc,
            fonts,
            glyph,
            FAMILY_ICONS,
            dp(16.0),
            FontEngine::weight_normal(),
            DWRITE_TEXT_ALIGNMENT_CENTER,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            btn_r,
            if hovered { pal.primary } else { pal.on_surface_variant },
            false,
        )?;
        out_hits.push(PanelHitRegion {
            rect: btn_r,
            action: PanelClickAction::MediaCycleSession(delta),
        });
    }

    let (sel_idx, sel) = sessions
        .iter()
        .enumerate()
        .find(|(_, s)| s.selected)
        .unwrap_or((0, &sessions[0]));
    let label = format!("{} · {}/{}", sel.name, sel_idx + 1, sessions.len());
    draw_text(
        dc,
        fonts,
        &label,
        FAMILY_SANS,
        dp(12.0),
        FontEngine::weight_semibold(),
        DWRITE_TEXT_ALIGNMENT_CENTER,
        DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        RectF::new(prev_r.right(), pill_r.y, (next_r.x - prev_r.right()).max(dp(20.0)), pill_r.h),
        pal.on_surface,
        false,
    )?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn draw_synced_preview(
    dc: &ID2D1DeviceContext,
    fonts: &FontEngine,
    pal: &M3DarkPalette,
    pill_r: RectF,
    scale: f32,
    lyrics: &Lyrics,
    elapsed: f64,
    hovered_panel_idx: Option<usize>,
    out_hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    let dp = |v: f32| v * scale;
    let hovered = hovered_panel_idx == Some(out_hits.len());
    panels::fill_and_stroke_rounded(
        dc,
        pill_r,
        dp(16.0),
        pal.surface_container_high.with_alpha(0.62),
        Some(pal.outline_variant.with_alpha(if hovered { 0.45 } else { 0.24 })),
        dp(1.0).max(1.0),
    )?;
    let accent = brush(dc, pal.primary)?;
    unsafe {
        if hovered {
            let wash = brush(dc, pal.primary.with_alpha(0.11))?;
            dc.FillRoundedRectangle(&rrect(pill_r, dp(16.0)), &wash);
        }
        let bar = RectF::new(pill_r.x + dp(10.0), pill_r.y + dp(12.0), dp(3.0), pill_r.h - dp(24.0));
        dc.FillRoundedRectangle(&rrect(bar, dp(1.5)), &accent);
    }

    let icon_r = RectF::new(pill_r.right() - dp(30.0), pill_r.y, dp(22.0), pill_r.h);
    draw_text(
        dc, fonts, "open_in_full", FAMILY_ICONS, dp(14.5),
        FontEngine::weight_normal(), DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        icon_r,
        if hovered { pal.primary } else { pal.on_surface_variant.with_alpha(0.50) },
        false,
    )?;

    let cur_idx = lyrics.line_at(elapsed);
    let cur_raw = cur_idx
        .and_then(|i| lyrics.lines.get(i))
        .map(|l| l.text.as_str())
        .unwrap_or("");
    let search_from = cur_idx.map_or(0, |i| i + 1);
    let next_text = lyrics.lines[search_from..]
        .iter()
        .find(|l| !l.text.is_empty())
        .map(|l| l.text.as_str());

    let (cur_text, cur_col) = if cur_raw.is_empty() {
        (INSTRUMENTAL_MARK, pal.primary.with_alpha(0.88))
    } else {
        (cur_raw, pal.on_surface)
    };

    let tx = pill_r.x + dp(21.0);
    let tw = (pill_r.w - dp(54.0)).max(dp(40.0));
    if let Some(next) = next_text {
        draw_text(
            dc, fonts, cur_text, FAMILY_SANS, dp(13.5),
            FontEngine::weight_semibold(), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            RectF::new(tx, pill_r.y + dp(9.0), tw, dp(21.0)), cur_col, false,
        )?;
        draw_text(
            dc, fonts, next, FAMILY_SANS, dp(12.0),
            FontEngine::weight_normal(), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            RectF::new(tx, pill_r.y + dp(32.0), tw, dp(19.0)),
            pal.on_surface_variant.with_alpha(0.65),
            false,
        )?;
    } else {
        draw_text(
            dc, fonts, cur_text, FAMILY_SANS, dp(14.0),
            FontEngine::weight_semibold(), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            RectF::new(tx, pill_r.y + dp(10.0), tw, pill_r.h - dp(20.0)), cur_col, false,
        )?;
    }

    out_hits.push(PanelHitRegion { rect: pill_r, action: PanelClickAction::LyricsToggle });
    Ok(())
}

fn draw_lyrics_chip(
    dc: &ID2D1DeviceContext,
    fonts: &FontEngine,
    pal: &M3DarkPalette,
    chip_r: RectF,
    scale: f32,
    hovered_panel_idx: Option<usize>,
    out_hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    let dp = |v: f32| v * scale;
    let hovered = hovered_panel_idx == Some(out_hits.len());
    panels::fill_and_stroke_rounded(
        dc,
        chip_r,
        chip_r.h * 0.5,
        pal.surface_container_high.with_alpha(0.82),
        Some(pal.outline_variant.with_alpha(if hovered { 0.55 } else { 0.30 })),
        dp(1.0).max(1.0),
    )?;
    if hovered {
        let wash = brush(dc, pal.primary.with_alpha(0.14))?;
        unsafe { dc.FillRoundedRectangle(&rrect(chip_r, chip_r.h * 0.5), &wash) };
    }
    draw_text(
        dc, fonts, "lyrics", FAMILY_ICONS, dp(14.5),
        FontEngine::weight_normal(), DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        RectF::new(chip_r.x + dp(13.0), chip_r.y, dp(18.0), chip_r.h), pal.primary, false,
    )?;
    draw_text(
        dc, fonts, "Lyrics", FAMILY_SANS, dp(12.5),
        FontEngine::weight_medium(), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        RectF::new(chip_r.x + dp(35.0), chip_r.y, chip_r.w - dp(44.0), chip_r.h),
        if hovered { pal.primary } else { pal.on_surface },
        false,
    )?;
    out_hits.push(PanelHitRegion { rect: chip_r, action: PanelClickAction::LyricsToggle });
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn draw_full_lyrics(
    dc: &ID2D1DeviceContext,
    fonts: &FontEngine,
    snap: &RenderSnapshot<'_>,
    card_r: RectF,
    scene: RectF,
    scale: f32,
    lyrics: &Lyrics,
    lyrics_scroll: usize,
    hovered_panel_idx: Option<usize>,
    out_hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    let pal = snap.palette;
    let dp = |v: f32| v * scale;
    let rx = scene.right() + dp(14.0);
    let rw = card_r.right() - rx - dp(16.0);
    let top = card_r.y + dp(14.0);
    let bottom = card_r.bottom() - dp(14.0);

    // Compact header with track identity, reachable play/pause, and close.
    let btn_sz = dp(34.0);
    let btn_gap = dp(8.0);
    let close_r = RectF::new(rx + rw - btn_sz, top + dp(4.0), btn_sz, btn_sz);
    let play_r = RectF::new(close_r.x - btn_gap - btn_sz, top + dp(4.0), btn_sz, btn_sz);
    let title_w = (play_r.x - rx - dp(12.0)).max(dp(40.0));

    draw_text(
        dc, fonts, &snap.media.title, FAMILY_SANS, dp(15.5),
        FontEngine::weight_semibold(), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        RectF::new(rx + dp(4.0), top, title_w, dp(22.0)), pal.on_surface, false,
    )?;
    draw_text(
        dc, fonts, &snap.media.artist, FAMILY_SANS, dp(12.5),
        FontEngine::weight_normal(), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        RectF::new(rx + dp(4.0), top + dp(22.0), title_w, dp(18.0)), pal.primary, false,
    )?;

    // Play/pause button
    let play_hovered = hovered_panel_idx == Some(out_hits.len());
    let primary_br = brush(dc, pal.primary)?;
    let play_center = Vector2::new(play_r.x + btn_sz * 0.5, play_r.y + btn_sz * 0.5);
    let play_rad = btn_sz * 0.5;
    unsafe {
        if play_hovered {
            let halo = brush(dc, pal.primary.with_alpha(0.22))?;
            dc.FillEllipse(
                &D2D1_ELLIPSE { point: play_center, radiusX: play_rad + dp(3.0), radiusY: play_rad + dp(3.0) },
                &halo,
            );
        }
        dc.FillEllipse(
            &D2D1_ELLIPSE { point: play_center, radiusX: play_rad, radiusY: play_rad },
            &primary_br,
        );
    }
    draw_text(
        dc, fonts, if snap.media.playing { "pause" } else { "play_arrow" }, FAMILY_ICONS, dp(19.0),
        FontEngine::weight_normal(), DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        play_r, pal.on_primary, false,
    )?;
    out_hits.push(PanelHitRegion { rect: play_r, action: PanelClickAction::MediaPlayPause });

    // Close button -> LyricsToggle
    let close_hovered = hovered_panel_idx == Some(out_hits.len());
    let close_bg = brush(dc, pal.surface_container_high)?;
    let close_center = Vector2::new(close_r.x + btn_sz * 0.5, close_r.y + btn_sz * 0.5);
    unsafe {
        dc.FillEllipse(
            &D2D1_ELLIPSE { point: close_center, radiusX: play_rad, radiusY: play_rad },
            &close_bg,
        );
        if close_hovered {
            let wash = brush(dc, pal.primary.with_alpha(0.16))?;
            dc.FillEllipse(
                &D2D1_ELLIPSE { point: close_center, radiusX: play_rad, radiusY: play_rad },
                &wash,
            );
        }
    }
    draw_text(
        dc, fonts, "close", FAMILY_ICONS, dp(17.0),
        FontEngine::weight_normal(), DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        close_r, if close_hovered { pal.primary } else { pal.on_surface_variant }, false,
    )?;
    out_hits.push(PanelHitRegion { rect: close_r, action: PanelClickAction::LyricsToggle });

    // Slim live progress hairline (or subtle divider when no timeline)
    let div_y = top + dp(47.0);
    let elapsed = snap.media.timeline.as_ref().map_or(0.0, media_timeline_elapsed);
    if let Some(timeline) = &snap.media.timeline {
        let ratio = media_progress_frac(elapsed, timeline.duration);
        let track = RectF::new(rx + dp(4.0), div_y, rw - dp(8.0), dp(3.0));
        let rail = brush(dc, pal.surface_container_highest)?;
        let fill = RectF::new(track.x, track.y, track.w * ratio, track.h);
        unsafe {
            dc.FillRoundedRectangle(&rrect(track, dp(1.5)), &rail);
            if fill.w > 0.5 {
                dc.FillRoundedRectangle(&rrect(fill, dp(1.5)), &primary_br);
            }
        }
    } else {
        let line_br = brush(dc, pal.outline_variant.with_alpha(0.28))?;
        let line_r = RectF::new(rx + dp(4.0), div_y + dp(1.0), rw - dp(8.0), (1.0 * scale).max(1.0));
        unsafe { dc.FillRectangle(&rect_d2d(line_r), &line_br) };
    }

    let viewport = RectF::new(rx, div_y + dp(10.0), rw, (bottom - (div_y + dp(10.0))).max(dp(80.0)));
    unsafe {
        dc.PushAxisAlignedClip(&rect_d2d(viewport), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
    }
    let result = if lyrics.synced {
        draw_synced_viewport(
            dc, fonts, pal, &primary_br, viewport, scale, lyrics, elapsed,
            snap.media.can_seek, hovered_panel_idx, out_hits,
        )
    } else {
        draw_unsynced_viewport(dc, fonts, pal, viewport, scale, lyrics, lyrics_scroll)
    };
    unsafe {
        dc.PopAxisAlignedClip();
    }
    result
}

fn measure_line(
    fonts: &FontEngine,
    fmt: &IDWriteTextFormat,
    text: &str,
    max_w: f32,
    max_h: f32,
    min_h: f32,
) -> Result<(IDWriteTextLayout, f32)> {
    let layout = fonts.layout(fmt, text, max_w, max_h)?;
    let mut metrics = Default::default();
    unsafe { layout.GetMetrics(&mut metrics)? };
    Ok((layout, metrics.height.clamp(min_h, max_h)))
}

fn clamp_to_viewport(r: RectF, vp: RectF) -> Option<RectF> {
    let x0 = r.x.max(vp.x);
    let y0 = r.y.max(vp.y);
    let x1 = r.right().min(vp.right());
    let y1 = r.bottom().min(vp.bottom());
    if x1 > x0 && y1 > y0 {
        Some(RectF::new(x0, y0, x1 - x0, y1 - y0))
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_lyric_row(
    dc: &ID2D1DeviceContext,
    pal: &M3DarkPalette,
    vp: RectF,
    scale: f32,
    text_x: f32,
    row_top: f32,
    row_h: f32,
    row_pad_v: f32,
    alpha: f32,
    layout: &IDWriteTextLayout,
    line_time: f64,
    can_seek: bool,
    hover_bg: &ID2D1SolidColorBrush,
    hover_ink: &ID2D1SolidColorBrush,
    hovered_panel_idx: Option<usize>,
    out_hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    let dp = |v: f32| v * scale;
    let row = RectF::new(vp.x + dp(2.0), row_top, vp.w - dp(4.0), row_h);
    let hit = can_seek.then(|| clamp_to_viewport(row, vp)).flatten().filter(|h| h.h >= dp(12.0));
    let hovered = hit.is_some() && hovered_panel_idx == Some(out_hits.len());
    if hovered {
        unsafe {
            dc.FillRoundedRectangle(&rrect(row, dp(10.0)), hover_bg);
            dc.DrawTextLayout(Vector2::new(text_x, row_top + row_pad_v), layout, hover_ink, D2D1_DRAW_TEXT_OPTIONS_CLIP);
        }
    } else {
        let dim = brush(dc, pal.on_surface_variant.with_alpha(alpha))?;
        unsafe {
            dc.DrawTextLayout(Vector2::new(text_x, row_top + row_pad_v), layout, &dim, D2D1_DRAW_TEXT_OPTIONS_CLIP);
        }
    }
    if let Some(hit_rect) = hit {
        out_hits.push(PanelHitRegion {
            rect: hit_rect,
            action: PanelClickAction::LyricSeek(line_time as f32),
        });
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn draw_synced_viewport(
    dc: &ID2D1DeviceContext,
    fonts: &FontEngine,
    pal: &M3DarkPalette,
    accent_br: &ID2D1SolidColorBrush,
    vp: RectF,
    scale: f32,
    lyrics: &Lyrics,
    elapsed: f64,
    can_seek: bool,
    hovered_panel_idx: Option<usize>,
    out_hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    let dp = |v: f32| v * scale;
    let active_ink = brush(dc, pal.on_surface)?;
    let hover_ink = brush(dc, pal.on_surface.with_alpha(0.95))?;
    let active_bg = brush(dc, pal.primary.with_alpha(0.11))?;
    let hover_bg = brush(dc, pal.primary.with_alpha(0.08))?;

    let fmt_active = fonts.create_format(
        FAMILY_SANS, dp(16.0), FontEngine::weight_semibold(),
        DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, true,
    )?;
    let fmt_normal = fonts.create_format(
        FAMILY_SANS, dp(14.0), FontEngine::weight_normal(),
        DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, true,
    )?;

    let text_x = vp.x + dp(16.0);
    let text_w = (vp.w - dp(28.0)).max(dp(40.0));
    let max_line_h = dp(112.0);
    let line_gap = dp(8.0);
    let active_pad_v = dp(9.0);
    let row_pad_v = dp(5.0);
    let center_y = vp.y + vp.h * 0.45;

    let cur_opt = lyrics.line_at(elapsed);
    let (cur_bottom, next_start) = match cur_opt {
        Some(cur_idx) => {
            let raw = lyrics.lines[cur_idx].text.as_str();
            let instrumental = raw.is_empty();
            let display = if instrumental { INSTRUMENTAL_MARK } else { raw };
            let (layout, text_h) = measure_line(fonts, &fmt_active, display, text_w, max_line_h, dp(22.0))?;
            let box_h = text_h + active_pad_v * 2.0;
            let top = center_y - box_h * 0.5;
            let pill = RectF::new(vp.x + dp(2.0), top, vp.w - dp(4.0), box_h);
            let seekable_here = can_seek && !instrumental;
            let hovered = seekable_here && hovered_panel_idx == Some(out_hits.len());
            unsafe {
                dc.FillRoundedRectangle(&rrect(pill, dp(12.0)), &active_bg);
                if hovered {
                    dc.FillRoundedRectangle(&rrect(pill, dp(12.0)), &hover_bg);
                }
                let bar = RectF::new(vp.x + dp(6.0), top + dp(8.0), dp(3.0), (box_h - dp(16.0)).max(dp(10.0)));
                dc.FillRoundedRectangle(&rrect(bar, dp(1.5)), accent_br);
                let ink = if instrumental { accent_br } else { &active_ink };
                dc.DrawTextLayout(Vector2::new(text_x, top + active_pad_v), &layout, ink, D2D1_DRAW_TEXT_OPTIONS_CLIP);
            }
            if seekable_here
                && let Some(hit) = clamp_to_viewport(pill, vp)
                && hit.h >= dp(12.0)
            {
                out_hits.push(PanelHitRegion {
                    rect: hit,
                    action: PanelClickAction::LyricSeek(lyrics.lines[cur_idx].time as f32),
                });
            }

            let mut cursor_bottom = top - line_gap;
            for i in (0..cur_idx).rev() {
                if cursor_bottom <= vp.y {
                    break;
                }
                let line = &lyrics.lines[i];
                if line.text.is_empty() {
                    cursor_bottom -= dp(12.0);
                    continue;
                }
                let (layout, text_h) = measure_line(fonts, &fmt_normal, &line.text, text_w, max_line_h, dp(19.0))?;
                let row_h = text_h + row_pad_v * 2.0;
                let row_top = cursor_bottom - row_h;
                if row_top < vp.y {
                    break;
                }
                let base_alpha = match cur_idx - i { 1 => 0.50, 2 => 0.35, _ => 0.23 };
                let edge_fade = ((row_top + row_h * 0.5 - vp.y) / dp(42.0)).clamp(0.45, 1.0);
                draw_lyric_row(
                    dc, pal, vp, scale, text_x, row_top, row_h, row_pad_v,
                    base_alpha * edge_fade, &layout, line.time, can_seek,
                    &hover_bg, &hover_ink, hovered_panel_idx, out_hits,
                )?;
                cursor_bottom = row_top - line_gap;
            }
            (top + box_h, cur_idx + 1)
        }
        None => {
            let (layout, text_h) = measure_line(fonts, &fmt_active, INSTRUMENTAL_MARK, text_w, max_line_h, dp(22.0))?;
            let box_h = text_h + active_pad_v * 2.0;
            let top = vp.y + dp(6.0);
            let pill = RectF::new(vp.x + dp(2.0), top, vp.w - dp(4.0), box_h);
            let intro_ink = brush(dc, pal.primary.with_alpha(0.90))?;
            unsafe {
                dc.FillRoundedRectangle(&rrect(pill, dp(12.0)), &active_bg);
                let bar = RectF::new(vp.x + dp(6.0), top + dp(8.0), dp(3.0), (box_h - dp(16.0)).max(dp(10.0)));
                dc.FillRoundedRectangle(&rrect(bar, dp(1.5)), accent_br);
                dc.DrawTextLayout(Vector2::new(text_x, top + active_pad_v), &layout, &intro_ink, D2D1_DRAW_TEXT_OPTIONS_CLIP);
            }
            (top + box_h, 0)
        }
    };

    let mut cursor_top = cur_bottom + line_gap;
    for (i, line) in lyrics.lines.iter().enumerate().skip(next_start) {
        if cursor_top >= vp.bottom() {
            break;
        }
        if line.text.is_empty() {
            cursor_top += dp(12.0);
            continue;
        }
        let (layout, text_h) = measure_line(fonts, &fmt_normal, &line.text, text_w, max_line_h, dp(19.0))?;
        let row_h = text_h + row_pad_v * 2.0;
        if cursor_top + row_h > vp.bottom() {
            break;
        }
        let base_alpha = match i.saturating_sub(next_start) + 1 { 1 => 0.78, 2 => 0.58, 3 => 0.40, 4 => 0.28, _ => 0.20 };
        let edge_fade = ((vp.bottom() - (cursor_top + row_h * 0.5)) / dp(42.0)).clamp(0.45, 1.0);
        draw_lyric_row(
            dc, pal, vp, scale, text_x, cursor_top, row_h, row_pad_v,
            base_alpha * edge_fade, &layout, line.time, can_seek,
            &hover_bg, &hover_ink, hovered_panel_idx, out_hits,
        )?;
        cursor_top += row_h + line_gap;
    }

    Ok(())
}

fn draw_unsynced_viewport(
    dc: &ID2D1DeviceContext,
    fonts: &FontEngine,
    pal: &M3DarkPalette,
    vp: RectF,
    scale: f32,
    lyrics: &Lyrics,
    lyrics_scroll: usize,
) -> Result<()> {
    let dp = |v: f32| v * scale;
    let ink = brush(dc, pal.on_surface.with_alpha(0.92))?;
    let fmt = fonts.create_format(
        FAMILY_SANS, dp(14.0), FontEngine::weight_normal(),
        DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, true,
    )?;

    let start = lyrics_scroll.min(lyrics.lines.len().saturating_sub(1));
    let text_x = vp.x + dp(6.0);
    let text_w = (vp.w - dp(20.0)).max(dp(40.0));
    let max_line_h = dp(112.0);
    let mut y = vp.y + dp(4.0);
    let mut visible = 0usize;

    for line in &lyrics.lines[start..] {
        if y >= vp.bottom() {
            break;
        }
        if line.text.is_empty() {
            visible += 1;
            y += dp(14.0);
            continue;
        }
        let (layout, text_h) = measure_line(fonts, &fmt, &line.text, text_w, max_line_h, dp(19.0))?;
        if visible > 0 && y + text_h > vp.bottom() {
            break;
        }
        visible += 1;
        unsafe {
            dc.DrawTextLayout(Vector2::new(text_x, y), &layout, &ink, D2D1_DRAW_TEXT_OPTIONS_CLIP);
        }
        y += text_h + dp(9.0);
    }

    // Subtle scrollbar on the right edge when lyrics exceed one viewport.
    if lyrics.lines.len() > visible || start > 0 {
        let total = lyrics.lines.len().max(1) as f32;
        let vis = visible.max(1) as f32;
        let track_r = RectF::new(vp.right() - dp(4.5), vp.y + dp(6.0), dp(3.0), (vp.h - dp(12.0)).max(dp(20.0)));
        let max_scroll = lyrics.lines.len().saturating_sub(visible.max(1)).max(1) as f32;
        panels::draw_scrollbar(dc, track_r, vis / total, start as f32 / max_scroll, dp(22.0), pal)?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use caelestia_core::lyrics::{LyricLine, Lyrics};
    use caelestia_core::state::KeyboardLayoutState;
    use windows::core::Interface;
    use windows::Win32::{
        Graphics::{Direct2D::*, Imaging::*},
        System::Com::*,
    };

    #[test]
    fn lyrics_and_spectrum_hit_regions_respect_config_and_bounds() -> Result<()> {
        let mut config = ShellConfig::default();
        let palette = M3DarkPalette::caelestia_default();
        let audio = AudioState { volume: 0.65, ..Default::default() };
        let synced = Lyrics {
            synced: true,
            lines: vec![
                LyricLine { time: 8.0, text: "Lanterns drift above the harbor pier".into() },
                LyricLine { time: 20.0, text: "Salt wind humming through the cedar eaves and stone wall".into() },
                LyricLine { time: 35.0, text: "Soft lavender reflections across the midnight tide".into() },
            ],
        };
        let unsynced = Lyrics {
            synced: false,
            lines: synced.lines.iter().map(|l| LyricLine { time: 0.0, text: l.text.clone() }).collect(),
        };
        let spectrum = [0.7f32; SPECTRUM_BANDS];
        let base_media = MediaState {
            active: true,
            playing: true,
            can_seek: true,
            timeline: Some(MediaTimeline {
                position: 22.0,
                duration: 180.0,
                rate: 0.0,
                sampled_at: std::time::Instant::now(),
            }),
            title: "The Moon and the Tides".into(),
            artist: "Island Radio".into(),
            ..Default::default()
        };
        let unseekable = MediaState { can_seek: false, ..base_media.clone() };

        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
            let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let fonts = FontEngine::new()?;

            for (enabled, open, can_seek, lyr) in [
                (true, false, true, Some(&synced)),
                (true, false, true, Some(&unsynced)),
                (true, true, true, Some(&synced)),
                (true, true, false, Some(&synced)),
                (true, true, true, Some(&unsynced)),
                (false, true, true, Some(&synced)),
            ] {
                config.media.lyrics = enabled;
                let mut dash = Dashboard::new(1920., 1080., 1., 1770.);
                dash.select(1);
                dash.step(1.0);
                dash.lyrics_open = open;
                dash.lyrics_scroll = 1;
                let (dw, dh) = dash.size();
                let bmp = wic.CreateBitmap(dw as u32, dh as u32, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
                let target = factory.CreateWicBitmapRenderTarget(&bmp, &D2D1_RENDER_TARGET_PROPERTIES::default())?;
                let dc: ID2D1DeviceContext = target.cast()?;
                let snap = RenderSnapshot {
                    palette: &palette,
                    wall_luminance: 0.18,
                    config: &config,
                    motionwm: &Default::default(),
                    audio: &audio,
                    media: if can_seek { &base_media } else { &unseekable },
                    network: &Default::default(),
                    bluetooth: &Default::default(),
                    battery: &Default::default(),
                    lock_keys: &Default::default(),
                    keyboard_layout: &KeyboardLayoutState::default(),
                    weather: &Default::default(),
                    gauges: &Default::default(),
                    notifications: &[],
                    tray_icons: &[],
                    tasks: &Default::default(), active_icon: None,
                    active_preview: None,
                    brightness_pct: 0.6,
                    wifi_radio: None,
                    keep_awake: false,
                    startup_enabled: false,
                    wifi: &Default::default(),
                    bluetooth_devices: &[],
                    lyrics: lyr,
                    spectrum: &spectrum,
                };
                let mut hits = Vec::new();
                dc.BeginDraw();
                draw_dashboard_panel(
                    &dc, POINT::default(), 0, &fonts, &snap, &dash, &RenderCache::default(),
                    &PlaybackMotion::new(true), 0, 0.5, 0.4, 18., 31., 49., 27., None, &mut hits,
                )?;
                dc.EndDraw(None, None)?;

                for hit in &hits {
                    assert!(hit.rect.x >= 0. && hit.rect.y >= 0. && hit.rect.right() <= dw && hit.rect.bottom() <= dh);
                }
                let has_toggle = hits.iter().any(|h| h.action == PanelClickAction::LyricsToggle);
                let has_seek = hits.iter().any(|h| matches!(h.action, PanelClickAction::LyricSeek(_)));
                let has_play = hits.iter().any(|h| h.action == PanelClickAction::MediaPlayPause);
                assert_eq!(has_toggle, enabled);
                assert!(has_play);
                assert_eq!(has_seek, enabled && open && can_seek && lyr.is_some_and(|l| l.synced));
            }

            // Multi-session switcher chips (2 players and 4 players) across controls & overview.
            let two_sessions = MediaState {
                sessions: vec![
                    caelestia_core::state::MediaSessionInfo {
                        app_id: "Spotify.exe".into(),
                        occurrence: 0,
                        name: "Spotify".into(),
                        playing: true,
                        selected: true,
                    },
                    caelestia_core::state::MediaSessionInfo {
                        app_id: "Chrome".into(),
                        occurrence: 0,
                        name: "Chrome".into(),
                        playing: true,
                        selected: false,
                    },
                ],
                ..base_media.clone()
            };
            let four_sessions = MediaState {
                sessions: vec![
                    caelestia_core::state::MediaSessionInfo {
                        app_id: "Spotify.exe".into(),
                        occurrence: 0,
                        name: "Spotify".into(),
                        playing: true,
                        selected: true,
                    },
                    caelestia_core::state::MediaSessionInfo {
                        app_id: "Chrome".into(),
                        occurrence: 0,
                        name: "Chrome".into(),
                        playing: true,
                        selected: false,
                    },
                    caelestia_core::state::MediaSessionInfo {
                        app_id: "firefox.exe".into(),
                        occurrence: 0,
                        name: "Firefox".into(),
                        playing: false,
                        selected: false,
                    },
                    caelestia_core::state::MediaSessionInfo {
                        app_id: "vlc.exe".into(),
                        occurrence: 0,
                        name: "VLC".into(),
                        playing: false,
                        selected: false,
                    },
                ],
                ..base_media.clone()
            };
            for (tab, media_ref, lyr) in [
                (0u8, &two_sessions, None),
                (1u8, &two_sessions, None),
                (1u8, &two_sessions, Some(&synced)),
                (1u8, &two_sessions, Some(&unsynced)),
                (1u8, &four_sessions, None),
            ] {
                config.media.lyrics = true;
                let mut dash = Dashboard::new(1920., 1080., 1., 1770.);
                dash.select(tab);
                dash.step(1.0);
                let (dw, dh) = dash.size();
                let bmp = wic.CreateBitmap(dw as u32, dh as u32, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
                let target = factory.CreateWicBitmapRenderTarget(&bmp, &D2D1_RENDER_TARGET_PROPERTIES::default())?;
                let dc: ID2D1DeviceContext = target.cast()?;
                let snap = RenderSnapshot {
                    palette: &palette,
                    wall_luminance: 0.18,
                    config: &config,
                    motionwm: &Default::default(),
                    audio: &audio,
                    media: media_ref,
                    network: &Default::default(),
                    bluetooth: &Default::default(),
                    battery: &Default::default(),
                    lock_keys: &Default::default(),
                    keyboard_layout: &KeyboardLayoutState::default(),
                    weather: &Default::default(),
                    gauges: &Default::default(),
                    notifications: &[],
                    tray_icons: &[],
                    tasks: &Default::default(), active_icon: None,
                    active_preview: None,
                    brightness_pct: 0.6,
                    wifi_radio: None,
                    keep_awake: false,
                    startup_enabled: false,
                    wifi: &Default::default(),
                    bluetooth_devices: &[],
                    lyrics: lyr,
                    spectrum: &spectrum,
                };
                let mut hits = Vec::new();
                dc.BeginDraw();
                draw_dashboard_panel(
                    &dc, POINT::default(), 0, &fonts, &snap, &dash, &RenderCache::default(),
                    &PlaybackMotion::new(true), 0, 0.5, 0.4, 18., 31., 49., 27., None, &mut hits,
                )?;
                dc.EndDraw(None, None)?;

                for hit in &hits {
                    assert!(hit.rect.x >= 0. && hit.rect.y >= 0. && hit.rect.right() <= dw && hit.rect.bottom() <= dh);
                }
                if tab == 0 {
                    // Overview cycle pill appears before DashTab(1) so clicks switch players first.
                    let cycle_pos = hits.iter().position(|h| h.action == PanelClickAction::MediaCycleSession(1)).unwrap();
                    let tab_pos = hits.iter().rposition(|h| h.action == PanelClickAction::DashTab(1)).unwrap();
                    assert!(cycle_pos < tab_pos);
                } else if media_ref.sessions.len() <= 3 {
                    let chips: Vec<_> = hits
                        .iter()
                        .filter(|h| matches!(h.action, PanelClickAction::MediaSelectSession { .. }))
                        .collect();
                    assert_eq!(chips.len(), 2);
                    assert!(chips[0].rect.right() < chips[1].rect.x);
                } else {
                    let prev = hits.iter().find(|h| h.action == PanelClickAction::MediaCycleSession(-1)).unwrap();
                    let next = hits.iter().find(|h| h.action == PanelClickAction::MediaCycleSession(1)).unwrap();
                    assert!(prev.rect.right() < next.rect.x);
                }
            }
            CoUninitialize();
        }
        Ok(())
    }
}
