//! The notification center, grouped by app with quick toggles, and live toasts.
use super::*;
use windows::Win32::Graphics::DirectWrite::DWRITE_LINE_METRICS;

const PAD_X: f32 = 16.;
const PAD_RIGHT: f32 = 18.;
const HEADER_H: f32 = 52.;
const LIST_BOTTOM_PAD: f32 = 6.;
const FOOTER_H: f32 = 136.;
const MAX_LIST_H: f32 = 460.;
const EMPTY_H: f32 = HEADER_H + 166. + FOOTER_H;

const GROUP_HEADER_H: f32 = 36.;
const CARD_TWO_LINE_H: f32 = 70.;
const CARD_ONE_LINE_H: f32 = 56.;
const CARD_COMPACT_H: f32 = 42.;
const CARD_GAP: f32 = 6.;
const STACK_PEEK_EXTRA: f32 = 6.;
/// Short bodies fit on a single line at 346 logical px; longer ones get two lines.
const ONE_LINE_BODY_CHARS: usize = 44;

struct NotifGroup<'a> {
    app_name: &'a str,
    icon: Option<&'a SharedBitmap>,
    items: Vec<&'a NotificationItem>,
    expanded: bool,
}

enum ListRow<'a> {
    Header {
        app_name: &'a str,
        icon: Option<&'a SharedBitmap>,
        count: usize,
        expanded: bool,
    },
    Item {
        item: &'a NotificationItem,
        body_lines: u32,
        collapsed_more: usize,
    },
}

fn body_line_budget(body: &str) -> u32 {
    let mut len = 0usize;
    for word in body.split_whitespace() {
        if len > 0 {
            len += 1;
        }
        len += word.chars().count();
        if len > ONE_LINE_BODY_CHARS {
            return 2;
        }
    }
    if len == 0 { 0 } else { 1 }
}

fn group_notifications<'a>(items: &'a [NotificationItem], expanded: &[String]) -> Vec<NotifGroup<'a>> {
    let mut groups: Vec<NotifGroup<'a>> = Vec::new();
    for item in items {
        if let Some(group) = groups.iter_mut().find(|g| g.app_name == item.app_name) {
            if group.icon.is_none() && item.icon.is_some() {
                group.icon = item.icon.as_ref();
            }
            group.items.push(item);
        } else {
            groups.push(NotifGroup {
                app_name: item.app_name.as_str(),
                icon: item.icon.as_ref(),
                items: vec![item],
                expanded: false,
            });
        }
    }
    for group in &mut groups {
        group.expanded = group.items.len() > 1 && expanded.iter().any(|name| name == group.app_name);
    }
    groups
}

fn build_rows<'a>(items: &'a [NotificationItem], expanded: &[String]) -> Vec<ListRow<'a>> {
    let groups = group_notifications(items, expanded);
    let mut rows = Vec::with_capacity(groups.len() * 2);
    for group in groups {
        rows.push(ListRow::Header {
            app_name: group.app_name,
            icon: group.icon,
            count: group.items.len(),
            expanded: group.expanded,
        });
        if group.expanded {
            for item in group.items {
                rows.push(ListRow::Item {
                    item,
                    body_lines: body_line_budget(&item.body),
                    collapsed_more: 0,
                });
            }
        } else if let Some(&newest) = group.items.first() {
            rows.push(ListRow::Item {
                item: newest,
                body_lines: body_line_budget(&newest.body),
                collapsed_more: group.items.len().saturating_sub(1),
            });
        }
    }
    rows
}

fn card_height(body_lines: u32) -> f32 {
    match body_lines {
        0 => CARD_COMPACT_H,
        1 => CARD_ONE_LINE_H,
        _ => CARD_TWO_LINE_H,
    }
}

fn row_height(row: &ListRow<'_>) -> f32 {
    match row {
        ListRow::Header { .. } => GROUP_HEADER_H,
        ListRow::Item { body_lines, collapsed_more, .. } => {
            card_height(*body_lines) + CARD_GAP + if *collapsed_more > 0 { STACK_PEEK_EXTRA } else { 0. }
        }
    }
}

/// Minimum list height needed to display notification cards (at least the
/// tallest row, and the first group header plus its first card when present).
fn min_list_height_for_rows(rows: &[ListRow<'_>]) -> f32 {
    if rows.is_empty() {
        return 0.;
    }
    let tallest = rows.iter().map(row_height).fold(0.0f32, f32::max);
    let first_group = if matches!(rows.first(), Some(ListRow::Header { .. })) && rows.len() >= 2 {
        row_height(&rows[0]) + row_height(&rows[1])
    } else {
        tallest
    };
    tallest.max(first_group)
}

fn panel_has_footer(panel_h: f32, rows: &[ListRow<'_>]) -> bool {
    if rows.is_empty() {
        panel_h + 0.5 >= HEADER_H + FOOTER_H
    } else {
        let remaining = panel_h - HEADER_H - FOOTER_H - LIST_BOTTOM_PAD;
        remaining + 0.5 >= min_list_height_for_rows(rows)
    }
}

fn list_viewport_height(panel_h: f32, rows: &[ListRow<'_>]) -> f32 {
    let footer = if panel_has_footer(panel_h, rows) { FOOTER_H } else { 0. };
    (panel_h - HEADER_H - footer - LIST_BOTTOM_PAD).max(0.)
}

fn max_scroll_for_rows(rows: &[ListRow<'_>], list_h: f32) -> usize {
    if rows.is_empty() {
        return 0;
    }
    let mut used = 0.0f32;
    let mut fit_from = rows.len();
    for (i, row) in rows.iter().enumerate().rev() {
        let rh = row_height(row);
        if used + rh <= list_h + 0.5 {
            used += rh;
            fit_from = i;
        } else {
            break;
        }
    }
    fit_from.min(rows.len() - 1)
}

/// Height of the notification center in logical pixels, at most `max`.
pub fn notification_panel_height(items: &[NotificationItem], expanded: &[String], max: f32) -> f32 {
    if items.is_empty() {
        return EMPTY_H.min(max);
    }
    let rows = build_rows(items, expanded);
    let content_h: f32 = rows.iter().map(row_height).sum();
    let footer = if panel_has_footer(max, &rows) { FOOTER_H } else { 0. };
    (HEADER_H + content_h.min(MAX_LIST_H) + LIST_BOTTOM_PAD + footer).min(max)
}

/// How far the list can scroll in a panel of this height, in logical pixels.
pub fn notification_max_scroll(items: &[NotificationItem], expanded: &[String], height: f32) -> usize {
    let rows = build_rows(items, expanded);
    max_scroll_for_rows(&rows, list_viewport_height(height, &rows))
}

#[allow(clippy::too_many_arguments)]
pub fn draw_notifications_panel(
    dc: &ID2D1DeviceContext,
    offset: POINT,
    fonts: &FontEngine,
    cache: &super::super::RenderCache,
    snap: &RenderSnapshot<'_>,
    toast: Option<&NotificationItem>,
    expanded: &[String],
    first: usize,
    w: f32,
    h: f32,
    scale: f32,
    hover: Hover,
    hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    hits.clear();
    start(dc, offset);
    let p = &layered(snap);
    let ui = Panel::new(dc, fonts, p, r(0., 0., w, h), scale);
    if let Some(one) = toast {
        return draw_toast(&ui, cache, one, hover, hits);
    }

    let (w, h) = (ui.width(), ui.height());
    let rows = if snap.notifications.is_empty() {
        Vec::new()
    } else {
        build_rows(snap.notifications, expanded)
    };
    let has_footer = panel_has_footer(h, &rows);
    let footer_y = h - FOOTER_H;

    // Header: title, total count badge, and "Clear all" pill.
    let title_label = "Notifications";
    let title_w = ui.text_width_with(title_label, 17., true)?.min(w - 130.);
    ui.text(r(18., 12., title_w + 4., 28.), title_label, 17., p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;

    if !snap.notifications.is_empty() {
        let total = stack_fmt!(12, "{}", snap.notifications.len());
        let pill_w = (ui.text_width_with(total.as_str(), 11.5, true)? + 14.).max(22.);
        let pill_x = 18. + title_w + 10.;
        if pill_x + pill_w < w - 102. {
            let pill = r(pill_x, 16., pill_w, 20.);
            ui.fill(pill, 10., p.primary_container)?;
            ui.text(pill, total.as_str(), 11.5, p.on_primary_container, DWRITE_TEXT_ALIGNMENT_CENTER, true)?;
        }
        let clear = r(w - 92., 12., 76., 28.);
        ui.fill(clear, 14., p.surface_container_high)?;
        ui.fill(clear, 14., p.primary.with_alpha(0.16 * hover.at(hits.len())))?;
        ui.stroke_rounded(clear, 14., p.outline_variant.with_alpha(0.22))?;
        ui.text(clear, "Clear all", 12., p.primary, DWRITE_TEXT_ALIGNMENT_CENTER, true)?;
        hits.push(PanelHitRegion { rect: ui.px(clear), action: PanelClickAction::NotifClearAll });
    }

    // Body: either empty state or grouped scrollable list.
    let list_top = HEADER_H;
    let list_h = list_viewport_height(h, &rows);
    let list_bottom = list_top + list_h;

    if rows.is_empty() {
        draw_empty_state(&ui, r(0., list_top, w, list_h))?;
    } else {
        let max_scroll = max_scroll_for_rows(&rows, list_h);
        let first = first.min(max_scroll);
        let content_w = (w - PAD_X - PAD_RIGHT).max(0.);

        if max_scroll > 0 && list_h > 24. {
            let total_h: f32 = rows.iter().map(row_height).sum();
            let track = ui.px(r(w - 8.5, list_top + 4., 3., (list_h - 8.).max(16.)));
            draw_scrollbar(ui.dc, track, list_h / total_h.max(1.), first as f32 / max_scroll as f32, 20. * ui.scale, p)?;
        }

        let mut y = list_top;
        let visible = &rows[first..];
        for (i, row) in visible.iter().enumerate() {
            let rh = row_height(row);
            if y + rh > list_bottom + 0.5 {
                break;
            }
            // Avoid leaving an orphaned group header at the bottom without its first item.
            if matches!(row, ListRow::Header { .. })
                && y > list_top
                && let Some(next) = visible.get(i + 1)
                && matches!(next, ListRow::Item { .. })
                && y + rh + row_height(next) > list_bottom + 0.5
            {
                break;
            }
            draw_row(&ui, cache, row, y, content_w, hover, hits)?;
            y += rh;
        }
    }

    if has_footer {
        draw_quick_toggles(&ui, snap, footer_y, hover, hits)?;
    }
    Ok(())
}

fn draw_empty_state(ui: &Panel<'_>, area: RectF) -> Result<()> {
    if area.h < 34. {
        return Ok(());
    }
    let p = ui.p;
    if area.h >= 108. {
        let cy = area.y + area.h * 0.5;
        let emblem = r((area.w - 50.) * 0.5, cy - 48., 50., 50.);
        ui.fill(emblem, 25., p.surface_container_high)?;
        ui.fill(emblem, 25., p.primary.with_alpha(0.10))?;
        ui.stroke_rounded(emblem, 25., p.outline_variant.with_alpha(0.24))?;
        ui.icon(emblem, "notifications_none", 25., p.primary)?;
        ui.text(r(20., emblem.bottom() + 10., area.w - 40., 22.), "All caught up", 14.5, p.on_surface, DWRITE_TEXT_ALIGNMENT_CENTER, true)?;
        ui.text(
            r(20., emblem.bottom() + 33., area.w - 40., 18.),
            "No new notifications",
            12.,
            p.on_surface_variant,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            false,
        )?;
    } else {
        let cy = area.y + (area.h - 24.) * 0.5;
        let label = "All caught up";
        let label_w = ui.text_width_with(label, 13.5, true)?;
        let start_x = ((area.w - (24. + 8. + label_w)) * 0.5).max(16.);
        ui.icon(r(start_x, cy, 24., 24.), "notifications_none", 20., p.primary)?;
        ui.text(
            r(start_x + 30., cy, (area.w - start_x - 46.).max(0.), 24.),
            label,
            13.5,
            p.on_surface_variant,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            true,
        )?;
    }
    Ok(())
}

fn draw_row(
    ui: &Panel<'_>,
    cache: &super::super::RenderCache,
    row: &ListRow<'_>,
    y: f32,
    content_w: f32,
    hover: Hover,
    hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    let p = ui.p;
    match row {
        ListRow::Header { app_name, icon, count, expanded } => {
            let (right, display_name) = (PAD_X + content_w, display_app_name(app_name));
            let dismiss = r(right - 24., y + 6., 24., 24.);
            let count_buf = stack_fmt!(12, "{count}");
            let count_str = count_buf.as_str();
            let count_w = ui.text_width_with(count_str, 11., true)?;
            let pill_x = if *count > 1 {
                let pill_w = (count_w + 30.).max(46.);
                let px = dismiss.x - 6. - pill_w;
                let expand_hit = r(PAD_X, y + 4., (dismiss.x - PAD_X - 4.).max(0.), 28.);
                let hot = hover.at(hits.len());
                if hot > 0. { ui.fill(expand_hit, 10., p.on_surface.with_alpha(0.05 * hot))?; }
                let pill = r(px, y + 7., pill_w, 22.);
                let (bg, fg) = if *expanded { (p.surface_container_high, p.primary) } else { (p.primary_container.with_alpha(0.80), p.on_primary_container) };
                ui.fill(pill, 11., bg)?;
                if hot > 0. { ui.fill(pill, 11., p.primary.with_alpha(0.18 * hot))?; }
                ui.text(r(pill.x + 7., pill.y, count_w + 6., pill.h), count_str, 11., fg, DWRITE_TEXT_ALIGNMENT_CENTER, true)?;
                ui.icon(r(pill.right() - 21., pill.y, 18., pill.h), if *expanded { "expand_less" } else { "expand_more" }, 15., fg)?;
                hits.push(PanelHitRegion { rect: ui.px(expand_hit), action: PanelClickAction::NotifExpand((*app_name).to_owned()) });
                px
            } else {
                let pill_w = (count_w + 12.).max(20.);
                let px = dismiss.x - 6. - pill_w;
                let pill = r(px, y + 8., pill_w, 20.);
                ui.fill(pill, 10., p.surface_container_high)?;
                ui.text(pill, count_str, 11., p.on_surface_variant, DWRITE_TEXT_ALIGNMENT_CENTER, true)?;
                px
            };
            draw_app_icon(ui, cache, r(PAD_X, y + 7., 22., 22.), 6., *icon, display_name)?;
            ui.text(r(PAD_X + 30., y + 7., (pill_x - (PAD_X + 30.) - 8.).max(0.), 22.), display_name, 12.5, p.on_surface, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
            ui.dismiss_btn(dismiss, 14.5, hover, p.outline, PanelClickAction::NotifDismissGroup((*app_name).to_owned()), hits)
        }
        ListRow::Item { item, body_lines, collapsed_more } => {
            let card_h = card_height(*body_lines);
            let card = r(PAD_X, y, content_w, card_h);
            if *collapsed_more > 0 {
                let peek = r(card.x + 12., card.bottom() - 6., card.w - 24., 11.);
                ui.fill(peek, 9., p.surface_container_high.with_alpha(0.60))?;
                ui.stroke_rounded(peek, 9., p.outline_variant.with_alpha(0.32))?;
            }
            ui.fill(card, 14., p.surface_container)?;
            ui.stroke_rounded(card, 14., p.outline_variant.with_alpha(0.24))?;
            let has_body = *body_lines > 0;
            let dismiss_y = if has_body { card.y + 6. } else { card.y + (card_h - 24.) * 0.5 };
            let dismiss = r(card.right() - 28., dismiss_y, 24., 24.);
            ui.dismiss_btn(dismiss, 14., hover, p.on_surface_variant, PanelClickAction::NotifDismiss(item.id), hits)?;

            let title_y = if has_body { card.y + 8. } else { card.y + (card_h - 20.) * 0.5 };
            let time = item.time_label.trim();
            let time_w = if time.is_empty() { 0. } else { 40. };
            if !time.is_empty() {
                ui.text(
                    r(dismiss.x - time_w - 2., title_y, time_w, 20.),
                    time,
                    11.,
                    p.on_surface_variant,
                    DWRITE_TEXT_ALIGNMENT_TRAILING,
                    false,
                )?;
            }
            let title_x = card.x + 12.;
            let title_right = if time.is_empty() { dismiss.x - 4. } else { dismiss.x - time_w - 8. };
            let title = if item.title.trim().is_empty() { display_app_name(&item.app_name) } else { item.title.trim() };
            ui.text(
                r(title_x, title_y, (title_right - title_x).max(0.), 20.),
                title,
                13.5,
                p.on_surface,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                true,
            )?;

            if has_body {
                let body_h = if *body_lines == 1 { 18. } else { 33. };
                draw_clamped_body(
                    ui,
                    r(title_x, card.y + 30., card.w - 24., body_h),
                    &item.body,
                    12.,
                    p.on_surface_variant,
                    *body_lines,
                )?;
            }
            Ok(())
        }
    }
}

struct QuickTile {
    glyph: &'static str,
    label: &'static str,
    active: bool,
    error_when_off: bool,
    action: PanelClickAction,
}

fn draw_quick_toggles(
    ui: &Panel<'_>,
    snap: &RenderSnapshot<'_>,
    footer_y: f32,
    hover: Hover,
    hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    let (p, w) = (ui.p, ui.width());
    ui.line(PAD_X, footer_y, w - PAD_X * 2.)?;

    let mut tiles = Vec::with_capacity(6);
    if let Some(wifi_on) = snap.wifi_radio {
        tiles.push(QuickTile {
            glyph: if wifi_on { "wifi" } else { "wifi_off" },
            label: "Wi-Fi",
            active: wifi_on,
            error_when_off: false,
            action: PanelClickAction::WifiSwitch,
        });
    }
    if snap.bluetooth.available {
        tiles.push(QuickTile {
            glyph: if snap.bluetooth.powered { "bluetooth" } else { "bluetooth_disabled" },
            label: "Bluetooth",
            active: snap.bluetooth.powered,
            error_when_off: false,
            action: PanelClickAction::BluetoothSwitch,
        });
    }
    let mic_on = !snap.audio.mic_muted;
    tiles.push(QuickTile {
        glyph: if mic_on { "mic" } else { "mic_off" },
        label: if mic_on { "Mic" } else { "Mic muted" },
        active: mic_on,
        error_when_off: true,
        action: PanelClickAction::MicToggleMute,
    });
    tiles.push(QuickTile {
        glyph: "coffee",
        label: "Keep awake",
        active: snap.keep_awake,
        error_when_off: false,
        action: PanelClickAction::KeepAwake,
    });
    tiles.push(QuickTile {
        glyph: "screenshot_monitor",
        label: "Screenshot",
        active: false,
        error_when_off: false,
        action: PanelClickAction::Screenshot,
    });
    tiles.push(QuickTile {
        glyph: "settings",
        label: "Settings",
        active: false,
        error_when_off: false,
        action: PanelClickAction::SettingsPage,
    });

    // Always lays out as 2 balanced rows: 3+3 (6), 3+2 (5), or 2+2 (4).
    let first_row = tiles.len().div_ceil(2);
    let (row0, row1) = tiles.split_at(first_row);
    let tile_h = 52.;
    let gap = 8.;
    let inner_w = w - PAD_X * 2.;

    for (row_idx, row_tiles) in [row0, row1].into_iter().enumerate() {
        if row_tiles.is_empty() {
            continue;
        }
        let cols = row_tiles.len();
        let tile_w = (inner_w - gap * (cols - 1) as f32) / cols as f32;
        let ty = footer_y + 10. + row_idx as f32 * (tile_h + gap);
        for (col_idx, tile) in row_tiles.iter().enumerate() {
            let tx = PAD_X + col_idx as f32 * (tile_w + gap);
            let rect = r(tx, ty, tile_w, tile_h);
            let hot = hover.at(hits.len());
            let (bg, hover_tint, icon_fg, text_fg) = if tile.active {
                (p.primary, p.on_primary.with_alpha(0.12 * hot), p.on_primary, p.on_primary)
            } else {
                let icon_col = if tile.error_when_off { p.error } else { p.primary };
                (p.surface_container_high, p.primary.with_alpha(0.14 * hot), icon_col, p.on_surface)
            };
            ui.fill(rect, 14., bg)?;
            if !tile.active {
                ui.stroke_rounded(rect, 14., p.outline_variant.with_alpha(0.22))?;
            }
            if hot > 0. {
                ui.fill(rect, 14., hover_tint)?;
            }
            ui.icon(r(rect.x, rect.y + 7., rect.w, 21.), tile.glyph, 19., icon_fg)?;
            ui.text(
                r(rect.x + 6., rect.y + 29., (rect.w - 12.).max(0.), 17.),
                tile.label,
                11.5,
                text_fg,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                true,
            )?;
            hits.push(PanelHitRegion { rect: ui.px(rect), action: tile.action.clone() });
        }
    }
    Ok(())
}

fn draw_toast(
    ui: &Panel<'_>,
    cache: &super::super::RenderCache,
    item: &NotificationItem,
    hover: Hover,
    hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    let (p, w, h) = (ui.p, ui.width(), ui.height());
    let name = display_app_name(&item.app_name);
    let title = if item.title.trim().is_empty() { name } else { item.title.trim() };
    let has_body = !item.body.trim().is_empty();

    let icon_sz = 42.;
    let icon_y = if has_body { 19. } else { (h - icon_sz) * 0.5 };
    draw_app_icon(ui, cache, r(16., icon_y, icon_sz, icon_sz), 12., item.icon.as_ref(), name)?;

    let dismiss = r(w - 38., 11., 26., 26.);
    ui.dismiss_btn(dismiss, 15., hover, p.on_surface_variant, PanelClickAction::NotifDismiss(item.id), hits)?;

    let x = 70.;
    let time = item.time_label.trim();
    let time_w = if time.is_empty() { 0. } else { 42. };
    let header_y = if has_body { 15. } else { (h - 44.) * 0.5 };

    if !time.is_empty() {
        ui.text(
            r(dismiss.x - time_w - 2., header_y, time_w, 18.),
            time,
            11.,
            p.on_surface_variant,
            DWRITE_TEXT_ALIGNMENT_TRAILING,
            false,
        )?;
    }
    let name_right = if time.is_empty() { dismiss.x - 4. } else { dismiss.x - time_w - 8. };
    ui.text(
        r(x, header_y, (name_right - x).max(0.), 18.),
        name,
        11.5,
        p.primary,
        DWRITE_TEXT_ALIGNMENT_LEADING,
        true,
    )?;
    ui.text(
        r(x, header_y + 20., (w - x - 16.).max(0.), 22.),
        title,
        14.5,
        p.on_surface,
        DWRITE_TEXT_ALIGNMENT_LEADING,
        true,
    )?;

    if has_body {
        draw_clamped_body(
            ui,
            r(x, header_y + 44., (w - x - 16.).max(0.), (h - header_y - 54.).max(18.)),
            &item.body,
            12.5,
            p.on_surface_variant,
            2,
        )?;
    }
    Ok(())
}

fn display_app_name(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.is_empty() { "Notification" } else { trimmed }
}

fn contains_ascii_icase(haystack: &str, needle: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

fn fallback_app_glyph(app_name: &str) -> &'static str {
    match app_category_icon(app_name) {
        "desktop_windows" => {
        if contains_ascii_icase(app_name, "calendar") { "calendar_month" }
        else if ["mail", "outlook", "thunderbird"].iter().any(|k| contains_ascii_icase(app_name, k)) { "mail" }
        else if ["message", "whatsapp", "signal"].iter().any(|k| contains_ascii_icase(app_name, k)) { "chat" }
        else if ["clock", "alarm", "timer"].iter().any(|k| contains_ascii_icase(app_name, k)) { "alarm" }
        else if contains_ascii_icase(app_name, "weather") { "cloud" }
        else if ["security", "defender"].iter().any(|k| contains_ascii_icase(app_name, k)) { "shield" }
        else if ["settings", "update"].iter().any(|k| contains_ascii_icase(app_name, k)) { "settings" }
        else { "notifications" }
        }
        icon => icon,
    }
}

fn draw_app_icon(
    ui: &Panel<'_>,
    cache: &super::super::RenderCache,
    slot: RectF,
    radius: f32,
    icon: Option<&SharedBitmap>,
    app_name: &str,
) -> Result<()> {
    if let Some(bmp) = icon
        && bmp.0 > 0
        && bmp.1 > 0
    {
        let (bw, bh) = (bmp.0 as f32, bmp.1 as f32);
        let fit = (slot.w / bw).min(slot.h / bh);
        let (dw, dh) = (bw * fit, bh * fit);
        let dst = r(slot.x + (slot.w - dw) * 0.5, slot.y + (slot.h - dh) * 0.5, dw, dh);
        if bmp.0 != bmp.1 {
            ui.fill(slot, radius, ui.p.surface_container_highest.with_alpha(0.55))?;
        }
        if let Ok(gpu_bmp) = cache.icon(ui.dc, bmp)
            && super::super::draw_rounded_bitmap(ui.dc, &gpu_bmp, ui.px(dst), radius * ui.scale).is_ok()
        {
            return Ok(());
        }
    }
    ui.fill(slot, radius, ui.p.primary.with_alpha(0.14))?;
    ui.icon(slot, fallback_app_glyph(app_name), (slot.h * 0.54).clamp(13., 22.), ui.p.primary)
}

fn trim_ellipsis_tail(s: &mut String) {
    while let Some(ch) = s.chars().last() {
        if ch.is_whitespace() || matches!(ch, ',' | ';' | ':' | '.' | '-' | '–' | '—' | '(' | '[') {
            s.pop();
        } else {
            break;
        }
    }
}

fn collapse_whitespace<'a>(raw: &'a str) -> std::borrow::Cow<'a, str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return std::borrow::Cow::Borrowed("");
    }
    let has_run = trimmed.as_bytes().windows(2).any(|w| w[0].is_ascii_whitespace() && w[1].is_ascii_whitespace())
        || trimmed.bytes().any(|b| matches!(b, b'\n' | b'\r' | b'\t'));
    if !has_run && !trimmed.contains(|c: char| c.is_whitespace() && c != ' ') {
        return std::borrow::Cow::Borrowed(trimmed);
    }
    let mut out = String::with_capacity(trimmed.len());
    for word in trimmed.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    std::borrow::Cow::Owned(out)
}

/// Draws wrapped body text clamped to `max_lines` with a trailing ellipsis when truncated.
fn draw_clamped_body(
    ui: &Panel<'_>,
    bounds: RectF,
    raw: &str,
    size: f32,
    color: Rgba,
    max_lines: u32,
) -> Result<()> {
    let clean = collapse_whitespace(raw);
    if clean.is_empty() || bounds.w <= 1. || bounds.h <= 1. || max_lines == 0 {
        return Ok(());
    }
    let px = ui.px(bounds);
    let fmt = ui.fonts.create_format(
        FAMILY_SANS,
        size * ui.scale,
        FontEngine::weight_normal(),
        DWRITE_TEXT_ALIGNMENT_LEADING,
        DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
        true,
    )?;
    let mut layout = ui.fonts.layout(&fmt, &clean, px.w, px.h)?;
    let mut metrics = Default::default();
    unsafe { layout.GetMetrics(&mut metrics)? };

    if metrics.lineCount > max_lines {
        let count = metrics.lineCount as usize;
        let mut stack_lm = [DWRITE_LINE_METRICS::default(); 8];
        let mut heap_lm = Vec::new();
        let line_metrics: &mut [DWRITE_LINE_METRICS] = if count <= stack_lm.len() {
            &mut stack_lm[..count]
        } else {
            heap_lm.resize(count, DWRITE_LINE_METRICS::default());
            heap_lm.as_mut_slice()
        };
        let mut actual = 0u32;
        unsafe { layout.GetLineMetrics(Some(line_metrics), &mut actual)? };
        let utf16_cap: usize = line_metrics
            .iter()
            .take((actual as usize).min(max_lines as usize))
            .map(|l| l.length as usize)
            .sum();

        let mut byte_end = 0usize;
        let mut u16_seen = 0usize;
        for (idx, ch) in clean.char_indices() {
            if u16_seen + ch.len_utf16() > utf16_cap {
                break;
            }
            u16_seen += ch.len_utf16();
            byte_end = idx + ch.len_utf8();
        }
        // Binary search on char boundaries with a single reused String buffer.
        let mut probe = String::with_capacity(byte_end + '…'.len_utf8());
        let (mut lo, mut hi) = (0usize, byte_end);
        let mut best_layout = None;
        while lo <= hi {
            let mid = (lo + hi) / 2;
            let mut end = mid;
            while end > 0 && !clean.is_char_boundary(end) {
                end -= 1;
            }
            probe.clear();
            probe.push_str(&clean[..end]);
            trim_ellipsis_tail(&mut probe);
            let trimmed_len = probe.len();
            probe.push('…');
            let test_layout = ui.fonts.layout(&fmt, &probe, px.w, px.h)?;
            let mut m = Default::default();
            unsafe { test_layout.GetMetrics(&mut m)? };
            if m.lineCount <= max_lines {
                best_layout = Some(test_layout);
                if trimmed_len == byte_end || mid == hi {
                    break;
                }
                lo = mid + 1;
            } else if end == 0 {
                best_layout = Some(test_layout);
                break;
            } else {
                hi = end - 1;
            }
        }
        if let Some(found) = best_layout {
            layout = found;
        }
    }

    let br = brush(ui.dc, color)?;
    unsafe {
        ui.dc.DrawTextLayout(Vector2::new(px.x, px.y), &layout, &br, D2D1_DRAW_TEXT_OPTIONS_CLIP);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use caelestia_core::config::ShellConfig;
    use caelestia_core::state::KeyboardLayoutState;
    use windows::Win32::{
        Graphics::{Direct2D::*, Imaging::*},
        System::Com::*,
    };
    use windows::core::Interface;

    fn fake_item(id: u32, app: &str, title: &str, body: &str, time: &str, icon: Option<SharedBitmap>) -> NotificationItem {
        NotificationItem {
            id,
            app_name: app.into(),
            title: title.into(),
            body: body.into(),
            time_label: time.into(),
            icon,
        }
    }

    fn make_fake_icon(bgra_primary: [u8; 4], bgra_accent: [u8; 4]) -> SharedBitmap {
        let size = 48u32;
        let mut px = vec![0u8; (size * size * 4) as usize];
        for y in 0..size {
            for x in 0..size {
                let dx = x as f32 - size as f32 * 0.5;
                let dy = y as f32 - size as f32 * 0.5;
                let dist = dx.hypot(dy);
                let col = if dist < size as f32 * 0.24 {
                    bgra_accent
                } else {
                    let t = y as f32 / size as f32;
                    [
                        ((bgra_primary[0] as f32) * (1. - 0.22 * t)) as u8,
                        ((bgra_primary[1] as f32) * (1. - 0.22 * t)) as u8,
                        ((bgra_primary[2] as f32) * (1. - 0.22 * t)) as u8,
                        255,
                    ]
                };
                let idx = ((y * size + x) * 4) as usize;
                px[idx..idx + 4].copy_from_slice(&col);
            }
        }
        SharedBitmap::new((size, size, px))
    }

    #[test]
    fn groups_order_by_newest_and_scroll_matches_height() {
        let items = vec![
            fake_item(10, "Discord", "Alex", "Ready for the build?", "14:22", None),
            fake_item(9, "Calendar", "Design sync", "Starts in 10 minutes", "14:15", None),
            fake_item(8, "Discord", "Sam", "Pushed the shader fix", "14:10", None),
            fake_item(7, "Discord", "Maya", "Screenshots look clean", "13:58", None),
            fake_item(6, "Mail", "Release notes", "", "13:40", None),
        ];

        // Collapsed: 3 groups (Discord, Calendar, Mail) -> 6 rows.
        let collapsed_rows = build_rows(&items, &[]);
        assert_eq!(collapsed_rows.len(), 6);
        assert!(matches!(collapsed_rows[0], ListRow::Header { app_name: "Discord", count: 3, expanded: false, .. }));
        assert!(matches!(collapsed_rows[1], ListRow::Item { item, collapsed_more: 2, .. } if item.id == 10));
        assert!(matches!(collapsed_rows[2], ListRow::Header { app_name: "Calendar", count: 1, expanded: false, .. }));
        assert!(matches!(collapsed_rows[4], ListRow::Header { app_name: "Mail", count: 1, expanded: false, .. }));

        // Expanded Discord: 3 items shown -> 8 rows.
        let exp = vec!["Discord".to_owned()];
        let expanded_rows = build_rows(&items, &exp);
        assert_eq!(expanded_rows.len(), 8);
        assert!(matches!(expanded_rows[0], ListRow::Header { app_name: "Discord", count: 3, expanded: true, .. }));
        assert!(matches!(expanded_rows[3], ListRow::Item { item, collapsed_more: 0, .. } if item.id == 7));

        let full_h = notification_panel_height(&items, &exp, 900.);
        assert!(full_h <= 900.);
        assert_eq!(notification_max_scroll(&items, &exp, full_h), 0);

        let tight_h = notification_panel_height(&items, &exp, 360.);
        assert!((tight_h - 360.).abs() < 0.01);
        let max_s = notification_max_scroll(&items, &exp, tight_h);
        assert!(max_s > 0 && max_s < expanded_rows.len());

        // Empty panel height includes the quick toggles footer.
        let empty_h = notification_panel_height(&[], &[], 900.);
        assert!(empty_h >= HEADER_H + FOOTER_H + 100.);
        assert_eq!(notification_max_scroll(&[], &[], empty_h), 0);

        // Compact 720p @ 200% (max = 234): drop the footer so cards remain visible and scrollable.
        let short_items = vec![
            fake_item(1, "Mail", "One", "", "10:00", None),
            fake_item(2, "Chat", "Two", "", "10:01", None),
            fake_item(3, "Calendar", "Three", "", "10:02", None),
        ];
        let short_rows = build_rows(&short_items, &[]);
        let compact_h = notification_panel_height(&short_items, &[], 234.);
        assert!((compact_h - 234.).abs() < 0.01);
        assert!(!panel_has_footer(compact_h, &short_rows));
        let compact_list_h = list_viewport_height(compact_h, &short_rows);
        assert!(compact_list_h >= min_list_height_for_rows(&short_rows));
        let compact_scroll = notification_max_scroll(&short_items, &[], compact_h);
        assert!(compact_scroll > 0 && compact_scroll < short_rows.len());

        // Single notification with plenty of space still keeps the footer.
        let single_h = notification_panel_height(&short_items[..1], &[], 640.);
        let single_rows = build_rows(&short_items[..1], &[]);
        assert!(panel_has_footer(single_h, &single_rows));
    }

    #[test]
    fn render_notification_views() -> Result<()> {
        let config = ShellConfig::default();
        let palette = M3DarkPalette::caelestia_default();
        let light = M3DarkPalette::light();

        let discord_icon = make_fake_icon([242, 101, 88, 255], [255, 255, 255, 255]);
        let spotify_icon = make_fake_icon([96, 215, 29, 255], [20, 24, 20, 255]);
        let code_icon = make_fake_icon([204, 122, 0, 255], [255, 255, 255, 255]);

        let items = vec![
            fake_item(
                101,
                "Discord",
                "Alex Rivera — #design-review-and-polish-channel-with-a-very-long-name",
                "Uploaded the revised Material 3 notification mockups with grouped stacks, real app icons, and quick toggles at the bottom so everything fits without overflow.",
                "14:28",
                Some(discord_icon.clone()),
            ),
            fake_item(
                102,
                "Calendar",
                "Weekly Windows Shell Sync",
                "Starts in 10 minutes · Room 4B",
                "14:20",
                None,
            ),
            fake_item(
                103,
                "Discord",
                "Sam Chen",
                "Checked high-DPI 175% scaling and ellipsis trimming on narrow cards.",
                "14:12",
                Some(discord_icon.clone()),
            ),
            fake_item(
                104,
                "Discord",
                "Maya Patel",
                "Looks super crisp!",
                "14:03",
                Some(discord_icon.clone()),
            ),
            fake_item(
                105,
                "Spotify",
                "Release Radar Updated",
                "New tracks from Island Radio, Tycho, and 14 other artists you follow are ready to play.",
                "13:45",
                Some(spotify_icon),
            ),
            fake_item(
                106,
                "Visual Studio Code — Insiders Edition",
                "Build succeeded in 1.4s",
                "",
                "13:12",
                Some(code_icon),
            ),
            fake_item(
                107,
                "Mail",
                "Flight itinerary confirmation for your upcoming trip to Tokyo",
                "Check-in opens 24 hours before departure.",
                "11:05",
                None,
            ),
        ];

        let expanded = vec!["Discord".to_owned()];
        let bt_on = BluetoothState { available: true, powered: true, connected_count: 1 };
        let bt_none = BluetoothState { available: false, powered: false, connected_count: 0 };
        let audio_live = AudioState { volume: 0.7, mic_volume: 0.5, mic_muted: false, ..Default::default() };
        let audio_muted = AudioState { volume: 0.7, mic_volume: 0.5, mic_muted: true, ..Default::default() };

        let mut base_snap = RenderSnapshot {
            palette: &palette,
            wall_luminance: 0.18,
            config: &config,
            motionwm: &Default::default(),
            audio: &audio_live,
            media: &Default::default(),
            network: &Default::default(),
            bluetooth: &bt_on,
            battery: &Default::default(),
            lock_keys: &Default::default(),
            keyboard_layout: &KeyboardLayoutState::default(),
            weather: &Default::default(),
            gauges: &Default::default(),
            notifications: &items,
            tray_icons: &[],
            tasks: &Default::default(), active_icon: None,
            active_preview: None,
            brightness_pct: 0.6,
            wifi_radio: Some(true),
            keep_awake: true,
            startup_enabled: false,
            wifi: &Default::default(),
            bluetooth_devices: &[],
            lyrics: None,
            spectrum: &[],
        };

        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
            let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let fonts = FontEngine::new()?;

            type NotifCase<'a> = (&'a str, f32, Option<&'a NotificationItem>, &'a [NotificationItem], &'a [String], usize, f32, bool, bool, bool, bool);
            let cases: &[NotifCase<'_>] = &[
                // name, scale, toast, list, expanded, first, max_h, wifi, bt, mic_muted, light_mode
                ("notif_collapsed_1x", 1.0, None, &items, &[], 0, 680., true, true, false, false),
                ("notif_expanded_1x", 1.0, None, &items, &expanded, 0, 680., true, true, true, false),
                ("notif_scrolled_1x", 1.0, None, &items, &expanded, 3, 520., true, true, false, false),
                ("notif_empty_1x", 1.0, None, &[], &[], 0, 680., true, true, false, false),
                ("notif_5toggles_1x", 1.0, None, &items[..3], &[], 0, 680., true, false, false, false),
                ("notif_4toggles_1x", 1.0, None, &items[..3], &[], 0, 680., false, false, true, false),
                ("notif_toast_1x", 1.0, Some(&items[0]), &items, &[], 0, 116., true, true, false, false),
                ("notif_toast_fallback_1x", 1.0, Some(&items[1]), &items, &[], 0, 116., true, true, false, false),
                ("notif_expanded_175x", 1.75, None, &items, &expanded, 0, 680., true, true, false, false),
                ("notif_toast_175x", 1.75, Some(&items[0]), &items, &[], 0, 116., true, true, false, false),
                ("notif_light_1x", 1.0, None, &items, &[], 0, 680., true, true, false, true),
            ];

            for &(name, scale, toast, list, exp, first, max_h, has_wifi, has_bt, mic_muted, is_light) in cases {
                base_snap.notifications = list;
                base_snap.wifi_radio = if has_wifi { Some(true) } else { None };
                base_snap.bluetooth = if has_bt { &bt_on } else { &bt_none };
                base_snap.audio = if mic_muted { &audio_muted } else { &audio_live };
                base_snap.palette = if is_light { &light } else { &palette };

                let (lw, lh) = if toast.is_some() {
                    (360., 116.)
                } else {
                    (380., notification_panel_height(list, exp, max_h))
                };
                let (pw, ph) = ((lw * scale).round() as u32, (lh * scale).round() as u32);

                let bitmap = wic.CreateBitmap(pw, ph, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
                let target = factory.CreateWicBitmapRenderTarget(&bitmap, &D2D1_RENDER_TARGET_PROPERTIES::default())?;
                let dc: ID2D1DeviceContext = target.cast()?;
                let mut hits = Vec::new();
                dc.BeginDraw();
                draw_notifications_panel(
                    &dc,
                    POINT::default(),
                    &fonts,
                    &super::super::RenderCache::default(),
                    &base_snap,
                    toast,
                    exp,
                    first,
                    pw as f32,
                    ph as f32,
                    scale,
                    Hover { index: Some(1), strength: 0.9 },
                    &mut hits,
                )?;
                dc.EndDraw(None, None)?;

                for (i, hit) in hits.iter().enumerate() {
                    assert!(
                        hit.rect.x >= 0.
                            && hit.rect.y >= 0.
                            && hit.rect.right() <= pw as f32 + 0.5
                            && hit.rect.bottom() <= ph as f32 + 0.5,
                        "{name}: out-of-bounds hit {hit:?} for {pw}x{ph}"
                    );
                    for other in &hits[i + 1..] {
                        let overlap_x = hit.rect.x < other.rect.right() && other.rect.x < hit.rect.right();
                        let overlap_y = hit.rect.y < other.rect.bottom() && other.rect.y < hit.rect.bottom();
                        assert!(
                            !(overlap_x && overlap_y),
                            "{name}: overlapping hits {hit:?} and {other:?}"
                        );
                    }
                }
                if toast.is_some() {
                    assert_eq!(hits.len(), 1, "{name}");
                } else {
                    let expected_toggles = 4 + usize::from(has_wifi) + usize::from(has_bt);
                    let toggle_count = hits
                        .iter()
                        .filter(|h| {
                            matches!(
                                h.action,
                                PanelClickAction::WifiSwitch
                                    | PanelClickAction::BluetoothSwitch
                                    | PanelClickAction::MicToggleMute
                                    | PanelClickAction::KeepAwake
                                    | PanelClickAction::Screenshot
                                    | PanelClickAction::SettingsPage
                            )
                        })
                        .count();
                    assert_eq!(toggle_count, expected_toggles, "{name}");
                }

                if let Some(dir) = std::env::var_os("SHELL_RENDER_DIR") {
                    let mut pixels = vec![0u8; (pw * ph * 4) as usize];
                    bitmap.CopyPixels(std::ptr::null(), pw * 4, &mut pixels)?;
                    for p in pixels.as_chunks_mut::<4>().0 {
                        let a = 255 - p[3] as u16;
                        for (v, c) in p.iter_mut().zip([
                            base_snap.palette.surface.b,
                            base_snap.palette.surface.g,
                            base_snap.palette.surface.r,
                        ]) {
                            *v = v.saturating_add((a * c as u16 / 255) as u8);
                        }
                        p[3] = 255;
                    }
                    let out_dir = std::path::PathBuf::from(dir);
                    let _ = std::fs::create_dir_all(&out_dir);
                    crate::write_png(&out_dir.join(format!("{name}.png")), pw, ph, &pixels);
                }
            }
        }
        Ok(())
    }
}
